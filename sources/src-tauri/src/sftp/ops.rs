//! SFTP 文件操作（P2.2，PLAN §5 2.2）：list/stat/mkdir/remove/rename。
//!
//! 全部为无状态转发：`SftpSession` 由 manager 的数据连接持有（Arc 共享，
//! 支持并发操作）；LRU 目录缓存（TTL 60s）在 P2.4 追加，本层保持纯函数式。

use russh_sftp::client::SftpSession;
use russh_sftp::protocol::{FileAttributes, SftpString};
use serde::Serialize;

use crate::ssh::client::SshError;

pub(crate) fn sftp_err(e: impl std::fmt::Display) -> SshError {
    SshError::Other(format!("SFTP 错误：{e}"))
}

/// 文件条目（FileBrowser 表格行；serde camelCase 给前端）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    /// 文件大小（字节）；目录/特殊文件可能为 None
    pub size: Option<u64>,
    /// Unix 权限位（rwxrwxrwx）；前端渲染权限串
    pub permissions: Option<u32>,
    /// 修改时间（Unix 秒）
    pub modified: Option<u32>,
}

impl FileEntry {
    fn from_parts(name: SftpString, path: SftpString, attrs: FileAttributes) -> Self {
        Self {
            name: name.to_string_lossy().into_owned(),
            path: path.to_string_lossy().into_owned(),
            is_dir: attrs.is_dir(),
            is_symlink: attrs.is_symlink(),
            size: attrs.size,
            permissions: attrs.permissions,
            modified: attrs.mtime,
        }
    }
}

/// 列目录（read_dir 一次性取回全部条目；万级目录的缓存/分页在 P2.4）。
pub async fn list(sftp: &SftpSession, path: &str) -> Result<Vec<FileEntry>, SshError> {
    let dir = sftp.read_dir(path).await.map_err(sftp_err)?;
    Ok(dir
        .map(|e| {
            FileEntry::from_parts(e.file_name(), e.path(), e.metadata())
        })
        .collect())
}

/// 用户主目录绝对路径（canonicalize "."；FileBrowser 初始目录）。
pub async fn cwd(sftp: &SftpSession) -> Result<String, SshError> {
    sftp.canonicalize(".")
        .await
        .map(|s| s.to_string_lossy().into_owned())
        .map_err(sftp_err)
}

/// 单条目 stat（symlink 不解析，取链接本身属性）。
pub async fn stat(sftp: &SftpSession, path: &str) -> Result<FileEntry, SshError> {
    let attrs = sftp.symlink_metadata(path).await.map_err(sftp_err)?;
    let name = std::path::Path::new(path)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string());
    Ok(FileEntry::from_parts(
        SftpString::from(name.clone()),
        SftpString::from(path.to_string()),
        attrs,
    ))
}

/// 创建目录（单级；多级创建用 mkdir -p 语义的 ensure_dirs）。
pub async fn mkdir(sftp: &SftpSession, path: &str) -> Result<(), SshError> {
    sftp.create_dir(path).await.map_err(sftp_err)
}

/// 逐级确保远端目录存在（mkdir -p 语义：try_exists 跳过已有；create_dir 建缺失级）。
/// 空段与 "."/".." 段跳过。
pub(crate) async fn ensure_dirs(sftp: &SftpSession, path: &str) -> Result<(), SshError> {
    let mut acc = String::new();
    for seg in path.split('/').filter(|s| !s.is_empty() && *s != "." && *s != "..") {
        acc.push('/');
        acc.push_str(seg);
        if !sftp.try_exists(acc.as_str()).await.map_err(sftp_err)? {
            sftp.create_dir(acc.as_str()).await.map_err(sftp_err)?;
        }
    }
    Ok(())
}

/// 删除：`is_dir=true` → remove_dir，否则 remove_file（幂等性由服务器决定）。
pub async fn remove(sftp: &SftpSession, path: &str, is_dir: bool) -> Result<(), SshError> {
    if is_dir {
        sftp.remove_dir(path).await.map_err(sftp_err)
    } else {
        sftp.remove_file(path).await.map_err(sftp_err)
    }
}

/// 重命名/移动（同文件系统；posix-rename 扩展不在 P2.2 范围）。
pub async fn rename(sftp: &SftpSession, from: &str, to: &str) -> Result<(), SshError> {
    sftp.rename(from, to).await.map_err(sftp_err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_entry_serializes_camel_case() {
        // 前端契约：camelCase 字段名（tauri invoke 返回 JSON 直接用）
        let e = FileEntry {
            name: "logs".into(),
            path: "/var/logs".into(),
            is_dir: true,
            is_symlink: false,
            size: None,
            permissions: Some(0o755),
            modified: Some(1700000000),
        };
        let v = serde_json::to_value(&e).unwrap();
        assert_eq!(v["isDir"], true);
        assert_eq!(v["permissions"], 0o755);
        assert!(v.get("is_dir").is_none());
    }

}

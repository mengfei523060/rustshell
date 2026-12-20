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

/// 创建目录（单级；递归创建用 mkdir -p 语义时前端循环调用）。
pub async fn mkdir(sftp: &SftpSession, path: &str) -> Result<(), SshError> {
    sftp.create_dir(path).await.map_err(sftp_err)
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

// ==================== P5.1 编辑器：读/写文本文件（PLAN §3.7） ====================

/// 编辑器读取结果（serde camelCase 给前端）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileContent {
    /// UTF-8 文本内容（已过二进制/超限校验）
    pub content: String,
    /// 实际字节数（= content.len()）
    pub size: u64,
    /// 读取时 mtime 快照（保存冲突检测基线）
    pub mtime: Option<u32>,
}

/// 编辑器保存错误：冲突是**流程状态**而非错误——前端据此弹
/// 「覆盖写入 / 重新加载 / 另存为」对话框（PLAN §3.7）。
#[derive(Debug)]
pub enum SaveError {
    /// 远端文件在打开后被修改（mtime 或 size 与快照不一致）
    Conflict {
        server_mtime: Option<u32>,
        server_size: Option<u64>,
        expect_mtime: Option<u32>,
        expect_size: Option<u64>,
    },
    /// 传输/IO 错误（包装 SshError，前端按既有分类展示）
    Transport(SshError),
}

impl SaveError {
    /// 前端展示串：冲突 → `[CONFLICT]` 前缀（编辑器特判弹框，不进错误分类表）；
    /// 其他 → 既有 `[机器码]` 格式。
    pub fn frontend_message(&self) -> String {
        match self {
            Self::Conflict {
                server_mtime,
                server_size,
                expect_mtime,
                expect_size,
            } => format!(
                "[CONFLICT] 远端文件在编辑期间已被修改（服务器当前 mtime {} / size {}，打开时快照 mtime {} / size {}），本次修改未写入。请选择：覆盖写入 / 重新加载 / 另存为",
                opt(server_mtime),
                opt64(server_size),
                opt(expect_mtime),
                opt64(expect_size)
            ),
            Self::Transport(e) => e.frontend_message(),
        }
    }
}

fn opt(v: &Option<u32>) -> String {
    v.map(|x| x.to_string()).unwrap_or_else(|| "—".into())
}
fn opt64(v: &Option<u64>) -> String {
    v.map(|x| x.to_string()).unwrap_or_else(|| "—".into())
}

/// 文本校验（P5.1，可单测纯函数）：前 8 KiB 含 NUL → 二进制拒开；
/// 整体非合法 UTF-8 → 拒开（两者都提示下载后本地编辑）。
pub(crate) fn validate_text(buf: &[u8]) -> Result<String, SshError> {
    if buf.iter().take(8192).any(|b| *b == 0) {
        return Err(SshError::Other(
            "二进制文件不支持编辑，请下载后本地处理".into(),
        ));
    }
    String::from_utf8(buf.to_vec())
        .map_err(|_| SshError::Other("文件不是合法的 UTF-8 文本，请下载后本地编辑".into()))
}

/// 临时文件路径（同目录隐藏文件 `.<name>.rustshell-tmp`，保证与目标同文件系统，
/// rename 才能原子替换；P5.1）。
pub(crate) fn tmp_path_for(path: &str) -> String {
    let p = std::path::Path::new(path);
    let dir = p
        .parent()
        .map(|d| d.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = p
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string());
    let dir = dir.trim_end_matches('/');
    if dir.is_empty() {
        format!("/.{name}.rustshell-tmp")
    } else {
        format!("{dir}/.{name}.rustshell-tmp")
    }
}

/// 读文本文件（P5.1，PLAN §3.7）：stat 预检大小 + 读取过程双重限流
/// （stat 与 open 之间大小可能变化），二进制/非 UTF-8 拒开。
/// 返回内容与 mtime/size 快照（保存冲突检测基线）。
pub async fn read_file(
    sftp: &SftpSession,
    path: &str,
    max_bytes: u64,
) -> Result<FileContent, SshError> {
    let attrs = sftp.symlink_metadata(path).await.map_err(sftp_err)?;
    if let Some(size) = attrs.size {
        if size > max_bytes {
            return Err(SshError::Other(format!(
                "文件过大（{size} 字节，限制 {max_bytes} 字节），请下载后本地编辑"
            )));
        }
    }
    let mut file = sftp.open(path).await.map_err(sftp_err)?;
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 8192];
    use tokio::io::AsyncReadExt;
    loop {
        let n = file.read(&mut chunk).await.map_err(sftp_err)?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.len() as u64 > max_bytes {
            return Err(SshError::Other(format!(
                "文件过大（超过限制 {max_bytes} 字节），请下载后本地编辑"
            )));
        }
    }
    let content = validate_text(&buf)?;
    Ok(FileContent {
        size: content.len() as u64,
        content,
        mtime: attrs.mtime,
    })
}

/// 写文本文件（P5.1，PLAN §3.7）：
/// 1. 冲突检测：`expect_mtime/expect_size` 为打开时快照，与远端 stat 不一致 →
///    [`SaveError::Conflict`]（两者皆 Some 才检查；None = 强制写，跳过检测）；
/// 2. 原子替换：写同目录临时文件 `.<name>.rustshell-tmp` → close →
///    `posix-rename@openssh.com` 原子覆盖（OpenSSH 支持）；服务器不支持扩展时
///    退化为 remove + rename（有秒级非原子窗口，偏差已记录 PROGRESS.md）；
/// 3. 返回写入后最新 [`FileEntry`]（前端刷新 mtime/size 快照）。
pub async fn write_file(
    sftp: &SftpSession,
    path: &str,
    content: &str,
    expect_mtime: Option<u32>,
    expect_size: Option<u64>,
) -> Result<FileEntry, SaveError> {
    fn tr(e: impl std::fmt::Display) -> SaveError {
        SaveError::Transport(sftp_err(e))
    }
    if expect_mtime.is_some() && expect_size.is_some() {
        let attrs = sftp.symlink_metadata(path).await.map_err(tr)?;
        if attrs.mtime != expect_mtime || attrs.size != expect_size {
            return Err(SaveError::Conflict {
                server_mtime: attrs.mtime,
                server_size: attrs.size,
                expect_mtime,
                expect_size,
            });
        }
    }
    let tmp = tmp_path_for(path);
    {
        let mut f = sftp.create(&tmp).await.map_err(tr)?;
        use tokio::io::AsyncWriteExt;
        f.write_all(content.as_bytes()).await.map_err(tr)?;
        f.flush().await.map_err(tr)?;
    } // drop → CLOSE 句柄（部分服务器对打开中的文件 rename 有限制）
    if !sftp.posix_rename(&tmp, path).await.map_err(tr)? {
        // 服务器无 posix-rename 扩展：先删目标再普通 rename（非原子，尽力而为）
        let _ = sftp.remove_file(path).await;
        sftp.rename(&tmp, path).await.map_err(tr)?;
    }
    // 返回最新条目（mtime/size 已变化；stat 失败不致命，构造降级条目）
    match stat(sftp, path).await {
        Ok(e) => Ok(e),
        Err(_) => Ok(FileEntry {
            name: std::path::Path::new(path)
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.to_string()),
            path: path.to_string(),
            is_dir: false,
            is_symlink: false,
            size: Some(content.len() as u64),
            permissions: None,
            modified: None,
        }),
    }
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

    #[test]
    fn validate_text_accepts_plain_and_cjk() {
        let ok = validate_text("# nginx.conf\nserver { listen 80; } # 注释\n".as_bytes()).unwrap();
        assert!(ok.contains("listen 80"));
        // 空文件合法
        assert_eq!(validate_text(b"").unwrap(), "");
    }

    #[test]
    fn validate_text_rejects_binary_and_bad_utf8() {
        // NUL 字节 → 二进制
        let bin = b"\x7fELF\x00\x01\x02\x03";
        let msg = validate_text(bin).unwrap_err().to_string();
        assert!(msg.contains("二进制"), "{msg}");
        // NUL 在 8 KiB 之外不检查（前 8 KiB 窗口语义）
        let mut late = vec![b'a'; 9000];
        late[8500] = 0;
        // 9000 字节全 'a' 前 8192 无 NUL → 但整体仍含 NUL？窗口外不查 → 应通过 UTF-8 校验
        assert!(validate_text(&late).is_ok());
        // 非法 UTF-8（0xC3 无后续字节）
        let bad = [0xC3u8];
        let msg = validate_text(&bad).unwrap_err().to_string();
        assert!(msg.contains("UTF-8"), "{msg}");
    }

    #[test]
    fn tmp_path_is_hidden_sibling() {
        assert_eq!(tmp_path_for("/etc/nginx/nginx.conf"), "/etc/nginx/.nginx.conf.rustshell-tmp");
        // 隐藏源文件：临时文件为双点前缀（仍是同目录隐藏文件）
        assert_eq!(tmp_path_for("/root/.bashrc"), "/root/..bashrc.rustshell-tmp");
        // 根目录文件
        assert_eq!(tmp_path_for("/file.txt"), "/.file.txt.rustshell-tmp");
        // 相对路径
        assert_eq!(tmp_path_for("sub/app.conf"), "sub/.app.conf.rustshell-tmp");
    }
}

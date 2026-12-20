//! IPC 命令：SFTP 数据连接与文件操作（P2.1/P2.2，PLAN §2.1/§2.5）。
//!
//! 数据连接懒建立：首次文件管理/监控请求时 `sftp_open` 建第二条 SSH
//! 连接并打开 sftp 子系统；状态独立展示（`rustshell://data/<id>` 事件）。
//! 操作命令（sftp_list/stat/mkdir/remove/rename）要求数据连接已建立
//! （未建立 → 错误提示先 sftp_open）。

use crate::ssh::manager::{ConnState, SessionManager};
use crate::store::Db;
use tauri::State;

fn err(e: anyhow::Error) -> String {
    format!("{e:#}")
}

/// 取数据连接句柄；未建立时给出可操作的错误提示。
pub(crate) fn require_sftp(
    mgr: &SessionManager,
    id: &str,
) -> Result<std::sync::Arc<russh_sftp::client::SftpSession>, String> {
    mgr.sftp_session(id)
        .ok_or_else(|| format!("[OTHER] 数据连接未建立，请先打开文件面板（会话 {id}）"))
}

/// 建立（或复用）数据连接。返回当前数据连接状态。
#[tauri::command]
pub async fn sftp_open(
    db: State<'_, Db>,
    mgr: State<'_, SessionManager>,
    id: String,
) -> Result<ConnState, String> {
    let sess = db
        .get_session(&id)
        .await
        .map_err(err)?
        .ok_or_else(|| format!("会话不存在：{id}"))?;
    mgr.open_sftp(&sess).await.map_err(|e| e.frontend_message())?;
    Ok(mgr.sftp_state(&id))
}

/// 查询数据连接状态（前端状态点/文件面板标题）。
#[tauri::command]
pub async fn sftp_state(mgr: State<'_, SessionManager>, id: String) -> Result<ConnState, String> {
    Ok(mgr.sftp_state(&id))
}

/// 关闭数据连接（幂等；终端连接不受影响，§2.1 独立关闭）。
/// P2.4：同时失效该会话的目录缓存（重连后目录内容可能已变化）。
#[tauri::command]
pub async fn sftp_close(
    mgr: State<'_, SessionManager>,
    id: String,
    cache: State<'_, crate::sftp::cache::DirCache>,
) -> Result<(), String> {
    mgr.close_sftp(&id).await;
    cache.invalidate_session(&id);
    Ok(())
}

/// 列目录（P2.2；P2.4 加 LRU 缓存 + 手动刷新，§3.6）。
///
/// `force=false`：先查缓存（TTL 60s 内命中直接返回），未命中再取远端并写缓存。
/// `force=true`（手动刷新）：先失效本条缓存再取远端。
#[tauri::command]
pub async fn sftp_list(
    mgr: State<'_, SessionManager>,
    id: String,
    path: String,
    force: bool,
    cache: State<'_, crate::sftp::cache::DirCache>,
) -> Result<Vec<crate::sftp::ops::FileEntry>, String> {
    if !force {
        if let Some(hit) = cache.get(&id, &path) {
            return Ok(hit);
        }
    } else {
        cache.invalidate(&id, &path);
    }
    let sftp = require_sftp(&mgr, &id)?;
    let entries = crate::sftp::ops::list(&sftp, &path)
        .await
        .map_err(|e| e.frontend_message())?;
    cache.put(&id, &path, entries.clone());
    Ok(entries)
}

/// 用户主目录绝对路径（P2.2：FileBrowser 初始目录）。
#[tauri::command]
pub async fn sftp_cwd(mgr: State<'_, SessionManager>, id: String) -> Result<String, String> {
    let sftp = require_sftp(&mgr, &id)?;
    crate::sftp::ops::cwd(&sftp)
        .await
        .map_err(|e| e.frontend_message())
}

/// 单条目 stat（P2.2）。
#[tauri::command]
pub async fn sftp_stat(
    mgr: State<'_, SessionManager>,
    id: String,
    path: String,
) -> Result<crate::sftp::ops::FileEntry, String> {
    let sftp = require_sftp(&mgr, &id)?;
    crate::sftp::ops::stat(&sftp, &path)
        .await
        .map_err(|e| e.frontend_message())
}

/// 创建目录（P2.2）。
#[tauri::command]
pub async fn sftp_mkdir(
    mgr: State<'_, SessionManager>,
    id: String,
    path: String,
) -> Result<(), String> {
    let sftp = require_sftp(&mgr, &id)?;
    crate::sftp::ops::mkdir(&sftp, &path)
        .await
        .map_err(|e| e.frontend_message())
}

/// 删除文件/目录（P2.2）。
#[tauri::command]
pub async fn sftp_remove(
    mgr: State<'_, SessionManager>,
    id: String,
    path: String,
    is_dir: bool,
) -> Result<(), String> {
    let sftp = require_sftp(&mgr, &id)?;
    crate::sftp::ops::remove(&sftp, &path, is_dir)
        .await
        .map_err(|e| e.frontend_message())
}

/// 重命名/移动（P2.2）。
#[tauri::command]
pub async fn sftp_rename(
    mgr: State<'_, SessionManager>,
    id: String,
    from: String,
    to: String,
) -> Result<(), String> {
    let sftp = require_sftp(&mgr, &id)?;
    crate::sftp::ops::rename(&sftp, &from, &to)
        .await
        .map_err(|e| e.frontend_message())
}

/// 读文本文件（P5.1 编辑器，PLAN §3.7）：默认限 10 MiB，二进制/非 UTF-8 拒开。
/// 返回内容 + mtime/size 快照（保存冲突检测基线）。
#[tauri::command]
pub async fn sftp_read_file(
    mgr: State<'_, SessionManager>,
    id: String,
    path: String,
    max_bytes: Option<u64>,
) -> Result<crate::sftp::ops::FileContent, String> {
    let sftp = require_sftp(&mgr, &id)?;
    let max = max_bytes.unwrap_or(10 * 1024 * 1024);
    crate::sftp::ops::read_file(&sftp, &path, max)
        .await
        .map_err(|e| e.frontend_message())
}

/// 写文本文件（P5.1 编辑器，PLAN §3.7）：mtime+size 冲突检测（不一致 →
/// `[CONFLICT]` 前缀错误，前端弹覆盖/重载/另存）+ 临时文件 rename 原子替换。
/// 返回写入后最新条目（前端刷新快照）；成功后失效父目录 LRU 缓存。
#[tauri::command]
pub async fn sftp_write_file(
    mgr: State<'_, SessionManager>,
    id: String,
    path: String,
    content: String,
    expect_mtime: Option<u32>,
    expect_size: Option<u64>,
    cache: State<'_, crate::sftp::cache::DirCache>,
) -> Result<crate::sftp::ops::FileEntry, String> {
    let sftp = require_sftp(&mgr, &id)?;
    let entry = crate::sftp::ops::write_file(&sftp, &path, &content, expect_mtime, expect_size)
        .await
        .map_err(|e| e.frontend_message())?;
    // 目录内容已变化 → 失效父目录缓存（下次 list 取远端最新）
    if let Some(parent) = std::path::Path::new(&path).parent() {
        cache.invalidate(&id, &parent.to_string_lossy());
    }
    Ok(entry)
}

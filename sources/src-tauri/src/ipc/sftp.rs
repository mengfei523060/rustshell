//! IPC 命令：SFTP 数据连接（P2.1，PLAN §2.1/§2.5）。
//!
//! 数据连接懒建立：首次文件管理/监控请求时 `sftp_open` 建第二条 SSH
//! 连接并打开 sftp 子系统；状态独立展示（`rustshell://data/<id>` 事件）。
//! P2.2 起追加 sftp_list / stat / mkdir / remove / rename 等操作命令。

use crate::ssh::manager::{ConnState, SessionManager};
use crate::store::Db;
use tauri::State;

fn err(e: anyhow::Error) -> String {
    format!("{e:#}")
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
#[tauri::command]
pub async fn sftp_close(mgr: State<'_, SessionManager>, id: String) -> Result<(), String> {
    mgr.close_sftp(&id).await;
    Ok(())
}
//! 打包传输 IPC（P5.2，PLAN §5.2）：远端打包下载 / 本地打包上传。
//! 队列/进度/取消复用传输体系（`rustshell://transfer` 事件 + transfer_cancel）。

use tauri::{AppHandle, State};

use crate::sftp::pack;
use crate::sftp::transfer::TransferManager;
use crate::ssh::manager::SessionManager;
use crate::store::Db;
use std::sync::Arc;

/// 远端目录/文件打包下载：远端 `tar czf -` 流式拉回本地解压到 local_dir。
/// 返回任务 id（进度/完成经 `rustshell://transfer` 事件）。
#[tauri::command(rename_all = "camelCase")]
pub async fn pack_download(
    app: AppHandle,
    db: State<'_, Db>,
    mgr: State<'_, SessionManager>,
    transfers: State<'_, Arc<TransferManager>>,
    session_id: String,
    remote_paths: Vec<String>,
    local_dir: String,
) -> Result<String, String> {
    if remote_paths.is_empty() {
        return Err("[OTHER] 路径列表为空".into());
    }
    let session = db
        .get_session(&session_id)
        .await
        .map_err(|e| format!("{e:#}"))?
        .ok_or_else(|| format!("会话不存在：{session_id}"))?;
    // 数据连接（懒建立；known_hosts 未确认时报 HOSTKEY 错误 → 前端引导重连）
    let handle = mgr
        .monitor_handle(&session)
        .await
        .map_err(|e| e.frontend_message())?;
    pack::enqueue_pack_download(
        &app,
        transfers.inner().clone(),
        handle,
        &session_id,
        remote_paths,
        local_dir,
    )
    .await
    .map_err(|e| e.frontend_message())
}

/// 本地目录打包上传：本地 `tar cz` 流式推送到远端 `tar xzf -` 解压到 remote_dir。
#[tauri::command(rename_all = "camelCase")]
pub async fn pack_upload(
    app: AppHandle,
    db: State<'_, Db>,
    mgr: State<'_, SessionManager>,
    transfers: State<'_, Arc<TransferManager>>,
    session_id: String,
    local_dir: String,
    remote_dir: String,
) -> Result<String, String> {
    if remote_dir.trim().is_empty() {
        return Err("[OTHER] 远端目录为空".into());
    }
    let session = db
        .get_session(&session_id)
        .await
        .map_err(|e| format!("{e:#}"))?
        .ok_or_else(|| format!("会话不存在：{session_id}"))?;
    let handle = mgr
        .monitor_handle(&session)
        .await
        .map_err(|e| e.frontend_message())?;
    pack::enqueue_pack_upload(
        &app,
        transfers.inner().clone(),
        handle,
        &session_id,
        local_dir,
        remote_dir,
    )
    .await
    .map_err(|e| e.frontend_message())
}
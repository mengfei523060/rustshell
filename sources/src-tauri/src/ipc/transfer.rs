//! IPC 命令：传输队列（P2.3，PLAN §2.5）：sftp_download / sftp_upload /
//! transfer_list / transfer_cancel / transfer_retry / transfer_pause /
//! transfer_resume（P5.4）。
//!
//! 数据连接自动建立/复用（与 sftp_open 同一路径 open_sftp）；进度走
//! `rustshell://transfer` 事件（Channel → 事件的偏差说明见 sftp/transfer.rs
//! 模块头）。目录在入队时展开为每文件一任务，返回 Vec<taskId>。

use std::sync::Arc;

use russh_sftp::client::SftpSession;
use tauri::{AppHandle, State};

use crate::sftp::transfer::{self, TransferManager, TransferStatus};
use crate::sftp::pack;
use crate::ssh::manager::SessionManager;
use crate::store::Db;

fn err(e: anyhow::Error) -> String {
    format!("{e:#}")
}

/// 确保数据连接存在（建立或复用），返回 sftp 句柄。
async fn ensure_sftp(
    db: &Db,
    mgr: &SessionManager,
    session_id: &str,
) -> Result<Arc<SftpSession>, String> {
    if let Some(s) = mgr.sftp_session(session_id) {
        return Ok(s);
    }
    let sess = db
        .get_session(session_id)
        .await
        .map_err(err)?
        .ok_or_else(|| format!("会话不存在：{session_id}"))?;
    mgr.open_sftp(&sess).await.map_err(|e| e.frontend_message())?;
    mgr.sftp_session(session_id)
        .ok_or_else(|| "[OTHER] 数据连接建立失败".to_string())
}

/// 下载入队：`remote` 目录递归展开；`local_dir` 为本地目标目录。
#[tauri::command]
pub async fn sftp_download(
    app: AppHandle,
    db: State<'_, Db>,
    mgr: State<'_, SessionManager>,
    tm: State<'_, Arc<TransferManager>>,
    session_id: String,
    remote: String,
    local_dir: String,
) -> Result<Vec<String>, String> {
    if local_dir.trim().is_empty() {
        return Err("[OTHER] 请选择本地保存目录".into());
    }
    let sftp = ensure_sftp(&db, &mgr, &session_id).await?;
    transfer::enqueue_download(&app, tm.inner().clone(), &session_id, sftp, &remote, &local_dir)
        .await
        .map_err(|e| e.frontend_message())
}

/// 上传入队：`local_paths` 中目录递归展开；`remote_dir` 为远端目标目录。
#[tauri::command]
pub async fn sftp_upload(
    app: AppHandle,
    db: State<'_, Db>,
    mgr: State<'_, SessionManager>,
    tm: State<'_, Arc<TransferManager>>,
    session_id: String,
    local_paths: Vec<String>,
    remote_dir: String,
) -> Result<Vec<String>, String> {
    if local_paths.is_empty() {
        return Err("[OTHER] 请选择要上传的文件".into());
    }
    let sftp = ensure_sftp(&db, &mgr, &session_id).await?;
    transfer::enqueue_upload(
        &app,
        tm.inner().clone(),
        &session_id,
        sftp,
        &local_paths,
        &remote_dir,
    )
    .await
    .map_err(|e| e.frontend_message())
}

/// 队列快照（按入队序号升序；前端打开传输面板时拉取 + 事件增量更新）。
#[tauri::command]
pub async fn transfer_list(
    tm: State<'_, Arc<TransferManager>>,
) -> Result<Vec<transfer::TransferTask>, String> {
    Ok(tm.list().await)
}

/// 取消任务（chunk 边界生效；排队中任务获许可后立即取消）。
#[tauri::command]
pub async fn transfer_cancel(
    tm: State<'_, Arc<TransferManager>>,
    task_id: String,
) -> Result<(), String> {
    if tm.cancel(&task_id).await {
        Ok(())
    } else {
        Err("[OTHER] 任务不存在或已结束".into())
    }
}

/// P5.4 暂停任务（worker 在下一个 chunk 边界停住，进度保留）。
#[tauri::command]
pub async fn transfer_pause(
    tm: State<'_, Arc<TransferManager>>,
    task_id: String,
) -> Result<transfer::TransferTask, String> {
    tm.pause(&task_id).await
}

/// P5.4 恢复暂停的任务。
#[tauri::command]
pub async fn transfer_resume(
    tm: State<'_, Arc<TransferManager>>,
    task_id: String,
) -> Result<transfer::TransferTask, String> {
    tm.resume(&task_id).await
}

/// 重试失败/已取消任务：以原参数重新入队（新任务 id；旧记录保留）。
#[tauri::command]
pub async fn transfer_retry(
    app: AppHandle,
    db: State<'_, Db>,
    mgr: State<'_, SessionManager>,
    tm: State<'_, Arc<TransferManager>>,
    task_id: String,
) -> Result<Vec<String>, String> {
    let task = tm
        .get(&task_id)
        .await
        .ok_or_else(|| "[OTHER] 任务不存在".to_string())?;
    if !matches!(
        task.status,
        TransferStatus::Failed | TransferStatus::Cancelled
    ) {
        return Err("[OTHER] 仅失败或已取消的任务可重试".into());
    }
    let tm = tm.inner().clone();
    let ids: Vec<String> = match task.kind {
        // 打包传输重试（P5.2）：无需 SFTP 会话——数据连接 exec 通道
        //（monitor_handle 懒建立）；src 重建：下载=路径表 split('\n')，上传=本地目录。
        transfer::TransferKind::PackDownload | transfer::TransferKind::PackUpload => {
            let sess = db
                .get_session(&task.session_id)
                .await
                .map_err(err)?
                .ok_or_else(|| format!("会话不存在：{}", task.session_id))?;
            let handle = mgr
                .monitor_handle(&sess)
                .await
                .map_err(|e| e.frontend_message())?;
            let id = match task.kind {
                transfer::TransferKind::PackDownload => {
                    let paths: Vec<String> = task
                        .src
                        .split('\n')
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect();
                    pack::enqueue_pack_download(
                        &app, tm, handle, &task.session_id, paths, task.dst,
                    )
                    .await
                    .map_err(|e| e.frontend_message())?
                }
                transfer::TransferKind::PackUpload => {
                    pack::enqueue_pack_upload(
                        &app, tm, handle, &task.session_id, task.src, task.dst,
                    )
                    .await
                    .map_err(|e| e.frontend_message())?
                }
                _ => unreachable!(),
            };
            vec![id]
        }
        _ => {
            let sftp = ensure_sftp(&db, &mgr, &task.session_id).await?;
            match task.kind {
                transfer::TransferKind::Download => {
                    // 原目标目录 = dst 的父目录
                    let local_dir = std::path::Path::new(&task.dst)
                        .parent()
                        .map(|p| p.to_string_lossy().into_owned())
                        .unwrap_or_else(|| ".".into());
                    transfer::enqueue_download(
                        &app, tm, &task.session_id, sftp, &task.src, &local_dir,
                    )
                    .await
                    .map_err(|e| e.frontend_message())?
                }
                transfer::TransferKind::Upload => {
                    let remote_dir = transfer::remote_parent(&task.dst);
                    transfer::enqueue_upload(
                        &app, tm, &task.session_id, sftp, &[task.src], &remote_dir,
                    )
                    .await
                    .map_err(|e| e.frontend_message())?
                }
                _ => unreachable!(),
            }
        }
    };
    Ok(ids)
}

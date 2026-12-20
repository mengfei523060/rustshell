//! 终端命令（P1.5，PLAN §2.5）：term_open / term_write / term_resize / term_close。
//!
//! 输入主路径：前端 xterm.js onData/onBinary → `rustshell://stdin/<id>` 事件 →
//! manager.push_stdin → 控制通道 → SSH 通道。term_write 命令为兜底路径
//! （事件通道不可用时，如测试或降级场景）。

use tauri::{AppHandle, State};

use crate::ssh::manager::{ConnState, SessionManager};
use crate::store::Db;

/// 错误格式化：`{:#}` 保留 anyhow 上下文链（与 sessions.rs 一致）。
fn err(e: anyhow::Error) -> String {
    format!("{e:#}")
}

/// 打开终端：确保连接已建立（未连接则 connect），并订阅 stdin 事件。
/// 前端终端面板挂载时调用；失败时前端展示错误（含首次连接的指纹确认流程）。
#[tauri::command]
pub async fn term_open(
    app: AppHandle,
    db: State<'_, Db>,
    mgr: State<'_, SessionManager>,
    session_id: String,
) -> Result<(), String> {
    let session = db
        .get_session(&session_id)
        .await
        .map_err(err)?
        .ok_or_else(|| format!("会话不存在：{session_id}"))?;
    let st = mgr.state(&session_id);
    if !matches!(st, ConnState::Authenticated | ConnState::Ready) {
        // 未连接/已关闭/错误态 → （重）连接（含 shell 通道打开）
        mgr.connect(&session)
            .await
            .map_err(|e| e.frontend_message())?;
    }
    mgr.register_stdin_listener(&app, &session_id);
    Ok(())
}

/// 写入输入（兜底路径；主路径是 stdin 事件）。
#[tauri::command]
pub fn term_write(
    mgr: State<'_, SessionManager>,
    session_id: String,
    data: Vec<u8>,
) -> Result<(), String> {
    if mgr.push_stdin(&session_id, data) {
        Ok(())
    } else {
        Err("会话未连接（请先 term_open）".into())
    }
}

/// 查询会话当前连接状态字符串（connecting/ready/error/closed）。
/// 用于前端挂载 listener 后补拉一次状态：`ready` 事件在 term_open 期间
/// 就可能发射，晚注册的 listener 会错过，导致状态栏永停「连接中…」。
#[tauri::command]
pub fn session_state(mgr: State<'_, SessionManager>, session_id: String) -> String {
    use crate::ssh::manager::ConnState;
    match mgr.state(&session_id) {
        ConnState::Disconnected | ConnState::Closed => "closed".to_string(),
        ConnState::Connecting | ConnState::Authenticated | ConnState::Reconnecting { .. } => {
            "connecting".to_string()
        }
        ConnState::Ready => "ready".to_string(),
        ConnState::Error { .. } => "error".to_string(),
    }
}

/// 调整窗口尺寸（PTY window-change；前端 xterm resize 后调用）。
#[tauri::command]
pub fn term_resize(
    mgr: State<'_, SessionManager>,
    session_id: String,
    cols: u32,
    rows: u32,
) -> Result<(), String> {
    if mgr.push_resize(&session_id, cols, rows, 0, 0) {
        Ok(())
    } else {
        Err("会话未连接（请先 term_open）".into())
    }
}

/// 关闭终端：停任务 + 优雅断开 + 退订（幂等）。
#[tauri::command]
pub async fn term_close(
    mgr: State<'_, SessionManager>,
    session_id: String,
) -> Result<(), String> {
    mgr.disconnect(&session_id).await;
    Ok(())
}

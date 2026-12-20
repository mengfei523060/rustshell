//! IPC 命令：会话凭据（P1.3）。PLAN §2.5：set_credential / clear_credential。
//!
//! 密码经 IPC 一次性写入钥匙串后即离开 IPC；读取接口只暴露「是否存在」，
//! 密码本体仅由后端 P1.4 连接层在建立 SSH 连接时取出注入。

use crate::creds;

/// 写入会话密码（service="rustshell", username=sessionId）。
#[tauri::command]
pub async fn set_credential(session_id: String, password: String) -> Result<(), String> {
    let id = session_id.clone();
    tokio::task::spawn_blocking(move || creds::set_credential(&id, &password))
        .await
        .map_err(|e| format!("钥匙串任务失败：{e}"))?
        .map_err(|e| format!("{e:#}"))
}

/// 删除会话密码（幂等；delete_session 也会在级联清理中调用）。
#[tauri::command]
pub async fn clear_credential(session_id: String) -> Result<(), String> {
    let id = session_id.clone();
    tokio::task::spawn_blocking(move || creds::clear_credential(&id))
        .await
        .map_err(|e| format!("钥匙串任务失败：{e}"))?
        .map_err(|e| format!("{e:#}"))
}

/// 会话是否已存密码（不回传密码本体）。
#[tauri::command]
pub async fn has_credential(session_id: String) -> Result<bool, String> {
    let id = session_id.clone();
    tokio::task::spawn_blocking(move || creds::has_credential(&id))
        .await
        .map_err(|e| format!("钥匙串任务失败：{e}"))?
        .map_err(|e| format!("{e:#}"))
}
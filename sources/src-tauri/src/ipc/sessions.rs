//! IPC 命令：会话与分组（P1.2）。
//!
//! 命令参数为 camelCase（tauri 自动转换），返回类型字段为 snake_case（serde 序列化）。
//! 错误类型用 String（tauri 2 要求 IpcResponse 错误可序列化，anyhow::Error 不行）；
//! P1.8 会换成结构化错误码 + 中文文案表。

use crate::store::{AuthType, Db, Group, Session, SessionInput};
use serde::Deserialize;
use tauri::State;

/// 错误格式化：`{:#}` 保留 anyhow 的上下文链（如 "创建数据目录失败：...: Operation not permitted"）。
fn err(e: anyhow::Error) -> String {
    format!("{e:#}")
}

/// 前端保存会话用 DTO（id 为 None 时新建）。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionDraft {
    pub id: Option<String>,
    pub name: String,
    pub group_id: Option<String>,
    pub host: String,
    pub port: u16,
    pub user_name: String,
    pub auth_type: AuthType,
    pub key_path: Option<String>,
    /// P1.2 仅存占位（如 {"type":"none"}）；P1.3 接钥匙串后存代理引用。
    pub proxy_json: Option<String>,
}

impl SessionDraft {
    fn to_input(&self) -> SessionInput {
        SessionInput {
            name: self.name.clone(),
            group_id: self.group_id.clone(),
            host: self.host.clone(),
            port: Some(self.port as i64),
            user_name: self.user_name.clone(),
            auth_type: self.auth_type,
            key_path: self.key_path.clone(),
            proxy_json: self.proxy_json.clone(),
        }
    }
}

#[tauri::command]
pub async fn list_sessions(db: State<'_, Db>) -> Result<Vec<Session>, String> {
    db.list_sessions().await.map_err(err)
}

#[tauri::command]
pub async fn list_groups(db: State<'_, Db>) -> Result<Vec<Group>, String> {
    db.list_groups().await.map_err(err)
}

#[tauri::command]
pub async fn save_session(
    db: State<'_, Db>,
    draft: SessionDraft,
) -> Result<Session, String> {
    if let Some(id) = draft.id.as_deref() {
        db.update_session(id, &draft.to_input()).await.map_err(err)?;
        db.get_session(id).await.map_err(err)?
            .ok_or_else(|| format!("会话不存在：{id}"))
    } else {
        db.create_session(&draft.to_input()).await.map_err(err)
    }
}

#[tauri::command]
pub async fn delete_session(db: State<'_, Db>, id: String) -> Result<(), String> {
    // P1.3：级联清理钥匙串条目（幂等；失败不阻塞会话删除——孤儿条目可后续手动清理）。
    if let Err(e) = tokio::task::spawn_blocking({
        let id = id.clone();
        move || crate::creds::clear_credential(&id)
    })
    .await
    {
        tracing::warn!("钥匙串级联清理任务失败（session={id}）：{e}");
    }
    db.delete_session(&id).await.map_err(err)
}

#[tauri::command]
pub async fn reorder_sessions(db: State<'_, Db>, ids: Vec<String>) -> Result<(), String> {
    db.reorder_sessions(&ids).await.map_err(err)
}

#[tauri::command]
pub async fn save_group(db: State<'_, Db>, id: Option<String>, name: String) -> Result<Group, String> {
    if let Some(id) = id.as_deref() {
        db.rename_group(id, &name).await.map_err(err)?;
        db.get_group(id).await.map_err(err)?
            .ok_or_else(|| format!("分组不存在：{id}"))
    } else {
        db.create_group(&name).await.map_err(err)
    }
}

#[tauri::command]
pub async fn delete_group(db: State<'_, Db>, id: String) -> Result<(), String> {
    db.delete_group(&id).await.map_err(err)
}

#[tauri::command]
pub async fn reorder_groups(db: State<'_, Db>, ids: Vec<String>) -> Result<(), String> {
    db.reorder_groups(&ids).await.map_err(err)
}
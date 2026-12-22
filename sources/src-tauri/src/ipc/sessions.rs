//! IPC 命令：会话与分组（P1.2）。
//!
//! 命令参数为 camelCase（tauri 自动转换），返回类型字段为 snake_case（serde 序列化）。
//! 错误类型用 String（tauri 2 要求 IpcResponse 错误可序列化，anyhow::Error 不行）；
//! P1.8 会换成结构化错误码 + 中文文案表。

use crate::ipc::err;
use crate::ssh::manager::{ConnState, HostKeyInfo, SessionManager, TestResult, TestTarget};
use crate::store::{AuthType, Db, Group, Session, SessionInput};
use serde::Deserialize;
use std::collections::HashMap;
use tauri::State;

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
    /// 兼容模式（PLAN §299；v3 迁移列）：老服务器追加遗留算法
    pub insecure_compat: bool,
    /// v4：agent socket 路径（auth_type=agent 时必填）
    pub agent_socket: Option<String>,
    /// v4：选定密钥 SHA256 指纹（None = agent 首把）
    pub agent_fingerprint: Option<String>,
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
            insecure_compat: self.insecure_compat,
            agent_socket: self.agent_socket.clone(),
            agent_fingerprint: self.agent_fingerprint.clone(),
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
    // P1.3/P6.1：级联清理钥匙串条目（SSH 密码 + 代理密码；幂等；失败不阻塞删除）。
    if let Err(e) = tokio::task::spawn_blocking({
        let id = id.clone();
        move || crate::creds::clear_credential(&id)
    })
    .await
    {
        tracing::warn!("钥匙串级联清理任务失败（session={id}）：{e}");
    }
    if let Err(e) = tokio::task::spawn_blocking({
        let id = id.clone();
        move || crate::creds::clear_proxy_credential(&id)
    })
    .await
    {
        tracing::warn!("代理密码级联清理任务失败（session={id}）：{e}");
    }
    db.delete_session(&id).await.map_err(err)
}

/// 枚举可达 SSH agent（ssh-agent / gpg-agent）及其持有密钥（连接对话框 agent 认证选择器）。
#[tauri::command]
pub async fn ssh_agent_list() -> Result<Vec<crate::ssh::agent::AgentInfo>, String> {
    Ok(crate::ssh::agent::discover().await)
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

// ---- P1.4 连接核心（PLAN §2.5 / §3.2） ----

/// `test_connection` 入参（§2.5）：已保存会话（sessionId）或未保存草稿。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TestDraft {
    /// 已保存会话 id；提供时 host/port/用户/认证方式从 DB 读取
    pub session_id: Option<String>,
    /// 草稿字段（session_id 缺省时必填）
    pub host: Option<String>,
    pub port: Option<u16>,
    pub user_name: Option<String>,
    pub auth_type: Option<AuthType>,
    pub key_path: Option<String>,
    /// 一次性密码（连接向导「测试」按钮）：不落盘、不回显（PLAN §2.5「不回显」、§3.2）。
    pub password: Option<String>,
    /// P6.1 代理配置 JSON（草稿探测用；已保存会话从 DB 读 proxy_json）
    pub proxy_json: Option<String>,
    /// 代理密码（草稿探测一次性传入；已保存会话从钥匙串 `{id}:proxy` 读）
    pub proxy_password: Option<String>,
    /// 兼容模式（草稿探测用；已保存会话从 DB 读）
    pub insecure_compat: Option<bool>,
    /// v4：agent socket 路径（草稿探测用；已保存会话从 DB 读）
    pub agent_socket: Option<String>,
    /// v4：选定密钥 SHA256 指纹（草稿探测用；已保存会话从 DB 读）
    pub agent_fingerprint: Option<String>,
}

/// 连接+认证探测（§2.5）：不回显密码；首连返回待确认指纹（hostKey.pending）。
#[tauri::command]
pub async fn test_connection(
    db: State<'_, Db>,
    mgr: State<'_, SessionManager>,
    draft: TestDraft,
) -> Result<TestResult, String> {
    // 解析探测目标：已保存会话读 DB；未保存草稿用入参
    let (host, port, user, auth_type, key_path, proxy_json, insecure_compat, agent_socket, agent_fingerprint) =
        if let Some(id) = draft.session_id.as_deref() {
        let sess = db
            .get_session(id)
            .await
            .map_err(err)?
            .ok_or_else(|| format!("会话不存在：{id}"))?;
        (
            sess.host,
            sess.port as u16,
            sess.user_name,
            sess.auth_type,
            sess.key_path,
            sess.proxy_json,
            sess.insecure_compat,
            sess.agent_socket,
            sess.agent_fingerprint,
        )
    } else {
        (
            draft
                .host
                .clone()
                .ok_or_else(|| "host 必填（或提供 sessionId）".to_string())?,
            draft.port.unwrap_or(22),
            draft
                .user_name
                .clone()
                .ok_or_else(|| "userName 必填（或提供 sessionId）".to_string())?,
            draft.auth_type.unwrap_or(AuthType::Password),
            draft.key_path.clone(),
            draft.proxy_json.clone(),
            draft.insecure_compat.unwrap_or(false),
            draft.agent_socket.clone(),
            draft.agent_fingerprint.clone(),
        )
    };
    // 钥匙串查找 id：草稿用占位符（永远无钥匙串条目，密码必须随草稿传入）
    let keyring_id = draft
        .session_id
        .clone()
        .unwrap_or_else(|| "__draft__".to_string());
    let auth = SessionManager::assemble_auth(
        &keyring_id,
        auth_type,
        key_path.as_deref(),
        draft.password.as_deref(),
        agent_socket.as_deref(),
        agent_fingerprint.as_deref(),
    )
    .await
    .map_err(|e| e.to_string())?;
    // P6.1：代理解析（草稿密码一次性传入；已保存会话从钥匙串读）
    let proxy = SessionManager::assemble_proxy(
        proxy_json.as_deref(),
        &keyring_id,
        draft.proxy_password.as_deref(),
    )
    .await
    .map_err(|e| e.to_string())?;
    Ok(mgr
        .test(&TestTarget {
            host,
            port,
            user,
            auth,
            proxy: proxy.as_ref().map(|(c, _)| c.clone()),
            proxy_password: proxy.as_ref().and_then(|(_, p)| p.clone()),
            insecure_compat,
        })
        .await)
}

/// 建立终端连接（已保存会话）；返回连接后状态。
#[tauri::command]
pub async fn connect_session(
    db: State<'_, Db>,
    mgr: State<'_, SessionManager>,
    id: String,
) -> Result<ConnState, String> {
    let sess = db
        .get_session(&id)
        .await
        .map_err(err)?
        .ok_or_else(|| format!("会话不存在：{id}"))?;
    mgr.connect(&sess)
        .await
        .map_err(|e| e.frontend_message())?;
    Ok(mgr.state(&id))
}

/// 断开终端连接（幂等；用户关闭 → Closed，§2.1）
#[tauri::command]
pub async fn disconnect_session(mgr: State<'_, SessionManager>, id: String) -> Result<(), String> {
    mgr.disconnect(&id).await;
    Ok(())
}

/// 手动重连（指数退避自动重连 P1.6 接线）
#[tauri::command]
pub async fn reconnect_session(
    db: State<'_, Db>,
    mgr: State<'_, SessionManager>,
    id: String,
) -> Result<ConnState, String> {
    let sess = db
        .get_session(&id)
        .await
        .map_err(err)?
        .ok_or_else(|| format!("会话不存在：{id}"))?;
    mgr.reconnect(&sess)
        .await
        .map_err(|e| e.frontend_message())?;
    Ok(mgr.state(&id))
}

/// 全部会话连接状态快照（前端轮询/渲染状态点）
#[tauri::command]
pub async fn conn_states(mgr: State<'_, SessionManager>) -> Result<HashMap<String, ConnState>, String> {
    Ok(mgr.states_snapshot())
}

/// 用户确认服务器指纹 → 写入 known_hosts（PLAN §3.2）
#[tauri::command]
pub async fn confirm_host_key(
    mgr: State<'_, SessionManager>,
    host: String,
    port: u16,
) -> Result<(), String> {
    mgr.confirm_host_key(&host, port)
        .map_err(|e| e.to_string())
}

/// 用户拒绝服务器指纹 → 丢弃暂存公钥
#[tauri::command]
pub async fn reject_host_key(
    mgr: State<'_, SessionManager>,
    host: String,
    port: u16,
) -> Result<(), String> {
    mgr.reject_host_key(&host, port);
    Ok(())
}

/// 查询待确认的服务器指纹（前端指纹确认框数据源；P1.4 收尾）。
/// 连接失败（HOSTKEY_PENDING）后，前端以会话的 host/port 查询指纹并弹确认框。
#[tauri::command]
pub async fn pending_host_key(
    mgr: State<'_, SessionManager>,
    host: String,
    port: u16,
) -> Result<Option<HostKeyInfo>, String> {
    Ok(mgr.pending_host_key(&host, port))
}

// ---- P6.1 代理凭据（PLAN §3.9：密码入钥匙串，绝不回前端） ----

/// 写入代理密码（钥匙串 `{session_id}:proxy`；空密码报错）。
#[tauri::command]
pub async fn set_proxy_credential(session_id: String, password: String) -> Result<(), String> {
    tokio::task::spawn_blocking(move || crate::creds::set_proxy_credential(&session_id, &password))
        .await
        .map_err(|e| format!("钥匙串任务失败：{e}"))?
        .map_err(|e| format!("{e:#}"))
}

/// 删除代理密码（幂等；关闭代理或删会话时调用）。
#[tauri::command]
pub async fn clear_proxy_credential(session_id: String) -> Result<(), String> {
    tokio::task::spawn_blocking(move || crate::creds::clear_proxy_credential(&session_id))
        .await
        .map_err(|e| format!("钥匙串任务失败：{e}"))?
        .map_err(|e| format!("{e:#}"))
}

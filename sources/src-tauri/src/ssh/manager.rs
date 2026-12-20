//! SessionManager（PLAN §2.1 / §2.3）：连接状态机 + 待确认指纹管理 + 会话生命周期。
//!
//! 状态机（§2.1）：`Disconnected → Connecting → Authenticated → Ready`；
//! 用户关闭/进程退出 → `Closed`；任意态可进入 `Error`（附原因）。
//! `Reconnecting`（指数退避，上限 5 次）的自动重连在 P1.6 接入读循环后接线；
//! P1.4 提供手动 `reconnect` 与状态迁移。
//!
//! 双连接模型（§2.1）：终端连接常驻（本文件管理）；数据连接（SFTP/监控）
//! P2.1 懒建立，届时以同一 manager 追加数据连接状态。
//!
//! 线程模型（§2.2）：钥匙串读取一律 `spawn_blocking`，不阻塞协议 task。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use russh::keys::PublicKey;
use serde::Serialize;

use crate::ssh::client::{
    self, Auth, ConnectParams, HostKeyError, HostKeyPolicy, PendingHostKeySink, Session, SshError,
};
use crate::store::{AuthType, Session as DbSession};

/// 钥匙串读取（§2.2：spawn_blocking，不阻塞协议 task）
async fn keyring_get(id: String) -> Result<Option<String>, SshError> {
    tokio::task::spawn_blocking(move || crate::creds::get_credential(&id))
        .await
        .map_err(|e| SshError::Other(format!("钥匙串任务失败：{e}")))?
        .map_err(|e| SshError::Other(format!("钥匙串读取失败：{e}")))
}

/// 连接状态（§2.1 状态机；serde 输出给前端做状态指示）
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConnState {
    Disconnected,
    Connecting,
    Authenticated,
    /// shell 通道已打开（P1.5 term_bridge 接线后迁移）
    Ready,
    Closed,
    Error { message: String },
    /// 自动重连中（P1.6 接线；attempt 从 1 起）
    Reconnecting { attempt: u32 },
}

/// 主机密钥信息（前端指纹确认框 / 状态展示）
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostKeyInfo {
    /// known_hosts 已记录且相符（连接成功即视为相符）
    pub known: bool,
    /// 首次连接：指纹待用户确认（已暂存，confirm 后写入 known_hosts）
    pub pending: bool,
    pub fingerprint: Option<String>,
    pub algorithm: Option<String>,
}

/// `test_connection` 结果（§2.5：连接+认证探测，不回显密码）
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TestResult {
    pub ok: bool,
    pub latency_ms: u64,
    pub error: Option<String>,
    pub host_key: HostKeyInfo,
}

/// 探测连接目标（IPC 层从 DB 记录或向导草稿解析后传入）
#[derive(Debug)]
pub struct TestTarget {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub auth: Auth,
}

/// 会话生命周期管理器（tauri managed state，全局单例）。
#[derive(Default)]
pub struct SessionManager {
    /// session_id → 状态
    states: Mutex<HashMap<String, ConnState>>,
    /// session_id → 已建立终端连接（数据连接 P2 追加）
    sessions: Mutex<HashMap<String, Session>>,
    /// session_id → 最近一次连接错误（前端展示）
    errors: Mutex<HashMap<String, String>>,
    /// (host, port) → 待确认服务器公钥（AcceptNew 首连暂存；确认/拒绝后移除）
    pending_host_keys: Mutex<HashMap<(String, u16), PublicKey>>,
}

impl SessionManager {
    // ---- 状态查询 ----

    pub fn state(&self, session_id: &str) -> ConnState {
        self.states
            .lock()
            .unwrap()
            .get(session_id)
            .cloned()
            .unwrap_or(ConnState::Disconnected)
    }

    pub fn states_snapshot(&self) -> HashMap<String, ConnState> {
        self.states.lock().unwrap().clone()
    }

    #[allow(dead_code)] // 错误详情已随 ConnState::Error 下发；此查询供 P1.5 UI 接线
    pub fn error_of(&self, session_id: &str) -> Option<String> {
        self.errors.lock().unwrap().get(session_id).cloned()
    }

    #[allow(dead_code)] // P1.5 term_open 前置检查使用
    pub fn is_connected(&self, session_id: &str) -> bool {
        self.sessions.lock().unwrap().contains_key(session_id)
    }

    fn set_state(&self, session_id: &str, state: ConnState) {
        self.states.lock().unwrap().insert(session_id.to_string(), state);
    }

    // ---- 认证组装（PLAN §3.2：密码只从钥匙串/草稿注入，绝不回前端） ----

    /// 组装认证参数。`session_id` 仅用于钥匙串查找（草稿探测用 "__draft__" 占位，
    /// 该 id 永远不会有钥匙串条目）；`draft_password` 为向导里一次性输入的密码
    /// （不落盘、不回显），优先于钥匙串。
    pub async fn assemble_auth(
        session_id: &str,
        auth_type: AuthType,
        key_path: Option<&str>,
        draft_password: Option<&str>,
    ) -> Result<Auth, SshError> {
        match auth_type {
            AuthType::Password => {
                let pw = match draft_password {
                    Some(p) => p.to_string(),
                    None => {
                        keyring_get(session_id.to_string()).await?
                            .ok_or_else(|| {
                                SshError::Other(
                                    "未保存密码凭据：请在连接框输入密码，或先「保存密码」".into(),
                                )
                            })?
                    }
                };
                Ok(Auth::Password(pw))
            }
            AuthType::Key => {
                let path = key_path.filter(|s| !s.is_empty()).ok_or_else(|| {
                    SshError::Other("未设置私钥文件路径（key_path）".to_string())
                })?;
                let passphrase = match draft_password {
                    Some(p) => Some(p.to_string()),
                    None => keyring_get(session_id.to_string()).await?,
                };
                Ok(Auth::KeyFile {
                    path: std::path::PathBuf::from(path),
                    passphrase,
                })
            }
            AuthType::KeyboardInteractive => {
                let pw = match draft_password {
                    Some(p) => p.to_string(),
                    None => keyring_get(session_id.to_string()).await?.ok_or_else(|| {
                        SshError::Other(
                            "keyboard-interactive 需要存储的密码：请先「保存密码」".into(),
                        )
                    })?,
                };
                Ok(Auth::KeyboardInteractive { password: pw })
            }
        }
    }

    // ---- 连接生命周期 ----

    /// 建立终端连接（已保存会话）：`Connecting → Authenticated`；
    /// 失败 → `Error{message}`。AcceptNew 首连时服务器公钥入 pending（前端确认）。
    pub async fn connect(&self, session: &DbSession) -> Result<(), SshError> {
        let auth =
            Self::assemble_auth(&session.id, session.auth_type, session.key_path.as_deref(), None)
                .await?;
        self.do_connect(
            session.id.clone(),
            &session.host,
            session.port as u16,
            &session.user_name,
            auth,
        )
        .await
    }

    /// 用户关闭 → `Closed`（§2.1）；幂等。底层句柄 drop 即断开 TCP。
    pub async fn disconnect(&self, session_id: &str) {
        self.sessions.lock().unwrap().remove(session_id);
        self.set_state(session_id, ConnState::Closed);
    }

    /// 手动重连：清理旧句柄 → `Reconnecting{1}` → 走 connect 流程。
    /// 指数退避自动重连（§2.1，上限 5 次）在 P1.6 接线读循环后实现。
    pub async fn reconnect(&self, session: &DbSession) -> Result<(), SshError> {
        self.sessions.lock().unwrap().remove(&session.id);
        self.set_state(&session.id, ConnState::Reconnecting { attempt: 1 });
        self.connect(session).await
    }

    /// 探测连接（test_connection）：成功/失败都立即释放，不持有会话。
    /// 返回延迟与主机密钥状态；首连 → `host_key.pending=true`（前端弹指纹确认框）。
    pub async fn test(&self, target: &TestTarget) -> TestResult {
        let t0 = Instant::now();
        let pending: PendingHostKeySink = Arc::new(Mutex::new(None));
        let params = ConnectParams {
            host: target.host.clone(),
            port: target.port,
            user: target.user.clone(),
            auth: target.auth.clone(),
            session_id: String::new(), // 探测连接，不关联会话
            insecure_compat: false,
            known_hosts_path: None,
            policy: HostKeyPolicy::AcceptNew,
            pending: Some(pending.clone()),
        };
        match client::connect(params).await {
            Ok(_session) => {
                // 探测不持有连接：drop 即断开
                let latency_ms = t0.elapsed().as_millis() as u64;
                tracing::info!(host = %target.host, port = target.port, latency_ms, "探测连接成功");
                TestResult {
                    ok: true,
                    latency_ms,
                    error: None,
                    host_key: HostKeyInfo {
                        known: true,
                        pending: false,
                        fingerprint: None,
                        algorithm: None,
                    },
                }
            }
            Err(SshError::HostKey(HostKeyError::UnknownNew { fingerprint, algorithm, .. })) => {
                // 首连：公钥入 pending 表，等用户确认（与正式连接同一机制）
                if let Some(key) = pending.lock().unwrap().take() {
                    self.pending_host_keys
                        .lock()
                        .unwrap()
                        .insert((target.host.clone(), target.port), key);
                }
                TestResult {
                    ok: false,
                    latency_ms: t0.elapsed().as_millis() as u64,
                    error: Some("首次连接：请确认服务器指纹后重试".into()),
                    host_key: HostKeyInfo {
                        known: false,
                        pending: true,
                        fingerprint: Some(fingerprint),
                        algorithm: Some(algorithm),
                    },
                }
            }
            Err(e) => {
                let latency_ms = t0.elapsed().as_millis() as u64;
                tracing::warn!(host = %target.host, port = target.port, error = %e, "探测连接失败");
                TestResult {
                    ok: false,
                    latency_ms,
                    error: Some(e.to_string()),
                    host_key: HostKeyInfo {
                        known: false,
                        pending: false,
                        fingerprint: None,
                        algorithm: None,
                    },
                }
            }
        }
    }

    /// 内部：建连 + 状态迁移 + pending 处置
    async fn do_connect(
        &self,
        session_id: String,
        host: &str,
        port: u16,
        user: &str,
        auth: Auth,
    ) -> Result<(), SshError> {
        self.set_state(&session_id, ConnState::Connecting);
        let pending: PendingHostKeySink = Arc::new(Mutex::new(None));
        let params = ConnectParams {
            host: host.to_string(),
            port,
            user: user.to_string(),
            auth,
            session_id: session_id.clone(),
            insecure_compat: false, // 会话级兼容开关：P1.6 接设置后接线
            known_hosts_path: None, // 默认 ~/.ssh/known_hosts
            policy: HostKeyPolicy::AcceptNew,
            pending: Some(pending.clone()),
        };
        match client::connect(params).await {
            Ok(session) => {
                self.sessions.lock().unwrap().insert(session_id.clone(), session);
                self.errors.lock().unwrap().remove(&session_id);
                self.set_state(&session_id, ConnState::Authenticated);
                Ok(())
            }
            Err(e) => {
                if matches!(e, SshError::HostKey(HostKeyError::UnknownNew { .. })) {
                    if let Some(key) = pending.lock().unwrap().take() {
                        self.pending_host_keys
                            .lock()
                            .unwrap()
                            .insert((host.to_string(), port), key);
                    }
                }
                let message = e.to_string();
                self.errors
                    .lock()
                    .unwrap()
                    .insert(session_id.clone(), message.clone());
                self.set_state(&session_id, ConnState::Error { message });
                Err(e)
            }
        }
    }

    // ---- 指纹确认（PLAN §3.2：用户接受后才写 known_hosts） ----

    /// 用户确认指纹 → 写入 known_hosts（与连接相同的默认路径）。
    pub fn confirm_host_key(&self, host: &str, port: u16) -> Result<(), SshError> {
        let key = self
            .pending_host_keys
            .lock()
            .unwrap()
            .remove(&(host.to_string(), port))
            .ok_or_else(|| {
                SshError::Other("没有待确认的指纹记录（可能已确认或已过期）".into())
            })?;
        russh::keys::known_hosts::learn_known_hosts_path(
            host,
            port,
            &key,
            client::default_known_hosts_path(),
        )
        .map_err(|e| SshError::Other(format!("写入 known_hosts 失败：{e}")))?;
        tracing::info!(host, port, "指纹已确认，写入 known_hosts");
        Ok(())
    }

    /// 用户拒绝指纹 → 丢弃暂存（不写 known_hosts）。
    pub fn reject_host_key(&self, host: &str, port: u16) {
        self.pending_host_keys
            .lock()
            .unwrap()
            .remove(&(host.to_string(), port));
    }

    /// 查询待确认指纹（前端确认框数据源；无记录返回 None）
    #[allow(dead_code)] // P1.4 前端指纹确认框接线后由 IPC 使用
    pub fn pending_host_key(&self, host: &str, port: u16) -> Option<HostKeyInfo> {
        let key = self
            .pending_host_keys
            .lock()
            .unwrap()
            .get(&(host.to_string(), port))?
            .clone();
        Some(HostKeyInfo {
            known: false,
            pending: true,
            fingerprint: Some(client::fingerprint_of(&key)),
            algorithm: Some(key.algorithm().to_string()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_machine_defaults_and_transitions() {
        let m = SessionManager::default();
        assert_eq!(m.state("nope"), ConnState::Disconnected);
        m.set_state("s1", ConnState::Connecting);
        assert_eq!(m.state("s1"), ConnState::Connecting);
        m.set_state("s1", ConnState::Authenticated);
        assert_eq!(m.state("s1"), ConnState::Authenticated);
        let snap = m.states_snapshot();
        assert_eq!(snap.get("s1"), Some(&ConnState::Authenticated));
        assert!(!m.is_connected("s1"));
    }

    #[test]
    fn error_state_records_message() {
        let m = SessionManager::default();
        m.set_state("s2", ConnState::Error { message: "boom".into() });
        assert_eq!(
            m.state("s2"),
            ConnState::Error { message: "boom".into() }
        );
    }

    #[test]
    fn pending_host_key_roundtrip() {
        let m = SessionManager::default();
        // 无记录 → None
        assert!(m.pending_host_key("h", 22).is_none());
        // 暂存 → 可查询指纹
        let key = russh::keys::PublicKey::from_openssh(
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJdD7y3aLq454yWBdwLWbieU1ebz9/cu7/QEXn9OIeZJ t",
        )
        .unwrap();
        m.pending_host_keys.lock().unwrap().insert(("h".into(), 22), key.clone());
        let info = m.pending_host_key("h", 22).unwrap();
        assert!(info.pending && !info.known);
        assert_eq!(info.fingerprint.as_deref(), Some(client::fingerprint_of(&key).as_str()));
        // 拒绝 → 移除
        m.reject_host_key("h", 22);
        assert!(m.pending_host_key("h", 22).is_none());
    }

    #[test]
    fn confirm_without_pending_errors() {
        let m = SessionManager::default();
        assert!(m.confirm_host_key("no-host", 22).is_err());
    }

    #[tokio::test]
    async fn disconnect_is_idempotent() {
        let m = SessionManager::default();
        m.disconnect("never-connected").await;
        assert_eq!(m.state("never-connected"), ConnState::Closed);
        m.disconnect("never-connected").await;
        assert_eq!(m.state("never-connected"), ConnState::Closed);
    }
}

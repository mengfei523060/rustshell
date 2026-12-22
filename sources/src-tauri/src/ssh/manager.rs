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
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use russh::client::Handle as RusshHandle;
use russh::keys::PublicKey;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Listener, Manager};
use tokio::sync::mpsc;

use crate::ssh::client::{
    self, Auth, ConnectParams, HostKeyError, HostKeyPolicy, PendingHostKeySink, Session,
    SshError, SshHandler,
};
use crate::ssh::events::{self, SessionEvent};
use crate::ssh::proxy::ProxyConfig;
use crate::ssh::term_bridge::{self, ChannelWriter, ControlMessage};
use crate::sftp::DataConn;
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
    /// P6.1 代理（PLAN §3.9）：Some → 探测连接也经代理
    pub proxy: Option<ProxyConfig>,
    /// 代理密码（钥匙串；草稿探测可为 None）
    pub proxy_password: Option<String>,
    /// 兼容模式（PLAN §299）：探测连接也走同一算法集
    pub insecure_compat: bool,
}

/// 终端任务控制句柄（open_shell 创建；disconnect/reconnect 消费）
pub struct TermControls {
    /// 控制消息发送端（drop = control_loop 退出）
    pub ctrl_tx: mpsc::Sender<ControlMessage>,
    /// 取消标志（读循环/控制循环共用）
    pub cancel: Arc<AtomicBool>,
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
    /// Tauri AppHandle（lib.rs setup 注入；用于向前端推送会话事件）
    app: OnceLock<AppHandle>,
    /// session_id → 终端控制通道（open_shell 创建；disconnect 时清理）
    controls: Mutex<HashMap<String, TermControls>>,
    /// session_id → stdin 事件订阅 id（disconnect 时 unlisten）
    listeners: Mutex<HashMap<String, tauri::EventId>>,
    /// session_id → 数据连接（§2.1 第二连接；首次 SFTP/监控时懒建立）
    data_conns: Mutex<HashMap<String, DataConn>>,
    /// session_id → 数据连接状态（与终端连接独立展示）
    data_states: Mutex<HashMap<String, ConnState>>,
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

    // ---- 事件推送与终端控制（P1.5） ----

    /// 注入 AppHandle（lib.rs setup 中 app.manage 前调用）。
    pub fn attach_app(&self, app: AppHandle) {
        let _ = self.app.set(app);
    }

    /// 推送状态事件到前端（未注入 AppHandle 时空操作，如单元测试）。
    fn emit_status(&self, session_id: &str, status: &str) {
        if let Some(app) = self.app.get() {
            let _ = app.emit(
                &events::SessionEvent::emit_name(session_id),
                SessionEvent::Status {
                    status: status.to_string(),
                },
            );
        }
    }

    /// 订阅前端 stdin 事件（term_open 调用；幂等：先退订旧订阅）。
    pub fn register_stdin_listener(&self, app: &AppHandle, session_id: &str) {
        self.unlisten_stdin(app, session_id);
        let name = events::stdin_event_name(session_id);
        let app2 = app.clone();
        let sid = session_id.to_string();
        let id = app.listen(&name, move |ev| {
            // 载荷为 JSON（StdinEvent）；解析失败忽略（前端协议错误不致命）
            let Ok(se) = serde_json::from_str::<events::StdinEvent>(ev.payload()) else {
                return;
            };
            if let Some(mgr) = app2.try_state::<SessionManager>() {
                mgr.push_stdin(&sid, se.data);
            }
        });
        self.listeners.lock().unwrap().insert(session_id.to_string(), id);
    }

    /// 退订 stdin 事件（disconnect 时调用）。
    fn unlisten_stdin(&self, app: &AppHandle, session_id: &str) {
        if let Some(id) = self.listeners.lock().unwrap().remove(session_id) {
            app.unlisten(id);
        }
    }

    /// 前端输入 → 控制通道（主路径是 stdin 事件；term_write 命令为兜底）。
    pub fn push_stdin(&self, session_id: &str, data: Vec<u8>) -> bool {
        self.controls
            .lock()
            .unwrap()
            .get(session_id)
            .map(|tc| tc.ctrl_tx.try_send(ControlMessage::Stdin(data)).is_ok())
            .unwrap_or(false)
    }

    /// 前端 resize → 控制通道。
    pub fn push_resize(&self, session_id: &str, cols: u32, rows: u32, pix_w: u32, pix_h: u32) -> bool {
        self.controls
            .lock()
            .unwrap()
            .get(session_id)
            .map(|tc| tc.ctrl_tx.try_send(ControlMessage::Resize { cols, rows, pix_w, pix_h }).is_ok())
            .unwrap_or(false)
    }

    /// 停止终端任务（cancel + Close + drop 控制发送端）；幂等。
    fn stop_terminal(&self, session_id: &str) {
        if let Some(tc) = self.controls.lock().unwrap().remove(session_id) {
            tc.cancel.store(true, Ordering::Release);
            let _ = tc.ctrl_tx.try_send(ControlMessage::Close);
            // ctrl_tx drop 后 control_loop 的 rx.recv() 返回 None → 任务退出
        }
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
        agent_socket: Option<&str>,
        agent_fingerprint: Option<&str>,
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
            AuthType::Agent => {
                let socket = agent_socket
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        SshError::Other("agent 认证需配置 agent socket（agent_socket）".to_string())
                    })?;
                Ok(Auth::Agent {
                    socket: socket.to_string(),
                    fingerprint: agent_fingerprint
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string),
                })
            }
        }
    }

    /// P6.1 组装代理参数（PLAN §3.9）：proxy_json 解析 + 钥匙串代理密码。
    /// 返回 `None` = 无代理（直连）。草稿场景（无 session id）密码用 `draft_password`。
    pub async fn assemble_proxy(
        proxy_json: Option<&str>,
        keyring_id: &str,
        draft_password: Option<&str>,
    ) -> Result<Option<(ProxyConfig, Option<String>)>, SshError> {
        let json = match proxy_json.map(str::trim) {
            Some(s) if !s.is_empty() => s,
            _ => return Ok(None),
        };
        let cfg = ProxyConfig::parse(json).map_err(SshError::Other)?;
        // 有用户名才查密码（无认证代理不碰钥匙串）
        let password = if cfg.username.is_some() {
            match draft_password {
                Some(p) => Some(p.to_string()),
                None => {
                    let id = keyring_id.to_string();
                    tokio::task::spawn_blocking(move || crate::creds::get_proxy_credential(&id))
                        .await
                        .map_err(|e| SshError::Other(format!("钥匙串任务失败：{e}")))?
                        .map_err(|e| SshError::Other(format!("代理密码读取失败：{e}")))?
                }
            }
        } else {
            None
        };
        Ok(Some((cfg, password)))
    }

    // ---- 连接生命周期 ----

    /// 建立终端连接（已保存会话）：`Connecting → Authenticated`；
    /// 失败 → `Error{message}`。AcceptNew 首连时服务器公钥入 pending（前端确认）。
    pub async fn connect(&self, session: &DbSession) -> Result<(), SshError> {
        let auth =
            Self::assemble_auth(
                &session.id,
                session.auth_type,
                session.key_path.as_deref(),
                None,
                session.agent_socket.as_deref(),
                session.agent_fingerprint.as_deref(),
            )
                .await?;
        // P6.1：会话级代理（proxy_json + 钥匙串代理密码）
        let proxy =
            Self::assemble_proxy(session.proxy_json.as_deref(), &session.id, None).await?;
        // P6.4 修复：连接全程留日志（此前日志只有启动行，失败无证据可查）
        tracing::info!(host = %session.host, port = session.port, "开始建立 SSH 连接");
        match self.do_connect(session, auth, proxy).await {
            Ok(()) => {
                tracing::info!(host = %session.host, port = session.port, "SSH 连接建立成功");
                Ok(())
            }
            Err(e) => {
                tracing::error!(
                    host = %session.host,
                    port = session.port,
                    code = e.code(),
                    error = %e,
                    "SSH 连接失败"
                );
                Err(e)
            }
        }
    }

    /// 用户关闭 → 停终端任务 + 优雅断开 SSH → `Closed`（§2.1）；幂等。
    pub async fn disconnect(&self, session_id: &str) {
        self.stop_terminal(session_id);
        if let Some(app) = self.app.get().cloned() {
            self.unlisten_stdin(&app, session_id);
        }
        // 先绑定再 await：MutexGuard 不能跨 await 点（否则 future 非 Send）
        let session = self.sessions.lock().unwrap().remove(session_id);
        if let Some(session) = session {
            // 优雅断开（ByApplication）；失败忽略（对端可能已消失）
            let _ = session
                .handle
                .disconnect(russh::Disconnect::ByApplication, "rustshell: closed by user", "en")
                .await;
        }
        self.set_state(session_id, ConnState::Closed);
        self.emit_status(session_id, "closed");
    }

    /// 手动重连：清理旧句柄 → `Reconnecting{1}` → 走 connect 流程。
    /// 指数退避自动重连（§2.1，上限 5 次）在 P1.6 接线读循环后实现。
    pub async fn reconnect(&self, session: &DbSession) -> Result<(), SshError> {
        self.stop_terminal(&session.id);
        self.sessions.lock().unwrap().remove(&session.id);
        self.set_state(&session.id, ConnState::Reconnecting { attempt: 1 });
        self.connect(session).await
    }

    // ---- 数据连接（§2.1：SFTP/监控的第二连接，懒建立、独立状态） ----

    /// 数据连接状态（独立于终端连接；未建立 = Disconnected）。
    pub fn sftp_state(&self, session_id: &str) -> ConnState {
        self.data_states
            .lock()
            .unwrap()
            .get(session_id)
            .cloned()
            .unwrap_or(ConnState::Disconnected)
    }

    /// 数据连接是否已就绪（可承载 SFTP/监控请求）。
    pub fn has_data_session(&self, session_id: &str) -> bool {
        self.data_conns.lock().unwrap().contains_key(session_id)
    }

    /// 取数据连接的 SFTP 会话句柄（Arc 克隆；IPC 层执行文件操作用）。
    /// 未建立/已关闭 → None（调用方提示先 `open_sftp`）。
    pub fn sftp_session(&self, session_id: &str) -> Option<std::sync::Arc<russh_sftp::client::SftpSession>> {
        self.data_conns
            .lock()
            .unwrap()
            .get(session_id)
            .map(|c| c.sftp.clone())
    }

    /// 懒建立数据连接（§2.1）：已就绪则直接复用；否则新建第二条 SSH
    /// 连接并打开 SFTP 子系统。失败 → `Error{message}`（可重试）。
    pub async fn open_sftp(&self, session: &DbSession) -> Result<(), SshError> {
        // 复用检查：健康（Ready）且句柄仍在 → 不重复建连。
        if self.has_data_session(&session.id)
            && self.sftp_state(&session.id) == ConnState::Ready
        {
            return Ok(());
        }
        self.set_data_state(&session.id, ConnState::Connecting);
        self.emit_data_status(&session.id, "connecting");
        match self.do_open_sftp(session).await {
            Ok(conn) => {
                // 旧句柄（若有）先显式关闭，避免连接泄漏。
                if let Some(old) = self.data_conns.lock().unwrap().remove(&session.id) {
                    tokio::spawn(async move { old.close().await });
                }
                self.data_conns.lock().unwrap().insert(session.id.clone(), conn);
                self.set_data_state(&session.id, ConnState::Ready);
                self.emit_data_status(&session.id, "ready");
                Ok(())
            }
            Err(e) => {
                let message = e.frontend_message();
                self.set_data_state(
                    &session.id,
                    ConnState::Error {
                        message: message.clone(),
                    },
                );
                self.emit_data_status(&session.id, "error");
                Err(e)
            }
        }
    }

    /// 新建数据连接：第二条 SSH 连接 → 打开会话通道 → 请求 sftp 子系统。
    /// 主机密钥走 known_hosts（终端连接首连时已确认写入；未知则报
    /// HOSTKEY_UNKNOWN 错误，由用户重连终端完成确认）。
    async fn do_open_sftp(&self, session: &DbSession) -> Result<DataConn, SshError> {
        let auth =
            Self::assemble_auth(
                &session.id,
                session.auth_type,
                session.key_path.as_deref(),
                None,
                session.agent_socket.as_deref(),
                session.agent_fingerprint.as_deref(),
            )
                .await?;
        let proxy =
            Self::assemble_proxy(session.proxy_json.as_deref(), &session.id, None).await?;
        let params = ConnectParams {
            host: session.host.clone(),
            port: session.port as u16,
            user: session.user_name.clone(),
            auth,
            session_id: session.id.clone(),
            // 兼容模式随会话走：SFTP 数据连接与终端连接同一开关（PLAN §299）
            insecure_compat: session.insecure_compat,
            known_hosts_path: None,
            policy: HostKeyPolicy::AcceptNew,
            pending: None, // 数据连接不弹指纹确认框（终端连接负责首连确认）
            proxy: proxy.as_ref().map(|(c, _)| c.clone()),
            proxy_password: proxy.as_ref().and_then(|(_, p)| p.clone()),
        };
        let sess = client::connect(params).await?;
        let channel = sess
            .handle
            .channel_open_session()
            .await
            .map_err(|e| SshError::Other(format!("数据连接打开会话通道失败：{e}")))?;
        channel
            .request_subsystem(true, "sftp")
            .await
            .map_err(|e| SshError::Other(format!("SFTP 子系统请求失败：{e}")))?;
        let sftp = russh_sftp::client::SftpSession::new(channel.into_stream())
            .await
            .map_err(|e| SshError::Other(format!("SFTP 会话初始化失败：{e}")))?;
        tracing::info!(host = %session.host, "数据连接（SFTP）已建立");
        Ok(DataConn {
            sftp: std::sync::Arc::new(sftp),
            handle: Arc::new(sess.handle),
        })
    }

    /// 关闭数据连接（§2.1：独立于终端连接）；幂等。
    pub async fn close_sftp(&self, session_id: &str) {
        // 先绑定再 await：MutexGuard 不能跨 await 点（否则 future 非 Send）。
        let old = self.data_conns.lock().unwrap().remove(session_id);
        if let Some(old) = old {
            old.close().await;
        }
        self.set_data_state(session_id, ConnState::Closed);
        self.emit_data_status(session_id, "closed");
    }

    /// 监控采样（P3.1，§2.1 数据连接承载「SFTP + 监控 exec」）：
    /// 取数据连接的共享句柄（`Arc<Handle>`——russh Handle 不可 Clone）。
    /// 数据连接不存在时先懒建立（与 SFTP 同路径：known_hosts 校验、
    /// 状态事件推送）；调用方拿到句柄后每轮新开 session channel 执行采样。
    pub async fn monitor_handle(
        &self,
        session: &DbSession,
    ) -> Result<Arc<RusshHandle<SshHandler>>, SshError> {
        // 已有数据连接 → 直接取共享句柄
        if let Some(conn) = self.data_conns.lock().unwrap().get(&session.id) {
            return Ok(Arc::clone(&conn.handle));
        }
        // 懒建立（复用 open_sftp：含 Connecting/Ready 状态迁移与事件）
        self.open_sftp(session).await?;
        self.data_conns
            .lock()
            .unwrap()
            .get(&session.id)
            .map(|conn| Arc::clone(&conn.handle))
            .ok_or_else(|| SshError::Other("数据连接建立失败".into()))
    }

    fn set_data_state(&self, session_id: &str, state: ConnState) {
        self.data_states
            .lock()
            .unwrap()
            .insert(session_id.to_string(), state);
    }

    fn emit_data_status(&self, session_id: &str, status: &str) {
        if let Some(app) = self.app.get() {
            let _ = app.emit(
                &events::data_event_name(session_id),
                SessionEvent::Status {
                    status: status.to_string(),
                },
            );
        }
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
            insecure_compat: target.insecure_compat,
            known_hosts_path: None,
            policy: HostKeyPolicy::AcceptNew,
            pending: Some(pending.clone()),
            proxy: target.proxy.clone(),
            proxy_password: target.proxy_password.clone(),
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
                    error: Some(e.frontend_message()),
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
        session: &DbSession,
        auth: Auth,
        proxy: Option<(ProxyConfig, Option<String>)>,
    ) -> Result<(), SshError> {
        let session_id = session.id.clone();
        let host = session.host.clone();
        let port = session.port as u16;
        let user = session.user_name.clone();
        let insecure_compat = session.insecure_compat;
        self.set_state(&session_id, ConnState::Connecting);
        self.emit_status(&session_id, "connecting");
        let pending: PendingHostKeySink = Arc::new(Mutex::new(None));
        let params = ConnectParams {
            host: host.to_string(),
            port,
            user: user.to_string(),
            auth,
            session_id: session_id.clone(),
            insecure_compat, // 会话级兼容开关（v3 迁移列；老服务器追加遗留算法）
            known_hosts_path: None, // 默认 ~/.ssh/known_hosts
            policy: HostKeyPolicy::AcceptNew,
            pending: Some(pending.clone()),
            proxy: proxy.as_ref().map(|(c, _)| c.clone()),
            proxy_password: proxy.as_ref().and_then(|(_, p)| p.clone()),
        };
        match client::connect(params).await {
            Ok(session) => {
                self.errors.lock().unwrap().remove(&session_id);
                // P1.5：认证成功后立即打开 shell 通道（终端常驻，§2.1）
                if let Err(e) = self.open_shell(&session_id, &session).await {
                    let message = e.frontend_message();
                    self.errors
                        .lock()
                        .unwrap()
                        .insert(session_id.clone(), message.clone());
                    self.set_state(&session_id, ConnState::Error { message });
                    self.emit_status(&session_id, "error");
                    return Err(e);
                }
                self.sessions.lock().unwrap().insert(session_id.clone(), session);
                self.set_state(&session_id, ConnState::Ready);
                self.emit_status(&session_id, "ready");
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
                let message = e.frontend_message();
                self.errors
                    .lock()
                    .unwrap()
                    .insert(session_id.clone(), message.clone());
                self.set_state(&session_id, ConnState::Error { message });
                self.emit_status(&session_id, "error");
                Err(e)
            }
        }
    }

    /// 打开 shell 通道并启动终端三件套（P1.5，PLAN §2.5）：
    /// 读循环（通道 → carry → 聚合 → 有界队列）+ 事件转发器（队列 → 前端 emit）+
    /// 控制循环（前端 stdin/resize/close → 通道写端）。
    async fn open_shell(&self, session_id: &str, session: &Session) -> Result<(), SshError> {
        let channel = session
            .handle
            .channel_open_session()
            .await
            .map_err(|e| SshError::Other(format!("打开通道失败：{e}")))?;
        // PTY 请求（xterm-256color，初始 80x24；前端打开后立即 resize 同步真实尺寸）
        channel
            .request_pty(true, "xterm-256color", 80, 24, 0, 0, &[])
            .await
            .map_err(|e| SshError::Other(format!("PTY 请求失败：{e}")))?;
        channel
            .request_shell(true)
            .await
            .map_err(|e| SshError::Other(format!("Shell 请求失败：{e}")))?;
        let (read_half, write_half) = channel.split();

        // 读循环：own read_half（make_reader 借用之）；EOF/cancel 后 flush 尾部退出
        let (ev_tx, mut ev_rx) = mpsc::channel::<SessionEvent>(term_bridge::QUEUE_CAPACITY);
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_read = cancel.clone();
        tokio::spawn(async move {
            let mut read_half = read_half;
            let reader = read_half.make_reader();
            term_bridge::read_loop(reader, ev_tx, cancel_read).await;
        });

        // 事件转发器：队列 → 前端 emit；读循环结束后队列排空自然退出
        // （单消费者，保证 Output/Exit 顺序）
        let app_emit = self.app.get().cloned();
        let sid_emit = session_id.to_string();
        tokio::spawn(async move {
            let name = events::SessionEvent::emit_name(&sid_emit);
            while let Some(ev) = ev_rx.recv().await {
                if let Some(app) = &app_emit {
                    let _ = app.emit(&name, ev);
                }
            }
            // 读循环结束（EOF/错误/cancel）：通知前端终端退出
            if let Some(app) = &app_emit {
                let _ = app.emit(&name, SessionEvent::Exit { status: None });
            }
        });

        // 控制循环：前端 stdin/resize/close → 通道写端
        let (ctrl_tx, ctrl_rx) = mpsc::channel::<ControlMessage>(term_bridge::CONTROL_QUEUE_CAPACITY);
        let cancel_ctrl = cancel.clone();
        tokio::spawn(async move {
            term_bridge::control_loop(RusshChannelWriter(write_half), ctrl_rx, cancel_ctrl).await;
        });
        self.controls
            .lock()
            .unwrap()
            .insert(session_id.to_string(), TermControls { ctrl_tx, cancel });
        Ok(())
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

/// russh 通道写端 → term_bridge::ChannelWriter（P1.5）
struct RusshChannelWriter(russh::ChannelWriteHalf<russh::client::Msg>);

impl ChannelWriter for RusshChannelWriter {
    fn write_stdin(&mut self, data: Vec<u8>) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + '_>> {
        Box::pin(async move { self.0.data_bytes(data).await.map_err(|e| e.to_string()) })
    }
    fn resize(&mut self, cols: u32, rows: u32, pix_w: u32, pix_h: u32) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + '_>> {
        Box::pin(async move { self.0.window_change(cols, rows, pix_w, pix_h).await.map_err(|e| e.to_string()) })
    }
    fn close(&mut self) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + '_>> {
        Box::pin(async move { self.0.close().await.map_err(|e| e.to_string()) })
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
    fn data_connection_state_lifecycle() {
        // §2.1：数据连接状态与终端连接独立，默认 Disconnected。
        let m = SessionManager::default();
        assert_eq!(m.sftp_state("s1"), ConnState::Disconnected);
        assert!(!m.has_data_session("s1"));
        m.set_data_state("s1", ConnState::Connecting);
        assert_eq!(m.sftp_state("s1"), ConnState::Connecting);
        m.set_data_state("s1", ConnState::Ready);
        assert_eq!(m.sftp_state("s1"), ConnState::Ready);
        // 终端连接状态不受影响（独立状态机）。
        assert_eq!(m.state("s1"), ConnState::Disconnected);
        m.set_data_state("s1", ConnState::Error {
            message: "x".into(),
        });
        assert!(matches!(m.sftp_state("s1"), ConnState::Error { .. }));
    }

    #[tokio::test]
    async fn close_sftp_is_idempotent() {
        // 未建立时关闭也应置 Closed 且不 panic（幂等语义）。
        let m = SessionManager::default();
        m.close_sftp("s1").await;
        assert_eq!(m.sftp_state("s1"), ConnState::Closed);
        assert!(!m.has_data_session("s1"));
        m.close_sftp("s1").await;
        assert_eq!(m.sftp_state("s1"), ConnState::Closed);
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

    #[test]
    fn push_without_controls_returns_false() {
        let m = SessionManager::default();
        assert!(!m.push_stdin("s1", vec![1]));
        assert!(!m.push_resize("s1", 80, 24, 0, 0));
    }

    #[test]
    fn stop_terminal_is_idempotent() {
        let m = SessionManager::default();
        m.stop_terminal("never");
        m.stop_terminal("never");
    }
}

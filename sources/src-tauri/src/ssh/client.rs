//! russh 连接核心（PLAN §2.1 / §2.3 / §3.2 / §3.11）
//!
//! 职责：
//! - 认证三分支：密码 / 公钥（密钥文件）/ keyboard-interactive（PLAN §1.4、§3.2）；
//!   密码一律由 manager 从钥匙串取出注入，绝不经前端明文回传。
//! - known_hosts 校验（§3.2）：相符 → 放行；不匹配 → 拒绝（中间人防护，不可省）；
//!   未知主机 → **不自动记录**：服务器公钥暂存到 pending 通道并返回 `UnknownNew`，
//!   由前端弹指纹确认框，用户接受后 manager 调 `learn_known_hosts_path` 写入。
//! - keepalive（§3.11）与会话级「兼容模式」（老服务器追加 SHA1/CBC/DSA 算法）。

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::client::{self, AuthResult, Handler, KeyboardInteractiveAuthResponse};
use russh::keys::agent::client::AgentClient;
use russh::keys::{self, Algorithm, HashAlg, PublicKey, PublicKeyOrCertificate};

/// AcceptNew 策略下服务器公钥的暂存通道：
/// 首连时 `check_server_key` 把密钥放入此处并返回 `HostKeyError::UnknownNew`，
/// 用户在前端确认指纹后由 manager 取出并写入 known_hosts（PLAN §3.2）。
pub type PendingHostKeySink = Arc<Mutex<Option<PublicKey>>>;

/// 主机密钥校验策略（PLAN §3.2）
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HostKeyPolicy {
    /// 首次连接 → 指纹确认框 → 用户接受后记录（默认）
    #[default]
    AcceptNew,
    /// 未知主机一律拒绝（用户自行维护 known_hosts）
    Strict,
    /// 跳过校验（不安全，仅测试/内网实验用）
    Off,
}

/// 认证方式（密码 / 公钥 / keyboard-interactive 三分支，PLAN §1.4）
#[derive(Debug, Clone)]
pub enum Auth {
    /// 密码认证；密码来自钥匙串（manager 注入）
    Password(String),
    /// 公钥认证（密钥文件）；passphrase 为加密私钥的口令（同样来自钥匙串）
    KeyFile {
        path: PathBuf,
        passphrase: Option<String>,
    },
    /// keyboard-interactive：对服务器每个质询以钥匙串存储的密码应答。
    /// MFA/OTP 多因子质询暂不支持（P1.4 范围外，见 PROGRESS.md）。
    KeyboardInteractive { password: String },
    /// SSH agent 认证（ssh-agent / gpg-agent）：私钥在 agent 内，客户端只签名。
    /// fingerprint = 选定密钥 SHA256 指纹（None = agent 首把）。
    Agent {
        socket: String,
        fingerprint: Option<String>,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum SshError {
    #[error("SSH 传输错误：{0}")]
    Transport(#[from] russh::Error),
    /// 认证失败（密码错误/公钥被拒/KI 失败/私钥加载失败）。P1.8 分类：AUTH
    #[error("{0}")]
    Auth(String),
    #[error(transparent)]
    HostKey(#[from] HostKeyError),
    #[error("{0}")]
    Other(String),
}

/// 错误分类（P1.8，PLAN §1.8「错误码 → 中文文案表」）。
/// 后端只负责给出稳定机器码（[`SshError::code`]）与分类标题；
/// 前端 `web/src/lib/errors.ts` 维护同表文案/样式，两侧由单测锁定文案同步。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    /// 连接失败：网络不可达 / KEX 失败 / 超时 / 对端断开
    Transport,
    /// 主机不可达 / 无路由（TCP 层 errno：EHOSTUNREACH/EHOSTDOWN/ENETUNREACH）
    NetUnreachable,
    /// 连接被拒绝（TCP 层 errno：ECONNREFUSED；端口未监听/防火墙拒绝）
    ConnRefused,
    /// 连接超时（TCP 层 errno：ETIMEDOUT）
    ConnTimeout,
    /// 认证失败：密码错误 / 公钥被拒 / KI 失败 / 私钥问题
    Auth,
    /// 主机密钥未知（strict 策略拒绝连接）
    HostKeyUnknown,
    /// 首次连接：指纹已暂存，等待用户确认（流程步骤，非错误）
    HostKeyPending,
    /// 主机密钥变更：疑似中间人攻击（安全告警，最高严重级）
    HostKeyChanged,
    /// 其他（含 known_hosts IO、证书不支持等）
    Other,
}

/// TCP 层 errno → 网络细分机器码（P6.4 修复：此前网络不可达/拒绝/超时
/// 全部归 CONNECT，用户无法区分「主机没开机/没路由」与「端口没开/防火墙」）。
/// macOS(Darwin) 与 Linux 的 errno 值并列；非 TCP 层错误返回 None（归 CONNECT）。
fn net_errno_kind(e: &russh::Error) -> Option<ErrorKind> {
    let russh::Error::IO(io) = e else { return None };
    match io.raw_os_error() {
        // EHOSTUNREACH: Darwin 65 / Linux 113；EHOSTDOWN: Darwin 64 / Linux 112；
        // ENETUNREACH: Darwin 51 / Linux 101
        Some(65) | Some(64) | Some(51) | Some(113) | Some(112) | Some(101) => {
            Some(ErrorKind::NetUnreachable)
        }
        // ECONNREFUSED: Darwin 61 / Linux 111
        Some(61) | Some(111) => Some(ErrorKind::ConnRefused),
        // ETIMEDOUT: Darwin 60 / Linux 110
        Some(60) | Some(110) => Some(ErrorKind::ConnTimeout),
        _ => None,
    }
}

impl SshError {
    /// 机器稳定码（前端分类键；文案可改，码不可改）。
    pub fn code(&self) -> &'static str {
        match self.kind() {
            ErrorKind::Transport => "CONNECT",
            ErrorKind::NetUnreachable => "CONNECT_NO_ROUTE",
            ErrorKind::ConnRefused => "CONNECT_REFUSED",
            ErrorKind::ConnTimeout => "CONNECT_TIMEOUT",
            ErrorKind::Auth => "AUTH",
            ErrorKind::HostKeyUnknown => "HOSTKEY_UNKNOWN",
            ErrorKind::HostKeyPending => "HOSTKEY_PENDING",
            ErrorKind::HostKeyChanged => "HOSTKEY_CHANGED",
            ErrorKind::Other => "OTHER",
        }
    }

    /// 中文分类标题（§1.8 文案表；与前端 errors.ts 同表）。
    /// 前端按机器码查自己的文案表展示，此方法供单测锁定文案同步
    /// （改这里必须同步改 errors.ts，error_classification_table 会先红）。
    #[allow(dead_code)]
    pub fn zh_title(&self) -> &'static str {
        match self.kind() {
            ErrorKind::Transport => "连接失败",
            ErrorKind::NetUnreachable => "主机不可达",
            ErrorKind::ConnRefused => "连接被拒绝",
            ErrorKind::ConnTimeout => "连接超时",
            ErrorKind::Auth => "认证失败",
            ErrorKind::HostKeyUnknown => "主机密钥未知",
            ErrorKind::HostKeyPending => "首次连接，待确认指纹",
            ErrorKind::HostKeyChanged => "主机密钥变更警告",
            ErrorKind::Other => "连接错误",
        }
    }

    pub fn kind(&self) -> ErrorKind {
        match self {
            Self::Transport(e) => net_errno_kind(e).unwrap_or(ErrorKind::Transport),
            Self::Auth(_) => ErrorKind::Auth,
            Self::HostKey(HostKeyError::Unknown { .. }) => ErrorKind::HostKeyUnknown,
            Self::HostKey(HostKeyError::UnknownNew { .. }) => ErrorKind::HostKeyPending,
            Self::HostKey(HostKeyError::Changed { .. }) => ErrorKind::HostKeyChanged,
            Self::HostKey(_) | Self::Other(_) => ErrorKind::Other,
        }
    }

    /// 前端展示串：`[机器码] 中文消息`。前端 errors.ts 解析 `[CODE]` 前缀分类，
    /// 无前缀时按键词兜底（老消息/非 SSH 错误）。
    pub fn frontend_message(&self) -> String {
        format!("[{}] {}", self.code(), self)
    }
}

/// 主机密钥相关错误（PLAN §3.2：不匹配一律拒绝并告警）
#[derive(Debug, thiserror::Error)]
pub enum HostKeyError {
    /// Strict 策略：未知主机，拒绝连接。
    #[error("未知主机 {host}:{port}（指纹 {fingerprint}，{algorithm}），strict 模式拒绝连接")]
    Unknown {
        host: String,
        port: u16,
        fingerprint: String,
        algorithm: String,
    },
    /// AcceptNew 策略：首次连接，公钥已入 pending 通道，等待用户指纹确认。
    #[error("首次连接 {host}:{port}，指纹 {fingerprint}（{algorithm}），等待用户确认")]
    UnknownNew {
        host: String,
        port: u16,
        fingerprint: String,
        algorithm: String,
    },
    /// known_hosts 中已记录但密钥不同：可能中间人攻击，拒绝。
    #[error("{host}:{port} 主机密钥不匹配（known_hosts 第 {line} 行），疑似中间人攻击，拒绝连接")]
    Changed { host: String, port: u16, line: usize },
    /// 服务器出示证书而非裸公钥（暂不支持，P2+ 再评估）
    #[error("服务器出示证书而非公钥：{host}（暂不支持）")]
    UnsupportedCertificate { host: String },
    #[error("known_hosts 读取失败：{0}")]
    Io(String),
}

/// russh Handler：主机密钥校验 + known_hosts 比对。
///
/// 注意：russh 的 `check_server_key` 默认实现返回 `Ok(false)`（拒绝），必须覆写。
/// host/port/策略/known_hosts 路径均作为字段注入（handler 拿不到连接参数）。
pub struct SshHandler {
    host: String,
    port: u16,
    known_hosts_path: PathBuf,
    policy: HostKeyPolicy,
    /// AcceptNew 暂存通道（None = 测试/无需确认流程）
    pending: Option<PendingHostKeySink>,
}

impl SshHandler {
    pub fn new(
        host: impl Into<String>,
        port: u16,
        known_hosts_path: PathBuf,
        policy: HostKeyPolicy,
    ) -> Self {
        Self {
            host: host.into(),
            port,
            known_hosts_path,
            policy,
            pending: None,
        }
    }

    pub fn new_with_pending(
        host: impl Into<String>,
        port: u16,
        known_hosts_path: PathBuf,
        policy: HostKeyPolicy,
        pending: PendingHostKeySink,
    ) -> Self {
        Self {
            host: host.into(),
            port,
            known_hosts_path,
            policy,
            pending: Some(pending),
        }
    }
}

impl Handler for SshHandler {
    type Error = SshError;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let host = self.host.clone();
        let port = self.port;
        let PublicKeyOrCertificate::PublicKey { key, .. } = server_public_key else {
            return Err(SshError::HostKey(HostKeyError::UnsupportedCertificate {
                host,
            }));
        };
        // OpenSSH 同款指纹（SHA256:xxx）与算法名，供前端确认框展示
        let fingerprint = fingerprint_of(key);
        let algorithm = key.algorithm().to_string();

        match keys::known_hosts::check_known_hosts_path(
            &host,
            port,
            key,
            &self.known_hosts_path,
        ) {
            Ok(true) => {
                tracing::debug!(host, port, "host key 与 known_hosts 相符");
                Ok(true)
            }
            Ok(false) => match self.policy {
                HostKeyPolicy::Off => {
                    tracing::warn!(host, port, %fingerprint, "host key 策略=off，跳过校验");
                    Ok(true)
                }
                HostKeyPolicy::Strict => {
                    tracing::error!(host, port, %fingerprint, "未知主机密钥，strict 模式拒绝");
                    Err(SshError::HostKey(HostKeyError::Unknown {
                        host,
                        port,
                        fingerprint,
                        algorithm,
                    }))
                }
                HostKeyPolicy::AcceptNew => {
                    // 不自动写入 known_hosts：暂存待用户确认（PLAN §3.2）
                    if let Some(sink) = &self.pending {
                        *sink.lock().unwrap_or_else(|e| e.into_inner()) = Some(key.clone());
                    }
                    tracing::info!(host, port, %fingerprint, "首次连接，等待指纹确认");
                    Err(SshError::HostKey(HostKeyError::UnknownNew {
                        host,
                        port,
                        fingerprint,
                        algorithm,
                    }))
                }
            },
            Err(keys::Error::KeyChanged { line }) => {
                tracing::error!(host, port, line, "host key 不匹配——疑似中间人攻击");
                Err(SshError::HostKey(HostKeyError::Changed { host, port, line }))
            }
            Err(e) => Err(SshError::HostKey(HostKeyError::Io(e.to_string()))),
        }
    }
}

/// 已建立的 SSH 会话（终端连接）。
/// 数据连接（SFTP/监控）在 P2 懒建立，由 manager 以独立 Session 管理。
/// 字段供 P1.5 term_bridge（shell 通道）与 P2 数据连接使用。
#[allow(dead_code)]
pub struct Session {
    pub handle: client::Handle<SshHandler>,
    pub session_id: String,
    pub host: String,
    pub port: u16,
}

impl Session {
    #[allow(dead_code)] // P1.5/P2 使用
    pub fn peer(&self) -> (&str, u16) {
        (&self.host, self.port)
    }
}

/// 连接参数（manager 组装；密码类字段来自钥匙串，绝不回前端）
#[derive(Debug, Clone)]
pub struct ConnectParams {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub auth: Auth,
    /// 会话 ID（空字符串 = 探测连接，如 test_connection）
    pub session_id: String,
    /// 会话级兼容模式（PLAN §3.2：老服务器追加 SHA1/CBC/DSA）
    pub insecure_compat: bool,
    /// known_hosts 路径；None = ~/.ssh/known_hosts
    pub known_hosts_path: Option<PathBuf>,
    pub policy: HostKeyPolicy,
    /// AcceptNew 暂存通道（manager 持有；收到 UnknownNew 后从中取回密钥）
    pub pending: Option<PendingHostKeySink>,
    /// P6.1 会话级代理（PLAN §3.9）：Some → 经代理建链（SOCKS5/HTTP CONNECT）
    pub proxy: Option<super::proxy::ProxyConfig>,
    /// 代理密码（钥匙串 `{session_id}:proxy` 条目；绝不回前端）
    pub proxy_password: Option<String>,
}

/// 建立 SSH 连接：TCP → KEX → 主机密钥校验 → 认证。
/// 认证失败或主机密钥异常时返回 Err 并释放底层连接。
pub async fn connect(params: ConnectParams) -> Result<Session, SshError> {
    let known_hosts_path = params
        .known_hosts_path
        .clone()
        .unwrap_or_else(default_known_hosts_path);
    let config = build_config(params.insecure_compat);
    let handler = match &params.pending {
        Some(sink) => SshHandler::new_with_pending(
            params.host.clone(),
            params.port,
            known_hosts_path,
            params.policy,
            sink.clone(),
        ),
        None => SshHandler::new(
            params.host.clone(),
            params.port,
            known_hosts_path,
            params.policy,
        ),
    };
    let host = params.host.clone();
    let port = params.port;
    // P6.1：有代理 → 先经代理建 TCP 流（SOCKS5/HTTP CONNECT），再交给 russh；
    // 无代理 → 直连（原路径）。
    let mut handle = match &params.proxy {
        Some(px) => {
            let stream =
                super::proxy::establish_stream(px, params.proxy_password.as_deref(), &host, port)
                    .await?;
            tracing::info!(host, port, proxy = %px.host, "经代理建链，开始 KEX");
            client::connect_stream(config, stream, handler).await?
        }
        None => client::connect(config, (host.as_str(), port), handler).await?,
    };
    tracing::info!(host, port, "KEX 完成，开始认证");

    let result = match &params.auth {
        Auth::Password(pw) => {
            handle
                .authenticate_password(params.user.as_str(), pw.as_str())
                .await?
        }
        Auth::KeyFile { path, passphrase } => {
            let key = keys::load_secret_key(path, passphrase.as_deref()).map_err(|e| {
                SshError::Auth(format!("私钥加载失败 {}：{e}", path.display()))
            })?;
            handle
                .authenticate_publickey(
                    params.user.as_str(),
                    keys::PrivateKeyWithHashAlg::new(Arc::new(key), None),
                )
                .await?
        }
        Auth::KeyboardInteractive { password } => {
            keyboard_interactive(&mut handle, &params.user, password).await?;
            AuthResult::Success
        }
        Auth::Agent {
            socket,
            fingerprint,
        } => {
            let mut agent = AgentClient::connect_uds(socket.as_str())
                .await
                .map_err(|e| SshError::Auth(format!("agent 连接失败（{socket}）：{e}")))?;
            // OpenSSH session-bind：请求密钥前绑定当前服务器会话（防转发劫持）
            if let Some(binding) = handle.agent_session_binding() {
                agent
                    .bind_session(binding, false)
                    .await
                    .map_err(|e| SshError::Auth(format!("agent bind_session 失败：{e}")))?;
            }
            let identities = agent
                .request_identities()
                .await
                .map_err(|e| SshError::Auth(format!("agent 取密钥失败：{e}")))?;
            let idx = super::agent::select_identity(&identities, fingerprint.as_deref())
                .ok_or_else(|| {
                    SshError::Auth(
                        "agent 中无可用密钥（检查 ssh-add -l 或会话指纹设置）".to_string(),
                    )
                })?;
            let key = super::agent::identity_public_key(&identities[idx]);
            handle
                .authenticate_publickey_with(params.user.as_str(), key, None, &mut agent)
                .await
                .map_err(|e| SshError::Auth(format!("agent 签名失败：{e}")))?
        }
    };

    match result {
        AuthResult::Success => {
            tracing::info!(host, port, session_id = %params.session_id, "SSH 认证成功");
            Ok(Session {
                handle,
                session_id: params.session_id,
                host,
                port,
            })
        }
        AuthResult::Failure {
            remaining_methods, ..
        } => {
            // MethodSet 为私有类型，仅能 Debug 展示
            Err(SshError::Auth(format!(
                "认证失败，服务器允许的方法：{remaining_methods:?}"
            )))
        }
    }
}

/// keyboard-interactive 认证循环（PLAN §3.2）：
/// 对服务器每个质询以钥匙串密码应答；MFA/OTP 暂不支持。
async fn keyboard_interactive(
    handle: &mut client::Handle<SshHandler>,
    user: &str,
    password: &str,
) -> Result<(), SshError> {
    let mut resp = handle
        .authenticate_keyboard_interactive_start(user, Option::<String>::None)
        .await?;
    loop {
        resp = match resp {
            KeyboardInteractiveAuthResponse::Success => return Ok(()),
            KeyboardInteractiveAuthResponse::Failure {
                partial_success, ..
            } => {
                return Err(SshError::Auth(if partial_success {
                    "keyboard-interactive：第一阶段通过，仍需进一步认证（暂不支持 MFA）".into()
                } else {
                    "keyboard-interactive 认证失败".into()
                }));
            }
            KeyboardInteractiveAuthResponse::InfoRequest {
                instructions, prompts, ..
            } => {
                if !instructions.is_empty() {
                    tracing::info!(target: "ssh", instructions, "KI 服务器提示");
                }
                let responses = vec![password.to_string(); prompts.len()];
                handle
                    .authenticate_keyboard_interactive_respond(responses)
                    .await?
            }
        };
    }
}

/// 构建 russh 配置：keepalive（§3.11）+ 可选兼容模式。
pub fn build_config(insecure_compat: bool) -> Arc<client::Config> {
    let config = client::Config {
        inactivity_timeout: Some(Duration::from_secs(60)),
        keepalive_interval: Some(Duration::from_secs(30)), // §3.11：30s 一次
        keepalive_max: 3,                                  // 连续 3 次无响应判离线
        preferred: if insecure_compat {
            legacy_preferred()
        } else {
            russh::Preferred::DEFAULT.clone()
        },
        ..Default::default()
    };
    Arc::new(config)
}

/// 兼容模式（PLAN §3.2，CentOS 7 时代老服务器）：
/// 在默认现代算法集基础上追加 SHA1 kex / CBC / SHA1 MAC / DSA。
/// kex 与 key 的遗留项放前面（老服务器通常只支持这些），cipher/mac 放后面
/// （双方都支持时仍优先现代算法）。
fn legacy_preferred() -> russh::Preferred {
    let base = russh::Preferred::DEFAULT.clone();
    russh::Preferred {
        kex: [
            vec![
                russh::kex::DH_G14_SHA1,
                russh::kex::DH_G1_SHA1,
                russh::kex::DH_GEX_SHA1,
            ],
            base.kex.to_vec(),
        ]
        .concat()
        .into(),
        key: [vec![Algorithm::Dsa], base.key.to_vec()].concat().into(),
        cipher: [
            base.cipher.to_vec(),
            vec![
                russh::cipher::AES_256_CBC,
                russh::cipher::AES_192_CBC,
                russh::cipher::AES_128_CBC,
            ],
        ]
        .concat()
        .into(),
        mac: [
            base.mac.to_vec(),
            vec![
                russh::mac::HMAC_SHA256,
                russh::mac::HMAC_SHA1,
                russh::mac::HMAC_SHA1_ETM,
            ],
        ]
        .concat()
        .into(),
        ..base
    }
}

/// ~/.ssh/known_hosts（与 OpenSSH 一致）
pub fn default_known_hosts_path() -> PathBuf {
    home_dir()
        .map(|h| h.join(".ssh").join("known_hosts"))
        .unwrap_or_else(|| PathBuf::from(".ssh/known_hosts"))
}

/// 用户主目录（三平台）：
/// - Unix：`HOME`；
/// - Windows：`USERPROFILE`，缺省回退 `HOMEDRIVE`+`HOMEPATH`（如 `C:\Users\foo`）。
fn home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let nonempty = |k: &str| std::env::var_os(k).filter(|s| !s.is_empty());
        if let Some(p) = nonempty("USERPROFILE") {
            return Some(PathBuf::from(p));
        }
        let drive = nonempty("HOMEDRIVE")?;
        let path = nonempty("HOMEPATH")?;
        Some(PathBuf::from(format!(
            "{}{}",
            drive.to_string_lossy(),
            path.to_string_lossy()
        )))
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("HOME")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
    }
}

/// OpenSSH 同款指纹（`SHA256:xxx`），供前端指纹确认框展示
pub fn fingerprint_of(key: &PublicKey) -> String {
    key.fingerprint(HashAlg::Sha256).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use russh::keys::known_hosts::{check_known_hosts_path, learn_known_hosts_path};

    // 取自 russh 自带测试的 ed25519 公钥。
    // 注意：不能带注释——ssh-key 0.7.1 的 PublicKey PartialEq 派生包含 comment，
    // 而 known_hosts 解析（parse_public_key_base64）只取 base64、注释必丢，
    // 带注释的密钥 round-trip 后必判 KeyChanged（误报中间人）。
    // 生产语义一致：服务器推送的密钥与 known_hosts 记录均无注释。
    const KEY_A: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJdD7y3aLq454yWBdwLWbieU1ebz9/cu7/QEXn9OIeZJ";
    const KEY_B: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIA6rWI3G1sz07DnfFlrouTcysQlj2P+jpNSOEWD9OJ3X";

    fn parse(s: &str) -> PublicKey {
        PublicKey::from_openssh(s).expect("测试公钥应可解析")
    }

    fn pkoc(key: &PublicKey) -> PublicKeyOrCertificate {
        PublicKeyOrCertificate::from(key.clone())
    }

    /// 每测试独立的临时 known_hosts（并行安全），用后即删
    fn temp_known_hosts(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!(
            "rustshell-known-hosts-test-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&p);
        p
    }

    #[test]
    fn default_known_hosts_is_dot_ssh_known_hosts() {
        // 以 .ssh/known_hosts 组件结尾（HOME 分支与回退相对路径均满足此断言）
        let p = default_known_hosts_path();
        assert!(
            p.ends_with(std::path::Path::new(".ssh").join("known_hosts")),
            "unexpected path: {p:?}"
        );
    }

    #[test]
    fn home_dir_found_when_env_set() {
        // 开发机/CI 必有 HOME（Unix）或 USERPROFILE（Windows）；两者皆无时回退相对路径
        if std::env::var_os("HOME").is_some() || std::env::var_os("USERPROFILE").is_some() {
            assert!(home_dir().is_some());
        }
    }

    fn cleanup(p: &Path) {
        let _ = std::fs::remove_file(p);
    }

    #[tokio::test]
    async fn known_host_match_passes() {
        let path = temp_known_hosts("match");
        let key = parse(KEY_A);
        learn_known_hosts_path("host-a", 22, &key, &path).unwrap();

        let mut h = SshHandler::new("host-a", 22, path.clone(), HostKeyPolicy::AcceptNew);
        assert!(h.check_server_key(&pkoc(&key)).await.unwrap());
        cleanup(&path);
    }

    #[tokio::test]
    async fn accept_new_pends_key_then_confirms() {
        let path = temp_known_hosts("acceptnew");
        let key = parse(KEY_A);
        let pending: PendingHostKeySink = Arc::new(Mutex::new(None));

        // 首连：文件不存在 → UnknownNew，密钥入 pending，不写文件
        let mut h = SshHandler::new_with_pending(
            "host-b",
            22,
            path.clone(),
            HostKeyPolicy::AcceptNew,
            pending.clone(),
        );
        let err = h.check_server_key(&pkoc(&key)).await.unwrap_err();
        match &err {
            SshError::HostKey(HostKeyError::UnknownNew {
                fingerprint,
                algorithm,
                ..
            }) => {
                assert_eq!(fingerprint, &fingerprint_of(&key));
                assert_eq!(algorithm, "ssh-ed25519");
            }
            other => panic!("应为 UnknownNew，实际：{other:?}"),
        }
        assert!(pending.lock().unwrap().is_some());
        assert!(!path.exists(), "AcceptNew 不得自动写入 known_hosts");

        // 模拟用户在前端确认指纹 → manager 写入
        learn_known_hosts_path("host-b", 22, &key, &path).unwrap();
        let mut h2 =
            SshHandler::new("host-b", 22, path.clone(), HostKeyPolicy::AcceptNew);
        assert!(h2.check_server_key(&pkoc(&key)).await.unwrap());
        cleanup(&path);
    }

    #[tokio::test]
    async fn strict_rejects_unknown() {
        let path = temp_known_hosts("strict");
        let key = parse(KEY_A);
        let mut h = SshHandler::new("host-c", 22, path, HostKeyPolicy::Strict);
        match h.check_server_key(&pkoc(&key)).await.unwrap_err() {
            SshError::HostKey(HostKeyError::Unknown { .. }) => {}
            other => panic!("应为 Unknown，实际：{other:?}"),
        }
    }

    #[tokio::test]
    async fn off_allows_unknown() {
        let path = temp_known_hosts("off");
        let key = parse(KEY_A);
        let mut h = SshHandler::new("host-d", 22, path, HostKeyPolicy::Off);
        assert!(h.check_server_key(&pkoc(&key)).await.unwrap());
    }

    #[tokio::test]
    async fn changed_key_rejected() {
        let path = temp_known_hosts("changed");
        let key_a = parse(KEY_A);
        let key_b = parse(KEY_B);
        learn_known_hosts_path("host-e", 22, &key_a, &path).unwrap();

        let mut h = SshHandler::new("host-e", 22, path.clone(), HostKeyPolicy::AcceptNew);
        match h.check_server_key(&pkoc(&key_b)).await.unwrap_err() {
            SshError::HostKey(HostKeyError::Changed { line, .. }) => assert!(line >= 1),
            other => panic!("应为 Changed，实际：{other:?}"),
        }
        cleanup(&path);
    }

    #[tokio::test]
    async fn nonstandard_port_uses_bracket_form() {
        let path = temp_known_hosts("port");
        let key = parse(KEY_A);
        // [host]:2222 形式记录，仅 2222 端口匹配
        learn_known_hosts_path("host-f", 2222, &key, &path).unwrap();
        assert!(check_known_hosts_path("host-f", 2222, &key, &path).unwrap());
        // 22 端口不匹配 → Strict 拒绝
        let mut h = SshHandler::new("host-f", 22, path.clone(), HostKeyPolicy::Strict);
        assert!(h.check_server_key(&pkoc(&key)).await.is_err());
        cleanup(&path);
    }

    #[tokio::test]
    async fn fingerprint_is_openssh_format() {
        let key = parse(KEY_A);
        let fp = fingerprint_of(&key);
        assert!(fp.starts_with("SHA256:"), "实际：{fp}");
        // SHA256: + 43 字符（32 字节 base64 去填充）
        assert_eq!(fp.len(), 50);
    }

    #[test]
    fn keepalive_config_matches_plan() {
        let cfg = build_config(false);
        assert_eq!(cfg.keepalive_interval, Some(Duration::from_secs(30)));
        assert_eq!(cfg.keepalive_max, 3);
        // 默认不含 SHA1 kex
        assert!(!cfg.preferred.kex.contains(&russh::kex::DH_G14_SHA1));
        assert!(!cfg.preferred.cipher.contains(&russh::cipher::AES_256_CBC));
    }

    #[test]
    fn compat_config_adds_legacy_algorithms() {
        let cfg = build_config(true);
        assert!(cfg.preferred.kex.contains(&russh::kex::DH_G14_SHA1));
        assert!(cfg.preferred.kex.contains(&russh::kex::DH_G1_SHA1));
        assert!(cfg.preferred.key.contains(&Algorithm::Dsa));
        assert!(cfg.preferred.cipher.contains(&russh::cipher::AES_256_CBC));
        assert!(cfg.preferred.mac.contains(&russh::mac::HMAC_SHA1));
        // 现代算法仍保留
        assert!(cfg.preferred.kex.contains(&russh::kex::CURVE25519));
        assert!(cfg
            .preferred
            .cipher
            .contains(&russh::cipher::CHACHA20_POLY1305));
    }

    // ---- P1.8 错误分类表（§1.8 验收：手工构造四类错误逐一验证）----
    // 这些断言同时锁定后端文案：前端 web/src/lib/errors.ts 的兜底关键词
    // 匹配依赖这些文案片段，改文案必须同步改前端。

    #[test]
    fn error_classification_table() {
        // ① 连接失败（传输层）
        let e = SshError::Transport(russh::Error::KexInit);
        assert_eq!(e.kind(), ErrorKind::Transport);
        assert_eq!(e.code(), "CONNECT");
        assert_eq!(e.zh_title(), "连接失败");
        assert!(e.frontend_message().starts_with("[CONNECT] "));

        // ② 认证失败（密码被拒 / 私钥加载失败 / KI 失败）
        let e = SshError::Auth("认证失败，服务器允许的方法：[password]".into());
        assert_eq!(e.kind(), ErrorKind::Auth);
        assert_eq!(e.code(), "AUTH");
        assert_eq!(e.zh_title(), "认证失败");
        assert!(e.to_string().contains("认证失败"));

        // ③ 主机密钥变更（疑似中间人，安全告警）
        let e = SshError::HostKey(HostKeyError::Changed {
            host: "example.com".into(),
            port: 22,
            line: 3,
        });
        assert_eq!(e.kind(), ErrorKind::HostKeyChanged);
        assert_eq!(e.code(), "HOSTKEY_CHANGED");
        assert_eq!(e.zh_title(), "主机密钥变更警告");
        assert!(e.to_string().contains("疑似中间人攻击"));

        // ④ 首连待确认指纹（流程步骤，非错误）
        let e = SshError::HostKey(HostKeyError::UnknownNew {
            host: "example.com".into(),
            port: 2222,
            fingerprint: "SHA256:abc".into(),
            algorithm: "ssh-ed25519".into(),
        });
        assert_eq!(e.kind(), ErrorKind::HostKeyPending);
        assert_eq!(e.code(), "HOSTKEY_PENDING");
        assert!(e.to_string().contains("等待用户确认"));

        // ⑤ strict 策略未知主机
        let e = SshError::HostKey(HostKeyError::Unknown {
            host: "example.com".into(),
            port: 22,
            fingerprint: "SHA256:abc".into(),
            algorithm: "ssh-ed25519".into(),
        });
        assert_eq!(e.kind(), ErrorKind::HostKeyUnknown);
        assert_eq!(e.code(), "HOSTKEY_UNKNOWN");

        // ⑥ 其他（known_hosts IO / 证书不支持 / 兜底）
        let e = SshError::HostKey(HostKeyError::Io("permission denied".into()));
        assert_eq!(e.kind(), ErrorKind::Other);
        assert_eq!(e.code(), "OTHER");

        // ⑦ TCP 层 errno 细分（P6.4：error 65 类网络错误单独分类）
        let e = SshError::Transport(russh::Error::IO(std::io::Error::from_raw_os_error(65)));
        assert_eq!(e.kind(), ErrorKind::NetUnreachable);
        assert_eq!(e.code(), "CONNECT_NO_ROUTE");
        assert_eq!(e.zh_title(), "主机不可达");
        let e = SshError::Transport(russh::Error::IO(std::io::Error::from_raw_os_error(61)));
        assert_eq!(e.code(), "CONNECT_REFUSED");
        assert_eq!(e.zh_title(), "连接被拒绝");
        let e = SshError::Transport(russh::Error::IO(std::io::Error::from_raw_os_error(60)));
        assert_eq!(e.code(), "CONNECT_TIMEOUT");
        assert_eq!(e.zh_title(), "连接超时");
        // 非 TCP errno（无 raw_os_error）仍归 CONNECT
        let e = SshError::Transport(russh::Error::IO(std::io::Error::new(
            std::io::ErrorKind::BrokenPipe,
            "broken pipe",
        )));
        assert_eq!(e.kind(), ErrorKind::Transport);
        assert_eq!(e.code(), "CONNECT");
    }

    #[test]
    fn frontend_message_carries_code_prefix() {
        // 前端解析契约：`[CODE] 消息`（errors.ts parseError 依赖）
        let msg = SshError::Auth("密码错误".into()).frontend_message();
        assert_eq!(msg, "[AUTH] 密码错误");
    }
}

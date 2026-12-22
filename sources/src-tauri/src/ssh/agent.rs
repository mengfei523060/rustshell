//! SSH agent 发现与接入（ssh-agent / gpg-agent 共用 ssh-agent 协议）。
//!
//! 阶段1（agent 认证）：见 ssh::client::Auth::Agent —— connect_uds 后
//! bind_session（session-bind@openssh.com）+ request_identities，
//! 再以 agent 为 Signer 走 Handle::authenticate_publickey_with 签名认证。
//! 阶段2（agent 转发）依赖客户端解析器支持 channel-agent 请求族，russh 0.66.2
//! 当前缺失（见 docs/PROGRESS.md「agent 转发缺口」），故未实现。
//!
//! gpg-agent 开启 enable-ssh-support 后与 ssh-agent 协议兼容（gpg 扩展命令
//! 只影响口令确认 UX），故一并纳入发现。

use russh::keys::agent::client::AgentClient;
use russh::keys::agent::AgentIdentity;
use russh::keys::{HashAlg, PublicKey};
use serde::Serialize;

/// agent 内单把密钥（连接对话框选择器展示用）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentKeyInfo {
    /// SHA256 指纹（与 `ssh-add -l` / sessions.agent_fingerprint 列同值）
    pub fingerprint: String,
    pub comment: String,
    /// true = OpenSSH 证书
    pub certificate: bool,
}

/// 一个可达 agent 及其持有密钥。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentInfo {
    pub socket: String,
    /// 发现来源：env / launchctl / launchd / gpg
    pub source: &'static str,
    pub keys: Vec<AgentKeyInfo>,
}

/// identity 对应的公钥（证书取证书内公钥；ssh-key 0.7 的 Certificate::public_key
/// 返回 &KeyData，需 PublicKey::new 包装，同 russh cert.rs 的做法）。
pub fn identity_public_key(id: &AgentIdentity) -> PublicKey {
    match id {
        AgentIdentity::PublicKey { key, .. } => key.clone(),
        AgentIdentity::Certificate { certificate, .. } => {
            PublicKey::new(certificate.public_key().clone(), "")
        }
    }
}

fn fingerprint_of(id: &AgentIdentity) -> String {
    identity_public_key(id)
        .fingerprint(HashAlg::Sha256)
        .to_string()
}

fn comment_of(id: &AgentIdentity) -> String {
    match id {
        AgentIdentity::PublicKey { comment, .. } => comment.clone(),
        AgentIdentity::Certificate { comment, .. } => comment.clone(),
    }
}

/// 按指纹选 identity（大小写不敏感）；None/空 = 取第一把。返回下标。
pub fn select_identity(identities: &[AgentIdentity], fingerprint: Option<&str>) -> Option<usize> {
    match fingerprint.map(str::trim).filter(|s| !s.is_empty()) {
        Some(fp) => identities
            .iter()
            .position(|id| fingerprint_of(id).eq_ignore_ascii_case(fp)),
        None => (!identities.is_empty()).then_some(0),
    }
}

/// 候选 socket（去重、保序）：env → launchctl getenv → macOS launchd
/// Listeners glob → gpg-agent socket。GUI 进程 env 可能缺 SSH_AUTH_SOCK，
/// 故补 launchctl/launchd 两条 macOS 通道。
pub fn candidate_sockets() -> Vec<(String, &'static str)> {
    let mut out: Vec<(String, &'static str)> = Vec::new();
    let mut push = |socket: String, source: &'static str| {
        if !socket.is_empty() && !out.iter().any(|(s, _)| *s == socket) {
            out.push((socket, source));
        }
    };
    if let Ok(s) = std::env::var("SSH_AUTH_SOCK") {
        push(s, "env");
    }
    if cfg!(target_os = "macos") {
        if let Ok(o) = std::process::Command::new("launchctl")
            .args(["getenv", "SSH_AUTH_SOCK"])
            .output()
        {
            if o.status.success() {
                push(String::from_utf8_lossy(&o.stdout).trim().to_string(), "launchctl");
            }
        }
        for dir in ["/private/tmp/com.apple.launchd.", "/var/run/com.apple.launchd."] {
            if let Ok(rd) = std::fs::read_dir(dir) {
                for entry in rd.flatten() {
                    let listener = entry.path().join("Listeners");
                    if listener.is_file() {
                        push(listener.to_string_lossy().into_owned(), "launchd");
                    }
                }
            }
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        let gnupg = std::path::PathBuf::from(home).join(".gnupg");
        for name in ["S.gpg-agent.ssh", "S.gpg-agent.extra", "S.gpg-agent"] {
            let p = gnupg.join(name);
            if p.is_file() {
                push(p.to_string_lossy().into_owned(), "gpg");
            }
        }
    }
    out
}

/// 探测单个 socket：connect + request_identities（陈旧 socket 直接报错跳过）。
pub async fn probe(socket: &str, source: &'static str) -> Result<AgentInfo, String> {
    let mut agent = AgentClient::connect_uds(socket)
        .await
        .map_err(|e| format!("agent 连接失败（{socket}）：{e}"))?;
    let identities = agent
        .request_identities()
        .await
        .map_err(|e| format!("agent 取密钥失败（{socket}）：{e}"))?;
    let keys = identities
        .iter()
        .map(|id| AgentKeyInfo {
            fingerprint: fingerprint_of(id),
            comment: comment_of(id),
            certificate: matches!(id, AgentIdentity::Certificate { .. }),
        })
        .collect();
    Ok(AgentInfo {
        socket: socket.to_string(),
        source,
        keys,
    })
}

/// 枚举全部可达 agent（保序；不可达的跳过）。
pub async fn discover() -> Vec<AgentInfo> {
    let mut results = Vec::new();
    for (socket, source) in candidate_sockets() {
        if let Ok(info) = probe(&socket, source).await {
            results.push(info);
        }
    }
    results
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn select_identity_empty_is_none() {
        assert_eq!(select_identity(&[], None), None);
        assert_eq!(select_identity(&[], Some("SHA256:abc")), None);
    }

    #[test]
    fn candidate_sockets_dedups() {
        let c = candidate_sockets();
        let n = c.len();
        let mut seen: Vec<&str> = c.iter().map(|(s, _)| s.as_str()).collect();
        seen.dedup();
        assert_eq!(seen.len(), n);
    }

    #[tokio::test]
    async fn probe_missing_socket_errors() {
        assert!(probe("/nonexistent/agent.sock", "test").await.is_err());
    }
}

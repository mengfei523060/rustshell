//! P6.1 代理支持（PLAN §3.9）：会话级 `proxy_json` → 建链时包装 TCP stream。
//!
//! - **SOCKS5**：`tokio-socks` 的 `Socks5Stream::connect[_with_password]`；
//! - **HTTP CONNECT**：手写握手（发 `CONNECT host:port HTTP/1.1` + 可选
//!   `Proxy-Authorization: Basic`，等 `200 Connection established`）；
//! - 包装后的 stream 交给 `russh::client::connect_stream`（要求
//!   AsyncRead+AsyncWrite+Unpin+Send，`TcpStream` 满足）。
//!
//! 代理密码**不入** `proxy_json`（同 SSH 密码规则，PLAN §3.9「钥匙串同密码规则」）：
//! 钥匙串条目 username = `{session_id}:proxy`（creds.rs），proxy_json 只存
//! `{kind, host, port, username?}`。
//!
//! proxy_json schema（前端 ConnectDialog 生成）：
//! ```json
//! { "kind": "socks5" | "http", "host": "127.0.0.1", "port": 1080, "username": "user" }
//! ```

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use super::client::SshError;

/// 代理类型（proxy_json `kind` 字段；serde 小写）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProxyKind {
    /// SOCKS5（tokio-socks）
    Socks5,
    /// HTTP CONNECT 隧道（手写握手）
    Http,
}

/// 会话级代理配置（proxy_json 反序列化结果；密码另存钥匙串）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProxyConfig {
    pub kind: ProxyKind,
    pub host: String,
    pub port: u16,
    /// 认证用户名（可选；密码从钥匙串取，空 = 无认证）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
}

impl ProxyConfig {
    /// 解析 proxy_json（前端写入的 camelCase JSON）。
    /// 校验：host 非空、port 1-65535、kind 合法；失败返回中文错误（前端直显）。
    pub fn parse(json: &str) -> Result<Self, String> {
        let cfg: ProxyConfig = serde_json::from_str(json)
            .map_err(|e| format!("代理配置 JSON 非法：{e}"))?;
        if cfg.host.trim().is_empty() {
            return Err("代理配置缺少 host".into());
        }
        if cfg.port == 0 {
            return Err("代理配置 port 非法（1-65535）".into());
        }
        Ok(cfg)
    }
}

/// 经代理建立到 `target_host:target_port` 的 TCP 流。
///
/// `password`：钥匙串中的代理密码（username 存在但密码缺失时按空串处理——
/// 部分代理只校验用户名）。
pub async fn establish_stream(
    proxy: &ProxyConfig,
    password: Option<&str>,
    target_host: &str,
    target_port: u16,
) -> Result<TcpStream, SshError> {
    match proxy.kind {
        ProxyKind::Socks5 => socks5_stream(proxy, password, target_host, target_port).await,
        ProxyKind::Http => http_connect_stream(proxy, password, target_host, target_port).await,
    }
}

/// SOCKS5 建链（tokio-socks）。有用户名 → username/password 认证（密码缺省空串）。
async fn socks5_stream(
    proxy: &ProxyConfig,
    password: Option<&str>,
    target_host: &str,
    target_port: u16,
) -> Result<TcpStream, SshError> {
    let proxy_addr = (proxy.host.as_str(), proxy.port);
    let target = (target_host, target_port);
    let stream = match proxy.username.as_deref() {
        Some(user) => {
            tokio_socks::tcp::Socks5Stream::connect_with_password(
                proxy_addr,
                target,
                user,
                password.unwrap_or(""),
            )
            .await
        }
        None => tokio_socks::tcp::Socks5Stream::connect(proxy_addr, target).await,
    }
    .map_err(|e| {
        SshError::Other(format!(
            "SOCKS5 代理 {}:{} 建链失败：{e}",
            proxy.host, proxy.port
        ))
    })?;
    Ok(stream.into_inner())
}

/// HTTP CONNECT 隧道（PLAN §3.9「手写 CONNECT 握手约 50 行」）：
/// 1. TCP 连到代理；
/// 2. 发 `CONNECT target:port HTTP/1.1` + `Host` + 可选 `Proxy-Authorization: Basic`；
/// 3. 读到空行（\r\n\r\n）为止，校验状态行 2xx（约定 200）；
/// 4. 返回原 socket（其后字节即目标服务器 SSH 流）。
async fn http_connect_stream(
    proxy: &ProxyConfig,
    password: Option<&str>,
    target_host: &str,
    target_port: u16,
) -> Result<TcpStream, SshError> {
    let fail = |msg: String| SshError::Other(format!("HTTP 代理 {}:{} 建链失败：{msg}", proxy.host, proxy.port));

    let mut stream = TcpStream::connect((proxy.host.as_str(), proxy.port))
        .await
        .map_err(|e| fail(format!("无法连接代理：{e}")))?;

    // 请求行 + 头
    let mut req = format!(
        "CONNECT {target_host}:{target_port} HTTP/1.1\r\nHost: {target_host}:{target_port}\r\n"
    );
    if let Some(user) = proxy.username.as_deref() {
        let cred = base64::engine::general_purpose::STANDARD
            .encode(format!("{user}:{}", password.unwrap_or("")));
        req.push_str(&format!("Proxy-Authorization: Basic {cred}\r\n"));
    }
    req.push_str("\r\n");
    stream
        .write_all(req.as_bytes())
        .await
        .map_err(|e| fail(format!("发送 CONNECT 请求失败：{e}")))?;

    // 读响应头直到空行（逐字节读，防缓冲吞掉后续 SSH 字节——最多 8KiB 防恶意超长头）
    let mut resp: Vec<u8> = Vec::with_capacity(256);
    let mut buf = [0u8; 1];
    loop {
        if resp.len() >= 8192 {
            return Err(fail("代理响应头超长（>8KiB），疑似非标准代理".into()));
        }
        let n = stream
            .read(&mut buf)
            .await
            .map_err(|e| fail(format!("读取代理响应失败：{e}")))?;
        if n == 0 {
            return Err(fail("代理在响应前关闭了连接".into()));
        }
        resp.push(buf[0]);
        if resp.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    let head = String::from_utf8_lossy(&resp);
    let status_line = head.lines().next().unwrap_or("");
    // 状态行格式：HTTP/1.x 200 ...
    let code: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    if code != 200 {
        return Err(fail(format!(
            "CONNECT 被拒绝（{status_line}）{}",
            if code == 407 { "：代理需要认证（检查用户名/密码）" } else { "" }
        )));
    }
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;

    #[test]
    fn parse_valid_socks5() {
        let c = ProxyConfig::parse(
            r#"{"kind":"socks5","host":"127.0.0.1","port":1080,"username":"u"}"#,
        )
        .unwrap();
        assert_eq!(c.kind, ProxyKind::Socks5);
        assert_eq!(c.host, "127.0.0.1");
        assert_eq!(c.port, 1080);
        assert_eq!(c.username.as_deref(), Some("u"));
    }

    #[test]
    fn parse_http_no_username() {
        let c = ProxyConfig::parse(r#"{"kind":"http","host":"proxy.lan","port":3128}"#).unwrap();
        assert_eq!(c.kind, ProxyKind::Http);
        assert_eq!(c.username, None);
    }

    #[test]
    fn parse_rejects_bad_input() {
        // kind 非法
        assert!(ProxyConfig::parse(r#"{"kind":"ssh","host":"h","port":22}"#).is_err());
        // host 空
        assert!(ProxyConfig::parse(r#"{"kind":"socks5","host":"","port":22}"#).is_err());
        // port 0
        assert!(ProxyConfig::parse(r#"{"kind":"socks5","host":"h","port":0}"#).is_err());
        // 未知字段（deny_unknown_fields）
        assert!(ProxyConfig::parse(r#"{"kind":"socks5","host":"h","port":22,"x":1}"#).is_err());
        // 非法 JSON
        assert!(ProxyConfig::parse("not json").is_err());
    }

    /// HTTP CONNECT 成功路径：mock 代理校验请求行/认证头 → 回 200 → 回声字节可读写。
    #[tokio::test]
    async fn http_connect_success() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = Vec::new();
            let mut b = [0u8; 1];
            while !buf.ends_with(b"\r\n\r\n") {
                let n = sock.read(&mut b).await.unwrap();
                assert!(n > 0);
                buf.push(b[0]);
                assert!(buf.len() < 4096, "请求头异常膨胀");
            }
            let req = String::from_utf8_lossy(&buf);
            assert!(req.starts_with("CONNECT target.example:22 HTTP/1.1\r\n"));
            assert!(req.contains("Host: target.example:22\r\n"));
            assert!(req.contains("Proxy-Authorization: Basic "));
            sock.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
                .await
                .unwrap();
            // 隧道建立后回声（验证 socket 仍可双向通信）
            let mut tmp = [0u8; 64];
            let n = sock.read(&mut tmp).await.unwrap();
            sock.write_all(&tmp[..n]).await.unwrap();
        });

        let proxy = ProxyConfig {
            kind: ProxyKind::Http,
            host: "127.0.0.1".into(),
            port: addr.port(),
            username: Some("user".into()),
        };
        let mut stream = establish_stream(&proxy, Some("pass"), "target.example", 22)
            .await
            .unwrap();
        stream.write_all(b"ping").await.unwrap();
        let mut got = [0u8; 4];
        stream.read_exact(&mut got).await.unwrap();
        assert_eq!(&got, b"ping");
        server.await.unwrap();
    }

    /// HTTP CONNECT 拒绝路径：代理回 407 → 错误信息含「需要认证」。
    #[tokio::test]
    async fn http_connect_rejected_407() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = Vec::new();
            let mut b = [0u8; 1];
            while !buf.ends_with(b"\r\n\r\n") {
                let n = sock.read(&mut b).await.unwrap();
                assert!(n > 0);
                buf.push(b[0]);
            }
            sock.write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\n\r\n")
                .await
                .unwrap();
        });

        let proxy = ProxyConfig {
            kind: ProxyKind::Http,
            host: "127.0.0.1".into(),
            port: addr.port(),
            username: None,
        };
        let err = establish_stream(&proxy, None, "target.example", 22)
            .await
            .unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("407"), "错误应含状态行：{msg}");
        assert!(msg.contains("需要认证"), "错误应提示认证：{msg}");
        server.await.unwrap();
    }
}
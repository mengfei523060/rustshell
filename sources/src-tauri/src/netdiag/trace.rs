//! traceroute 子进程（P3.6，PLAN §3.5）：单次路由追踪 + 跨平台解析。
//!
//! - macOS/Linux：`traceroute -m <hops> -w 2 <host>`
//! - Windows：`tracert -h <hops> -w 2000 -d <host>`（兼容中文输出「毫秒」「请求超时。」）
//! - 二进制缺失（spawn 失败）→ `TraceResult.unavailable = true`（PLAN：两者都失败则标记不可用）
//! - 整体预算超时 → kill 子进程，解析已收集输出（部分结果）

use std::process::Stdio;
use std::time::Duration;

use serde::Serialize;

/// 单跳
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TraceHop {
    /// 跳号（1 起）
    pub hop: u32,
    /// 反向 DNS 主机名（Unix traceroute 才有；Windows/不可解析 → None）
    pub host: Option<String>,
    /// IP（dotted IPv4；超时行可能 None）
    pub ip: Option<String>,
    /// 3 个探测的 RTT（ms）；None = 该探测超时（`*`）
    pub rtts: Vec<Option<f64>>,
}

/// 一次 traceroute 结果
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TraceResult {
    pub host: String,
    pub hops: Vec<TraceHop>,
    /// traceroute/tracert 均不可用（spawn 失败）
    pub unavailable: bool,
    pub error: Option<String>,
}

/// token 是否形如 dotted IPv4（4 段纯数字）——与 "3.571" 这类 RTT 数字区分。
/// 容忍包裹括号（Unix 格式 `(1.2.3.4)`）。
fn looks_like_ip(tok: &str) -> bool {
    let t = tok.trim_matches(|c| c == '(' || c == ')');
    let parts: Vec<&str> = t.split('.').collect();
    parts.len() == 4
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}

/// 若 body 以单位结尾（ms/毫秒）返回数字部分
fn strip_unit(body: &str) -> Option<&str> {
    body.strip_suffix("ms")
        .or_else(|| body.strip_suffix("毫秒"))
}

/// 扫描 RTT 探测（最多 3 个）：`*` = 超时；数字 + 单位（单位可在同一 token
/// 如 `12.3ms`/`10毫秒`，或在下一 token 如 Unix `3.571` `ms`）。
/// 其他 token（主机名、`!X` 标志、IP）跳过。
fn parse_rtts(tokens: &[&str]) -> Vec<Option<f64>> {
    let mut rtts: Vec<Option<f64>> = Vec::new();
    let mut i = 0;
    while i < tokens.len() && rtts.len() < 3 {
        let t = tokens[i];
        if t == "*" {
            rtts.push(None);
            i += 1;
            continue;
        }
        let body = t.strip_prefix('<').unwrap_or(t);
        // 单位在同一 token："12.3ms" / "10毫秒" / "<1毫秒"
        if let Some(v) = strip_unit(body) {
            if let Ok(x) = v.parse::<f64>() {
                rtts.push(Some(x));
                i += 1;
                continue;
            }
        }
        // 单位在下一 token（Unix 风格："3.571" "ms"）
        if let Some(next) = tokens.get(i + 1) {
            if matches!(*next, "ms" | "毫秒") {
                if let Ok(x) = body.parse::<f64>() {
                    rtts.push(Some(x));
                    i += 2;
                    continue;
                }
            }
        }
        i += 1;
    }
    rtts
}

/// 解析一行 traceroute/tracert 输出；非跳行（表头/空行/摘要）返回 None。
///
/// 兼容：
/// - Unix：` 1  host (1.2.3.4)  3.571 ms  2.104 ms  1.982 ms`、` 2  * * *`、`!X` 标志
/// - Windows EN：`  1    <1 ms    <1 ms    <1 ms  192.168.1.1`（IP 在行尾）
/// - Windows ZH：单位「毫秒」、超时行「请求超时。」
pub fn parse_trace_line(line: &str) -> Option<TraceHop> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut tokens = trimmed.split_whitespace();
    let first = tokens.next()?;
    // 行首必须是整数 = 跳号（表头/摘要行首是单词 → None）
    let hop: u32 = first.parse().ok()?;
    let rest: Vec<&str> = tokens.collect();

    let lower = trimmed.to_lowercase();
    let is_timeout_line = lower.contains("timed out")
        || lower.contains("超时")
        || lower.contains("unreachable")
        || lower.contains("无法访问");

    let ip = rest
        .iter()
        .copied()
        .find(|t| looks_like_ip(t))
        .map(|s| s.trim_matches(|c| c == '(' || c == ')').to_string());

    // 主机名（仅 Unix：跳号后、首个 `(` 前的文本）
    let host = rest
        .iter()
        .position(|t| t.starts_with('('))
        .and_then(|open| {
            let name = rest[..open].join(" ");
            if name.trim().is_empty() {
                None
            } else {
                Some(name)
            }
        });

    let rtts = if is_timeout_line {
        vec![None; 3]
    } else {
        parse_rtts(&rest)
    };

    // 是跳行才返回：有 IP / 有 RTT 探测 / `*` 行；其余（如意外数字行首）丢弃
    if rtts.is_empty() && ip.is_none() && !rest.contains(&"*") {
        return None;
    }
    Some(TraceHop {
        hop,
        host,
        ip,
        rtts,
    })
}

/// 执行一次 traceroute（单次语义）。
///
/// - `max_hops` 默认 30（clamp 1..=60）。
/// - 整体预算 = hops×6s + 15s：到点 kill 子进程并解析已收集输出（部分结果）。
/// - 二进制缺失 → `unavailable: true`（不视为错误）。
pub async fn traceroute_once(host: &str, max_hops: Option<u32>) -> Result<TraceResult, String> {
    let host = host.trim().to_string();
    if host.is_empty() {
        return Err("traceroute_once：host 为空".into());
    }
    let hops = max_hops.unwrap_or(30).clamp(1, 60);

    #[cfg(windows)]
    let mut cmd = {
        let mut c = tokio::process::Command::new("tracert");
        c.args([
            "-h".to_string(),
            hops.to_string(),
            "-w".to_string(),
            "2000".to_string(),
            "-d".to_string(), // 跳过反向解析，更快
            host.clone(),
        ]);
        c
    };
    #[cfg(not(windows))]
    let mut cmd = {
        let mut c = tokio::process::Command::new("traceroute");
        c.args([
            "-m".to_string(),
            hops.to_string(),
            "-w".to_string(),
            "2".to_string(),
            host.clone(),
        ]);
        c
    };
    cmd.stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return Ok(TraceResult {
                host,
                hops: vec![],
                unavailable: true,
                error: Some(format!("traceroute 不可用：{e}")),
            });
        }
    };

    let budget = Duration::from_secs(hops as u64 * 6 + 15);
    let deadline = tokio::time::Instant::now() + budget;
    let mut buf = String::new();
    if let Some(stdout) = child.stdout.take() {
        use tokio::io::AsyncBufReadExt;
        let mut reader = tokio::io::BufReader::new(stdout);
        loop {
            if tokio::time::Instant::now() >= deadline {
                let _ = child.start_kill();
                break;
            }
            let mut line = String::new();
            match tokio::time::timeout(Duration::from_millis(500), reader.read_line(&mut line)).await
            {
                Ok(Ok(0)) => break, // EOF
                Ok(Ok(_)) => buf.push_str(&line),
                Ok(Err(_)) => break,
                Err(_) => continue, // 500ms 轮询超时 → 重查 deadline
            }
        }
    }
    let _ = child.wait().await;

    let parsed: Vec<TraceHop> = buf.lines().filter_map(parse_trace_line).collect();
    Ok(TraceResult {
        host,
        hops: parsed,
        unavailable: false,
        error: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unix_reply_line() {
        let h = parse_trace_line(
            " 1  router.login.iijdns.net (210.173.160.256)  3.571 ms  2.104 ms  1.982 ms",
        )
        .unwrap();
        assert_eq!(h.hop, 1);
        assert_eq!(h.host.as_deref(), Some("router.login.iijdns.net"));
        assert_eq!(h.ip.as_deref(), Some("210.173.160.256"));
        assert_eq!(h.rtts, vec![Some(3.571), Some(2.104), Some(1.982)]);
    }

    #[test]
    fn unix_no_hostname_with_flag() {
        let h = parse_trace_line(
            " 3  192.168.1.1 (192.168.1.1)  1.234 ms !X  2.345 ms  3.456 ms",
        )
        .unwrap();
        assert_eq!(h.hop, 3);
        assert_eq!(h.host.as_deref(), Some("192.168.1.1"));
        assert_eq!(h.ip.as_deref(), Some("192.168.1.1"));
        assert_eq!(h.rtts.len(), 3);
        assert_eq!(h.rtts[0], Some(1.234));
        assert_eq!(h.rtts[1], Some(2.345));
    }

    #[test]
    fn unix_timeout_stars() {
        let h = parse_trace_line(" 2  * * *").unwrap();
        assert_eq!(h.hop, 2);
        assert_eq!(h.rtts, vec![None, None, None]);
        assert_eq!(h.ip, None);
        assert_eq!(h.host, None);
    }

    #[test]
    fn windows_en_line() {
        let h = parse_trace_line("  1    <1 ms    <1 ms    <1 ms  192.168.1.1").unwrap();
        assert_eq!(h.hop, 1);
        assert_eq!(h.ip.as_deref(), Some("192.168.1.1"));
        assert_eq!(h.rtts, vec![Some(1.0), Some(1.0), Some(1.0)]);
        assert_eq!(h.host, None);
    }

    #[test]
    fn windows_zh_line() {
        let h = parse_trace_line(
            " 1     <1 毫秒     <1 毫秒     <1 毫秒  192.168.1.1",
        )
        .unwrap();
        assert_eq!(h.rtts, vec![Some(1.0), Some(1.0), Some(1.0)]);
        assert_eq!(h.ip.as_deref(), Some("192.168.1.1"));
    }

    #[test]
    fn windows_timeout_lines() {
        let h = parse_trace_line("  3    Request timed out.").unwrap();
        assert_eq!(h.hop, 3);
        assert_eq!(h.rtts, vec![None, None, None]);
        assert_eq!(h.ip, None);
        let h2 = parse_trace_line("  4    请求超时。").unwrap();
        assert_eq!(h2.hop, 4);
        assert_eq!(h2.rtts, vec![None, None, None]);
    }

    #[test]
    fn header_and_summary_lines_ignored() {
        assert!(parse_trace_line("Tracing route to example.com [93.184.216.34] over a maximum of 30 hops:").is_none());
        assert!(parse_trace_line("Trace complete.").is_none());
        assert!(parse_trace_line("通过最多 30 个跃点跟踪").is_none());
        assert!(parse_trace_line("").is_none());
        assert!(parse_trace_line("traceroute to example.com (93.184.216.34), 30 hops max").is_none());
    }

    #[test]
    fn sub_ms_and_large_rtt() {
        let h = parse_trace_line(" 5  gw (10.0.0.1)  0.047 ms  0.052 ms  0.049 ms").unwrap();
        assert_eq!(h.rtts[0], Some(0.047));
        let h2 = parse_trace_line(" 6  gw (10.1.1.1)  123.456 ms  120.001 ms  125.7 ms").unwrap();
        assert_eq!(h2.rtts[0], Some(123.456));
    }
}
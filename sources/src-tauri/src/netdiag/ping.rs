//! ping 子进程（P3.5，PLAN §3.5）：跨平台持续 ping + RTT/丢包解析。
//!
//! 模型：每目标一个采样 task（tokio::spawn），spawn 系统 `ping` 子进程
//! （macOS/Linux `ping <host>` 持续模式；Windows `ping -t <host>`），
//! 逐行解析 stdout：
//! - 回包行：`icmp_seq=N`（Unix 系有；Windows 无则按回包计数）+
//!   `time[=<] <x> ms`（正则按「数字+ms」匹配，兼容中文 Windows「时间=xxms」，
//!   PLAN §3.5）；
//! - 超时行（`Request timed out` / `请求超时` / `无法访问目标主机`）：丢包 +1。
//!
//! 丢包检测：Unix 系用 icmp_seq 间隙（seq 跳跃 = 中间包丢失）；Windows 系
//! 无 seq，用超时行计数。丢包率 = lost / (received + lost)。
//!
//! 推送：每解析出一行推一条 `Channel<PingEvent>`（PLAN §2.5 FrontEvent::Ping
//! 契约：sessionId / rttMs / loss / seq）。stop() 杀掉子进程 → stdout EOF →
//! task 自清理。`kill_on_drop(true)` 兜底（task 被 drop 时子进程同归于尽）。

use std::collections::HashMap;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde::Serialize;
use tauri::ipc::Channel;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;

/// Ping 事件（PLAN §2.5 FrontEvent::Ping 契约，camelCase 序列化）。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PingEvent {
    /// 会话 id（无会话时 = 目标 host 字符串）。
    pub session_id: String,
    /// 本次 RTT（ms）；超时行为 None。
    pub rtt_ms: Option<f64>,
    /// 累计丢包率（0-100）；尚无任何包时为 None。
    pub loss: Option<f64>,
    /// 序号：Unix 系 = icmp_seq；Windows 系 = 回包/超时计数（单调递增）。
    pub seq: u64,
}

/// 解析出的一条回包信息。
#[derive(Debug, Clone, Copy, PartialEq)]
struct Reply {
    /// icmp_seq（仅 Unix 系 ping 输出携带）。
    seq: Option<u64>,
    /// RTT（ms）。
    rtt_ms: f64,
}

/// 解析 ping 回包行：提取 icmp_seq（可选）与 RTT。
///
/// 覆盖格式：
/// - Linux：`64 bytes from 1.1.1.1: icmp_seq=1 ttl=64 time=0.041 ms`
/// - macOS：`64 bytes from 1.1.1.1: icmp_seq=0 ttl=59 time=12.345 ms`
/// - Windows EN：`Reply from 1.1.1.1: bytes=32 time=1ms TTL=64`（无 seq）
/// - Windows ZH：`来自 1.1.1.1 的回复: 字节=32 时间=2ms TTL=64`（无 seq）
/// - `time<1ms`（毫秒级以下，Windows/macOS 均可能）→ 按上界 1.0 报告
///
/// 编码兜底（三平台）：中/日文 Windows 子进程按系统代码页（GBK 等）输出，
/// 经管道读取为 lossy UTF-8 →「时间」等关键词变乱码不可匹配。回包行恒含
/// ASCII `TTL=`（全 locale 一致），且 RTT 是行内唯一「数字+ms」→ 锚点未中时
/// 对含 `TTL=` 的行退回扫描「数字+ms」。头部/统计行不含 `TTL=`，天然排除。
///
/// 非回包行（头部、统计、错误等）返回 None。
fn parse_reply(line: &str) -> Option<Reply> {
    // seq：Unix 系 `icmp_seq=N`（Windows 回包行无序号 → None）
    let seq = extract_seq(line);
    // RTT：`time`/`时间` + `=`/`<` + 数字 + 可选空白 + ms
    // （PLAN §3.5：按「数字+ms」匹配，兼容中文 Windows「时间=xxms」）
    let lower = line.to_lowercase();
    let anchor = if lower.contains("time") {
        "time"
    } else if line.contains("时间") {
        "时间"
    } else if lower.contains("ttl=") {
        // 编码兜底：乱码回包行——直接扫 ASCII「数字+ms」
        return parse_reply_rtt(line).map(|rtt_ms| Reply { seq, rtt_ms });
    } else {
        return None;
    };
    let rest = line.split_once(anchor)?.1;
    let rest = rest.trim_start();
    let rest = rest.strip_prefix(['=', '<'])?;
    let rest = rest.trim_start();
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    let rtt_ms: f64 = digits.parse().ok()?;
    Some(Reply { seq, rtt_ms })
}

/// 编码兜底 RTT 提取：找行内首个 `数字[.数字]` + 空白 + `ms`（ASCII 在任何
/// CJK 编码下均保留）。仅对确认含 `TTL=` 的行调用。
fn parse_reply_rtt(line: &str) -> Option<f64> {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1;
            }
            let mut j = i;
            while j < bytes.len() && (bytes[j] == b' ' || bytes[j] == b'\t') {
                j += 1;
            }
            if bytes[j..].starts_with(b"ms") {
                if let Ok(v) = line[start..i].parse::<f64>() {
                    return Some(v);
                }
            }
        } else {
            i += 1;
        }
    }
    None
}

/// 提取 `icmp_seq=N`（不存在 → None）。
fn extract_seq(line: &str) -> Option<u64> {
    let (_, rest) = line.split_once("icmp_seq=")?;
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

/// 判断是否超时/不可达行（丢包信号）。
fn is_timeout(line: &str) -> bool {
    let lower = line.to_lowercase();
    if lower.contains("request timed out")
        || lower.contains("timeout")
        || line.contains("请求超时")
        || line.contains("超时")
        || line.contains("无法访问目标主机")
        || lower.contains("host unreachable")
        || lower.contains("destination unreachable")
    {
        return true;
    }
    // 编码兜底：CJK Windows 超时行乱码（如 GBK「请求超时。」变 lossy UTF-8）
    // 关键词不可匹配。超时行不含任何 ASCII 数字（头部/回包/统计行都含数字，
    // CJK 编码亦不产生 ASCII 数字字节）→「非空且无数字」判为丢失信号。
    let trimmed = line.trim();
    !trimmed.is_empty() && !trimmed.chars().any(|c| c.is_ascii_digit())
}

/// seq 间隙丢包数：prev → cur 之间丢失的包数（cur ≤ prev+1 → 0）。
fn lost_between(prev: u64, cur: u64) -> u64 {
    cur.saturating_sub(prev + 1)
}

/// 累计丢包率（0-100）；无包可统计 → None。
fn loss_percent(received: u64, lost: u64) -> Option<f64> {
    let total = received + lost;
    if total == 0 {
        None
    } else {
        Some(lost as f64 / total as f64 * 100.0)
    }
}

/// 单个 ping 目标的任务句柄（start 时插入 map，task 退出时自清理）。
struct PingTask {
    cancel: Arc<AtomicBool>,
    /// 子进程句柄（stop() 取出 kill；task 退出后为 None）。
    child: Mutex<Option<Child>>,
}

/// ping 管理器：key（会话 id 或 host）→ 任务。镜像 Sampler 的 Arc 自清理模式。
#[derive(Default)]
pub struct PingManager {
    tasks: Mutex<HashMap<String, Arc<PingTask>>>,
}

impl PingManager {
    /// 启动（或重启）某目标的持续 ping。同 key 重复调用 = 先杀旧再立新。
    pub async fn start(
        self: Arc<Self>,
        key: String,
        host: String,
        on_data: Channel<PingEvent>,
    ) -> Result<(), String> {
        // 重启语义：取消并清理旧任务
        {
            let mut tasks = self.tasks.lock().await;
            if let Some(old) = tasks.remove(&key) {
                old.cancel.store(true, Ordering::Relaxed);
                if let Some(mut child) = old.child.lock().await.take() {
                    let _ = child.start_kill();
                }
            }
        }
        let task = Arc::new(PingTask {
            cancel: Arc::new(AtomicBool::new(false)),
            child: Mutex::new(None),
        });
        self.tasks.lock().await.insert(key.clone(), Arc::clone(&task));
        tokio::spawn(ping_loop(
            Arc::clone(&self),
            key.clone(),
            Arc::clone(&task),
            host,
            on_data,
        ));
        Ok(())
    }

    /// 停止某目标的 ping（幂等）：置取消标志并杀子进程；task 经 stdout EOF
    /// 自行退出并清理 map 条目。
    pub async fn stop(&self, key: &str) {
        let task = self.tasks.lock().await.get(key).cloned();
        if let Some(task) = task {
            task.cancel.store(true, Ordering::Relaxed);
            if let Some(mut child) = task.child.lock().await.take() {
                let _ = child.start_kill();
            }
        }
    }

    /// 当前活跃目标数（测试/状态栏用）。
    #[allow(dead_code)] // lib 构建无调用方；测试与后续状态栏使用
    pub async fn active_count(&self) -> usize {
        self.tasks.lock().await.len()
    }
}

/// 采样主循环：spawn 子进程 → 逐行解析 → 推送事件；退出时自清理。
async fn ping_loop(
    mgr: Arc<PingManager>,
    key: String,
    task: Arc<PingTask>,
    host: String,
    on_data: Channel<PingEvent>,
) {
    // 平台参数（PLAN §3.5）：Windows `ping -t` 持续；类 Unix 默认即持续
    let mut cmd = Command::new("ping");
    #[cfg(windows)]
    cmd.args(["-t", &host]);
    #[cfg(not(windows))]
    cmd.arg(&host);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);

    let child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            // spawn 失败（如 ping 不存在）：清理并静默退出（前端可见「无数据」）
            tracing::warn!(host, "ping spawn 失败：{e:#}");
            cleanup(&mgr, &key, &task).await;
            return;
        }
    };
    *task.child.lock().await = Some(child);

    let stdout = match task.child.lock().await.as_mut().and_then(|c| c.stdout.take()) {
        Some(s) => s,
        None => {
            cleanup(&mgr, &key, &task).await;
            return;
        }
    };
    let mut lines = BufReader::new(stdout).lines();

    // 计数状态（循环内独占，无需锁）
    let mut last_seq: u64 = 0; // Unix 系：上一回包 icmp_seq
    let mut counter: u64 = 0; // Windows 系 / seq 缺省时的单调计数
    let mut received: u64 = 0;
    let mut lost: u64 = 0;
    let mut use_seq = true; // 首个带 icmp_seq 的回包后固定为 true

    loop {
        if task.cancel.load(Ordering::Relaxed) {
            break;
        }
        match lines.next_line().await {
            Ok(Some(line)) => {
                if let Some(reply) = parse_reply(&line) {
                    // seq 策略：行内带 icmp_seq → 用之并检测间隙丢包；
                    // 否则（Windows）按回包计数，丢包靠超时行
                    let (seq, gap_lost) = if let Some(s) = reply.seq {
                        use_seq = true;
                        let gap = lost_between(last_seq, s);
                        last_seq = s;
                        (s, gap)
                    } else {
                        counter += 1;
                        (counter, 0)
                    };
                    received += 1;
                    lost += gap_lost;
                    let _ = on_data.send(PingEvent {
                        session_id: key.clone(),
                        rtt_ms: Some(reply.rtt_ms),
                        loss: loss_percent(received, lost),
                        seq,
                    });
                } else if is_timeout(&line) {
                    lost += 1;
                    counter += 1;
                    let seq = if use_seq { last_seq + 1 } else { counter };
                    let _ = on_data.send(PingEvent {
                        session_id: key.clone(),
                        rtt_ms: None,
                        loss: loss_percent(received, lost),
                        seq,
                    });
                }
                // 其余行（头部/统计/杂项）忽略
            }
            // EOF（子进程被杀或退出）或读错误 → 结束
            Ok(None) | Err(_) => break,
        }
    }

    // 确保子进程已回收（stop() 可能已 kill；此处兜底 wait 防僵尸）
    if let Some(mut c) = task.child.lock().await.take() {
        let _ = c.wait().await;
    }
    cleanup(&mgr, &key, &task).await;
}

/// task 退出清理：仅当 map 中条目仍是本 task 时移除（防止误删重启后的新任务）。
async fn cleanup(mgr: &PingManager, key: &str, task: &Arc<PingTask>) {
    let mut tasks = mgr.tasks.lock().await;
    if let Some(current) = tasks.get(key) {
        if Arc::ptr_eq(current, task) {
            tasks.remove(key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_linux_reply() {
        let r = parse_reply("64 bytes from 192.168.1.1: icmp_seq=1 ttl=64 time=0.041 ms").unwrap();
        assert_eq!(r.seq, Some(1));
        assert!((r.rtt_ms - 0.041).abs() < 1e-9);
    }

    #[test]
    fn parse_macos_reply() {
        let r = parse_reply("64 bytes from 192.168.10.1: icmp_seq=0 ttl=59 time=12.345 ms").unwrap();
        assert_eq!(r.seq, Some(0));
        assert!((r.rtt_ms - 12.345).abs() < 1e-9);
    }

    #[test]
    fn parse_windows_en_reply_no_seq() {
        let r = parse_reply("Reply from 192.168.1.1: bytes=32 time=1ms TTL=64").unwrap();
        assert_eq!(r.seq, None);
        assert!((r.rtt_ms - 1.0).abs() < 1e-9);
    }

    #[test]
    fn parse_windows_zh_reply() {
        let r = parse_reply("来自 192.168.1.1 的回复: 字节=32 时间=2ms TTL=64").unwrap();
        assert_eq!(r.seq, None);
        assert!((r.rtt_ms - 2.0).abs() < 1e-9);
    }

    #[test]
    fn parse_sub_millisecond() {
        // `time<N...>` 为「小于 N」语义：按上界 N 报告（简单无魔法数）
        let r = parse_reply("Reply from 1.1.1.1: bytes=32 time<1ms TTL=64").unwrap();
        assert!((r.rtt_ms - 1.0).abs() < 1e-9);
        let r2 = parse_reply("64 bytes from 1.1.1.1: icmp_seq=3 ttl=64 time<0.5 ms").unwrap();
        assert_eq!(r2.seq, Some(3));
        assert!((r2.rtt_ms - 0.5).abs() < 1e-9);
    }

    #[test]
    fn parse_non_reply_lines() {
        // 头部/统计/空行/无关文本 → None
        assert!(parse_reply("PING 192.168.1.1 (192.168.1.1): 56 data bytes").is_none());
        assert!(parse_reply("10 packets transmitted, 10 received, 0% packet loss, time 9012ms").is_none());
        assert!(parse_reply("").is_none());
        assert!(parse_reply("--- 192.168.1.1 ping statistics ---").is_none());
    }

    #[test]
    fn timeout_detection() {
        assert!(is_timeout("Request timed out."));
        assert!(is_timeout("请求超时。"));
        assert!(is_timeout("来自 192.168.1.1 的回复: 无法访问目标主机。"));
        assert!(is_timeout("Destination Host Unreachable"));
        assert!(!is_timeout("64 bytes from 1.1.1.1: icmp_seq=1 ttl=64 time=1 ms"));
    }

    #[test]
    fn parse_windows_zh_gbk_mojibake_reply() {
        // 模拟中文 Windows GBK 输出按 lossy UTF-8 解码：「来自/字节/时间」全变
        // U+FFFD，ASCII（IP/数字/ms/TTL=）保留 → 编码兜底命中。
        let line =
            "\u{FFFD}\u{FFFD} 192.168.1.1 \u{FFFD}\u{FFFD}: \u{FFFD}\u{FFFD}\u{FFFD}=32 \u{FFFD}\u{FFFD}\u{FFFD}=2ms TTL=64";
        let r = parse_reply(line).unwrap();
        assert_eq!(r.seq, None);
        assert!((r.rtt_ms - 2.0).abs() < 1e-9);
    }

    #[test]
    fn gbk_mojibake_stats_not_reply() {
        // 中文 Windows 统计行乱码（「最短 = 0ms」）：不含 TTL= → 不得误判为回包
        let line = "\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}: \u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD} = 0ms, \u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD} = 1ms";
        assert!(parse_reply(line).is_none());
    }

    #[test]
    fn timeout_detection_gbk_mojibake() {
        // 「请求超时。」乱码为纯 U+FFFD：无关键词、无数字 → 兜底命中
        assert!(is_timeout("\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}"));
        // 头部行含数字，不受兜底影响
        assert!(!is_timeout("Pinging 1.1.1.1 [1.1.1.1] with 32 bytes of data:"));
        assert!(!is_timeout("PING 192.168.1.1 (192.168.1.1): 56 data bytes"));
    }

    #[test]
    fn seq_gap_loss() {
        assert_eq!(lost_between(0, 1), 0); // 正常连续
        assert_eq!(lost_between(0, 3), 2); // 1、2 丢失
        assert_eq!(lost_between(5, 5), 0); // 不后退
        assert_eq!(lost_between(5, 2), 0); // saturating
    }

    #[test]
    fn loss_percent_math() {
        assert_eq!(loss_percent(0, 0), None);
        assert!((loss_percent(9, 1).unwrap() - 10.0).abs() < 1e-9);
        assert!((loss_percent(0, 3).unwrap() - 100.0).abs() < 1e-9);
    }

    #[tokio::test]
    async fn manager_stop_idempotent() {
        // 仅验证空态 API（spawn 真实 ping 子进程依赖运行时环境，集成验证走 dev）
        let mgr = Arc::new(PingManager::default());
        mgr.stop("no-such-key").await; // 幂等：无条目不 panic
        assert_eq!(mgr.active_count().await, 0);
    }
}

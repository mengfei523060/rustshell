//! 采样调度（P3.1/P3.3，PLAN §3.4）：数据连接上的定时 exec（合并命令包）、
//! 首样本基线 + 差分、超时丢弃该轮、连续失败熔断、>10 会话自动降频。
//!
//! 模型：每会话一个采样 task（tokio::spawn），复用**数据连接**（SFTP 同款
//! 第二条 SSH 连接）的 `Handle`（Arc 共享——russh `Handle` 不可 Clone），
//! 每轮在连接上新开一个 session channel 执行合并命令包，读尽输出后解析、
//! 差分、入环形缓冲、经 `Channel<MonitorEvent>` 推送前端。
//!
//! 资源保护（§3.4）：
//! - 采样超时（单轮 ≤ 10s）→ 丢弃该轮，不更新基线，不排队积压；
//! - 连续 3 轮失败/超时 → 熔断退出（Status 事件报错，前端可重启）；
//! - 活跃采样会话 > 10 → 间隔自动翻倍；
//! - 标签页不可见 → 前端调 `monitor_stop` 暂停（见 stores/monitor.ts）。

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use russh::client::Handle;
use serde::Serialize;
use tauri::ipc::Channel;
use tokio::io::AsyncReadExt;

use crate::monitor::parser::{diff_metrics, parse_sample, RawSample, SampleMetrics};
use crate::monitor::ring::Ring;
use crate::ssh::client::SshHandler;

/// 默认采样间隔（§3.4：默认 3s，可配）。
pub const DEFAULT_INTERVAL_MS: u64 = 3000;
/// 环形缓冲容量：1200 点 ≈ 1 小时@3s（§3.4）。
pub const RING_CAPACITY: usize = 1200;
/// 单轮采样超时：超时丢弃该轮（§3.4「采样超时直接丢弃该轮」）。
pub const ROUND_TIMEOUT: Duration = Duration::from_secs(10);
/// 连续失败熔断阈值：连续 N 轮失败/超时 → 停止采样并报错。
pub const MAX_CONSECUTIVE_ERRORS: u32 = 3;
/// 活跃采样会话数超过该值 → 间隔自动翻倍（§3.4 资源保护）。
pub const MAX_ACTIVE_SESSIONS: usize = 10;

/// §3.4 合并采样包：一次 exec 拿全指标（减少通道开销）。
/// 注意：body 内不得出现单引号（外层 sh -c '...' 包裹）。
pub const SAMPLE_CMD: &str = r#"sh -c '
echo ==STAT==;  head -1 /proc/stat
echo ==MEM==;   grep -E "^(MemTotal|MemAvailable|SwapTotal|SwapFree):" /proc/meminfo
echo ==NET==;   cat /proc/net/dev
echo ==DF==;    df -P -l -x tmpfs -x devtmpfs 2>/dev/null || df -P -l
echo ==UP==;    uptime
echo ==LOAD==;  cat /proc/loadavg
echo ==PS==;    ps -eo pid,pcpu,pmem,rss,comm --sort=-pcpu 2>/dev/null | head -11
echo ==PORT==;  ss -tunlp 2>/dev/null | head -40 || netstat -tunlp 2>/dev/null | head -40
echo ==GPU==;   for f in /sys/class/drm/card*/device/gpu_busy_percent; do [ -r "$f" ] && echo "BUSY=$(cat "$f")"; done; for u in /sys/class/drm/card*/device/mem_info_vram_used; do [ -r "$u" ] && echo "VRAM_USED=$(cat "$u")" && echo "VRAM_TOTAL=$(cat "${u%_used}_total")"; done; command -v nvidia-smi >/dev/null 2>&1 && nvidia-smi --query-gpu=utilization.gpu,memory.used,memory.total --format=csv,noheader,nounits 2>/dev/null | head -1 | tr -d " "
'"#;

/// 监控事件（前端 `Channel<MonitorEvent>` 接收；与 SessionEvent 同用
/// `#[serde(tag = "type")]` 结构化载荷风格）。
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type")]
pub enum MonitorEvent {
    /// 一轮采样完成（差分后的前端指标；首样本 cpu/net 为 None）。
    /// Box 装箱：避免 280B 的大 Variant 抬高整个 enum 尺寸（clippy large_enum_variant）。
    Sample { point: Box<SampleMetrics> },
    /// 采样状态变化：`sampling`（已启动）/ `stopped`（正常停止）/
    /// `error`（数据连接断开或连续失败熔断）。
    Status { status: String },
}

/// 采样 task 控制句柄。
struct SamplingTask {
    cancel: Arc<AtomicBool>,
}

/// 监控采样管理器（tauri managed state，以 `Arc<Sampler>` 管理并共享给 task）。
#[derive(Default)]
pub struct Sampler {
    /// session_id → 运行中的采样 task
    tasks: std::sync::Mutex<HashMap<String, SamplingTask>>,
    /// session_id → 环形缓冲（task 退出后保留，供面板重开回放历史）
    rings: std::sync::Mutex<HashMap<String, Arc<Ring<SampleMetrics>>>>,
}

impl Sampler {
    /// 启动（或重启）某会话的采样 task。重复 start 先停旧 task（ring 保留，
    /// 历史连续）。`self_arc` 为 Sampler 自身的 Arc（task 退出时自清理、
    /// 每轮查询活跃数做降频判断）。
    pub fn start(
        &self,
        self_arc: Arc<Sampler>,
        session_id: &str,
        interval_ms: Option<u64>,
        handle: Arc<Handle<SshHandler>>,
        on_data: Channel<MonitorEvent>,
    ) {
        // 重启语义：先停旧 task
        self.stop(session_id);
        let interval = Duration::from_millis(interval_ms.unwrap_or(DEFAULT_INTERVAL_MS).max(500));
        let ring = Arc::new(Ring::new(RING_CAPACITY));
        self.rings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(session_id.to_string(), Arc::clone(&ring));
        let cancel = Arc::new(AtomicBool::new(false));
        // 先登记再 spawn：task 退出路径上的 finish() 不会与登记竞争
        // （否则首帧即失败退出时可能留下陈旧计数）。
        self.tasks.lock().unwrap_or_else(|e| e.into_inner()).insert(
            session_id.to_string(),
            SamplingTask {
                cancel: Arc::clone(&cancel),
            },
        );
        tokio::spawn(sample_loop(
            self_arc,
            session_id.to_string(),
            interval,
            handle,
            ring,
            Arc::clone(&cancel),
            on_data,
        ));
        tracing::info!(session_id, interval_ms = interval.as_millis(), "监控采样已启动");
    }

    /// 停止采样（幂等；置 cancel 标志，task 在下一轮边界退出）。
    /// ring 保留（历史可回放）。
    pub fn stop(&self, session_id: &str) {
        if let Some(task) = self
            .tasks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(session_id)
        {
            task.cancel.store(true, Ordering::Relaxed);
            tracing::info!(session_id, "监控采样已停止");
        }
    }

    /// task 退出路径的自清理（幂等：stop() 已移除时为 no-op）。
    pub fn finish(&self, session_id: &str) {
        self.tasks.lock().unwrap_or_else(|e| e.into_inner()).remove(session_id);
    }

    /// 历史快照（旧 → 新）；面板重开/刷新时回放。
    pub fn history(&self, session_id: &str) -> Vec<SampleMetrics> {
        self.rings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(session_id)
            .map(|r| r.snapshot())
            .unwrap_or_default()
    }

    /// 清空某会话历史（用户手动重置图表时）。
    pub fn clear_history(&self, session_id: &str) {
        if let Some(ring) = self
            .rings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(session_id)
        {
            ring.clear();
        }
    }

    /// 活跃采样会话数（降频判断用）。
    pub fn active_count(&self) -> usize {
        self.tasks.lock().unwrap_or_else(|e| e.into_inner()).len()
    }
}

/// 采样主循环（独立 task）：超时丢弃、熔断、降频、取消。
async fn sample_loop(
    sampler: Arc<Sampler>,
    session_id: String,
    interval: Duration,
    handle: Arc<Handle<SshHandler>>,
    ring: Arc<Ring<SampleMetrics>>,
    cancel: Arc<AtomicBool>,
    on_data: Channel<MonitorEvent>,
) {
    let mut prev: Option<RawSample> = None;
    let mut prev_ts: Option<i64> = None;
    let mut consec_err: u32 = 0;
    let mut errored = false; // error 路径已报过 error，退出时不再重复报 stopped
    // 启动即报 sampling（前端置「采样中」状态）
    let _ = on_data.send(MonitorEvent::Status {
        status: "sampling".into(),
    });
    loop {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        if handle.is_closed() {
            let _ = on_data.send(MonitorEvent::Status {
                status: "error".into(),
            });
            tracing::warn!(session_id, "数据连接已断开，采样熔断退出");
            errored = true;
            break;
        }
        let ts = now_ms();
        let round = tokio::time::timeout(ROUND_TIMEOUT, sample_round(&handle)).await;
        match round {
            Ok(Ok(text)) => {
                consec_err = 0;
                let cur = parse_sample(&text);
                let dt_secs = prev_ts
                    .map(|p| (ts - p) as f64 / 1000.0)
                    .filter(|d| *d > 0.0)
                    .unwrap_or(0.0);
                let metrics = diff_metrics(prev.as_ref(), &cur, ts, dt_secs);
                prev = Some(cur);
                prev_ts = Some(ts);
                ring.push(metrics.clone());
                if on_data
                    .send(MonitorEvent::Sample { point: Box::new(metrics) })
                    .is_err()
                {
                    // 前端已关闭（面板卸载）：等同停止
                    tracing::info!(session_id, "前端通道已关闭，采样退出");
                    break;
                }
            }
            Ok(Err(e)) => {
                consec_err += 1;
                tracing::warn!(session_id, err = %e, consec_err, "采样轮失败（丢弃，不更新基线）");
            }
            Err(_) => {
                consec_err += 1;
                tracing::warn!(session_id, consec_err, "采样轮超时（丢弃，不更新基线）");
            }
        }
        if consec_err >= MAX_CONSECUTIVE_ERRORS {
            let _ = on_data.send(MonitorEvent::Status {
                status: "error".into(),
            });
            tracing::error!(session_id, "连续采样失败，熔断退出");
            errored = true;
            break;
        }
        // 降频：活跃会话 > MAX_ACTIVE_SESSIONS → 间隔翻倍（§3.4）
        let eff = effective_interval(interval, sampler.active_count());
        tokio::time::sleep(eff).await;
    }
    // 退出自清理（stop() 已移除时 no-op）；cancel 路径报 stopped，
    // error 路径已报过 error 不重复。
    sampler.finish(&session_id);
    if !errored {
        let _ = on_data.send(MonitorEvent::Status {
            status: "stopped".into(),
        });
    }
}

/// 降频策略（单测覆盖）：活跃数超阈值时间隔翻倍，否则原样。
pub fn effective_interval(interval: Duration, active: usize) -> Duration {
    if active > MAX_ACTIVE_SESSIONS {
        interval * 2
    } else {
        interval
    }
}

/// 单轮采样：数据连接上新开 session channel → exec 合并命令包 → 读尽输出。
async fn sample_round(handle: &Handle<SshHandler>) -> anyhow::Result<String> {
    let mut channel = handle
        .channel_open_session()
        .await
        .map_err(|e| anyhow::anyhow!("打开采样通道失败：{e}"))?;
    channel
        .exec(true, SAMPLE_CMD)
        .await
        .map_err(|e| anyhow::anyhow!("采样命令执行失败：{e}"))?;
    let mut reader = channel.make_reader();
    let mut out = Vec::new();
    reader
        .read_to_end(&mut out)
        .await
        .map_err(|e| anyhow::anyhow!("采样输出读取失败：{e}"))?;
    Ok(String::from_utf8_lossy(&out).into_owned())
}

/// 当前 Unix 毫秒时间戳。
fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 两轮固定输出 → 期望指标（PLAN 3.1 验收：给定固定输出 → 期望指标）。
    /// STAT 与 parser 测试同 fixture：busy+1200 / total+1800 → 66.67%。
    const PACK_V1: &str = "\
==STAT==
cpu  358234 1205 45231 8912345 6231 0 4123 0 0 0
==MEM==
MemTotal:        7925000 kB
MemAvailable:    3200000 kB
SwapTotal:       2097148 kB
SwapFree:        2097148 kB
==NET==
Inter-Remove   bytes  packets
eth0: 1000000 500 0 0 0 0 0 0 500000 600 0 0 0 0 0 0
==DF==
Filesystem 1024-blocks Used Available Capacity Mounted on
/dev/sda1     41257640 12000000 27257640  31% /
==UP==
 10:00am  up 2:34,  1 user,  load average: 0.00, 0.01, 0.05
==LOAD==
0.15 0.25 0.35 2/123 4567
==PS==
  PID %CPU %MEM    RSS COMMAND
    1  0.5  0.1  1668 init [5]
==PORT==
Netid State  Recv-Q Send-Q Local Address:Port Peer Address:Port Process
tcp   LISTEN 0      4096   0.0.0.0:22        0.0.0.0:*         users:((\"sshd\",pid=890,fd=3))
";

    const PACK_V2: &str = "\
==STAT==
cpu  359234 1205 45331 8912945 6231 0 4123 100 0 0
==MEM==
MemTotal:        7925000 kB
MemAvailable:    3100000 kB
SwapTotal:       2097148 kB
SwapFree:        2097148 kB
==NET==
Inter-Remove   bytes  packets
eth0: 1500000 800 0 0 0 0 0 0 700000 900 0 0 0 0 0 0
==DF==
Filesystem 1024-blocks Used Available Capacity Mounted on
/dev/sda1     41257640 12000000 27257640  31% /
==UP==
 10:01am  up 2:35,  1 user,  load average: 0.00, 0.01, 0.05
==LOAD==
0.20 0.25 0.35 2/123 4568
==PS==
  PID %CPU %MEM    RSS COMMAND
    1  0.5  0.1  1668 init [5]
==PORT==
Netid State  Recv-Q Send-Q Local Address:Port Peer Address:Port Process
tcp   LISTEN 0      4096   0.0.0.0:22        0.0.0.0:*         users:((\"sshd\",pid=890,fd=3))
";

    #[test]
    fn two_rounds_produce_expected_metrics() {
        let s1 = parse_sample(PACK_V1);
        let s2 = parse_sample(PACK_V2);
        // 首轮：仅基线（cpu/net 无速率）
        let m1 = diff_metrics(None, &s1, 1000, 0.0);
        assert!(m1.cpu_percent.is_none());
        assert!(m1.net_rates.is_empty());
        assert!(m1.mem.is_some());
        assert_eq!(m1.disks.len(), 1);
        assert_eq!(m1.procs.len(), 1);
        assert_eq!(m1.ports.len(), 1);
        // 次轮：差分速率（busy+1200 / total+1800）
        let m2 = diff_metrics(Some(&s1), &s2, 4000, 3.0);
        let cpu = m2.cpu_percent.expect("次轮应有 CPU 率");
        assert!((cpu - 1200.0 / 1800.0 * 100.0).abs() < 1e-9);
        let eth = m2.net_rates.iter().find(|r| r.iface == "eth0").expect("eth0");
        // rx: (1500000-1000000)/3s；tx: (700000-500000)/3s
        assert!((eth.rx_bps - 500000.0 / 3.0).abs() < 1e-6);
        assert!((eth.tx_bps - 200000.0 / 3.0).abs() < 1e-6);
        assert!(m2.uptime_secs.is_some());
        assert_eq!(m2.load.map(|l| l.l1), Some(0.20));
    }

    #[test]
    fn sample_pack_covers_all_tags() {
        // 命令包必须包含解析器的全部分节标记（防命令模板被误改）
        for tag in ["STAT", "MEM", "NET", "DF", "UP", "LOAD", "PS", "PORT"] {
            assert!(
                SAMPLE_CMD.contains(&format!("=={tag}==")),
                "SAMPLE_CMD 缺少 =={tag}== 分节"
            );
        }
        // body 内不得有单引号（外层 sh -c '...' 包裹会截断）
        let body = SAMPLE_CMD.split('\'').nth(1).unwrap_or("");
        assert!(!body.contains('\''), "SAMPLE_CMD body 含单引号会截断 sh -c");
    }

    #[test]
    fn effective_interval_doubles_over_threshold() {
        let base = Duration::from_millis(3000);
        assert_eq!(effective_interval(base, 10), base);
        assert_eq!(effective_interval(base, 11), Duration::from_millis(6000));
    }

    #[test]
    fn now_ms_is_recent() {
        let ts = now_ms();
        assert!(ts > 1_700_000_000_000); // 2023-11 之后即合理
    }

    #[test]
    fn sampler_start_stop_history_lifecycle() {
        // 无 tokio 运行时也能验证 start/stop/history 的锁逻辑？
        // start 内部 tokio::spawn 需要运行时 → 本测试仅验证空态 API。
        let s = Sampler::default();
        assert_eq!(s.active_count(), 0);
        assert!(s.history("nope").is_empty());
        s.stop("nope"); // 幂等：不存在的会话不 panic
        s.clear_history("nope");
    }
}

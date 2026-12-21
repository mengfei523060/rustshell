// 监控解析器（P3.2，PLAN §3.4/§5 3.2）：把 §3.4 合并采样包的原始文本解析为
// 结构化指标。CPU 率与网卡速率需两次采样差分（首样本仅建基线，diff 层处理）。
// 字段差异回退链：ps 按表头列名映射（兼容 busybox/老版本缺列）；
// 端口表按首行识别 ss（Netid…）或 netstat（Proto…）格式。
// 纯函数 + fixture 单测（≥15 组），不依赖 SSH。

/// /proc/stat 首行 CPU 累计计数器（jiffies）。
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CpuCounters {
    pub user: u64,
    pub nice: u64,
    pub system: u64,
    pub idle: u64,
    pub iowait: u64,
    pub irq: u64,
    pub softirq: u64,
    pub steal: u64,
}

impl CpuCounters {
    pub fn total(&self) -> u64 {
        self.user
            + self.nice
            + self.system
            + self.idle
            + self.iowait
            + self.irq
            + self.softirq
            + self.steal
    }
    /// 忙碌时间（不含 idle/iowait）。
    pub fn busy(&self) -> u64 {
        self.user + self.nice + self.system + self.irq + self.softirq + self.steal
    }
}

/// 两次 CPU 采样差分 → 忙碌百分比（0..=100）。
/// 计数器回绕/重置（delta 为负）→ None（调用方跳过该点）。
pub fn cpu_rate(prev: &CpuCounters, cur: &CpuCounters) -> Option<f64> {
    let total_d = cur.total().checked_sub(prev.total())?;
    let busy_d = cur.busy().checked_sub(prev.busy())?;
    if total_d == 0 {
        return None;
    }
    Some(busy_d as f64 / total_d as f64 * 100.0)
}

/// /proc/meminfo 关键四项（kB）。
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemInfo {
    pub total_kb: u64,
    pub available_kb: u64,
    pub swap_total_kb: u64,
    pub swap_free_kb: u64,
}

impl MemInfo {
    pub fn used_kb(&self) -> u64 {
        self.total_kb.saturating_sub(self.available_kb)
    }
    pub fn used_percent(&self) -> f64 {
        if self.total_kb == 0 {
            0.0
        } else {
            self.used_kb() as f64 / self.total_kb as f64 * 100.0
        }
    }
}

/// 解析 meminfo 片段（只取 grep 出的四键；单位 kB）。
pub fn parse_meminfo(text: &str) -> Option<MemInfo> {
    let mut info = MemInfo::default();
    for line in text.lines() {
        let Some((key, rest)) = line.split_once(':') else {
            continue; // 无冒号的杂行跳过，不中断整体解析
        };
        let Some(val) = rest.trim().split_whitespace().next().and_then(|s| s.parse::<u64>().ok()) else {
            continue;
        };
        match key.trim() {
            "MemTotal" => info.total_kb = val,
            "MemAvailable" => info.available_kb = val,
            "SwapTotal" => info.swap_total_kb = val,
            "SwapFree" => info.swap_free_kb = val,
            _ => {}
        }
    }
    // MemTotal 必须有；老内核（<3.14）无 MemAvailable → 用 MemFree 近似由采样包保证，
    // 这里仅要求 total 存在即认为有效。
    if info.total_kb > 0 {
        Some(info)
    } else {
        None
    }
}

/// /proc/net/dev 单网卡累计计数。
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NicCounters {
    pub iface: String,
    pub rx_bytes: u64,
    pub rx_packets: u64,
    pub rx_errs: u64,
    pub rx_drop: u64,
    pub tx_bytes: u64,
    pub tx_packets: u64,
    pub tx_errs: u64,
    pub tx_drop: u64,
}

/// 解析 /proc/net/dev（跳过两行表头；iface 名可含空格前的冒号）。
pub fn parse_net_dev(text: &str) -> Vec<NicCounters> {
    let mut out = Vec::new();
    for line in text.lines() {
        let Some((name, rest)) = line.split_once(':') else {
            continue;
        };
        let iface = name.trim();
        if iface.is_empty() || iface.contains('|') || iface.starts_with("Inter") {
            continue; // 表头/说明行
        }
        let f: Vec<&str> = rest.split_whitespace().collect();
        if f.len() < 16 {
            continue;
        }
        let num = |i: usize| f.get(i).and_then(|s| s.parse().ok()).unwrap_or(0);
        out.push(NicCounters {
            iface: iface.to_string(),
            rx_bytes: num(0),
            rx_packets: num(1),
            rx_errs: num(2),
            rx_drop: num(3),
            tx_bytes: num(8),
            tx_packets: num(9),
            tx_errs: num(10),
            tx_drop: num(11),
        });
    }
    out
}

/// 两次网卡采样差分 → 每秒字节速率（按 iface 配对；计数器重置 → 0）。
pub fn nic_rates(prev: &[NicCounters], cur: &[NicCounters], dt_secs: f64) -> Vec<NicRate> {
    if dt_secs <= 0.0 {
        return Vec::new();
    }
    cur.iter()
        .map(|c| {
            let p = prev.iter().find(|p| p.iface == c.iface);
            let rx = match p {
                Some(p) => c.rx_bytes.saturating_sub(p.rx_bytes) as f64 / dt_secs,
                None => 0.0, // 首见网卡：无基线，速率记 0
            };
            let tx = match p {
                Some(p) => c.tx_bytes.saturating_sub(p.tx_bytes) as f64 / dt_secs,
                None => 0.0,
            };
            NicRate {
                iface: c.iface.clone(),
                rx_bps: rx,
                tx_bps: tx,
            }
        })
        .collect()
}

/// 网卡速率（字节/秒）。
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NicRate {
    pub iface: String,
    pub rx_bps: f64,
    pub tx_bps: f64,
}

/// df -P 单文件系统用量。
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskUsage {
    pub filesystem: String,
    pub mount: String,
    pub size_kb: u64,
    pub used_kb: u64,
    pub avail_kb: u64,
    pub percent: u32,
}

/// 解析 `df -P -l` 输出（首行 Filesystem 表头跳过；Mounted on 列可含空格）。
pub fn parse_df(text: &str) -> Vec<DiskUsage> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim_end();
        if line.is_empty() || line.starts_with("Filesystem") {
            continue;
        }
        // df -P 保证单行；列：fs size used avail pct mount...
        let mut it = line.split_whitespace();
        let Some(fs) = it.next() else { continue };
        let Some(size) = it.next().and_then(|s| s.parse().ok()) else {
            continue;
        };
        let Some(used) = it.next().and_then(|s| s.parse().ok()) else {
            continue;
        };
        let Some(avail) = it.next().and_then(|s| s.parse().ok()) else {
            continue;
        };
        let Some(pct) = it
            .next()
            .and_then(|s| s.trim_end_matches('%').parse().ok())
        else {
            continue;
        };
        let mount: String = it.collect::<Vec<_>>().join(" ");
        out.push(DiskUsage {
            filesystem: fs.to_string(),
            mount,
            size_kb: size,
            used_kb: used,
            avail_kb: avail,
            percent: pct,
        });
    }
    out
}

/// /proc/loadavg。
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadAvg {
    pub l1: f64,
    pub l5: f64,
    pub l15: f64,
    pub running: u32,
    pub total: u32,
}

/// 解析 `0.52 0.58 0.60 2/345 6789`。
pub fn parse_loadavg(text: &str) -> Option<LoadAvg> {
    let mut it = text.split_whitespace();
    let l1: f64 = it.next()?.parse().ok()?;
    let l5: f64 = it.next()?.parse().ok()?;
    let l15: f64 = it.next()?.parse().ok()?;
    let (running, total) = it
        .next()
        .and_then(|s| s.split_once('/'))
        .map(|(r, t)| {
            (
                r.parse().unwrap_or(0),
                t.parse().unwrap_or(0),
            )
        })?;
    Some(LoadAvg {
        l1,
        l5,
        l15,
        running,
        total,
    })
}

/// uptime 输出 → 已运行秒数。
/// 兼容 `up 2:34`（H:MM）、`up 1 day, 2:34`、`up 12 days, 3:45, ...`。
pub fn parse_uptime_secs(text: &str) -> Option<f64> {
    let up_pos = text.find("up ")? + 3;
    let rest = &text[up_pos..];
    // days："<num> day(s)" 标记前的数字
    let days: f64 = {
        let toks: Vec<&str> = rest
            .split([',', ' '])
            .filter(|t| !t.is_empty())
            .collect();
        let mut found = 0.0;
        for (i, t) in toks.iter().enumerate() {
            if (*t == "day" || *t == "days") && i > 0 {
                found = toks[i - 1].parse().unwrap_or(0.0);
                break;
            }
        }
        found
    };
    // H:MM：从右往左找第一个可解析的（避开 "load average:" 等干扰段）
    let hm: f64 = {
        let mut best: Option<f64> = None;
        'outer: for seg in rest.split(',').rev() {
            for tok in seg.split_whitespace().rev() {
                let Some((h, m)) = tok.split_once(':') else {
                    continue;
                };
                if let (Ok(h), Ok(m)) = (h.trim().parse::<f64>(), m.trim().parse::<f64>()) {
                    best = Some(h * 3600.0 + m * 60.0);
                    break 'outer;
                }
            }
        }
        best.unwrap_or(0.0)
    };
    Some(days * 86400.0 + hm)
}

/// ps 进程行（列可缺 → None）。
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcRow {
    pub pid: u32,
    pub cpu: Option<f64>,
    pub mem: Option<f64>,
    pub rss_kb: Option<u64>,
    pub command: String,
}

/// 解析 `ps -eo pid,pcpu,pmem,rss,comm` 或 busybox `ps`（按表头列名映射，
/// 缺列 → None；无表头（busybox 直接输出）时按 PID 首列启发式）。
pub fn parse_ps(text: &str) -> Vec<ProcRow> {
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let Some(header) = lines.next() else {
        return Vec::new();
    };
    let cols: Vec<String> = header
        .to_lowercase()
        .split_whitespace()
        .map(|s| s.to_string())
        .collect();
    let idx = |names: &[&str]| cols.iter().position(|c| names.contains(&c.as_str()));
    let i_pid = idx(&["pid"]);
    let i_cpu = idx(&["%cpu", "pcpu", "cpu", "cpu%"]);
    let i_mem = idx(&["%mem", "pmem", "mem%", "%memory"]);
    let i_rss = idx(&["rss", "rsz", "vsz"]);
    let i_cmd = idx(&["command", "comm", "args", "cmd"]);
    // busybox 无表头场景：首列即 PID、末列为 COMMAND 的启发式
    let (i_pid, i_cmd) = match (i_pid, i_cmd) {
        (Some(a), Some(b)) => (Some(a), Some(b)),
        _ if cols.len() >= 2 => (Some(0), Some(cols.len() - 1)),
        _ => (None, None),
    };
    let mut out = Vec::new();
    for line in lines {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.is_empty() {
            continue;
        }
        let pid = i_pid.and_then(|i| f.get(i)).and_then(|s| s.parse().ok());
        let Some(pid) = pid else { continue };
        let fnum = |i: Option<usize>| {
            i.and_then(|i| f.get(i))
                .and_then(|s| s.parse().ok())
        };
        let fnu64 = |i: Option<usize>| {
            i.and_then(|i| f.get(i))
                .and_then(|s| s.parse().ok())
        };
        let command = i_cmd
            .and_then(|i| f.get(i..).map(|sub| sub.join(" ")))
            .unwrap_or_default();
        out.push(ProcRow {
            pid,
            cpu: fnum(i_cpu),
            mem: fnum(i_mem),
            rss_kb: fnu64(i_rss),
            command,
        });
    }
    out
}

/// 端口/连接行（ss 或 netstat 解析结果统一结构）。
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PortRow {
    pub proto: String, // tcp/tcp6/udp/udp6
    pub local: String, // 本地地址（含端口）
    pub state: String, // LISTEN/UNCONN/…（netstat UDP 无状态 → ""）
    pub process: String, // pid/name 或 users:(("name",pid=N,…))
}

/// 解析 ss -tunlp 或 netstat -tunlp 输出（按首行自动识别格式；
/// 采样包可能无表头——首列即 tcp/udp 时按 ss 数据行解析）。
pub fn parse_ports(text: &str) -> Vec<PortRow> {
    let trimmed = text.trim_start();
    let first_tok = trimmed.split_whitespace().next().unwrap_or("");
    if trimmed.starts_with("Netid") {
        parse_ss(trimmed)
    } else if trimmed.starts_with("Proto") {
        parse_netstat(trimmed)
    } else if matches!(first_tok, "tcp" | "tcp6" | "udp" | "udp6") {
        parse_ss(trimmed) // 无表头 ss 数据
    } else {
        Vec::new()
    }
}

/// ss 格式：Netid State Recv-Q Send-Q Local Address:Port Peer Address:Port Process
/// （表头可缺省：首行以 "Netid" 开头才跳过）
fn parse_ss(text: &str) -> Vec<PortRow> {
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        if i == 0 && line.trim_start().starts_with("Netid") {
            continue; // 表头
        }
        // ss 的 Process 列可含空格（users:(("x",pid=1,fd=2)) 无空格，但保险按前 6 列切）
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 6 {
            continue;
        }
        out.push(PortRow {
            proto: f[0].to_string(),
            local: f[4].to_string(),
            state: f[1].to_string(),
            process: f[6..].join(" "),
        });
    }
    out
}

/// netstat 格式：Proto Recv-Q Send-Q Local Address Foreign Address [State] PID/Program
/// TCP 行 7 列（有 State）；UDP 行 6 列（无 State → ""）。
fn parse_netstat(text: &str) -> Vec<PortRow> {
    let mut out = Vec::new();
    for line in text.lines().skip(1) {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 6 {
            continue;
        }
        let (state, process) = if f.len() >= 7 {
            (f[5].to_string(), f[6..].join(" "))
        } else {
            (String::new(), f[5].to_string())
        };
        out.push(PortRow {
            proto: f[0].to_string(),
            local: f[3].to_string(),
            state,
            process,
        });
    }
    out
}

/// 一次采样包的解析结果（原始累计值，未差分）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RawSample {
    pub cpu: Option<CpuCounters>,
    pub mem: Option<MemInfo>,
    pub net: Vec<NicCounters>,
    pub df: Vec<DiskUsage>,
    pub load: Option<LoadAvg>,
    pub uptime_secs: Option<f64>,
    pub procs: Vec<ProcRow>,
    pub ports: Vec<PortRow>,
    pub gpu: Option<GpuInfo>,
}

/// GPU 瞬时指标（m06703 侧栏新增）：sysfs（amdgpu/intel gpu_busy_percent、
/// mem_info_vram_*）优先，nvidia-smi 回退补齐；无 GPU 信息时为 None。
/// 注意：sysfs 的 mem_info_vram_* 单位是字节，入库统一换算为 KB。
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuInfo {
    /// GPU 利用率 %（0-100）。
    pub busy_percent: Option<f64>,
    /// 显存已用（KB）。
    pub vram_used_kb: Option<u64>,
    /// 显存总量（KB）。
    pub vram_total_kb: Option<u64>,
}

/// 差分后的前端展示指标（每采样周期一条）。
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SampleMetrics {
    pub ts_ms: i64,
    pub cpu_percent: Option<f64>,
    pub mem: Option<MemInfo>,
    pub mem_used_percent: Option<f64>,
    pub net_rates: Vec<NicRate>,
    pub disks: Vec<DiskUsage>,
    pub load: Option<LoadAvg>,
    pub uptime_secs: Option<f64>,
    pub procs: Vec<ProcRow>,
    pub ports: Vec<PortRow>,
    pub gpu: Option<GpuInfo>,
}

/// 解析 §3.4 采样包输出（==TAG== 分节）。缺节不报错（降级为 None/空）。
pub fn parse_sample(raw: &str) -> RawSample {
    let mut s = RawSample::default();
    let mut sections: Vec<(&str, String)> = Vec::new();
    let mut cur_tag: Option<&str> = None;
    let mut cur_buf = String::new();
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("==") {
            if let Some((tag, _)) = rest.split_once("==") {
                if let Some(t) = cur_tag.take() {
                    sections.push((t, std::mem::take(&mut cur_buf)));
                }
                cur_tag = Some(tag);
                continue;
            }
        }
        if cur_tag.is_some() {
            cur_buf.push_str(line);
            cur_buf.push('\n');
        }
    }
    if let Some(t) = cur_tag {
        sections.push((t, cur_buf));
    }
    for (tag, body) in sections {
        match tag {
            "STAT" => {
                s.cpu = body.lines().next().and_then(parse_cpu_stat);
            }
            "MEM" => s.mem = parse_meminfo(&body),
            "NET" => s.net = parse_net_dev(&body),
            "DF" => s.df = parse_df(&body),
            "LOAD" => s.load = parse_loadavg(&body),
            "UP" => s.uptime_secs = parse_uptime_secs(&body),
            "PS" => s.procs = parse_ps(&body),
            "PORT" => s.ports = parse_ports(&body),
            "GPU" => s.gpu = parse_gpu(&body),
            _ => {}
        }
    }
    s
}

/// 解析 ==GPU== 节：sysfs 的 BUSY=/VRAM_USED=/VRAM_TOTAL=（KB）优先；
/// nvidia-smi 逗号行（util%,used MiB,total MiB）仅补缺失项（MiB→KB ×1024）。
fn parse_gpu(body: &str) -> Option<GpuInfo> {
    let mut g = GpuInfo::default();
    let mut got = false;
    for line in body.lines() {
        let t = line.trim();
        if let Some(v) = t.strip_prefix("BUSY=") {
            if let Ok(x) = v.trim().parse::<f64>() {
                g.busy_percent = Some(x);
                got = true;
            }
        } else if let Some(v) = t.strip_prefix("VRAM_USED=") {
            if let Ok(x) = v.trim().parse::<u64>() {
                // sysfs mem_info_vram_used 单位是字节 → KB
                g.vram_used_kb = Some(x / 1024);
                got = true;
            }
        } else if let Some(v) = t.strip_prefix("VRAM_TOTAL=") {
            if let Ok(x) = v.trim().parse::<u64>() {
                // sysfs mem_info_vram_total 单位是字节 → KB
                g.vram_total_kb = Some(x / 1024);
                got = true;
            }
        } else if t.matches(',').count() == 2 && t.split(',').all(|p| p.parse::<u64>().is_ok()) {
            let mut it = t.split(',');
            if let (Some(a), Some(b), Some(c)) = (it.next(), it.next(), it.next()) {
                if let (Ok(busy), Ok(used), Ok(total)) =
                    (a.parse::<f64>(), b.parse::<u64>(), c.parse::<u64>())
                {
                    if g.busy_percent.is_none() {
                        g.busy_percent = Some(busy);
                    }
                    if g.vram_used_kb.is_none() {
                        g.vram_used_kb = Some(used * 1024);
                    }
                    if g.vram_total_kb.is_none() {
                        g.vram_total_kb = Some(total * 1024);
                    }
                    got = true;
                }
            }
        }
    }
    if got { Some(g) } else { None }
}

/// 解析 /proc/stat 首行：`cpu  user nice system idle iowait irq softirq steal [guest guest_nice]`。
pub fn parse_cpu_stat(line: &str) -> Option<CpuCounters> {
    let mut it = line.split_whitespace();
    if it.next()? != "cpu" {
        return None; // 只取聚合行（cpu0/cpu1… 为单核）
    }
    let mut n = || it.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    Some(CpuCounters {
        user: n(),
        nice: n(),
        system: n(),
        idle: n(),
        iowait: n(),
        irq: n(),
        softirq: n(),
        steal: n(),
    })
}

/// 差分计算：prev（上一原始样本，首样本为 None）→ cur 的前端指标。
/// CPU/网卡为差分速率；其余为瞬时值。dt 由调用方按 ts 差传入（秒）。
pub fn diff_metrics(prev: Option<&RawSample>, cur: &RawSample, ts_ms: i64, dt_secs: f64) -> SampleMetrics {
    let cpu_percent = match (prev.map(|p| &p.cpu), cur.cpu.as_ref()) {
        (Some(Some(p)), Some(c)) => cpu_rate(p, c),
        _ => None, // 首样本无基线
    };
    let net_rates = match prev {
        Some(p) => nic_rates(&p.net, &cur.net, dt_secs),
        None => Vec::new(),
    };
    SampleMetrics {
        ts_ms,
        cpu_percent,
        mem: cur.mem.clone(),
        mem_used_percent: cur.mem.as_ref().map(|m| m.used_percent()),
        net_rates,
        disks: cur.df.clone(),
        load: cur.load.clone(),
        uptime_secs: cur.uptime_secs,
        procs: cur.procs.clone(),
        ports: cur.ports.clone(),
        gpu: cur.gpu.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- fixture：/proc/stat ----
    const STAT_V1: &str = "cpu  358234 1205 45231 8912345 6231 0 4123 0 0 0";
    const STAT_V2: &str = "cpu  359234 1205 45331 8912945 6231 0 4123 100 0 0";

    #[test]
    fn cpu_stat_parse_full() {
        let c = parse_cpu_stat(STAT_V1).unwrap();
        assert_eq!(
            c,
            CpuCounters {
                user: 358234,
                nice: 1205,
                system: 45231,
                idle: 8912345,
                iowait: 6231,
                irq: 0,
                softirq: 4123,
                steal: 0,
            }
        );
        assert_eq!(c.total(), 358234 + 1205 + 45231 + 8912345 + 6231 + 4123);
    }

    #[test]
    fn cpu_stat_parse_short_no_steal() {
        // 老内核只有 7 列（无 steal）：steal 缺省 0
        let c = parse_cpu_stat("cpu 100 20 30 400 50 60 70").unwrap();
        assert_eq!((c.user, c.softirq, c.steal), (100, 70, 0));
    }

    #[test]
    fn cpu_rate_diff() {
        let a = parse_cpu_stat(STAT_V1).unwrap();
        let b = parse_cpu_stat(STAT_V2).unwrap();
        let r = cpu_rate(&a, &b).unwrap();
        // busy 增量 = 1000(user)+100(system)+100(steal) = 1200；total 增量 = 1200+600(idle) = 1800
        assert!((r - 1200.0 / 1800.0 * 100.0).abs() < 1e-9);
    }

    #[test]
    fn cpu_rate_counter_reset_none() {
        let a = parse_cpu_stat(STAT_V2).unwrap();
        let b = parse_cpu_stat(STAT_V1).unwrap();
        assert!(cpu_rate(&a, &b).is_none()); // 回绕 → None
    }

    // ---- fixture：meminfo ----
    const MEMINFO: &str = "MemTotal:       16316480 kB\nMemFree:         1234567 kB\nMemAvailable:    8123456 kB\nBuffers:          500000 kB\nSwapTotal:       2097148 kB\nSwapFree:        1097148 kB\n";

    #[test]
    fn meminfo_parse() {
        let m = parse_meminfo(MEMINFO).unwrap();
        assert_eq!(m.total_kb, 16316480);
        assert_eq!(m.available_kb, 8123456);
        assert_eq!(m.swap_total_kb, 2097148);
        assert_eq!(m.swap_free_kb, 1097148);
        assert_eq!(m.used_kb(), 16316480 - 8123456);
        assert!((m.used_percent() - 50.21).abs() < 0.1);
    }

    #[test]
    fn meminfo_no_available_old_kernel() {
        // 老内核无 MemAvailable：仍应解析（total 存在）
        let m = parse_meminfo("MemTotal:       4096000 kB\nMemFree:         100000 kB\n").unwrap();
        assert_eq!(m.total_kb, 4096000);
        assert_eq!(m.available_kb, 0);
    }

    // ---- fixture：/proc/net/dev ----
    const NETDEV: &str = "Inter-|   Receive                                                |  Transmit\n face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed\n    lo: 1234567    8901    0    0    0     0          0         0  1234567    8901    0    0    0     0       0          0\n  eth0: 98765432 123456    0    0    0     0          0         0  45678901  65432    0    0    0     0       0          0\n";

    #[test]
    fn netdev_parse_skips_header() {
        let n = parse_net_dev(NETDEV);
        assert_eq!(n.len(), 2);
        assert_eq!(n[0].iface, "lo");
        assert_eq!(n[0].rx_bytes, 1234567);
        assert_eq!(n[1].iface, "eth0");
        assert_eq!(n[1].rx_bytes, 98765432);
        assert_eq!(n[1].tx_bytes, 45678901);
    }

    #[test]
    fn nic_rates_diff_by_iface() {
        let prev = parse_net_dev(NETDEV);
        let cur_text = NETDEV.replace("98765432", "99765432").replace("45678901", "46678901");
        let cur = parse_net_dev(&cur_text);
        let rates = nic_rates(&prev, &cur, 2.0);
        let eth = rates.iter().find(|r| r.iface == "eth0").unwrap();
        assert!((eth.rx_bps - 500000.0).abs() < 1e-6); // 1000000 bytes / 2s = 500000 B/s
        assert!((eth.tx_bps - 500000.0).abs() < 1e-6); // 1000000 / 2s
        let lo = rates.iter().find(|r| r.iface == "lo").unwrap();
        assert_eq!(lo.rx_bps, 0.0);
    }

    // ---- fixture：df -P ----
    const DF: &str = "Filesystem     1024-blocks    Used Available Capacity Mounted on\n/dev/disk1s1    488265184 12345678 200000000      6%   /\n/dev/disk1s5     114266  123456 200000     39%   /System/Volumes/VM\n";

    #[test]
    fn df_parse() {
        let d = parse_df(DF);
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].filesystem, "/dev/disk1s1");
        assert_eq!(d[0].mount, "/");
        assert_eq!(d[0].percent, 6);
        assert_eq!(d[1].mount, "/System/Volumes/VM");
    }

    // ---- fixture：loadavg / uptime ----
    #[test]
    fn loadavg_parse() {
        let l = parse_loadavg("0.52 0.58 0.60 2/345 6789\n").unwrap();
        assert!((l.l1 - 0.52).abs() < 1e-9);
        assert_eq!(l.running, 2);
        assert_eq!(l.total, 345);
    }

    #[test]
    fn uptime_parse_variants() {
        // "up 2:34" = 2 小时 34 分 = 9240s
        assert!((parse_uptime_secs(" 3:23pm  up 2:34,  1 user,  load average: 0.00, 0.01, 0.05").unwrap() - 9240.0).abs() < 1e-6);
        assert!((parse_uptime_secs(" 10:00am  up 1 day,  2:30,  2 users,  load average: 0.5, 0.5, 0.5").unwrap() - 95400.0).abs() < 1e-6);
        assert!((parse_uptime_secs(" 10:00am  up 12 days,  3:45,  2 users,  load average: 0.5, 0.5, 0.5").unwrap() - (12.0 * 86400.0 + 3.0 * 3600.0 + 45.0 * 60.0)).abs() < 1e-6);
        assert!(parse_uptime_secs("no uptime here").is_none());
    }

    // ---- fixture：ps（标准 + busybox 回退）----
    const PS_STD: &str = "    PID %CPU %MEM    RSS COMMAND\n   123  5.2  1.1 123456 /usr/sbin/mysqld\n   456  1.0  0.5  54321 nginx: worker process\n";

    #[test]
    fn ps_parse_standard() {
        let p = parse_ps(PS_STD);
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].pid, 123);
        assert!((p[0].cpu.unwrap() - 5.2).abs() < 1e-9);
        assert_eq!(p[0].rss_kb, Some(123456));
        assert_eq!(p[0].command, "/usr/sbin/mysqld");
        assert_eq!(p[1].command, "nginx: worker process"); // 含空格命令完整保留
    }

    #[test]
    fn ps_parse_busybox_fallback() {
        // busybox ps：PID USER VSZ STAT COMMAND（无 %CPU/%MEM → None）
        let bb = "PID USER VSZ STAT COMMAND\n  1 root  1668 S init [5]\n 22 root  4392 S /usr/sbin/sshd -D\n";
        let p = parse_ps(bb);
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].pid, 1);
        assert_eq!(p[0].command, "init [5]");
        assert!(p[0].cpu.is_none());
        assert_eq!(p[1].rss_kb, Some(4392)); // vsz 列被映射为 rss（回退链）
    }

    // ---- fixture：端口（ss + netstat 回退）----
    const SS_OUT: &str = "Netid State  Recv-Q Send-Q Local Address:Port  Peer Address:Port Process\nudp   UNCONN 0      0      0.0.0.0:68                   0.0.0.0:*    users:((\"dhclient\",pid=521,fd=12))\ntcp   LISTEN 0      128    0.0.0.0:22                  0.0.0.0:*    users:((\"sshd\",pid=890,fd=3))\n";

    #[test]
    fn ports_parse_ss() {
        let p = parse_ports(SS_OUT);
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].proto, "udp");
        assert_eq!(p[0].local, "0.0.0.0:68");
        assert_eq!(p[0].state, "UNCONN");
        assert!(p[0].process.contains("dhclient"));
        assert_eq!(p[1].local, "0.0.0.0:22");
    }

    #[test]
    fn ports_parse_netstat_fallback() {
        let ns = "Proto Recv-Q Send-Q Local Address           Foreign Address         State       PID/Program name\ntcp        0      0 0.0.0.0:22              0.0.0.0:*               LISTEN      890/sshd\nudp        0      0 0.0.0.0:68              0.0.0.0:*                           521/dhclient\n";
        let p = parse_ports(ns);
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].proto, "tcp");
        assert_eq!(p[0].state, "LISTEN");
        assert_eq!(p[0].process, "890/sshd");
        assert_eq!(p[1].state, ""); // UDP 无状态列
        assert_eq!(p[1].process, "521/dhclient");
    }

    // ---- 采样包整体解析 ----
    const FULL_PACK: &str = "==STAT==\ncpu  358234 1205 45231 8912345 6231 0 4123 0 0 0\n==MEM==\nMemTotal:       16316480 kB\nMemAvailable:    8123456 kB\nSwapTotal:       2097148 kB\nSwapFree:        1097148 kB\n==NET==\n    lo: 1234567    8901    0    0    0     0          0         0  1234567    8901    0    0    0     0       0          0\n==DF==\nFilesystem     1024-blocks    Used Available Capacity Mounted on\n/dev/disk1s1    488265184 12345678 200000000      6%   /\n==UP==\n 10:00am  up 12 days,  3:45,  2 users,  load average: 0.52, 0.58, 0.60\n==LOAD==\n0.52 0.58 0.60 2/345 6789\n==PS==\n    PID %CPU %MEM    RSS COMMAND\n   123  5.2  1.1 123456 /usr/sbin/mysqld\n==PORT==\ntcp   LISTEN 0      128    0.0.0.0:22                  0.0.0.0:*    users:((\"sshd\",pid=890,fd=3))\n";

    #[test]
    fn parse_sample_full_pack() {
        let s = parse_sample(FULL_PACK);
        assert!(s.cpu.is_some());
        assert!(s.mem.is_some());
        assert_eq!(s.net.len(), 1);
        assert_eq!(s.df.len(), 1);
        assert!(s.load.is_some());
        assert!(s.uptime_secs.is_some());
        assert_eq!(s.procs.len(), 1);
        assert_eq!(s.ports.len(), 1);
    }

    #[test]
    fn parse_sample_missing_sections_degrade() {
        let s = parse_sample("==STAT==\ncpu 1 2 3 4 5 6 7 8\n");
        assert!(s.cpu.is_some());
        assert!(s.mem.is_none());
        assert!(s.net.is_empty());
        assert!(s.df.is_empty());
    }

    #[test]
    fn diff_metrics_first_sample_no_rates() {
        let cur = parse_sample(FULL_PACK);
        let m = diff_metrics(None, &cur, 1000, 3.0);
        assert!(m.cpu_percent.is_none()); // 首样本仅基线
        assert!(m.net_rates.is_empty());
        assert!(m.mem.is_some()); // 瞬时值照常
        assert_eq!(m.ts_ms, 1000);
    }

    #[test]
    fn diff_metrics_second_sample_has_rates() {
        let prev = parse_sample(FULL_PACK);
        // 与 cpu_rate_diff 同一组计数：busy+1200 / total+1800
        let cur_text = FULL_PACK.replace(
            "cpu  358234 1205 45231 8912345 6231 0 4123 0 0 0",
            "cpu  359234 1205 45331 8912945 6231 0 4123 100 0 0",
        );
        let cur = parse_sample(&cur_text);
        let m = diff_metrics(Some(&prev), &cur, 4000, 3.0);
        assert!(m.cpu_percent.is_some());
        assert!((m.cpu_percent.unwrap() - 1200.0 / 1800.0 * 100.0).abs() < 1e-9);
    }

    /// m06703：GPU 节解析（sysfs 优先、nvidia-smi 回退、缺节 None）。
    #[test]
    fn parses_gpu_section() {
        // sysfs 值为字节：1 GiB = 1073741824 B，8 GiB = 8589934592 B
        let s = parse_sample("==GPU==\nBUSY=37\nVRAM_USED=1073741824\nVRAM_TOTAL=8589934592\n");
        let g = s.gpu.expect("sysfs gpu");
        assert_eq!(g.busy_percent, Some(37.0));
        assert_eq!(g.vram_used_kb, Some(1048576));
        assert_eq!(g.vram_total_kb, Some(8388608));
        let n = parse_sample("==GPU==\n41,1234,8192\n").gpu.expect("nvidia gpu");
        assert_eq!(n.busy_percent, Some(41.0));
        assert_eq!(n.vram_used_kb, Some(1234 * 1024));
        assert_eq!(n.vram_total_kb, Some(8192 * 1024));
        assert!(parse_sample("==STAT==\ncpu 1 2 3 4\n").gpu.is_none());
        // diff 透传
        let raw = parse_sample("==GPU==\nBUSY=10\n");
        let m = diff_metrics(None, &raw, 1000, 3.0);
        assert_eq!(m.gpu.as_ref().and_then(|g| g.busy_percent), Some(10.0));
    }
}

//! agentless 监控（P3 实现，PLAN §3.4）：
//! - `parser`：合并采样包（==TAG== 分节）解析 + 差分计算；
//! - `ring`：每指标环形缓冲（1200 点 ≈ 1 小时@3s）；
//! - `sampler`：数据连接上的定时 exec 采样调度 + `MonitorEvent` 推送。

pub mod parser;
pub mod ring;
pub mod sampler;
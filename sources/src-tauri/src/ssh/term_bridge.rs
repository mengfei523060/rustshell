//! shell 通道 ↔ Channel<TermEvent> 桥（P1 实现，PLAN §3.1）：PTY 请求（xterm-256color + 初始尺寸）、
//! UTF-8 carry buffer、32KB/16ms 限频聚合。

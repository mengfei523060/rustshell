//! ping 子进程（P3 实现，PLAN §3.5）：跨平台参数（-c/-n、-t/-w）+ RTT/丢包解析
//! （兼容中文 Windows「时间=xxms」，按数字+ms 匹配）。

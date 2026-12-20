//! 环形缓冲（P3.3，PLAN §3.4「存储与推送」）：每指标固定容量
//! （默认 1200 点 ≈ 1 小时@3s），满后覆盖最旧点，供图表回放与
//! 面板重开时的历史快照。
//!
//! 内部可变（`Mutex<VecDeque>`）：采样 task 与 IPC 命令共享 `Arc<Ring<T>>`，
//! 无锁跨 await（锁仅在 push/snapshot 的同步段内短暂持有）。

use std::collections::VecDeque;
use std::sync::Mutex;

/// 固定容量环形缓冲：push 满时丢弃最旧元素；snapshot 按时间序
/// （旧 → 新）克隆输出。容量下限 1（cap=0 视为 1，避免丢弃全部点）。
#[derive(Debug)]
pub struct Ring<T> {
    buf: Mutex<VecDeque<T>>,
    cap: usize,
}

impl<T: Clone> Ring<T> {
    pub fn new(cap: usize) -> Self {
        Ring {
            buf: Mutex::new(VecDeque::with_capacity(cap.max(1))),
            cap: cap.max(1),
        }
    }

    // 以下访问器供 P3.4 面板/历史回放与单测使用，采样主循环暂未全部用到。
    #[allow(dead_code)]
    pub fn capacity(&self) -> usize {
        self.cap
    }

    /// 追加一个点；缓冲已满时先弹出最旧点。
    pub fn push(&self, value: T) {
        let mut buf = self.buf.lock().unwrap_or_else(|e| e.into_inner());
        if buf.len() == self.cap {
            buf.pop_front();
        }
        buf.push_back(value);
    }

    #[allow(dead_code)]
    pub fn len(&self) -> usize {
        self.buf.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// 时间序快照（旧 → 新）。
    pub fn snapshot(&self) -> Vec<T> {
        self.buf.lock().unwrap_or_else(|e| e.into_inner()).iter().cloned().collect()
    }

    /// 最新 N 个点（时间序）；N ≥ len 时等价 snapshot。
    #[allow(dead_code)]
    pub fn tail(&self, n: usize) -> Vec<T> {
        let buf = self.buf.lock().unwrap_or_else(|e| e.into_inner());
        let n = n.min(buf.len());
        buf.iter().skip(buf.len() - n).cloned().collect()
    }

    pub fn clear(&self) {
        self.buf.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_under_capacity_keeps_all() {
        let r = Ring::new(3);
        r.push(1);
        r.push(2);
        assert_eq!(r.snapshot(), vec![1, 2]);
        assert_eq!(r.len(), 2);
    }

    #[test]
    fn push_over_capacity_drops_oldest() {
        let r = Ring::new(3);
        for i in 1..=5 {
            r.push(i);
        }
        assert_eq!(r.len(), 3);
        assert_eq!(r.snapshot(), vec![3, 4, 5]);
    }

    #[test]
    fn snapshot_is_chronological() {
        let r = Ring::new(10);
        for i in 0..10 {
            r.push(i * 10);
        }
        assert_eq!(r.snapshot(), (0..10).map(|i| i * 10).collect::<Vec<_>>());
    }

    #[test]
    fn tail_returns_last_n() {
        let r = Ring::new(5);
        for i in 1..=5 {
            r.push(i);
        }
        assert_eq!(r.tail(2), vec![4, 5]);
        assert_eq!(r.tail(99), vec![1, 2, 3, 4, 5]);
        assert_eq!(r.tail(0), Vec::<i32>::new());
    }

    #[test]
    fn clear_resets_but_keeps_capacity() {
        let r = Ring::new(4);
        r.push(1);
        r.clear();
        assert!(r.is_empty());
        assert_eq!(r.capacity(), 4);
        r.push(9);
        assert_eq!(r.snapshot(), vec![9]);
    }

    #[test]
    fn zero_capacity_treated_as_one() {
        let r = Ring::new(0);
        assert_eq!(r.capacity(), 1);
        r.push(1);
        r.push(2);
        assert_eq!(r.snapshot(), vec![2]);
    }
}
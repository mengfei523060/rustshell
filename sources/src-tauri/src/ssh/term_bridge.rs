//! term_bridge（PLAN §2.5）：SSH 通道 ↔ xterm.js 桥接层。
//!
//! - `read_loop`：从通道读数据 → UTF-8 carry（跨 chunk 多字节码点不产生乱码）
//!   → 聚合（10ms 或 4KB 先到者）→ 有界队列（64）背压 → `SessionEvent::Output`。
//! - `control_loop`：前端控制消息（stdin / resize / close）按序应用到通道写端。
//! - 本模块不依赖 russh：通道写端经 `ChannelWriter` trait 注入，便于单测。

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::mpsc;
use tokio::io::AsyncReadExt;

use super::events::SessionEvent;

/// 聚合窗口（毫秒）：PLAN §2.5 建议 10ms。
pub const COALESCE_WINDOW_MS: u64 = 10;
/// 聚合字节阈值：累积超过该值立即下发，避免大输出被窗口拖住。
pub const COALESCE_BYTES: usize = 4096;
/// 有界输出队列容量（PLAN §2.5：64，背压点）。
pub const QUEUE_CAPACITY: usize = 64;
/// 控制队列容量：前端输入突发时提供背压。
pub const CONTROL_QUEUE_CAPACITY: usize = 64;
/// UTF-8 carry 上限：一个码点最多 4 字节，留余量；超限判定损坏数据。
pub const MAX_CARRY_BYTES: usize = 8;

/// 前端 → 后端控制消息（经 Tauri 事件进入，由 SessionManager 按会话路由）。
#[derive(Debug, Clone)]
pub enum ControlMessage {
    /// 用户输入（原样写入通道 stdin）。
    Stdin(Vec<u8>),
    /// 窗口尺寸变化（cols/rows 为字符格，pix 为像素，0 表示不提供）。
    Resize {
        cols: u32,
        rows: u32,
        pix_w: u32,
        pix_h: u32,
    },
    /// 终端关闭。
    Close,
}

/// 按首字节判定 UTF-8 序列总长；None = 非法起始字节。
/// 注意：0xC0/0xC1（过度编码）与 0xF5–0xF7（越界）都是非法首字节。
fn seq_len(b: u8) -> Option<usize> {
    match b {
        0x00..=0x7F => Some(1),
        0xC2..=0xDF => Some(2),
        0xE0..=0xEF => Some(3),
        0xF0..=0xF4 => Some(4),
        _ => None,
    }
}

/// UTF-8 流式解码 carry：跨 chunk 的多字节码点不产生乱码。
#[derive(Default)]
pub struct Utf8Carry {
    carry: Vec<u8>,
}

impl Utf8Carry {
    pub fn new() -> Self {
        Self {
            carry: Vec::with_capacity(MAX_CARRY_BYTES),
        }
    }

    /// 喂入新数据，返回本次可安全下发的字符串（可能为空；不完整序列留在 carry）。
    pub fn push(&mut self, data: &[u8]) -> String {
        let mut out = String::with_capacity(data.len());
        self.carry.extend_from_slice(data);
        loop {
            if self.carry.is_empty() {
                break;
            }
            match std::str::from_utf8(&self.carry) {
                Ok(s) => {
                    out.push_str(s);
                    self.carry.clear();
                    break;
                }
                Err(e) => {
                    let valid = e.valid_up_to();
                    if valid > 0 {
                        // valid_up_to 保证是合法前缀
                        out.push_str(std::str::from_utf8(&self.carry[..valid]).unwrap_or(""));
                        self.carry.drain(..valid);
                        continue;
                    }
                    match seq_len(self.carry[0]) {
                        // 非法起始字节：替换字符兜底并前进
                        None => {
                            out.push('\u{FFFD}');
                            self.carry.drain(..1);
                        }
                        // 合法起始但数据未到齐：等待下一批
                        Some(n) if self.carry.len() < n => break,
                        // 声明长度与实际不符的坏序列：丢弃首字节重来
                        Some(_) => {
                            out.push('\u{FFFD}');
                            self.carry.drain(..1);
                        }
                    }
                }
            }
            if self.carry.len() >= MAX_CARRY_BYTES {
                // 异常兜底：carry 超限仍无完整码点，判定损坏
                out.push('\u{FFFD}');
                self.carry.clear();
                break;
            }
        }
        out
    }

    /// 流结束（EOF）时把残留 carry 以替换字符强制下发。
    pub fn flush(&mut self) -> String {
        if self.carry.is_empty() {
            return String::new();
        }
        let out = String::from_utf8_lossy(&self.carry).to_string();
        self.carry.clear();
        out
    }

    /// carry 中待消费的字节数（诊断/测试用）
    #[allow(dead_code)]
    pub fn pending(&self) -> usize {
        self.carry.len()
    }
}

/// 下发一批聚合数据：try_send + 短轮询（队列满即背压，暂停 SSH 读）。
/// 返回 true 表示已取消/接收端关闭，读循环应退出。
async fn flush_output(acc: &mut String, tx: &mpsc::Sender<SessionEvent>, cancel: &AtomicBool) -> bool {
    if acc.is_empty() {
        return false;
    }
    let data = std::mem::take(acc);
    loop {
        match tx.try_send(SessionEvent::Output { data: data.clone() }) {
            Ok(()) => return false,
            Err(mpsc::error::TrySendError::Full(_)) => {
                if cancel.load(Ordering::Acquire) {
                    *acc = data;
                    return true;
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            Err(mpsc::error::TrySendError::Closed(_)) => return true,
        }
    }
}

/// 读循环：通道 → carry → 聚合 → 有界队列。
///
/// `reader` 实现 `tokio::io::AsyncRead`（russh `ChannelReadHalf::make_reader()` 满足，
/// 其 poll_read 取消安全：未读部分保留在内部 buffer）；`cancel` 置位后尽快退出；
/// EOF/错误/取消后下发尾部数据（carry 以 lossy 兜底）。
pub async fn read_loop<R>(mut reader: R, tx: mpsc::Sender<SessionEvent>, cancel: Arc<AtomicBool>)
where
    R: tokio::io::AsyncRead + Unpin,
{
    let mut carry = Utf8Carry::new();
    let mut acc = String::with_capacity(COALESCE_BYTES);
    let mut buf = [0u8; 8192];
    let mut last_flush = tokio::time::Instant::now();
    let mut ticker = tokio::time::interval(Duration::from_millis(COALESCE_WINDOW_MS));
    let window = Duration::from_millis(COALESCE_WINDOW_MS);

    loop {
        // 稀疏输出也按窗口及时下发，不让前端等 EOF
        if !acc.is_empty() && last_flush.elapsed() >= window {
            if flush_output(&mut acc, &tx, &cancel).await {
                break;
            }
            last_flush = tokio::time::Instant::now();
        }
        tokio::select! {
            biased;
            _ = ticker.tick() => {
                if cancel.load(Ordering::Acquire) {
                    break;
                }
            }
            r = reader.read(&mut buf) => {
                match r {
                    Ok(0) | Err(_) => break, // EOF / 通道错误
                    Ok(n) => {
                        acc.push_str(&carry.push(&buf[..n]));
                        if acc.len() >= COALESCE_BYTES {
                            if flush_output(&mut acc, &tx, &cancel).await {
                                return;
                            }
                            last_flush = tokio::time::Instant::now();
                        }
                    }
                }
            }
        }
    }

    // 收尾：flush 残留 carry 与未下发聚合数据
    let tail = carry.flush();
    if !acc.is_empty() || !tail.is_empty() {
        let mut data = std::mem::take(&mut acc);
        data.push_str(&tail);
        let _ = tx.send(SessionEvent::Output { data }).await;
    }
}

/// 通道写端抽象：便于对 russh 通道与测试替身分别实现（返回装箱 future）。
pub trait ChannelWriter: Send {
    fn write_stdin(&mut self, data: Vec<u8>) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + '_>>;
    fn resize(&mut self, cols: u32, rows: u32, pix_w: u32, pix_h: u32) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + '_>>;
    fn close(&mut self) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + '_>>;
}

/// 控制循环：按序消费前端控制消息（stdin/resize/close），应用到通道写端。
/// 控制队列断开或收到 Close 后退出；期间周期检查 cancel。
pub async fn control_loop<W>(mut writer: W, mut rx: mpsc::Receiver<ControlMessage>, cancel: Arc<AtomicBool>)
where
    W: ChannelWriter,
{
    loop {
        tokio::select! {
            biased;
            _ = tokio::time::sleep(Duration::from_millis(100)) => {
                if cancel.load(Ordering::Acquire) {
                    break;
                }
            }
            msg = rx.recv() => {
                match msg {
                    Some(ControlMessage::Stdin(bytes)) => {
                        if !bytes.is_empty() {
                            if let Err(e) = writer.write_stdin(bytes).await {
                                tracing::warn!(error = %e, "term_bridge: stdin 写入失败");
                                break;
                            }
                        }
                    }
                    Some(ControlMessage::Resize { cols, rows, pix_w, pix_h }) => {
                        if let Err(e) = writer.resize(cols, rows, pix_w, pix_h).await {
                            tracing::warn!(error = %e, "term_bridge: resize 失败");
                        }
                    }
                    Some(ControlMessage::Close) | None => break,
                }
            }
        }
    }
    // 退出前尽力关闭通道
    let _ = writer.close().await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use tokio::io::AsyncWriteExt;

    #[test]
    fn carry_splits_multibyte_across_chunks() {
        let mut c = Utf8Carry::new();
        // "中" = E4 B8 AD，分三段喂入
        assert!(c.push(&[0xE4]).is_empty());
        assert_eq!(c.pending(), 1);
        assert!(c.push(&[0xB8]).is_empty());
        assert_eq!(c.push(&[0xAD]), "中");
        assert_eq!(c.pending(), 0);
    }

    #[test]
    fn carry_handles_invalid_and_truncated() {
        // 非法起始字节 0xF5（越界）/0xC0（过度编码）→ 替换字符兜底
        let mut c = Utf8Carry::new();
        let out = c.push(&[0xF5, b'A']);
        assert!(out.contains('\u{FFFD}'));
        assert!(out.contains('A'));
        let mut c3 = Utf8Carry::new();
        assert!(c3.push(&[0xC0, 0x80]).contains('\u{FFFD}'));
        let mut c4 = Utf8Carry::new();
        assert!(c4.push(&[0xF7, 0x80, 0x80, 0x80]).contains('\u{FFFD}'));
        // 截断的 3 字节序列：flush 时 lossy 兜底
        let mut c2 = Utf8Carry::new();
        assert!(c2.push(&[0xE4, 0xB8]).is_empty());
        assert!(!c2.flush().is_empty());
        assert_eq!(c2.pending(), 0);
    }

    #[tokio::test]
    async fn read_loop_coalesces_and_flashes_on_eof() {
        // 注入端写两块数据后关闭，读循环应聚合并下发
        let (mut a, b) = tokio::io::duplex(64 * 1024);
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, mut rx) = mpsc::channel::<SessionEvent>(QUEUE_CAPACITY);
        let writer_task = tokio::spawn(async move {
            let _ = a.write_all(b"hello ").await;
            let _ = a.write_all(b"world").await;
            let _ = a.shutdown().await; // EOF
        });
        read_loop(b, tx, cancel).await;
        writer_task.await.unwrap();
        let mut got = String::new();
        while let Ok(ev) = rx.try_recv() {
            if let SessionEvent::Output { data } = ev {
                got.push_str(&data);
            }
        }
        assert_eq!(got, "hello world");
    }

    #[tokio::test]
    async fn read_loop_preserves_multibyte_across_chunks() {
        // "你" = E4 BD A0 拆成两 chunk，carry 必须拼出完整字符
        let (mut a, b) = tokio::io::duplex(1024);
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, mut rx) = mpsc::channel::<SessionEvent>(QUEUE_CAPACITY);
        let writer_task = tokio::spawn(async move {
            let _ = a.write_all(&[0xE4, 0xBD]).await;
            tokio::time::sleep(Duration::from_millis(20)).await;
            let _ = a.write_all(&[0xA0, b'A']).await;
            let _ = a.shutdown().await;
        });
        read_loop(b, tx, cancel).await;
        writer_task.await.unwrap();
        let mut got = String::new();
        while let Ok(ev) = rx.try_recv() {
            if let SessionEvent::Output { data } = ev {
                got.push_str(&data);
            }
        }
        assert_eq!(got, "你A");
    }

    #[tokio::test]
    async fn read_loop_stops_on_cancel() {
        let (_a, b) = tokio::io::duplex(1024);
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, _rx) = mpsc::channel::<SessionEvent>(QUEUE_CAPACITY);
        cancel.store(true, Ordering::Release);
        // cancel 已置位：ticker 分支应尽快退出（不阻塞）
        tokio::time::timeout(Duration::from_millis(500), read_loop(b, tx, cancel))
            .await
            .expect("cancel 后读循环应退出");
    }

    struct MockWriter {
        log: Arc<Mutex<Vec<String>>>,
    }

    impl ChannelWriter for MockWriter {
        fn write_stdin(&mut self, data: Vec<u8>) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + '_>> {
            let log = self.log.clone();
            Box::pin(async move {
                log.lock().unwrap().push(format!("stdin:{}", String::from_utf8_lossy(&data)));
                Ok(())
            })
        }
        fn resize(&mut self, cols: u32, rows: u32, _pw: u32, _ph: u32) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + '_>> {
            let log = self.log.clone();
            Box::pin(async move {
                log.lock().unwrap().push(format!("resize:{}x{}", cols, rows));
                Ok(())
            })
        }
        fn close(&mut self) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + '_>> {
            let log = self.log.clone();
            Box::pin(async move {
                log.lock().unwrap().push("close".to_string());
                Ok(())
            })
        }
    }

    #[tokio::test]
    async fn control_loop_applies_messages_in_order() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let writer = MockWriter { log: log.clone() };
        let (tx, rx) = mpsc::channel::<ControlMessage>(CONTROL_QUEUE_CAPACITY);
        let cancel = Arc::new(AtomicBool::new(false));
        let c2 = cancel.clone();
        let h = tokio::spawn(async move { control_loop(writer, rx, c2).await });
        tx.try_send(ControlMessage::Stdin(b"ls\n".to_vec())).unwrap();
        tx.try_send(ControlMessage::Resize { cols: 120, rows: 40, pix_w: 0, pix_h: 0 }).unwrap();
        tx.try_send(ControlMessage::Close).unwrap();
        drop(tx);
        h.await.unwrap();
        let log = log.lock().unwrap();
        assert_eq!(&log[..3], &["stdin:ls\n".to_string(), "resize:120x40".to_string(), "close".to_string()]);
    }
}

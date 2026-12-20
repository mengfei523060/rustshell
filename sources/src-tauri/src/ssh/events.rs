//! 会话事件：russh 后台任务 → 前端（`rustshell://session/<id>`），
//! 以及前端按键 → 后台任务（`rustshell://stdin/<id>`）。
//!
//! 设计要点（PLAN §2.5）：
//! - 事件用结构化载荷（Output/Status/Exit），**不透明字符串**，前端按类型解码；
//! - 状态变化（Authenticating/Authenticated/Closed 等）由后端主动推送，
//!   前端不轮询；
//! - stdin 事件载荷就是原始字节，term_bridge 直接写入 SSH channel。

use serde::{Deserialize, Serialize};

/// 会话事件前缀（与前端 `src/lib/bridge.ts` 保持一致）。
pub const EVENT_PREFIX: &str = "rustshell://";

/// 后台任务 → 前端：终端输出 / 状态变化 / 退出。
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type")]
pub enum SessionEvent {
    /// PTY/终端输出（UTF-8 安全字符串，term_bridge 保证）。
    Output { data: String },
    /// 连接状态变化。
    Status { status: String },
    /// 远端退出（status = 退出码，若可得）。
    Exit { status: Option<i32> },
}

impl SessionEvent {
    /// 事件对应的 Tauri emit 事件名：`rustshell://session/<session_id>`。
    pub fn emit_name(session_id: &str) -> String {
        format!("{EVENT_PREFIX}session/{session_id}")
    }
}

/// 数据连接事件名（§2.1 第二连接，状态独立展示）：
/// `rustshell://data/<session_id>`。载荷复用 `SessionEvent::Status`。
pub fn data_event_name(session_id: &str) -> String {
    format!("{EVENT_PREFIX}data/{session_id}")
}

/// 前端 → 后台任务：终端输入（原始字节）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StdinEvent {
    /// 原始字节（xterm.js onBinary 转来的 Uint8Array）。
    pub data: Vec<u8>,
}

/// 终端输入事件的 Tauri listen 名：`rustshell://stdin/<session_id>`。
pub fn stdin_event_name(session_id: &str) -> String {
    format!("{EVENT_PREFIX}stdin/{session_id}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_names_follow_convention() {
        assert_eq!(
            SessionEvent::emit_name("abc123"),
            "rustshell://session/abc123"
        );
        assert_eq!(stdin_event_name("abc123"), "rustshell://stdin/abc123");
        assert_eq!(data_event_name("abc123"), "rustshell://data/abc123");
    }

    #[test]
    fn output_event_is_typed_payload() {
        let v = serde_json::to_value(SessionEvent::Output { data: "hello".into() }).unwrap();
        assert_eq!(v["type"], "Output");
        assert_eq!(v["data"], "hello");
        let v = serde_json::to_value(SessionEvent::Exit { status: Some(0) }).unwrap();
        assert_eq!(v["type"], "Exit");
        assert_eq!(v["status"], 0);
    }

    #[test]
    fn stdin_event_roundtrips_bytes() {
        let ev = StdinEvent { data: vec![0x03, 0x0D] }; // Ctrl-C + Enter
        let json = serde_json::to_string(&ev).unwrap();
        let back: StdinEvent = serde_json::from_str(&json).unwrap();
        assert_eq!(back.data, vec![0x03, 0x0D]);
    }
}

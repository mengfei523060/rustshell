//! 网络诊断命令（P3.5/P3.6，PLAN §2.5）：ping_start / ping_stop / traceroute_once。
//!
//! 推送走 `Channel<PingEvent>`（PLAN §2.5 契约）。ping_start 接受 sessionId
//! （自动解析 host）或直接 host 字符串；key = sessionId（无会话时 = host）。

use std::sync::Arc;

use tauri::{ipc::Channel, State};

use crate::netdiag::ping::{PingEvent, PingManager};
use crate::netdiag::trace::TraceResult;
use crate::store::Db;

/// 开始（或重启）某会话/主机的持续 ping。
///
/// - 传 `session_id`：从库中解析 host（会话不存在 → 错误）。
/// - 传 `host`（无 session_id）：直接 ping 该主机，key = host。
///
/// 每解析出一行 ping 输出即推一条 PingEvent（回包 rttMs=Some，超时 rttMs=None）。
#[tauri::command]
pub async fn ping_start(
    db: State<'_, Db>,
    pings: State<'_, Arc<PingManager>>,
    session_id: Option<String>,
    host: Option<String>,
    _interval_secs: Option<u64>,
    on_data: Channel<PingEvent>,
) -> Result<(), String> {
    let (key, target) = match session_id.filter(|s| !s.trim().is_empty()) {
        Some(sid) => {
            let session = db
                .get_session(&sid)
                .await
                .map_err(|e| format!("{e:#}"))?
                .ok_or_else(|| format!("会话不存在：{sid}"))?;
            (sid, session.host)
        }
        None => {
            let h = host
                .map(|h| h.trim().to_string())
                .filter(|h| !h.is_empty())
                .ok_or_else(|| "ping_start 需要 session_id 或 host 之一".to_string())?;
            (h.clone(), h)
        }
    };
    let mgr = Arc::clone(pings.inner());
    mgr.start(key, target, on_data).await
}

/// 停止某会话/主机的 ping（幂等）。
#[tauri::command]
pub fn ping_stop(pings: State<'_, Arc<PingManager>>, session_id: String) {
    let pings = Arc::clone(pings.inner());
    tauri::async_runtime::spawn(async move {
        pings.stop(&session_id).await;
    });
}

/// 单次路由追踪（P3.6，PLAN §3.5 traceroute_once）。
///
/// 优先 session_id（从库解析 host）；否则直接传 host。traceroute/tracert
/// 均不可用时返回 `unavailable: true`（非错误）。
#[tauri::command]
pub async fn traceroute_once(
    db: State<'_, Db>,
    session_id: Option<String>,
    host: Option<String>,
    max_hops: Option<u32>,
) -> Result<TraceResult, String> {
    let target = match session_id.filter(|s| !s.trim().is_empty()) {
        Some(sid) => {
            let session = db
                .get_session(&sid)
                .await
                .map_err(|e| format!("{e:#}"))?
                .ok_or_else(|| format!("会话不存在：{sid}"))?;
            session.host
        }
        None => host
            .map(|h| h.trim().to_string())
            .filter(|h| !h.is_empty())
            .ok_or_else(|| "traceroute_once 需要 session_id 或 host 之一".to_string())?,
    };
    crate::netdiag::trace::traceroute_once(&target, max_hops).await
}
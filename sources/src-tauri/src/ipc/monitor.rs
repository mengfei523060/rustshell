//! 监控命令（P3.1/P3.3，PLAN §2.5）：monitor_start / monitor_stop /
//! monitor_history / monitor_clear。
//!
//! 推送走 `Channel<MonitorEvent>`（PLAN §2.5 契约：onData 通道，每轮采样
//! 完成即推一条，不做中间冗余推送）。采样复用数据连接（manager.monitor_handle，
//! 懒建立）；环形缓冲保留在 Sampler，面板重开经 monitor_history 回放。

use std::sync::Arc;

use tauri::{ipc::Channel, State};

use crate::monitor::parser::SampleMetrics;
use crate::monitor::sampler::{MonitorEvent, Sampler};
use crate::ssh::manager::SessionManager;
use crate::store::Db;

/// 开始（或重启）某会话的监控采样。
///
/// 返回当前环形缓冲快照（面板重开/切换会话时立即渲染已有历史；
/// 首次启动为空，后续经 Channel 逐轮推送）。
#[tauri::command]
pub async fn monitor_start(
    db: State<'_, Db>,
    mgr: State<'_, SessionManager>,
    sampler: State<'_, Arc<Sampler>>,
    session_id: String,
    interval_ms: Option<u64>,
    on_data: Channel<MonitorEvent>,
) -> Result<Vec<SampleMetrics>, String> {
    let session = db
        .get_session(&session_id)
        .await
        .map_err(|e| format!("{e:#}"))?
        .ok_or_else(|| format!("会话不存在：{session_id}"))?;
    // 数据连接（懒建立；known_hosts 未确认时报 HOSTKEY 错误 → 前端引导重连终端）
    let handle = mgr
        .monitor_handle(&session)
        .await
        .map_err(|e| e.frontend_message())?;
    // Sampler 以 Arc 管理：task 持有自身 Arc 做退出自清理与降频计数
    let sampler_arc = Arc::clone(sampler.inner());
    sampler_arc.start(
        Arc::clone(&sampler_arc),
        &session_id,
        interval_ms,
        handle,
        on_data,
    );
    Ok(sampler_arc.history(&session_id))
}

/// 停止某会话的采样（幂等；标签页不可见时前端亦调用此命令暂停）。
#[tauri::command]
pub fn monitor_stop(sampler: State<'_, Arc<Sampler>>, session_id: String) {
    sampler.stop(&session_id);
}

/// 环形缓冲历史快照（旧 → 新）；面板重开/刷新时回放。
#[tauri::command]
pub fn monitor_history(
    sampler: State<'_, Arc<Sampler>>,
    session_id: String,
) -> Result<Vec<SampleMetrics>, String> {
    Ok(sampler.history(&session_id))
}

/// 清空某会话的采样历史（用户手动重置图表）。
#[tauri::command]
pub fn monitor_clear(sampler: State<'_, Arc<Sampler>>, session_id: String) {
    sampler.clear_history(&session_id);
}

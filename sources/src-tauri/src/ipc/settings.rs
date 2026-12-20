//! 设置与外观（P6.2/P6.3，PLAN §3.10/§5）：settings_get / settings_set /
//! settings_all。设置中心与主题系统共用 settings 键值表（k/v，ON CONFLICT 覆写）。
//!
//! 约定键（前端 stores/settings.ts 为唯一读写方）：
//! - `theme`：当前主题完整 JSON（含导入的自定义主题，自包含可移植）
//! - `terminal.fontSize` / `terminal.lineHeight` / `terminal.fontFamily`
//! - `monitor.intervalSec`：监控采样间隔（前端传给 monitor_start）
//! - `transfer.concurrency`：传输队列并发上限（启动时读取，改动重启生效）
//!
//! 凭据类命令（set_credential 等）在 ipc/credentials.rs（keyring，不入库）。

use std::collections::HashMap;

use tauri::State;

use crate::store::Db;

fn err(e: anyhow::Error) -> String {
    format!("{e:#}")
}

/// 读单个设置键（不存在 → Ok(None)）。
#[tauri::command]
pub async fn settings_get(db: State<'_, Db>, key: String) -> Result<Option<String>, String> {
    db.get_setting(&key).await.map_err(err)
}

/// 写单个设置键（存在即覆写）。
#[tauri::command]
pub async fn settings_set(
    db: State<'_, Db>,
    key: String,
    value: String,
) -> Result<(), String> {
    db.set_setting(&key, &value).await.map_err(err)
}

/// 全量设置键值（设置中心启动加载；k 升序）。
#[tauri::command]
pub async fn settings_all(db: State<'_, Db>) -> Result<HashMap<String, String>, String> {
    let rows = db.list_settings().await.map_err(err)?;
    Ok(rows.into_iter().collect())
}
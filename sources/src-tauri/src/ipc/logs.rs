//! IPC 命令：日志与排障（P6.8，PLAN §505-513）。
//!
//! - 日志本体由 P0 步 0.3 的 `tracing_appender::rolling::daily` 写入
//!   `app_log_dir()`（macOS: `~/Library/Logs/<bundle-id>/rustshell.log.YYYY-MM-DD`）；
//!   目录不可写时回退 stderr（无文件可导出，`export_logs` 会明确报错）。
//! - `export_logs`：把**最新一份**日志复制到用户选择的路径（一键导出不整目录打包）。

use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager};

/// 找到日志目录中最新的一份日志文件（按 mtime）。无日志文件（stderr 回退模式）→ None。
fn latest_log_file(dir: &Path) -> Option<PathBuf> {
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with("rustshell.log") {
            continue;
        }
        let path = entry.path();
        let mtime = entry.metadata().and_then(|m| m.modified()).ok();
        if let Some(mtime) = mtime {
            match &best {
                Some((best_mtime, _)) if *best_mtime >= mtime => {}
                _ => best = Some((mtime, path)),
            }
        }
    }
    best.map(|(_, p)| p)
}

/// 日志目录路径（前端展示用；目录不可用返回错误）。
#[tauri::command]
pub fn log_dir(app: AppHandle) -> Result<String, String> {
    let dir = app
        .path()
        .app_log_dir()
        .map_err(|e| format!("日志目录不可用：{e}"))?;
    Ok(dir.display().to_string())
}

/// 前端异常上报（ErrorBoundary / 全局捕获）→ 写同一份日志文件。
/// 黑屏静默故障治理：render 期异常等无 ErrorBoundary 时整树卸载、界面纯黑且无日志；
/// 上报后 rustshell.log 可取到完整堆栈。前端已截断 4000 字符。
#[tauri::command]
pub fn report_client_error(message: String) {
    tracing::error!(target: "rustshell::client", "前端异常：{message}");
}

/// 一键导出日志：把最新一份日志复制到 `save_path`（tauri-plugin-dialog 保存框选出的路径）。
/// 返回实际写出的路径。
#[tauri::command]
pub fn export_logs(app: AppHandle, save_path: String) -> Result<String, String> {
    let dir = app
        .path()
        .app_log_dir()
        .map_err(|e| format!("日志目录不可用：{e}"))?;
    let src = latest_log_file(&dir).ok_or_else(
        || "当前没有日志文件（日志目录不可写，运行日志走 stderr）。".to_string(),
    )?;
    let dst = Path::new(&save_path);
    // 覆盖写：fs::copy 对已存在目标直接截断覆盖
    std::fs::copy(&src, dst).map_err(|e| format!("日志导出失败：{e}"))?;
    tracing::info!(src = %src.display(), dst = %dst.display(), "日志已导出");
    Ok(dst.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latest_log_picks_newest_mtime() {
        let dir = std::env::temp_dir().join(format!("rustshell-logtest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // 两份日志 + 一个无关文件
        let old = dir.join("rustshell.log.2026-12-19");
        let new = dir.join("rustshell.log.2026-12-20");
        std::fs::write(&old, b"old").unwrap();
        std::fs::write(&new, b"new").unwrap();
        std::fs::write(dir.join("other.txt"), b"x").unwrap();
        // 显式制造 mtime 差（文件系统粒度可能相同，手动改旧文件时间不可移植——
        // 这里用写入顺序 + sleep 保证）
        std::thread::sleep(std::time::Duration::from_millis(50));
        std::fs::write(&new, b"newer").unwrap();

        let got = latest_log_file(&dir).unwrap();
        assert_eq!(got, new);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn latest_log_none_when_empty_or_missing() {
        let dir = std::env::temp_dir().join(format!("rustshell-logtest-empty-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(latest_log_file(&dir).is_none());
        // 目录不存在也不 panic
        assert!(latest_log_file(&dir.join("nope")).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

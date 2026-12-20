//! RustShell 后端入口：Tauri builder、命令注册、tracing 初始化。
//! 模块划分见 PLAN §2.3；IPC 契约见 PLAN §2.5。

mod creds;
mod error;
mod integration;
mod ipc;
mod monitor;
mod netdiag;
mod sftp;
mod ssh;
mod state;
mod store;
mod templates;

use tauri::Manager;

/// 应用信息（P0 步骤 0.4：IPC 往返测试，验证 invoke + serde 链路）
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    name: &'static str,
    version: &'static str,
    platform: &'static str,
    arch: &'static str,
}

#[tauri::command]
fn app_info() -> AppInfo {
    AppInfo {
        name: "RustShell",
        version: env!("CARGO_PKG_VERSION"),
        platform: std::env::consts::OS,
        arch: std::env::consts::ARCH,
    }
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            // P0 步骤 0.3：日志写应用数据目录（macOS: ~/Library/Application Support/<id>/logs）
            // 注意：tauri 2.x 的 app_log_dir() 返回 Result<PathBuf, tauri::Error>
            match app.path().app_log_dir() {
                Ok(log_dir) => {
                    let _ = std::fs::create_dir_all(&log_dir);
                    let file_appender = tracing_appender::rolling::daily(&log_dir, "rustshell.log");
                    tracing_subscriber::fmt()
                        .with_writer(file_appender)
                        .with_env_filter(
                            tracing_subscriber::EnvFilter::try_from_default_env()
                                .unwrap_or_else(|_| "rustshell=debug,info".into()),
                        )
                        .init();
                }
                Err(e) => eprintln!("日志目录不可用，回退到 stderr：{e}"),
            }
            tracing::info!(
                "RustShell v{} 启动（{}）",
                env!("CARGO_PKG_VERSION"),
                std::env::consts::OS
            );
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![app_info])
        .run(tauri::generate_context!())
        .expect("RustShell 运行失败");
}

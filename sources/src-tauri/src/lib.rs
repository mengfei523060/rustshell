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

use tauri::{Emitter, Manager, WindowEvent};

/// P6.12 关窗确认：前端确认「断开并退出」后解除关闭拦截
/// （on_window_event 拦截 CloseRequested；置位后窗口关闭放行）。
static FORCE_CLOSE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// P6.12 关窗确认（前端已确认断开并退出）：解除拦截并退出应用。
#[tauri::command]
fn confirm_close(app: tauri::AppHandle) {
    FORCE_CLOSE.store(true, std::sync::atomic::Ordering::Relaxed);
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.close();
    }
    app.exit(0);
}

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
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_notification::init())
        // P6.11 单实例强制：再次启动时不新开窗口，回调里拉起并聚焦已有主窗口
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.show();
                let _ = w.set_focus();
            }
        }))
        // P6.12 关窗行为：有活动连接 → 拦截并让前端确认（断开并退出）；
        // 无连接 → 最小化到托盘（隐藏窗口）而非销毁。
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                use std::sync::atomic::Ordering;
                if FORCE_CLOSE.load(Ordering::Relaxed) {
                    return;
                }
                api.prevent_close();
                let mgr = window.state::<crate::ssh::manager::SessionManager>();
                let active = mgr
                    .states_snapshot()
                    .values()
                    .filter(|s| {
                        matches!(
                            s,
                            crate::ssh::manager::ConnState::Connecting
                                | crate::ssh::manager::ConnState::Authenticated
                                | crate::ssh::manager::ConnState::Ready
                                | crate::ssh::manager::ConnState::Reconnecting { .. }
                        )
                    })
                    .count();
                if active > 0 {
                    let _ = window.emit("rustshell://close-request", active as u32);
                } else if let Some(w) = window.app_handle().get_webview_window("main") {
                    let _ = w.hide();
                }
            }
        })
        .setup(|app| {
            // P6.3：传输并发上限（从设置读取，见下方 db_result Ok 分支；
            // DB 不可用时保持默认 MAX_CONCURRENT）
            let mut transfer_concurrency = sftp::transfer::MAX_CONCURRENT;
            // P0 步骤 0.3：日志写应用日志目录（macOS: ~/Library/Logs/<id>/）
            // tauri 2.x 的 app_log_dir() 返回 Result；目录创建也可能失败（如沙箱限制）——
            // 任一步失败都回退 stderr，日志初始化绝不允许 panic 拖垮应用。
            let env_filter = tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "rustshell=debug,info".into());
            let log_dir = app
                .path()
                .app_log_dir()
                .map_err(|e| e.to_string())
                .and_then(|dir| {
                    std::fs::create_dir_all(&dir)
                        .map(|_| dir)
                        .map_err(|e| e.to_string())
                });
            match log_dir {
                Ok(dir) => {
                    // rolling::daily 在无法创建首个日志文件时会 panic（沙箱下 ~/Library 写被拒，
                    // 而目录已存在时 create_dir_all 仍返回 Ok）——先用探针文件验证可写性。
                    let probe = dir.join("rustshell.log.probe");
                    let writable = std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(&probe)
                        .is_ok();
                    let _ = std::fs::remove_file(&probe);
                    if writable {
                        let file_appender = tracing_appender::rolling::daily(&dir, "rustshell.log");
                        tracing_subscriber::fmt()
                            .with_writer(file_appender)
                            .with_env_filter(env_filter)
                            .init();
                    } else {
                        eprintln!("日志目录不可写（{}/…），回退到 stderr", dir.display());
                        tracing_subscriber::fmt().with_env_filter(env_filter).init();
                    }
                }
                Err(e) => {
                    eprintln!("日志目录不可用（{e}），回退到 stderr");
                    tracing_subscriber::fmt().with_env_filter(env_filter).init();
                }
            }
            tracing::info!(
                "RustShell v{} 启动（{}）",
                env!("CARGO_PKG_VERSION"),
                std::env::consts::OS
            );
            // P6.8 崩溃兜底：panic 时把位置与原因写入日志/stderr（尽力而为，
            //  subscriber 未就绪时 eprintln 仍可见）。不改变默认 panic 行为（仍 unwind/abort）。
            std::panic::set_hook(Box::new(|info| {
                let payload = info
                    .payload()
                    .downcast_ref::<&str>()
                    .copied()
                    .or_else(|| info.payload().downcast_ref::<String>().map(String::as_str))
                    .unwrap_or("未知 panic");
                let location = info
                    .location()
                    .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
                    .unwrap_or_else(|| "<未知位置>".to_string());
                eprintln!("[rustshell] PANIC {location}: {payload}");
                tracing::error!(target: "rustshell::panic", "PANIC {location}: {payload}");
            }));
            // P1.1：SQLite 状态。路径决策：RUSTSHELL_DATA_DIR 环境变量 > app_data_dir。
            // 初始化失败只记错误不阻塞启动（会话存储不可用，后续 IPC 再报错）。
            let db_result: anyhow::Result<store::Db> = (|| {
                let dir = match std::env::var("RUSTSHELL_DATA_DIR") {
                    Ok(d) if !d.is_empty() => std::path::PathBuf::from(d),
                    _ => app.path().app_data_dir()?,
                };
                store::Db::open(&dir.join("rustshell.db"))
            })();
            match db_result {
                Ok(db) => {
                    tracing::info!("SQLite 就绪");
                    // P6.3：传输并发设置（启动同步读取；设置中心改动后重启生效）
                    transfer_concurrency = db
                        .get_setting_sync("transfer.concurrency")
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(sftp::transfer::MAX_CONCURRENT);
                    app.manage(db);
                }
                Err(e) => tracing::error!("SQLite 初始化失败（会话存储不可用）：{e:#}"),
            }
            // P1.4：会话连接管理器（全局单例；即使 DB 初始化失败也可用，
            // 连接命令会在 DB 查询处正常报错）
            // P1.5：注入 AppHandle 供会话事件推送（rustshell://session/<id>）
            let mgr = ssh::manager::SessionManager::default();
            mgr.attach_app(app.handle().clone());
            app.manage(mgr);
            // P2.3：传输队列（Arc 共享给后台 worker；P6.3 并发上限读自设置）
            app.manage(std::sync::Arc::new(
                sftp::transfer::TransferManager::with_concurrency(transfer_concurrency.clamp(1, 10)),
            ));
            // P2.4：目录 LRU 缓存（TTL 60s，大目录二次进入秒开）
            app.manage(sftp::cache::DirCache::new());
            // P3.1：监控采样管理器（Arc 共享给采样 task 与 IPC 命令）
            app.manage(std::sync::Arc::new(monitor::sampler::Sampler::default()));
            // P3.5：ping 管理器（Arc 共享给 ping task 与 IPC 命令）
            app.manage(std::sync::Arc::new(netdiag::ping::PingManager::default()));

            // P6.12 系统托盘（macOS 菜单栏）：点击切换显隐；菜单提供显示 + 退出
            {
                use tauri::menu::{MenuBuilder, MenuItemBuilder};
                use tauri::tray::{TrayIconBuilder, TrayIconEvent};
                let show_item =
                    MenuItemBuilder::with_id("show-main", "显示主窗口").build(app)?;
                let quit_item = MenuItemBuilder::with_id("quit", "退出 RustShell").build(app)?;
                let menu = MenuBuilder::new(app)
                    .items(&[&show_item, &quit_item])
                    .build()?;
                let icon = app
                    .default_window_icon()
                    .cloned()
                    .unwrap_or_else(|| {
                        tauri::image::Image::from_bytes(include_bytes!("../icons/128x128.png"))
                            .expect("托盘图标加载失败")
                    });
                // macOS：模板图标（菜单栏单色自适应深浅模式）；其余平台常规图标
                let mut tray = TrayIconBuilder::new()
                    .tooltip("RustShell")
                    .menu(&menu);
                tray = if cfg!(target_os = "macos") {
                    tray.icon_templated(icon)
                } else {
                    tray.icon(icon)
                };
                let _tray = tray
                    .on_menu_event(|app, event| match event.id().as_ref() {
                        "show-main" => {
                            if let Some(w) = app.get_webview_window("main") {
                                let _ = w.show();
                                let _ = w.set_focus();
                            }
                        }
                        "quit" => app.exit(0),
                        _ => {}
                    })
                    .on_tray_icon_event(|tray, event| {
                        if let TrayIconEvent::Click { .. } = event {
                            let app = tray.app_handle();
                            if let Some(w) = app.get_webview_window("main") {
                                if w.is_visible().unwrap_or(false) {
                                    let _ = w.hide();
                                } else {
                                    let _ = w.show();
                                    let _ = w.set_focus();
                                }
                            }
                        }
                    })
                    .build(app)?;
            }

            // P6.17 中文主菜单栏：替换 Tauri 默认英文菜单（File/Edit/View/Window）。
            // 结构对齐默认菜单；预定义项用 text 参数给中文标题、动作保持原生
            //（复制/粘贴/最小化/退出等不受影响）；「新建会话」转事件给前端开连接对话框。
            {
                use tauri::menu::{
                    MenuBuilder, MenuItemBuilder, PredefinedMenuItem, SubmenuBuilder,
                };
                let pkg = app.package_info().name.clone();
                // 菜单栏设置入口：应用菜单「设置…」（⌘,），转事件给前端开设置中心。
                let settings_item = MenuItemBuilder::with_id("menu-settings", "设置…")
                    .accelerator("COMMAND+,")
                    .build(app)?;
                let app_menu = SubmenuBuilder::new(app, pkg.clone())
                    .item(&PredefinedMenuItem::about(app, Some("关于 RustShell"), None)?)
                    .separator()
                    .item(&settings_item)
                    .separator()
                    .item(&PredefinedMenuItem::services(app, Some("服务"))?)
                    .separator()
                    .item(&PredefinedMenuItem::hide(app, Some("隐藏 RustShell"))?)
                    .item(&PredefinedMenuItem::hide_others(app, Some("隐藏其他"))?)
                    .separator()
                    .item(&PredefinedMenuItem::quit(app, Some("退出 RustShell"))?)
                    .build()?;
                let file_menu = SubmenuBuilder::new(app, "文件")
                    .item(&MenuItemBuilder::with_id("menu-new-session", "新建会话").build(app)?)
                    .separator()
                    .item(&PredefinedMenuItem::close_window(app, Some("关闭窗口"))?)
                    .build()?;
                let edit_menu = SubmenuBuilder::new(app, "编辑")
                    .item(&PredefinedMenuItem::undo(app, Some("撤销"))?)
                    .item(&PredefinedMenuItem::redo(app, Some("重做"))?)
                    .separator()
                    .item(&PredefinedMenuItem::cut(app, Some("剪切"))?)
                    .item(&PredefinedMenuItem::copy(app, Some("复制"))?)
                    .item(&PredefinedMenuItem::paste(app, Some("粘贴"))?)
                    .item(&PredefinedMenuItem::select_all(app, Some("全选"))?)
                    .build()?;
                let view_menu = SubmenuBuilder::new(app, "视图")
                    .item(&PredefinedMenuItem::fullscreen(app, Some("全屏"))?)
                    .build()?;
                let window_menu = SubmenuBuilder::new(app, "窗口")
                    .item(&PredefinedMenuItem::minimize(app, Some("最小化"))?)
                    .item(&PredefinedMenuItem::maximize(app, Some("缩放"))?)
                    .build()?;
                let menu = MenuBuilder::new(app)
                    .items(&[&app_menu, &file_menu, &edit_menu, &view_menu, &window_menu])
                    .build()?;
                app.set_menu(menu)?;
                app.on_menu_event(|app, event| {
                    match event.id().as_ref() {
                        "menu-new-session" => {
                            if let Some(w) = app.get_webview_window("main") {
                                let _ = w.emit("rustshell://menu-new-session", ());
                            }
                        }
                        "menu-settings" => {
                            if let Some(w) = app.get_webview_window("main") {
                                let _ = w.emit("rustshell://menu-settings", ());
                            }
                        }
                        _ => {}
                    }
                });
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            app_info,
            // P6.12 关窗确认（有活动连接时前端确认后退出）
            confirm_close,
            // P1.2 会话树
            ipc::sessions::list_sessions,
            ipc::sessions::list_groups,
            ipc::sessions::save_session,
            ipc::sessions::delete_session,
            ipc::sessions::ssh_agent_list,
            ipc::sessions::reorder_sessions,
            ipc::sessions::save_group,
            ipc::sessions::delete_group,
            ipc::sessions::reorder_groups,
            // P1.3 凭据（钥匙串）
            ipc::credentials::set_credential,
            ipc::credentials::clear_credential,
            ipc::credentials::has_credential,
            // P6.1 代理凭据（钥匙串 `{id}:proxy`）
            ipc::sessions::set_proxy_credential,
            ipc::sessions::clear_proxy_credential,
            // P6.2/P6.3 设置与外观
            ipc::settings::settings_get,
            ipc::settings::settings_set,
            ipc::settings::settings_all,
            // P6.8 日志与排障
            ipc::logs::log_dir,
            ipc::logs::export_logs,
            ipc::logs::report_client_error,
            // P1.4 连接核心（PLAN §2.5）
            ipc::sessions::test_connection,
            ipc::sessions::connect_session,
            ipc::sessions::disconnect_session,
            ipc::sessions::reconnect_session,
            ipc::sessions::conn_states,
            ipc::sessions::confirm_host_key,
            ipc::sessions::reject_host_key,
            ipc::sessions::pending_host_key,
            // P1.5 终端（PLAN §2.5）
            ipc::terminal::term_open,
            ipc::terminal::term_write,
            ipc::terminal::session_state,
            ipc::terminal::term_resize,
            ipc::terminal::term_close,
            // P2.1 SFTP 数据连接（PLAN §2.1/§2.5）
            ipc::sftp::sftp_open,
            ipc::sftp::sftp_state,
            ipc::sftp::sftp_close,
            // P2.2 SFTP 文件操作（PLAN §2.5）
            ipc::sftp::sftp_list,
            ipc::sftp::sftp_cwd,
            ipc::sftp::sftp_stat,
            ipc::sftp::sftp_mkdir,
            ipc::sftp::sftp_remove,
            ipc::sftp::sftp_rename,
            // P2.3 传输队列（上传/下载/队列管理）
            ipc::transfer::sftp_download,
            ipc::transfer::sftp_upload,
            ipc::transfer::transfer_list,
            ipc::transfer::transfer_cancel,
            ipc::transfer::transfer_retry,
            ipc::transfer::transfer_pause,
            ipc::transfer::transfer_resume,
            // P5.2 打包传输（PLAN §3.6：tar.gz 单流，千文件目录提速）
            ipc::pack::pack_download,
            ipc::pack::pack_upload,
            // P2.6 目录跟随集成钩子（PLAN §2.5 install_integration + 卸载/状态扩展）
            ipc::integration::integration_install,
            ipc::integration::integration_uninstall,
            ipc::integration::integration_status,
            // P3.1/P3.3 监控采样（PLAN §2.5：Channel<MonitorEvent> 推送）
            ipc::monitor::monitor_start,
            ipc::monitor::monitor_stop,
            ipc::monitor::monitor_history,
            ipc::monitor::monitor_clear,
            // P3.5 网络诊断（PLAN §2.5：Channel<PingEvent> 推送）
            ipc::netdiag::ping_start,
            ipc::netdiag::ping_stop,
            ipc::netdiag::traceroute_once,
            // P4 命令系统（PLAN §2.5：模板/快捷命令 CRUD、批量执行、历史）
            ipc::commands::list_templates,
            ipc::commands::save_template,
            ipc::commands::delete_template,
            ipc::commands::list_quick,
            ipc::commands::save_quick,
            ipc::commands::delete_quick,
            ipc::commands::list_history,
            ipc::commands::add_history,
            ipc::commands::batch_exec,
            ipc::commands::run_template
        ])
        .build(tauri::generate_context!())
        .expect("RustShell 构建失败")
        .run(|handle, event| {
            // macOS Dock 重新激活（窗口隐藏到托盘后点 Dock）：恢复显示主窗口
            if let tauri::RunEvent::Reopen { .. } = event {
                if let Some(w) = handle.get_webview_window("main") {
                    let _ = w.show();
                    let _ = w.set_focus();
                }
            }
        });
}

//! IPC 命令：目录跟随集成钩子（P2.6，PLAN §2.5 `install_integration`）。
//!
//! PLAN 契约只列 install；`uninstall_integration` / `integration_status` 为
//! 卸载/状态查询扩展（前端「启用目录跟随」开关需要，偏差已记 PROGRESS.md）。

use tauri::State;

use crate::integration::{self, IntegrationInfo, ShellKind};
use crate::ipc::sftp::require_sftp;
use crate::ssh::manager::SessionManager;

/// 解析 shell 参数：None/""/"auto" → 自动探测；其余必须可识别。
fn parse_shell(shell: Option<&str>) -> Result<Option<ShellKind>, String> {
    match shell.map(str::trim) {
        None | Some("") | Some("auto") => Ok(None),
        Some(s) => ShellKind::parse(s)
            .map(Some)
            .ok_or_else(|| format!("[OTHER] 未知 shell：{s}（支持 bash/zsh/fish）")),
    }
}

/// 安装目录跟随钩子（幂等：已装则整块替换，不重复追加）。
#[tauri::command]
pub async fn integration_install(
    mgr: State<'_, SessionManager>,
    id: String,
    shell: Option<String>,
) -> Result<IntegrationInfo, String> {
    let shell = parse_shell(shell.as_deref())?;
    let sftp = require_sftp(&mgr, &id)?;
    let info = integration::install(&sftp, shell)
        .await
        .map_err(|e| e.frontend_message())?;
    // P6.5：安装成功后立即在当前终端生效——把 `source <rc>` 当作键入写入 PTY，
    // 否则已打开的 shell 要重新登录/手动 source 才发 OSC 7（「跟随没作用」的主因）。
    // 终端未打开时 push_stdin 返回 false，自然跳过（下次启动 shell 即生效）。
    let _ = mgr.push_stdin(&id, format!("source {}\n", info.path).into_bytes());
    Ok(info)
}

/// 卸载钩子（bash/zsh 移除标记块；fish 删除专用文件）。
#[tauri::command]
pub async fn integration_uninstall(
    mgr: State<'_, SessionManager>,
    id: String,
    shell: Option<String>,
) -> Result<IntegrationInfo, String> {
    let shell = parse_shell(shell.as_deref())?;
    let sftp = require_sftp(&mgr, &id)?;
    integration::uninstall(&sftp, shell)
        .await
        .map_err(|e| e.frontend_message())
}

/// 查询安装状态（探测 shell + 标记块检查；不改动远端）。
#[tauri::command]
pub async fn integration_status(
    mgr: State<'_, SessionManager>,
    id: String,
) -> Result<IntegrationInfo, String> {
    let sftp = require_sftp(&mgr, &id)?;
    integration::status(&sftp)
        .await
        .map_err(|e| e.frontend_message())
}
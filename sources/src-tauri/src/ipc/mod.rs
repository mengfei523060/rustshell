//! Tauri command 层（薄封装：参数校验 + 转发）。完整 IPC 契约见 PLAN §2.5。
//! P0 仅在 lib.rs 注册 app_info；下列命令文件按 P1–P6 逐步实现并注册。

pub mod commands;
pub mod credentials;
pub mod integration;
pub mod logs;
pub mod monitor;
pub mod netdiag;
pub mod pack;
pub mod sessions;
pub mod settings;
pub mod sftp;
pub mod terminal;
pub mod transfer;

//! SFTP 层（P2 实现）。
//!
//! §2.1 双连接模型：终端连接常驻（ssh/manager），数据连接（本层）懒建立，
//! 承载 SFTP 子系统 + 监控 exec + 打包传输；大流量不阻塞终端。
//! 数据连接与终端连接可独立重连/关闭。

pub mod ops;
pub mod cache;
pub mod pack;
pub mod transfer;

use russh::client::Handle;
use russh_sftp::client::SftpSession;

use crate::ssh::client::SshHandler;

/// 数据连接（§2.1 第二连接）：russh 连接句柄 + SFTP 协议会话。
///
/// `handle` 必须随 `SftpSession` 一起持有——drop 句柄即断开底层 SSH 连接；
/// `SftpSession` 内部持有 channel 的 AsyncRead/Write 流，channel 随
/// 会话事件循环存活。关闭顺序：先 drop `sftp`（关 SFTP 子系统通道），
/// 再 drop `handle`（优雅断开连接）。
///
/// `sftp` 以 `Arc` 共享：IPC 层取克隆句柄执行文件操作（并发安全，
/// 方法均为 `&self`），close 时 drop 克隆不影响在途操作。
/// `handle` 同样 `Arc` 共享（russh `Handle` 不可 Clone）：P3 监控采样
/// task 复用数据连接执行合并采样命令包（§2.1「数据连接承载 SFTP + 监控 exec」）。
pub struct DataConn {
    pub sftp: std::sync::Arc<SftpSession>,
    pub handle: std::sync::Arc<Handle<SshHandler>>,
}

impl DataConn {
    /// 主动关闭：先关 SFTP 通道（ChannelCloseOnDrop 语义），再断开连接。
    pub async fn close(self) {
        // drop(sftp) 在函数结束时发生；此处显式提前释放以尽快通知对端。
        drop(self.sftp);
        let _ = self
            .handle
            .disconnect(
                russh::Disconnect::ByApplication,
                "rustshell: data connection closed",
                "en",
            )
            .await;
    }
}

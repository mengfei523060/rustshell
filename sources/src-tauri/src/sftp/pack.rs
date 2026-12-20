//! 打包传输（P5.2，PLAN §3.6/§5.2）：远端打包下载 / 本地打包上传。
//!
//! 相比逐文件 SFTP 传输，打包传输把成百上千个小文件合并成**单条 tar.gz
//! 流**，消除逐文件往返——PLAN 验收口径：千文件目录显著快于逐文件。
//!
//! - 下载：远端 `tar czf - -- <paths>` exec 流 → 本地流式解包
//!   （flate2 `GzDecoder` + tar-rs `unpack_in`，内建拒绝绝对路径与 `..` 穿越）。
//! - 上传：本地递归打包 tar.gz → 远端 `mkdir -p <dir> && tar xzf - -C <dir>`
//!   （exec 经用户登录 shell 解释）。
//!
//! 进度：上传总量在入队时已知（本地文件大小和）→ 分母精确；下载总量未知
//! → total=0，前端只显示字节数 + 速度。
//! 取消：下载在消息间隙检查（关通道 → 远端 tar 收到 EOF/SIGPIPE 退出）；
//! 上传在打包线程逐文件检查（构建中止 → 接收端关闭 → data() 返回）。
//!
//! 为什么不用 `make_reader` 而用统一 `wait()` 循环（下载侧）：
//! russh 的 `ChannelRx` 会把 `ExitStatus`/`Close` 消息**消费后丢弃**
//! （rx.rs `_ => wake + Pending` 分支），退出码将不可见；单循环路由
//! Data/ExtendedData/ExitStatus/Eof/Close 全量保留（与 commands.rs 同模式）。
//! stderr 走 `ExtendedData{ext:1}` 独立通道，不污染 gz 数据流。
//!
//! 已知局限（PROGRESS.md 同步记录）：
//! - `--` 操作符为 GNU tar 语法，busybox tar 可能不支持（主流服务器 GNU tar 无恙）。
//! - 下载取消/解包粒度为「tar 条目边界」：超大单文件解包中途取消需等该条目完成。
//! - 内存上限 = mpsc 通道容量 8 × 消息大小（SSH 窗口天然背压，远端按窗口停发）。

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use russh::client::Handle as RusshHandle;
use russh::ChannelMsg;
use tauri::AppHandle;
use tokio::io::{AsyncRead, ReadBuf};
use tokio::sync::mpsc;

use super::transfer::{
    emit_progress, speed_of, wait_if_paused, PauseCtl, TransferKind, TransferManager,
    TransferStatus, TransferTask,
};
use crate::ssh::client::{SshError, SshHandler};

/// 进度事件节流间隔（与 transfer.rs 一致）。
const EMIT: Duration = Duration::from_millis(100);
/// 下载等待通道的宽限超时：远端长时间静默时仍能响应取消
/// （正常传输消息不断流不会触发；连接真死由 keepalive 报错）。
const WAIT_GRACE: Duration = Duration::from_secs(10);
/// 流桥通道容量（条数）：消息大小由 SSH 窗口决定，8 条 ≈ 数百 KB 缓冲。
const BRIDGE_CAP: usize = 8;

// ---------------------------------------------------------------------------
// 错误
// ---------------------------------------------------------------------------

/// 打包传输错误（worker 内映射为任务终态；消息带 `[OTHER]` 前缀与前端契约一致）。
#[derive(Debug)]
pub enum PackError {
    Io(std::io::Error),
    /// SSH 通道层错误（打开/执行/读写）。
    Ssh(String),
    /// 远端 tar 非零退出（附 stderr 尾部）。
    Remote { exit: u32, stderr: String },
    /// 流为空（远端无匹配文件 / 本地无可打包文件）。
    Empty,
    Cancelled,
}

impl std::fmt::Display for PackError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PackError::Io(e) => write!(f, "IO 错误：{e}"),
            PackError::Ssh(m) => write!(f, "{m}"),
            PackError::Remote { exit, stderr } => {
                let tail = stderr.trim();
                if tail.is_empty() {
                    write!(f, "远端 tar 退出码 {exit}")
                } else {
                    let tail = if tail.len() > 300 { &tail[tail.len() - 300..] } else { tail };
                    write!(f, "远端 tar 退出码 {exit}：{tail}")
                }
            }
            PackError::Empty => write!(f, "tar 流为空（没有匹配的文件？）"),
            PackError::Cancelled => write!(f, "已取消"),
        }
    }
}

impl std::error::Error for PackError {}

impl From<std::io::Error> for PackError {
    fn from(e: std::io::Error) -> Self {
        PackError::Io(e)
    }
}

impl PackError {
    /// 前端展示串（与 SshError::frontend_message 同契约：`[CODE] 消息`）。
    pub fn frontend_message(&self) -> String {
        format!("[OTHER] {self}")
    }
}

// ---------------------------------------------------------------------------
// 命令构造（纯函数，可测）
// ---------------------------------------------------------------------------

/// POSIX 单引号转义：整体单引号包裹，内部 `'` → `'\''`。
pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// 下载命令：`tar czf - -- <paths...>`。
/// `--` 终止选项解析（防 `-` 开头路径被当作选项）；stdout 为 gz 流。
pub fn pack_download_cmd(paths: &[String]) -> String {
    let mut cmd = String::from("tar czf - --");
    for p in paths {
        cmd.push(' ');
        cmd.push_str(&shell_quote(p));
    }
    cmd
}

/// 上传命令：确保目标目录存在后从 stdin 解包（exec 经用户 shell，`&&` 可用）。
pub fn pack_upload_cmd(remote_dir: &str) -> String {
    format!(
        "mkdir -p {} && tar xzf - -C {}",
        shell_quote(remote_dir),
        shell_quote(remote_dir)
    )
}

// ---------------------------------------------------------------------------
// 核心：解包 / 打包（纯同步函数，内存缓冲可测）
// ---------------------------------------------------------------------------

/// 解包结果。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ExtractOutcome {
    /// 成功解出的条目数（文件 + 目录）。
    pub entries: usize,
    /// 解出的未压缩字节数（条目 header 声明值累加）。
    pub bytes: u64,
    /// 取消命中（在条目边界停下；已解部分保留在磁盘）。
    pub cancelled: bool,
}

/// 流式解包：gz → tar → `dest`（`unpack_in` 拒绝绝对路径与 `..` 穿越）。
/// 取消粒度：条目边界。`on_bytes` 每条目回调未压缩大小（进度用）。
pub fn extract_tar_gz<R: Read>(
    src: R,
    dest: &Path,
    cancel: &AtomicBool,
    mut on_bytes: impl FnMut(u64),
) -> Result<ExtractOutcome, PackError> {
    let mut gz = GzDecoder::new(src);
    // Archive 需要 BufRead；GzDecoder 只有 Read → BufReader 适配。
    let mut ar = tar::Archive::new(std::io::BufReader::new(&mut gz));
    let mut out = ExtractOutcome::default();
    for entry in ar.entries()? {
        if cancel.load(Ordering::SeqCst) {
            out.cancelled = true;
            return Ok(out);
        }
        let mut entry = entry?;
        let size = entry.header().size()?;
        entry.unpack_in(dest)?;
        out.entries += 1;
        out.bytes += size;
        on_bytes(size);
    }
    Ok(out)
}

/// 打包结果。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct BuildOutcome {
    /// 打包的文件数（目录条目不计）。
    pub files: usize,
    /// 文件原始大小和（未压缩；与入队时 total 同口径）。
    pub bytes: u64,
    /// 取消命中（半成品归档**不**写入 sink）。
    pub cancelled: bool,
}

/// 流式打包：递归打包 `root` 下内容 → gz → `sink`。
/// 条目名 = 相对 `root` 的路径（root 本身不入档）；符号链接跳过（防环，
/// 与 transfer.rs walk_local 同语义）；条目按文件名排序（归档确定性）。
/// 取消粒度：文件边界。`on_bytes` 每文件回调原始大小。
pub fn build_tar_gz<W: Write>(
    root: &Path,
    sink: W,
    cancel: &AtomicBool,
    mut on_bytes: impl FnMut(u64),
) -> Result<BuildOutcome, PackError> {
    let gz = GzEncoder::new(sink, Compression::fast());
    let mut builder = tar::Builder::new(gz);
    let mut out = BuildOutcome::default();
    pack_walk(&mut builder, root, "", cancel, &mut out, &mut on_bytes)?;
    if out.cancelled {
        return Ok(out); // 取消：不写尾块，半成品流丢弃
    }
    if out.files == 0 {
        return Err(PackError::Empty);
    }
    let gz = builder.into_inner()?; // tar 尾块（finish 消费 self，无需 mut）
    gz.finish()?; // gz 尾块
    Ok(out)
}

/// 递归遍历打包（目录条目 + 文件条目；symlink 跳过）。
fn pack_walk<W: Write>(
    builder: &mut tar::Builder<GzEncoder<W>>,
    dir: &Path,
    prefix: &str,
    cancel: &AtomicBool,
    out: &mut BuildOutcome,
    on_bytes: &mut impl FnMut(u64),
) -> Result<(), PackError> {
    let rd = std::fs::read_dir(dir).map_err(PackError::Io)?;
    let mut entries: Vec<_> = rd.collect::<Result<Vec<_>, _>>().map_err(PackError::Io)?;
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        if cancel.load(Ordering::SeqCst) {
            out.cancelled = true;
            return Ok(());
        }
        let path = e.path();
        let ft = e.file_type().map_err(PackError::Io)?;
        let name = e.file_name().to_string_lossy().into_owned();
        let entry_name = format!("{prefix}{name}");
        if ft.is_symlink() {
            continue; // 防环（与逐文件传输语义一致）
        } else if ft.is_dir() {
            builder.append_dir(&entry_name, &path)?;
            pack_walk(builder, &path, &format!("{entry_name}/"), cancel, out, on_bytes)?;
            if out.cancelled {
                return Ok(());
            }
        } else if ft.is_file() {
            let size = std::fs::metadata(&path).map_err(PackError::Io)?.len();
            // 注意参数序：path=实际路径，name=归档内名称（与 append_dir 相反）。
            builder.append_path_with_name(&path, &entry_name)?;
            out.files += 1;
            out.bytes += size;
            on_bytes(size);
        }
        // 非常规文件（socket/fifo 等）跳过
    }
    Ok(())
}

/// 本地目录统计（文件数 + 大小和；symlink 跳过）——上传入队时算进度分母。
pub fn local_dir_stats(root: &Path) -> Result<(usize, u64), SshError> {
    let mut files = 0usize;
    let mut bytes = 0u64;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let rd = std::fs::read_dir(&dir).map_err(|e| {
            SshError::Other(format!("目录不可读：{}（{e}）", dir.display()))
        })?;
        for e in rd {
            let e = e.map_err(|e| SshError::Other(format!("目录项读取失败：{e}")))?;
            let ft = e
                .file_type()
                .map_err(|e| SshError::Other(format!("目录项类型失败：{e}")))?;
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                stack.push(e.path());
            } else if ft.is_file() {
                files += 1;
                bytes += e
                    .metadata()
                    .map_err(|e| SshError::Other(format!("文件元数据失败：{e}")))?
                    .len();
            }
        }
    }
    Ok((files, bytes))
}

// ---------------------------------------------------------------------------
// async ↔ sync 流桥
// ---------------------------------------------------------------------------

/// std `Read`+`BufRead` 桥：mpsc 接收端 → 阻塞解包线程。接收端关闭 = EOF。
/// 约定：发送端永不发空 Vec（空包会被误判 EOF）。
struct BridgeRead {
    rx: mpsc::Receiver<Vec<u8>>,
    cur: Vec<u8>,
    pos: usize,
}

impl BridgeRead {
    fn new(rx: mpsc::Receiver<Vec<u8>>) -> Self {
        Self {
            rx,
            cur: Vec::new(),
            pos: 0,
        }
    }
}

impl Read for BridgeRead {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.pos >= self.cur.len() {
            match self.rx.blocking_recv() {
                Some(v) => {
                    self.cur = v;
                    self.pos = 0;
                }
                None => return Ok(0), // EOF
            }
            if self.cur.is_empty() {
                return Ok(0);
            }
        }
        let n = std::cmp::min(buf.len(), self.cur.len() - self.pos);
        buf[..n].copy_from_slice(&self.cur[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

impl std::io::BufRead for BridgeRead {
    fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
        if self.pos >= self.cur.len() {
            if let Some(v) = self.rx.blocking_recv() {
                self.cur = v;
                self.pos = 0;
            }
        }
        Ok(&self.cur[self.pos..])
    }

    fn consume(&mut self, amt: usize) {
        self.pos = std::cmp::min(self.pos + amt, self.cur.len());
    }
}

/// std `Write` 桥：阻塞打包线程 → mpsc 发送端。通道满即阻塞 = 背压；
/// 接收端关闭（消费侧取消/出错）→ BrokenPipe，构建中止。
struct SendWrite {
    tx: mpsc::Sender<Vec<u8>>,
}

impl SendWrite {
    fn new(tx: mpsc::Sender<Vec<u8>>) -> Self {
        Self { tx }
    }
}

impl Write for SendWrite {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        self.tx
            .blocking_send(buf.to_vec())
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::BrokenPipe, "传输接收端已关闭"))?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// tokio `AsyncRead` 桥：mpsc 接收端 → `channel.data()` 发送侧。
/// 接收端关闭 = EOF（data() 正常返回）。
struct PipeRead {
    rx: mpsc::Receiver<Vec<u8>>,
    cur: Vec<u8>,
    pos: usize,
}

impl PipeRead {
    fn new(rx: mpsc::Receiver<Vec<u8>>) -> Self {
        Self {
            rx,
            cur: Vec::new(),
            pos: 0,
        }
    }
}

impl AsyncRead for PipeRead {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let this = &mut *self;
        loop {
            if this.pos < this.cur.len() {
                let n = std::cmp::min(buf.remaining(), this.cur.len() - this.pos);
                buf.put_slice(&this.cur[this.pos..this.pos + n]);
                this.pos += n;
                return std::task::Poll::Ready(Ok(()));
            }
            match this.rx.poll_recv(cx) {
                std::task::Poll::Ready(Some(v)) => {
                    if v.is_empty() {
                        return std::task::Poll::Ready(Ok(())); // EOF
                    }
                    this.cur = v;
                    this.pos = 0;
                }
                std::task::Poll::Ready(None) => return std::task::Poll::Ready(Ok(())), // EOF
                std::task::Poll::Pending => return std::task::Poll::Pending,
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 入队 + worker
// ---------------------------------------------------------------------------

/// 打包下载入队（单任务：全部路径合并为一条 tar 流）。
/// `handle` 为数据连接共享句柄（manager.monitor_handle，懒建立）。
pub async fn enqueue_pack_download(
    app: &AppHandle,
    tm: Arc<TransferManager>,
    handle: Arc<RusshHandle<SshHandler>>,
    session_id: &str,
    remote_paths: Vec<String>,
    local_dir: String,
) -> Result<String, SshError> {
    let dest = PathBuf::from(&local_dir);
    if !dest.is_dir() {
        return Err(SshError::Other(format!("本地目录不存在：{local_dir}")));
    }
    // src 存路径表（\n 连接）：重试用 split 重建。
    let task = tm
        .register(
            session_id.to_string(),
            TransferKind::PackDownload,
            remote_paths.join("\n"),
            local_dir,
            0, // 总量未知 → 前端显示字节 + 速度
        )
        .await;
    let cancel = tm.cancel_flag(&task.id).await;
    let id = task.id.clone();
    tokio::spawn(run_pack_download(
        app.clone(),
        Arc::clone(&tm),
        task,
        cancel,
        handle,
    ));
    Ok(id)
}

/// 打包上传入队：本地目录 → 远端目录。总量入队时已知（进度分母精确）。
pub async fn enqueue_pack_upload(
    app: &AppHandle,
    tm: Arc<TransferManager>,
    handle: Arc<RusshHandle<SshHandler>>,
    session_id: &str,
    local_dir: String,
    remote_dir: String,
) -> Result<String, SshError> {
    let src = PathBuf::from(&local_dir);
    if !src.is_dir() {
        return Err(SshError::Other(format!("本地目录不存在：{local_dir}")));
    }
    let (files, total) = local_dir_stats(&src)?;
    if files == 0 {
        return Err(SshError::Other(format!("目录「{local_dir}」没有可打包的文件")));
    }
    let task = tm
        .register(
            session_id.to_string(),
            TransferKind::PackUpload,
            local_dir,
            remote_dir,
            total,
        )
        .await;
    let cancel = tm.cancel_flag(&task.id).await;
    let id = task.id.clone();
    tokio::spawn(run_pack_upload(
        app.clone(),
        Arc::clone(&tm),
        task,
        cancel,
        handle,
    ));
    Ok(id)
}

/// 打包下载 worker：等许可 → 远端 tar 流 → 本地流式解包。
async fn run_pack_download(
    app: AppHandle,
    tm: Arc<TransferManager>,
    task: TransferTask,
    cancel: Arc<AtomicBool>,
    handle: Arc<RusshHandle<SshHandler>>,
) {
    let _permit = tm.sem().acquire().await;
    if cancel.load(Ordering::SeqCst) {
        tm.finish(&app, &task.id, TransferStatus::Cancelled, None).await;
        return;
    }
    tm.set_running(&task.id).await;
    let outcome = download_stream(&app, &tm, &task, &cancel, &handle).await;
    match outcome {
        Ok(()) => tm.finish(&app, &task.id, TransferStatus::Done, None).await,
        Err(PackError::Cancelled) => {
            tm.finish(&app, &task.id, TransferStatus::Cancelled, None).await
        }
        Err(e) => {
            tm.finish(&app, &task.id, TransferStatus::Failed, Some(e.frontend_message()))
                .await
        }
    }
}

/// 下载流主体：exec 通道 → wait() 循环路由 → 解包线程 → 结果归因。
async fn download_stream(
    app: &AppHandle,
    tm: &TransferManager,
    task: &TransferTask,
    cancel: &Arc<AtomicBool>,
    handle: &Arc<RusshHandle<SshHandler>>,
) -> Result<(), PackError> {
    let paths: Vec<String> = task
        .src
        .split('\n')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    if paths.is_empty() {
        return Err(PackError::Ssh("路径列表为空".into()));
    }
    // P5.4 暂停控制（消息边界生效；远端 tar 因管道背压自然停顿）
    let pause_ctl = tm.pause_flag(&task.id).await;
    let cmd = pack_download_cmd(&paths);
    let dest = PathBuf::from(&task.dst);

    let mut channel = handle
        .channel_open_session()
        .await
        .map_err(|e| PackError::Ssh(format!("打开 exec 通道失败：{e}")))?;
    channel
        .exec(false, cmd)
        .await
        .map_err(|e| PackError::Ssh(format!("发送 exec 请求失败：{e}")))?;

    // 解包线程（spawn_blocking）：接收端关闭 = 流结束
    let (tx, rx) = mpsc::channel::<Vec<u8>>(BRIDGE_CAP);
    let cancel_x = cancel.clone();
    let dest_x = dest.clone();
    let extractor = tokio::task::spawn_blocking(move || {
        extract_tar_gz(BridgeRead::new(rx), &dest_x, &cancel_x, |_| {})
    });

    let mut done = 0u64;
    let start = Instant::now();
    let mut last_emit = Instant::now();
    let mut exit: Option<u32> = None;
    let mut stderr = String::new();
    let mut stream_err: Option<PackError> = None;

    // 消息循环（取消/暂停在消息间隙检查；宽限超时防远端静默时无响应）
    loop {
        wait_if_paused(tm, &pause_ctl, cancel, &task.id).await;
        let msg = match tokio::time::timeout(WAIT_GRACE, channel.wait()).await {
            Ok(m) => m,
            Err(_) => {
                if cancel.load(Ordering::SeqCst) {
                    break;
                }
                continue; // 连接仍健康，只是慢
            }
        };
        let Some(msg) = msg else { break }; // 通道关闭
        match msg {
            ChannelMsg::Data { data } => {
                done += data.len() as u64;
                if tx.send(data.to_vec()).await.is_err() {
                    stream_err = Some(PackError::Ssh("解包线程已退出（磁盘错误或已取消）".into()));
                    break;
                }
                tm.set_done(&task.id, done).await;
                if last_emit.elapsed() >= EMIT {
                    emit_progress(app, &task.id, done, 0, speed_of(done, start));
                    last_emit = Instant::now();
                }
            }
            ChannelMsg::ExtendedData { data, ext: 1 } => {
                // stderr 独立通道：只留尾部用于失败归因
                stderr.push_str(&String::from_utf8_lossy(&data));
                if stderr.len() > 4096 {
                    stderr.drain(..stderr.len() - 2048);
                }
            }
            ChannelMsg::ExitStatus { exit_status } => exit = Some(exit_status),
            ChannelMsg::Eof => {} // exit-status/close 可能随后到达，继续等
            ChannelMsg::Close => break,
            _ => {}
        }
        if cancel.load(Ordering::SeqCst) {
            break;
        }
    }

    if cancel.load(Ordering::SeqCst) {
        // 关通道 → 远端 tar 写 stdout 遇 EOF/SIGPIPE 退出；解包线程随接收端关闭收尾
        let _ = channel.close().await;
        drop(tx);
        let _ = extractor.await;
        return Err(PackError::Cancelled);
    }
    drop(tx); // 流结束：解包线程排空缓冲后收尾
    // 双层 Result：外层 = JoinHandle（线程 panic），内层 = 解包本身。
    let extracted = extractor
        .await
        .map_err(|e| PackError::Io(std::io::Error::other(format!("解包线程异常：{e}"))))?
        ?;
    if let Some(e) = stream_err {
        return Err(e);
    }
    if extracted.cancelled {
        return Err(PackError::Cancelled);
    }
    if extracted.entries == 0 {
        return Err(PackError::Empty);
    }
    // 退出码归因（服务端未上报时信任解包结果）
    if let Some(c) = exit {
        if c != 0 {
            return Err(PackError::Remote { exit: c, stderr });
        }
    }
    tm.set_done(&task.id, done).await;
    emit_progress(app, &task.id, done, 0, speed_of(done, start));
    let _ = channel.close().await;
    Ok(())
}

/// 打包上传 worker：等许可 → 本地打包线程 → channel.data() → 远端解包。
async fn run_pack_upload(
    app: AppHandle,
    tm: Arc<TransferManager>,
    task: TransferTask,
    cancel: Arc<AtomicBool>,
    handle: Arc<RusshHandle<SshHandler>>,
) {
    let _permit = tm.sem().acquire().await;
    if cancel.load(Ordering::SeqCst) {
        tm.finish(&app, &task.id, TransferStatus::Cancelled, None).await;
        return;
    }
    tm.set_running(&task.id).await;
    let pause_ctl = tm.pause_flag(&task.id).await;
    let outcome = upload_stream(&app, &tm, &task, &cancel, &handle, &pause_ctl).await;
    match outcome {
        Ok(()) => tm.finish(&app, &task.id, TransferStatus::Done, None).await,
        Err(PackError::Cancelled) => {
            tm.finish(&app, &task.id, TransferStatus::Cancelled, None).await
        }
        Err(e) => {
            tm.finish(&app, &task.id, TransferStatus::Failed, Some(e.frontend_message()))
                .await
        }
    }
}

/// 上传流主体：打包线程（阻塞）→ mpsc → PipeRead → channel.data() → 等退出码。
/// P5.4 暂停：打包线程在进度回调处轮询暂停标记（阻塞线程 sleep 可接受——
/// 仅暂停期间、专属 blocking 线程；PipeRead 因无数据自然停流，远端 tar
/// 阻塞在 stdin，恢复后继续）。
async fn upload_stream(
    app: &AppHandle,
    tm: &TransferManager,
    task: &TransferTask,
    cancel: &Arc<AtomicBool>,
    handle: &Arc<RusshHandle<SshHandler>>,
    pause: &Arc<PauseCtl>,
) -> Result<(), PackError> {
    let src = PathBuf::from(&task.src);
    let cmd = pack_upload_cmd(&task.dst);
    let mut channel = handle
        .channel_open_session()
        .await
        .map_err(|e| PackError::Ssh(format!("打开 exec 通道失败：{e}")))?;
    channel
        .exec(false, cmd)
        .await
        .map_err(|e| PackError::Ssh(format!("发送 exec 请求失败：{e}")))?;

    let (tx, rx) = mpsc::channel::<Vec<u8>>(BRIDGE_CAP);
    // 打包线程：逐文件取消检查 + 节流进度（emit_progress 为同步函数，
    // app.emit 可直接调用；set_done 需 async → 结束后在异步侧补写）。
    let app_b = app.clone();
    let task_id = task.id.clone();
    let cancel_b = cancel.clone();
    let pause_b = Arc::clone(pause);
    let total = task.total_bytes;
    let start = Instant::now();
    let builder = tokio::task::spawn_blocking(move || {
        let mut last = Instant::now();
        let mut done_local = 0u64;
        let res = build_tar_gz(&src, SendWrite::new(tx), &cancel_b, |n| {
            // P5.4 暂停：chunk 边界轮询（150ms），取消优先退出
            while pause_b.is_paused() && !cancel_b.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(150));
            }
            done_local += n;
            if last.elapsed() >= EMIT {
                emit_progress(&app_b, &task_id, done_local, total, speed_of(done_local, start));
                last = Instant::now();
            }
        });
        (res, done_local)
    });

    let send_res = channel.data(PipeRead::new(rx)).await;
    let (built, done_bytes) = builder
        .await
        .map_err(|e| PackError::Io(std::io::Error::other(format!("打包线程异常：{e}"))))?;

    if let Err(e) = send_res {
        let _ = channel.close().await;
        return Err(PackError::Ssh(format!("发送数据失败：{e}")));
    }
    match built {
        Ok(out) if out.cancelled => {
            let _ = channel.close().await;
            Err(PackError::Cancelled)
        }
        Ok(_) => {
            tm.set_done(&task.id, done_bytes).await;
            channel
                .eof()
                .await
                .map_err(|e| PackError::Ssh(format!("发送 EOF 失败：{e}")))?;
            // 等通道收尾：退出码 + stderr 尾部（Close/通道关闭即停；
            // 类型推断避免显式标注 Channel<Send> 泛型参数）。
            let mut exit = None;
            let mut stderr = String::new();
            while let Some(msg) = channel.wait().await {
                match msg {
                    ChannelMsg::ExitStatus { exit_status } => exit = Some(exit_status),
                    ChannelMsg::ExtendedData { data, ext: 1 } => {
                        stderr.push_str(&String::from_utf8_lossy(&data));
                        if stderr.len() > 4096 {
                            stderr.drain(..stderr.len() - 2048);
                        }
                    }
                    ChannelMsg::Close => break,
                    _ => {}
                }
            }
            if let Some(c) = exit {
                if c != 0 {
                    return Err(PackError::Remote { exit: c, stderr });
                }
            }
            emit_progress(app, &task.id, done_bytes, task.total_bytes, speed_of(done_bytes, start));
            let _ = channel.close().await;
            Ok(())
        }
        Err(e) => {
            let _ = channel.close().await;
            Err(e)
        }
    }
}

// ---------------------------------------------------------------------------
// 测试
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_quote_wraps_and_escapes() {
        assert_eq!(shell_quote("abc"), "'abc'");
        assert_eq!(shell_quote("a b"), "'a b'");
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
        assert_eq!(shell_quote("--x"), "'--x'");
        assert_eq!(shell_quote(""), "''");
        // 组合：引号内引号
        assert_eq!(shell_quote("a'b'c"), r"'a'\''b'\''c'");
    }

    #[test]
    fn download_cmd_joins_quoted_paths() {
        let paths = vec!["/var/log/nginx".to_string(), "a b".to_string()];
        assert_eq!(
            pack_download_cmd(&paths),
            "tar czf - -- '/var/log/nginx' 'a b'"
        );
    }

    #[test]
    fn upload_cmd_mkdir_then_extract() {
        assert_eq!(
            pack_upload_cmd("/srv/uploads"),
            "mkdir -p '/srv/uploads' && tar xzf - -C '/srv/uploads'"
        );
    }

    /// 往返：build_tar_gz → extract_tar_gz，目录结构/内容/取消语义全验证。
    #[test]
    fn build_then_extract_roundtrip() {
        let root = std::env::temp_dir().join("rustshell_pack_rt");
        let _ = std::fs::remove_dir_all(&root);
        // 构造：root/a.txt、root/sub/b.txt、root/sub/deep/c.bin、symlink（跳过）
        std::fs::create_dir_all(root.join("sub/deep")).unwrap();
        std::fs::write(root.join("a.txt"), b"hello a\n").unwrap();
        std::fs::write(root.join("sub/b.txt"), vec![7u8; 300]).unwrap();
        std::fs::write(root.join("sub/deep/c.bin"), b"\x00\x01\x02").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.join("a.txt"), root.join("link.txt")).unwrap();

        let cancel = AtomicBool::new(false);
        // 打包到内存
        let mut packed: Vec<u8> = Vec::new();
        let mut counted = 0u64;
        let out = build_tar_gz(&root, &mut packed, &cancel, |n| counted += n).unwrap();
        assert_eq!(out.files, 3, "symlink 不计入");
        assert_eq!(out.bytes, counted, "on_bytes 累计 = out.bytes");
        assert_eq!(out.bytes, 8 + 300 + 3, "a.txt(8)+b.txt(300)+c.bin(3)");
        // 解包到第二目录
        let dest = std::env::temp_dir().join("rustshell_pack_rt_dest");
        let _ = std::fs::remove_dir_all(&dest);
        std::fs::create_dir_all(&dest).unwrap();
        let ext = extract_tar_gz(std::io::Cursor::new(&packed), &dest, &cancel, |_| {}).unwrap();
        assert_eq!(ext.entries, out.files + 2, "文件 3 + 目录 sub、sub/deep");
        assert!(!ext.cancelled);
        assert_eq!(std::fs::read(dest.join("a.txt")).unwrap(), b"hello a\n");
        assert_eq!(std::fs::read(dest.join("sub/b.txt")).unwrap(), vec![7u8; 300]);
        assert_eq!(
            std::fs::read(dest.join("sub/deep/c.bin")).unwrap(),
            b"\x00\x01\x02"
        );
        assert!(!dest.join("link.txt").exists(), "symlink 不入档");

        std::fs::remove_dir_all(&root).unwrap();
        std::fs::remove_dir_all(&dest).unwrap();
    }

    #[test]
    fn roundtrip_bytes_exact() {
        // 精确字节断言（与 roundtrip 分离，避免口算干扰）
        let root = std::env::temp_dir().join("rustshell_pack_rt2");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("a.txt"), b"hello a\n").unwrap(); // 8 字节
        let cancel = AtomicBool::new(false);
        let mut packed: Vec<u8> = Vec::new();
        let out = build_tar_gz(&root, &mut packed, &cancel, |_| {}).unwrap();
        assert_eq!(out.files, 1);
        assert_eq!(out.bytes, 8);
        let dest = std::env::temp_dir().join("rustshell_pack_rt2_dest");
        let _ = std::fs::remove_dir_all(&dest);
        std::fs::create_dir_all(&dest).unwrap();
        let ext = extract_tar_gz(std::io::Cursor::new(&packed), &dest, &cancel, |_| {}).unwrap();
        assert_eq!(ext.entries, 1);
        assert_eq!(ext.bytes, 8);
        std::fs::remove_dir_all(&root).unwrap();
        std::fs::remove_dir_all(&dest).unwrap();
    }

    #[test]
    fn build_cancel_before_start_yields_cancelled() {
        let root = std::env::temp_dir().join("rustshell_pack_cancel");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("a.txt"), b"x").unwrap();
        let cancel = AtomicBool::new(true); // 预置取消
        let mut sink: Vec<u8> = Vec::new();
        let out = build_tar_gz(&root, &mut sink, &cancel, |_| {}).unwrap();
        assert!(out.cancelled);
        assert!(
            out.files == 0 && out.bytes == 0,
            "取消发生在任何文件写入之前"
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn extract_cancel_midway_stops_at_entry_boundary() {
        // 多条目归档 + 预置取消：第一条解出后即停
        let root = std::env::temp_dir().join("rustshell_pack_ec");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("a.txt"), b"a").unwrap();
        std::fs::write(root.join("b.txt"), b"b").unwrap();
        let cancel = AtomicBool::new(false);
        let mut packed: Vec<u8> = Vec::new();
        build_tar_gz(&root, &mut packed, &cancel, |_| {}).unwrap();
        std::fs::remove_dir_all(&root).unwrap();

        let dest = std::env::temp_dir().join("rustshell_pack_ec_dest");
        let _ = std::fs::remove_dir_all(&dest);
        std::fs::create_dir_all(&dest).unwrap();
        // 解包到一半置取消：on_bytes 第一条后置位
        let flag = AtomicBool::new(false);
        let ext = extract_tar_gz(
            std::io::Cursor::new(&packed),
            &dest,
            &flag,
            |_| {
                flag.store(true, Ordering::SeqCst); // 第一条解出后请求取消
            },
        )
        .unwrap();
        assert!(ext.cancelled);
        assert_eq!(ext.entries, 1, "停在条目边界");
        assert!(dest.join("a.txt").exists());
        assert!(!dest.join("b.txt").exists(), "后续条目未解");
        std::fs::remove_dir_all(&dest).unwrap();
    }

    #[test]
    fn empty_dir_build_errors() {
        let root = std::env::temp_dir().join("rustshell_pack_empty");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let cancel = AtomicBool::new(false);
        let mut sink: Vec<u8> = Vec::new();
        let err = build_tar_gz(&root, &mut sink, &cancel, |_| {}).unwrap_err();
        assert!(matches!(err, PackError::Empty));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn unpack_in_rejects_traversal() -> Result<(), Box<dyn std::error::Error>> {
        // tar-rs 的防护分两层：构造侧（append_data 直接 Err）与解包侧
        // （unpack_in 拒绝 ..）。生产路径（extract_tar_gz）依赖解包侧防护，
        // 这里直接验证 unpack_in 对含 ../ 条目的归档报错且不落盘。
        let dest = std::env::temp_dir().join("rustshell_pack_trav");
        let _ = std::fs::remove_dir_all(&dest);
        std::fs::create_dir_all(&dest).unwrap();

        // 构造侧防护：append_data 对 ../ 路径应直接报错。
        let mut probe: Vec<u8> = Vec::new();
        {
            let mut ar = tar::Builder::new(&mut probe);
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(tar::EntryType::Regular);
            header.set_size(3);
            header.set_mode(0o644);
            header.set_cksum();
            assert!(
                ar.append_data(&mut header, "../evil.txt", &b"bad"[..]).is_err(),
                "append_data 应拒绝 ../ 路径"
            );
        }

        // 解包侧防护：手写含 ../ 条目的最小 tar（无 gz 层）验证 unpack_in。
        // 注：tar-rs 0.4 的 unpack_in 对 ParentDir 组件返回 Ok(false) 跳过
        //（entry.rs:415「skip over unpacking … to prevent directory
        // traversal」），而非 Err——生产路径 extract_tar_gz 只统计成功条目，
        // 跳过即等于拒绝。
        let packed = handcraft_tar_with_dotdot();
        let mut ar = tar::Archive::new(std::io::Cursor::new(&packed));
        let mut skipped = false;
        for e in ar.entries().unwrap() {
            if e.unwrap().unpack_in(&dest)? == false {
                skipped = true;
                break;
            }
        }
        assert!(skipped, "../evil.txt 必须被跳过（unpack_in 返回 false）");
        assert!(
            !dest.join("evil.txt").exists() && !dest.parent().unwrap().join("evil.txt").exists(),
            "穿越文件不得落盘"
        );
        std::fs::remove_dir_all(&dest).unwrap();
        Ok(())
    }

    /// 手写一个含 `../evil.txt` 条目的最小 tar（512B 头 + 数据 + 尾块），
    /// 绕过 tar-rs 构造侧校验，专测解包侧 unpack_in 的穿越防护。
    fn handcraft_tar_with_dotdot() -> Vec<u8> {
        fn block(buf: &mut Vec<u8>, start: usize, content: &[u8]) {
            buf.resize(start + 512, 0);
            buf[start..start + content.len()].copy_from_slice(content);
        }
        fn set_octal(buf: &mut Vec<u8>, start: usize, off: usize, val: u64, len: usize) {
            // ustar 数值字段格式：len-1 位八进制 + NUL（总长 len 含 NUL）
            let s = format!("{val:0>width$}\0", width = len - 1);
            buf[start + off..start + off + len].copy_from_slice(s.as_bytes());
        }
        let name = b"../evil.txt";
        let mut buf: Vec<u8> = Vec::new();
        // 头块：name(0,100) mode(100,8) uid(108,8) gid(116,8) size(124,12)
        // mtime(136,12) chksum(148,8) typeflag(156,1) linkname(157,100) magic(257,6)
        buf.resize(512, 0);
        buf[0..name.len()].copy_from_slice(name);
        set_octal(&mut buf, 0, 100, 0o644, 8); // mode
        set_octal(&mut buf, 0, 108, 0, 8); // uid
        set_octal(&mut buf, 0, 116, 0, 8); // gid
        set_octal(&mut buf, 0, 124, 3, 12); // size=3（12 字节含尾随 NUL）
        set_octal(&mut buf, 0, 136, 0, 11); // mtime
        buf[156] = b'0'; // typeflag = regular
        buf[257..263].copy_from_slice(b"ustar\0"); // magic
        buf[263..265].copy_from_slice(b"00"); // version
        // chksum：头块按空格填充计算；字段格式 = 6 位八进制 + NUL + 空格
        //（tar-rs octal_into 写序：NUL 在 dst 末位、八进制在低位，见 header.rs:1489）
        for b in &mut buf[148..156] {
            *b = b' ';
        }
        let sum: u32 = buf[..512].iter().map(|&b| b as u32).sum();
        let oct = format!("{sum:06o}");
        let cs = [
            oct.as_bytes()[0], oct.as_bytes()[1], oct.as_bytes()[2],
            oct.as_bytes()[3], oct.as_bytes()[4], oct.as_bytes()[5], 0, b' ',
        ];
        buf[148..156].copy_from_slice(&cs);
        // 数据块（3 字节 + 补零）
        block(&mut buf, 512, b"bad");
        // 两个尾块（全零）
        buf.resize(512 * 4, 0);
        buf
    }

    #[test]
    fn local_dir_stats_counts_and_skips_symlinks() {
        #[cfg(unix)]
        {
            let root = std::env::temp_dir().join("rustshell_pack_stats");
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(root.join("sub")).unwrap();
            std::fs::write(root.join("a.txt"), b"12345").unwrap();
            std::fs::write(root.join("sub/b.txt"), b"678").unwrap();
            std::os::unix::fs::symlink(root.join("a.txt"), root.join("link")).unwrap();
            let (files, bytes) = local_dir_stats(&root).unwrap();
            assert_eq!(files, 2);
            assert_eq!(bytes, 8);
            std::fs::remove_dir_all(&root).unwrap();
        }
    }
}

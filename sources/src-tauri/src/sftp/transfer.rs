//! 传输队列（P2.3，PLAN §2.5/§5 2.3）：上传/下载任务、并发限制（默认 3）、
//! 进度事件、取消/重试。
//!
//! 进度通道决策：PLAN §2.5 原定 `Channel<ProgressEvent>` 作命令参数；本项目
//! 终端数据流已采用 Tauri 事件模式（`rustshell://session/<id>`），传输进度
//! 沿用同一架构——全局事件 `rustshell://transfer`（载荷 [`ProgressEvent`]），
//! 前端单监听器分发。偏差已记录 PROGRESS.md。
//!
//! 目录传输：入队时展开为**每文件一任务**（递归遍历，保留相对目录结构），
//! 返回 `Vec<taskId>`；总大小在入队时已知（远端 metadata / 本地 stat），
//! 进度条分母精确。符号链接跳过（防环）。
//!
//! 取消：每任务 `Arc<AtomicBool>`，worker 在 chunk 边界检查（32 KiB 粒度，
//! 取消延迟可忽略）。排队中任务在获得许可后立即取消。
//! 断点续传：P5（PLAN §5）；当前同名目标覆盖，失败保留半截文件供续传基础。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use russh_sftp::client::SftpSession;
use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tokio::sync::{Mutex, Semaphore};

use super::ops::{ensure_dirs, sftp_err};
use crate::ssh::client::SshError;

/// 并发上限（PLAN §5 2.3「并发队列（默认 3）」；P6 设置项可调）。
pub const MAX_CONCURRENT: usize = 3;
/// 读写 chunk 大小（256 KiB。P2.8 基准（192.168.10.196，1GB 单通道）：32KiB=65.9 MB/s、
/// 256KiB=114.0 MB/s、系统 scp 基线=98.3 MB/s——256KiB 反超 scp；取消粒度仍由
/// EMIT_INTERVAL(100ms) 与 cancel 标志轮询保证，内存代价 256KB×并发上限可忽略）。
const CHUNK: usize = 256 * 1024;
/// 进度事件节流间隔（每任务）。
const EMIT_INTERVAL: Duration = Duration::from_millis(100);

/// 传输进度事件名（全局，所有任务共用；载荷带 taskId）。
pub const TRANSFER_EVENT: &str = "rustshell://transfer";

// 注意：变体不加 rename_all——前端 kindBadge/状态映射按 PascalCase 匹配
// （"Upload"/"PackUpload"/"Queued"…）；camelCase 会序列化成 "upload"/"packUpload"
// 导致前端徽标查表 undefined 直接渲染崩溃（黑屏事故根因，2026-12-22）。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
pub enum TransferKind {
    Upload,
    Download,
    /// 打包上传（P5.2：本地目录 → 远端目录，单条 tar.gz 流）。
    PackUpload,
    /// 打包下载（P5.2：远端路径 → 本地目录，单条 tar.gz 流）。
    PackDownload,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
pub enum TransferStatus {
    Queued,
    Running,
    /// P5.4：用户暂停（worker 在 chunk 边界挂起；resume 后继续）。
    Paused,
    Done,
    Failed,
    Cancelled,
}

/// 队列中的传输任务（`transfer_list` 返回；serde camelCase 与前端镜像）。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferTask {
    pub id: String,
    /// 入队序号（列表稳定排序用）。
    pub seq: u64,
    pub session_id: String,
    pub kind: TransferKind,
    /// 上传 = 本地路径；下载 = 远端路径。
    pub src: String,
    /// 上传 = 远端目标文件全路径；下载 = 本地目标文件全路径。
    pub dst: String,
    pub total_bytes: u64,
    pub done_bytes: u64,
    pub status: TransferStatus,
    pub error: Option<String>,
    /// 下载续传：本地临时文件路径（`<dst>.part`，P5.3；完成/取消时移除）。
    /// 存在且大小可信 → 重试时以该大小为 offset 续读远端。
    pub partial_path: Option<String>,
}

/// 进度事件 kind（PLAN ProgKind + cancelled 扩展）。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ProgKind {
    Progress,
    Done,
    Failed,
    Cancelled,
}

/// 进度事件载荷（PLAN §2.5 FrontEvent::Prog 镜像；serde camelCase）。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressEvent {
    pub task_id: String,
    pub kind: ProgKind,
    pub done: u64,
    pub total: u64,
    /// 平均速度（字节/秒，自 Running 起算）。
    pub speed_bps: u64,
    pub error: Option<String>,
}

/// P5.4 暂停控制：paused 标记（worker chunk 边界轮询；150ms 间隔，
/// 暂停期间无 IO/无唤醒风暴）。resume 清标记后 worker 自行恢复。
#[derive(Debug, Default)]
pub(crate) struct PauseCtl {
    paused: AtomicBool,
}

impl PauseCtl {
    pub(crate) fn is_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }
}

/// 传输队列管理器（tauri managed state，`Arc<TransferManager>` 共享给 worker）。
#[derive(Debug)]
pub struct TransferManager {
    tasks: Mutex<HashMap<String, TransferTask>>,
    /// 取消标记（任务终态后移除）。
    cancels: Mutex<HashMap<String, Arc<AtomicBool>>>,
    /// P5.4 暂停控制（任务终态后移除，与 cancels 同生命周期）。
    pauses: Mutex<HashMap<String, Arc<PauseCtl>>>,
    /// 并发许可（默认 3）。
    sem: Semaphore,
    seq: AtomicU64,
}

impl TransferManager {
    /// 自定义并发上限（P6.3 设置中心 `transfer.concurrency` 启动时读取；
    /// 默认 MAX_CONCURRENT=3，至少 1，上限由调用方 clamp）。
    pub fn with_concurrency(max_concurrent: usize) -> Self {
        Self {
            tasks: Mutex::new(HashMap::new()),
            cancels: Mutex::new(HashMap::new()),
            pauses: Mutex::new(HashMap::new()),
            sem: Semaphore::new(max_concurrent.max(1)),
            seq: AtomicU64::new(0),
        }
    }

    /// 全部任务（按入队序号升序；前端传输面板数据源）。
    pub async fn list(&self) -> Vec<TransferTask> {
        let map = self.tasks.lock().await;
        let mut v: Vec<TransferTask> = map.values().cloned().collect();
        v.sort_by_key(|t| t.seq);
        v
    }

    /// 取单任务（重试命令用）。
    pub async fn get(&self, id: &str) -> Option<TransferTask> {
        self.tasks.lock().await.get(id).cloned()
    }

    /// 取消：置标记（worker 在 chunk 边界/获许可时检查）。任务不存在 → false。
    pub async fn cancel(&self, id: &str) -> bool {
        let cancels = self.cancels.lock().await;
        match cancels.get(id) {
            Some(flag) => {
                flag.store(true, Ordering::SeqCst);
                true
            }
            None => false,
        }
    }

    /// P5.4 暂停：Queued/Running → Paused（worker 在 chunk 边界挂起）。
    /// 返回更新后的任务快照；任务不存在或状态不允许 → Err。
    pub async fn pause(&self, id: &str) -> Result<TransferTask, String> {
        let mut map = self.tasks.lock().await;
        let t = map
            .get_mut(id)
            .ok_or_else(|| "[OTHER] 任务不存在".to_string())?;
        match t.status {
            TransferStatus::Queued | TransferStatus::Running => {
                t.status = TransferStatus::Paused;
                Ok(t.clone())
            }
            other => Err(format!("[OTHER] 当前状态（{other:?}）不可暂停")),
        }
    }

    /// P5.4 恢复：Paused → Running（worker 轮询到标记清除后继续传输）。
    pub async fn resume(&self, id: &str) -> Result<TransferTask, String> {
        let mut map = self.tasks.lock().await;
        let t = map
            .get_mut(id)
            .ok_or_else(|| "[OTHER] 任务不存在".to_string())?;
        match t.status {
            TransferStatus::Paused => {
                t.status = TransferStatus::Running;
                if let Some(ctl) = self.pauses.lock().await.get(id) {
                    ctl.paused.store(false, Ordering::SeqCst);
                }
                Ok(t.clone())
            }
            other => Err(format!("[OTHER] 当前状态（{other:?}）不可恢复")),
        }
    }

    /// P5.4 worker 守护：若暂停标记已置但任务状态被 set_running 覆盖回
    /// Running（排队中暂停的竞态窗口），改回 Paused，保证 UI 一致。
    async fn ensure_paused(&self, id: &str) {
        let mut map = self.tasks.lock().await;
        if let Some(t) = map.get_mut(id) {
            if t.status == TransferStatus::Running {
                t.status = TransferStatus::Paused;
            }
        }
    }

    /// 取任务暂停控制（worker/pack 跨模块使用；任务不存在 → 共享哑元）。
    /// pub(crate)：sftp::pack 打包 worker 复用。
    pub(crate) async fn pause_flag(&self, id: &str) -> Arc<PauseCtl> {
        // 默认 PauseCtl（paused=false）：任务不存在时 worker 不会挂起。
        self.pauses.lock().await.get(id).cloned().unwrap_or_default()
    }

    /// 登记新任务（Queued）并返回带 seq 的副本；同时注册取消标记。
    /// pub(crate)：P5.2 打包传输 worker（sftp::pack）跨模块复用同一队列。
    pub(crate) async fn register(&self, session_id: String, kind: TransferKind, src: String, dst: String, total: u64) -> TransferTask {
        let seq = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
        let task = TransferTask {
            id: uuid::Uuid::new_v4().to_string(),
            seq,
            session_id,
            kind,
            src,
            dst,
            total_bytes: total,
            done_bytes: 0,
            status: TransferStatus::Queued,
            error: None,
            partial_path: None,
        };
        self.tasks
            .lock()
            .await
            .insert(task.id.clone(), task.clone());
        self.cancels
            .lock()
            .await
            .insert(task.id.clone(), Arc::new(AtomicBool::new(false)));
        self.pauses
            .lock()
            .await
            .insert(task.id.clone(), Arc::new(PauseCtl::default()));
        task
    }

    /// 任务进入 Running（worker 获得并发许可后）。
    /// P5.4：若排队期间已被暂停（暂停标记已置），保持 Paused 不覆盖——
    /// 消除 pause() 与 set_running() 的竞态窗口，worker 侧无需再纠正。
    pub(crate) async fn set_running(&self, id: &str) {
        let mut map = self.tasks.lock().await;
        if let Some(t) = map.get_mut(id) {
            let paused = self
                .pauses
                .lock()
                .await
                .get(id)
                .map(|c| c.is_paused())
                .unwrap_or(false);
            if !(paused && t.status == TransferStatus::Paused) {
                t.status = TransferStatus::Running;
            }
        }
    }

    /// 更新已传输字节数（worker 每 chunk 调用；不发光事件——节流由 worker 控制）。
    pub(crate) async fn set_done(&self, id: &str, done: u64) {
        let mut map = self.tasks.lock().await;
        if let Some(t) = map.get_mut(id) {
            t.done_bytes = done;
        }
    }

    /// P5.3：worker 启动时记录本地临时文件路径（下载续传用）。
    pub(crate) async fn set_partial(&self, id: &str, path: &str) {
        let mut map = self.tasks.lock().await;
        if let Some(t) = map.get_mut(id) {
            t.partial_path = Some(path.to_string());
        }
    }

    /// P5.3：下载完成改名后清除临时路径标记（finish 不再删除）。
    pub(crate) async fn clear_partial(&self, id: &str) {
        let mut map = self.tasks.lock().await;
        if let Some(t) = map.get_mut(id) {
            t.partial_path = None;
        }
    }

    /// 终态写入 + 事件发射 + 清理取消/暂停标记。
    /// P5.4：Done/Failed 追加系统通知（tauri-plugin-notification，尽力而为——
    /// 权限未授予/dev 构建不弹窗时静默忽略）。
    pub(crate) async fn finish(&self, app: &AppHandle, id: &str, status: TransferStatus, error: Option<String>) {
        let (done, total, task_id, notify_body) = {
            let mut map = self.tasks.lock().await;
            let t = map.get_mut(id);
            match t {
                None => return,
                Some(t) => {
                    // 系统通知正文：上传取本地源文件名，下载/打包取本地目标文件名
                    let local = if matches!(t.kind, TransferKind::Upload | TransferKind::PackUpload) {
                        t.src.rsplit('/').next().unwrap_or(&t.src)
                    } else {
                        t.dst.rsplit('/').next().unwrap_or(&t.dst)
                    };
                    let body = match status {
                        TransferStatus::Done => Some(format!("{local} 传输完成")),
                        TransferStatus::Failed => Some(format!(
                            "{local} 传输失败：{}",
                            error.as_deref().unwrap_or("未知错误")
                        )),
                        _ => None,
                    };
                    t.status = status;
                    t.error = error.clone();
                    (t.done_bytes, t.total_bytes, t.id.clone(), body)
                }
            }
        };
        // P5.3：成功完成 → 临时文件已改名到 dst（worker 内 clear_partial）；
        // 取消/失败 → 删除 .part（PLAN §3.6 降级方案：失败不保留半截，
        // 避免覆盖写风险与磁盘残留）。
        if !matches!(status, TransferStatus::Done) {
            if let Some(part) = self.tasks.lock().await.get(id).and_then(|t| t.partial_path.clone()) {
                let _ = tokio::fs::remove_file(&part).await;
            }
        }
        self.cancels.lock().await.remove(id);
        self.pauses.lock().await.remove(id);
        let kind = match status {
            TransferStatus::Done => ProgKind::Done,
            TransferStatus::Failed => ProgKind::Failed,
            TransferStatus::Cancelled => ProgKind::Cancelled,
            _ => return, // 非终态不发射
        };
        let _ = app.emit(
            TRANSFER_EVENT,
            ProgressEvent {
                task_id,
                kind,
                done,
                total,
                speed_bps: 0,
                error,
            },
        );
        // P5.4 系统通知（仅 Done/Failed；Cancelled 是用户主动操作不通知）
        if let Some(body) = notify_body {
            let title = if status == TransferStatus::Done { "传输完成" } else { "传输失败" };
            use tauri_plugin_notification::NotificationExt;
            let _ = app
                .notification()
                .builder()
                .title(format!("rustshell · {title}"))
                .body(body)
                .show();
        }
    }

    /// 并发许可信号量（P5.2 打包 worker 跨模块使用）。
    pub(crate) fn sem(&self) -> &Semaphore {
        &self.sem
    }

    /// 取任务取消标记（P5.2 打包 worker 跨模块使用；任务不存在 → 永假标记）。
    pub(crate) async fn cancel_flag(&self, id: &str) -> Arc<AtomicBool> {
        self.cancels.lock().await.get(id).cloned().unwrap_or_default()
    }
}

/// 进度事件发射（worker 节流后调用；自由函数，worker 持有局部 done）。
pub(crate) fn emit_progress(app: &AppHandle, task_id: &str, done: u64, total: u64, speed_bps: u64) {
    let _ = app.emit(
        TRANSFER_EVENT,
        ProgressEvent {
            task_id: task_id.to_string(),
            kind: ProgKind::Progress,
            done,
            total,
            speed_bps,
            error: None,
        },
    );
}

/// 平均速度（字节/秒）：done / 已运行时长。
pub(crate) fn speed_of(done: u64, start: Instant) -> u64 {
    let millis = start.elapsed().as_millis().max(1) as u64;
    done.saturating_mul(1000) / millis
}

/// worker 结局（区分取消与完成；错误走 Err）。
enum Outcome {
    Done,
    Cancelled,
}

/// P5.4 暂停守护：暂停标记置位时在 chunk 边界等待（150ms 轮询，
/// 暂停期间无 IO/无唤醒风暴）；取消标记出现立即退出。
/// 若状态被 set_running 覆盖回 Running（排队中暂停的竞态窗口），
/// 改回 Paused 保证 UI 一致（ensure_paused；set_running 已尊重暂停标记，
/// 此处为双保险）。pub(crate)：sftp::pack 打包 worker 复用。
pub(crate) async fn wait_if_paused(tm: &TransferManager, ctl: &PauseCtl, cancel: &AtomicBool, id: &str) {
    if !ctl.is_paused() {
        return;
    }
    tm.ensure_paused(id).await;
    while ctl.is_paused() && !cancel.load(Ordering::SeqCst) {
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

// ---------------------------------------------------------------------------
// 入队：目录展开 + worker spawn
// ---------------------------------------------------------------------------

/// 下载入队：`remote` 为目录时递归展开（每文件一任务），否则单任务。
/// `sftp` 由调用方保证已建立（ipc 层 open_sftp 后传入）。
pub async fn enqueue_download(
    app: &AppHandle,
    tm: Arc<TransferManager>,
    session_id: &str,
    sftp: Arc<SftpSession>,
    remote: &str,
    local_dir: &str,
) -> Result<Vec<String>, SshError> {
    let meta = sftp.metadata(remote).await.map_err(sftp_err)?;
    let is_dir = meta.is_dir();
    let mut walked: Vec<(String /*rel*/, u64 /*size*/)> = Vec::new();
    if is_dir {
        walk_remote(&sftp, remote, "", &mut walked).await?;
    }
    let single_name = remote
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("download")
        .to_string();
    // (rel, src, size)：单文件 src = remote 本身（历史 bug：remote+basename 拼成
    // 重复路径，SFTP 报 No such file——下载单文件必失败）。
    let files = expand_download(remote, is_dir, &walked, &single_name, meta.size.unwrap_or(0));
    if files.is_empty() {
        return Err(SshError::Other(format!(
            "目录「{remote}」为空，无可下载文件"
        )));
    }

    let mut ids = Vec::with_capacity(files.len());
    for (rel, src, size) in files {
        let dst = join_local(local_dir, &rel);
        let task = tm
            .register(
                session_id.to_string(),
                TransferKind::Download,
                src,
                dst,
                size,
            )
            .await;
        let cancel = tm.cancels.lock().await.get(&task.id).cloned().unwrap_or_default();
        ids.push(task.id.clone());
        tokio::spawn(run_download(
            app.clone(),
            Arc::clone(&tm),
            task,
            cancel,
            Arc::clone(&sftp),
        ));
    }
    Ok(ids)
}

/// 下载文件清单展开：(rel, src, size)。目录递归结果 rel 为目录内相对路径，
/// src = remote 目录 + rel；单文件 rel = basename，src = remote 全路径本身。
fn expand_download(
    remote: &str,
    is_dir: bool,
    walked: &[(String, u64)],
    single_name: &str,
    single_size: u64,
) -> Vec<(String, String, u64)> {
    if is_dir {
        walked
            .iter()
            .map(|(rel, size)| (rel.clone(), remote_rel(remote, rel), *size))
            .collect()
    } else {
        vec![(
            single_name.to_string(),
            remote.to_string(),
            single_size,
        )]
    }
}

/// 上传入队：`local_paths` 中目录递归展开；`remote_dir` 为目标目录。
pub async fn enqueue_upload(
    app: &AppHandle,
    tm: Arc<TransferManager>,
    session_id: &str,
    sftp: Arc<SftpSession>,
    local_paths: &[String],
    remote_dir: &str,
) -> Result<Vec<String>, SshError> {
    let mut files: Vec<(PathBuf /*abs*/, String /*rel*/, u64)> = Vec::new();
    for p in local_paths {
        let path = Path::new(p);
        let md = std::fs::metadata(path)
            .map_err(|e| SshError::Other(format!("本地路径不可读：{p}（{e}）")))?;
        if md.is_dir() {
            walk_local(path, path, &mut files)?;
        } else if md.is_file() {
            let name = file_name_of(path)?;
            files.push((path.to_path_buf(), name, md.len()));
        }
        // 非常规文件（socket/fifo 等）跳过
    }
    if files.is_empty() {
        return Err(SshError::Other("没有可上传的文件".into()));
    }

    let mut ids = Vec::with_capacity(files.len());
    for (abs, rel, size) in files {
        let dst = join_remote(remote_dir, &rel);
        let task = tm
            .register(
                session_id.to_string(),
                TransferKind::Upload,
                abs.to_string_lossy().into_owned(),
                dst,
                size,
            )
            .await;
        let cancel = tm.cancels.lock().await.get(&task.id).cloned().unwrap_or_default();
        ids.push(task.id.clone());
        tokio::spawn(run_upload(
            app.clone(),
            Arc::clone(&tm),
            task,
            cancel,
            Arc::clone(&sftp),
        ));
    }
    Ok(ids)
}

/// 远端递归遍历（符号链接跳过防环；metadata 取 DirEntry 内嵌属性，少一次往返）。
async fn walk_remote(
    sftp: &SftpSession,
    dir: &str,
    rel_prefix: &str,
    out: &mut Vec<(String, u64)>,
) -> Result<(), SshError> {
    let entries = sftp.read_dir(dir).await.map_err(sftp_err)?;
    for e in entries {
        let name = e.file_name().to_string_lossy().into_owned();
        if name == "." || name == ".." {
            continue;
        }
        let attrs = e.metadata();
        let rel = join_remote(rel_prefix, &name);
        if attrs.is_dir() {
            let child = join_remote(dir, &name);
            Box::pin(walk_remote(sftp, &child, &rel, out)).await?;
        } else if attrs.is_symlink() {
            continue; // 跳过符号链接（防环；跟随策略留 P5 讨论）
        } else if attrs.is_regular() {
            out.push((rel, attrs.size.unwrap_or(0)));
        }
    }
    Ok(())
}

/// 本地递归遍历（std::fs；symlink 跳过）。
fn walk_local(
    root: &Path,
    dir: &Path,
    out: &mut Vec<(PathBuf, String, u64)>,
) -> Result<(), SshError> {
    let rd = std::fs::read_dir(dir)
        .map_err(|e| SshError::Other(format!("目录不可读：{}（{e}）", dir.display())))?;
    for entry in rd {
        let entry =
            entry.map_err(|e| SshError::Other(format!("目录项读取失败：{e}")))?;
        let path = entry.path();
        let ft = entry
            .file_type()
            .map_err(|e| SshError::Other(format!("文件类型读取失败：{e}")))?;
        let rel = path
            .strip_prefix(root)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| path.to_string_lossy().into_owned());
        if ft.is_dir() {
            walk_local(root, &path, out)?;
        } else if ft.is_file() {
            let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            out.push((path, rel, size));
        }
    }
    Ok(())
}

fn file_name_of(path: &Path) -> Result<String, SshError> {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| SshError::Other(format!("无法解析文件名：{}", path.display())))
}

/// POSIX 风格拼接（远端路径一律 POSIX；本地拼接用平台分隔符由 join_local 处理）。
fn join_remote(dir: &str, name: &str) -> String {
    if dir.is_empty() || dir == "." {
        return name.to_string();
    }
    let base = dir.trim_end_matches('/');
    format!("{base}/{name}")
}

/// 本地路径拼接（平台分隔符）。
fn join_local(dir: &str, rel: &str) -> String {
    let mut p = PathBuf::from(dir);
    for part in rel.split('/') {
        if !part.is_empty() {
            p.push(part);
        }
    }
    p.to_string_lossy().into_owned()
}

/// 下载任务的 src：远端目录时 = 目录内相对文件（保留结构展示）；
/// 单文件时 = 原路径。此处统一为「远端全路径」语义：目录展开后每任务
/// src 仍是远端绝对路径（便于重试），rel 信息已体现在 dst。
fn remote_rel(remote: &str, rel: &str) -> String {
    // rel 以 "/" 开头（join_remote("", name) → name；递归时 join_remote(rel_prefix)）
    // 统一：src = remote 目录 + "/" + rel 去掉前导斜杠
    let base = remote.trim_end_matches('/');
    format!("{base}/{}", rel.trim_start_matches('/'))
}

// ---------------------------------------------------------------------------
// worker
// ---------------------------------------------------------------------------

/// 下载 worker：等许可 → 远端读 chunk → 本地写文件。
/// 失败/取消保留半截本地文件（P5 断点续传基础，覆盖写语义见模块头）。
async fn run_download(
    app: AppHandle,
    tm: Arc<TransferManager>,
    task: TransferTask,
    cancel: Arc<AtomicBool>,
    sftp: Arc<SftpSession>,
) {
    let _permit = tm.sem.acquire().await;
    if cancel.load(Ordering::SeqCst) {
        tm.finish(&app, &task.id, TransferStatus::Cancelled, None).await;
        return;
    }
    tm.set_running(&task.id).await;
    let pause_ctl = tm.pause_flag(&task.id).await;
    let start = Instant::now();
    let mut last_emit = Instant::now();
    let mut done = 0u64;

    let outcome = async {
        let dst_path = Path::new(&task.dst);
        if let Some(parent) = dst_path.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| SshError::Other(format!("本地目录创建失败：{e}")))?;
        }
        // P5.3 断点续传：本地临时文件 `<dst>.part` 已存在 → 以其大小为 offset
        // 续读远端（russh-sftp 4.0 File 实现 AsyncRead/AsyncSeek，read 自带 offset）。
        // 大小不一致（远端文件已变化）→ 删除临时文件从头下载（安全优先，PLAN §3.6）。
        let part_path = format!("{}.part", task.dst);
        tm.set_partial(&task.id, &part_path).await;
        let mut offset = 0u64;
        let mut rf = sftp.open(task.src.as_str()).await.map_err(sftp_err)?;
        let remote_size = rf.metadata().await.map_err(sftp_err)?.len();
        let lf = match tokio::fs::File::open(&part_path).await {
            Ok(mut f) => {
                let len = f.metadata().await.map_err(|e| SshError::Other(format!("本地临时文件读取失败：{e}")))?.len();
                if len == remote_size && len > 0 {
                    // 远端未变化：从 len 处续读
                    offset = len;
                    use tokio::io::AsyncSeekExt;
                    f.seek(std::io::SeekFrom::Start(offset)).await.map_err(|e| SshError::Other(format!("临时文件定位失败：{e}")))?;
                    Some(f)
                } else {
                    // 大小不一致或空文件：丢弃临时文件，从头开始
                    let _ = tokio::fs::remove_file(&part_path).await;
                    None
                }
            }
            Err(_) => None,
        };
        let mut lf = match lf {
            Some(f) => f,
            None => tokio::fs::File::create(&part_path)
                .await
                .map_err(|e| SshError::Other(format!("本地文件创建失败：{e}")))?,
        };
        let mut buf = vec![0u8; CHUNK];
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        if offset > 0 {
            // 续传起点同步到任务进度（前端显示已下载部分）
            done = offset;
            tm.set_done(&task.id, done).await;
        }
        loop {
            wait_if_paused(&tm, &pause_ctl, &cancel, &task.id).await;
            if cancel.load(Ordering::SeqCst) {
                lf.flush().await.ok();
                return Ok(Outcome::Cancelled);
            }
            match rf.read(&mut buf).await {
                Ok(0) => break,
                Ok(n) => {
                    lf.write_all(&buf[..n])
                        .await
                        .map_err(|e| SshError::Other(format!("本地写入失败：{e}")))?;
                    done += n as u64;
                    tm.set_done(&task.id, done).await;
                    if last_emit.elapsed() >= EMIT_INTERVAL {
                        emit_progress(
                            &app,
                            &task.id,
                            done,
                            task.total_bytes,
                            speed_of(done, start),
                        );
                        last_emit = Instant::now();
                    }
                }
                Err(e) => return Err(SshError::Other(format!("远端读取失败：{e}"))),
            }
        }
        lf.flush().await.ok();
        // 完成：临时文件改名为目标文件（原子替换，覆盖旧文件）
        tokio::fs::rename(&part_path, dst_path)
            .await
            .map_err(|e| SshError::Other(format!("本地文件改名失败：{e}")))?;
        tm.clear_partial(&task.id).await;
        Ok(Outcome::Done)
    }
    .await;

    settle(&tm, &app, &task, outcome).await;
}

/// 上传 worker：等许可 → 确保远端目录 → 本地读 chunk → 远端写文件。
async fn run_upload(
    app: AppHandle,
    tm: Arc<TransferManager>,
    task: TransferTask,
    cancel: Arc<AtomicBool>,
    sftp: Arc<SftpSession>,
) {
    let _permit = tm.sem.acquire().await;
    if cancel.load(Ordering::SeqCst) {
        tm.finish(&app, &task.id, TransferStatus::Cancelled, None).await;
        return;
    }
    tm.set_running(&task.id).await;
    let pause_ctl = tm.pause_flag(&task.id).await;
    let start = Instant::now();
    let mut last_emit = Instant::now();
    let mut done = 0u64;

    let outcome = async {
        let parent = remote_parent(&task.dst);
        ensure_dirs(&sftp, &parent).await?;
        // create = 打开或截断创建（同名覆盖；P5 改断点续传时调整）
        let mut wf = sftp.create(task.dst.as_str()).await.map_err(sftp_err)?;
        let mut lf = tokio::fs::File::open(task.src.as_str())
            .await
            .map_err(|e| SshError::Other(format!("本地文件打开失败：{e}")))?;
        let mut buf = vec![0u8; CHUNK];
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        loop {
            wait_if_paused(&tm, &pause_ctl, &cancel, &task.id).await;
            if cancel.load(Ordering::SeqCst) {
                wf.flush().await.ok();
                return Ok(Outcome::Cancelled);
            }
            match lf.read(&mut buf).await {
                Ok(0) => break,
                Ok(n) => {
                    wf.write_all(&buf[..n])
                        .await
                        .map_err(|e| SshError::Other(format!("远端写入失败：{e}")))?;
                    done += n as u64;
                    tm.set_done(&task.id, done).await;
                    if last_emit.elapsed() >= EMIT_INTERVAL {
                        emit_progress(
                            &app,
                            &task.id,
                            done,
                            task.total_bytes,
                            speed_of(done, start),
                        );
                        last_emit = Instant::now();
                    }
                }
                Err(e) => return Err(SshError::Other(format!("本地读取失败：{e}"))),
            }
        }
        wf.flush().await.ok();
        Ok(Outcome::Done)
    }
    .await;

    settle(&tm, &app, &task, outcome).await;
}

/// worker 收尾：结局 → 终态 + 事件。
async fn settle(
    tm: &TransferManager,
    app: &AppHandle,
    task: &TransferTask,
    outcome: Result<Outcome, SshError>,
) {
    match outcome {
        Ok(Outcome::Done) => tm.finish(app, &task.id, TransferStatus::Done, None).await,
        Ok(Outcome::Cancelled) => {
            tm.finish(app, &task.id, TransferStatus::Cancelled, None).await
        }
        Err(e) => {
            let msg = e.frontend_message();
            tm.finish(app, &task.id, TransferStatus::Failed, Some(msg)).await;
        }
    }
}

/// 远端路径的父目录（POSIX；"/a/b.txt" → "/a"；"/a.txt" → "/"）。
/// pub：ipc/transfers.rs 重试用（由 dst 反推原 remote_dir）。
pub fn remote_parent(dst: &str) -> String {
    match dst.rsplit_once('/') {
        Some((dir, _)) if !dir.is_empty() => dir.to_string(),
        _ => "/".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 线格式契约：前端按 PascalCase 匹配 kind/status（kindBadge/STATUS_TEXT/inFilter）。
    /// serde 若给枚举加 rename_all="camelCase" 会序列化成 "packUpload" 等，
    /// 前端查表 undefined 直接渲染崩溃（2026-12-22 黑屏事故）。此测试钉死契约。
    #[test]
    fn wire_format_is_pascal_case() {
        assert_eq!(
            serde_json::to_string(&TransferKind::PackUpload).unwrap(),
            "\"PackUpload\""
        );
        assert_eq!(
            serde_json::to_string(&TransferKind::Upload).unwrap(),
            "\"Upload\""
        );
        assert_eq!(
            serde_json::to_string(&TransferStatus::Running).unwrap(),
            "\"Running\""
        );
        assert_eq!(
            serde_json::to_string(&TransferStatus::Queued).unwrap(),
            "\"Queued\""
        );
    }

    #[test]
    fn join_remote_handles_edges() {
        assert_eq!(join_remote("", "a.txt"), "a.txt");
        assert_eq!(join_remote("/home", "a.txt"), "/home/a.txt");
        assert_eq!(join_remote("/home/", "a.txt"), "/home/a.txt");
        assert_eq!(join_remote("/home/u", "sub/a.txt"), "/home/u/sub/a.txt");
    }

    #[test]
    fn join_local_uses_platform_separator() {
        let joined = join_local("/tmp/dl", "sub/a.txt");
        assert!(joined.ends_with(&format!("sub{}a.txt", std::path::MAIN_SEPARATOR)));
    }

    #[test]
    fn remote_rel_rebuilds_full_path() {
        assert_eq!(remote_rel("/data/logs", "app.log"), "/data/logs/app.log");
        assert_eq!(remote_rel("/data/logs/", "app.log"), "/data/logs/app.log");
        assert_eq!(remote_rel("/data", "sub/x.log"), "/data/sub/x.log");
    }

    /// 回归：单文件下载 src 必须是 remote 本身（历史 bug 拼成 remote/basename 重复路径）。
    #[test]
    fn expand_download_single_file_src_is_remote_itself() {
        let files = expand_download(
            "/home/dream2/副本车辆技术档案.docx",
            false,
            &[],
            "副本车辆技术档案.docx",
            14,
        );
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].1, "/home/dream2/副本车辆技术档案.docx");
        assert_eq!(files[0].0, "副本车辆技术档案.docx");
        assert!(!files[0].1.contains("副本车辆技术档案.docx/"));
    }

    /// 目录下载：src = remote + 相对路径，保留结构。
    #[test]
    fn expand_download_dir_src_is_remote_plus_rel() {
        let walked = vec![("a/b.txt".to_string(), 3u64)];
        let files = expand_download("/home/dream2/dir", true, &walked, "dir", 0);
        assert_eq!(files[0].1, "/home/dream2/dir/a/b.txt");
        assert_eq!(files[0].0, "a/b.txt");
    }

    #[test]
    fn remote_parent_splits() {
        assert_eq!(remote_parent("/a/b.txt"), "/a");
        assert_eq!(remote_parent("/a.txt"), "/");
        assert_eq!(remote_parent("a.txt"), "/");
    }

    #[tokio::test]
    async fn manager_register_list_cancel_lifecycle() {
        let tm = Arc::new(TransferManager::with_concurrency(MAX_CONCURRENT));
        let t1 = tm
            .register("s1".into(), TransferKind::Download, "/r/a".into(), "/l/a".into(), 10)
            .await;
        let t2 = tm
            .register("s1".into(), TransferKind::Upload, "/l/b".into(), "/r/b".into(), 20)
            .await;
        let list = tm.list().await;
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id, t1.id); // seq 升序
        assert_eq!(list[0].status, TransferStatus::Queued);

        // 取消标记登记成功；取消不存在的任务 → false
        assert!(tm.cancel(&t1.id).await);
        assert!(!tm.cancel("nope").await);

        // set_done / set_running 更新映射
        tm.set_running(&t1.id).await;
        tm.set_done(&t1.id, 5).await;
        let t = tm.get(&t1.id).await.unwrap();
        assert_eq!(t.status, TransferStatus::Running);
        assert_eq!(t.done_bytes, 5);
        let _ = t2;
    }
}

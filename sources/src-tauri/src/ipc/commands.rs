//! 命令系统 IPC（P4，PLAN §2.5/§3.8）：模板/快捷命令 CRUD、历史、
//! batch_exec（exec 通道并发流式）、run_template（参数化执行聚合返回）。
//!
//! 执行核心：对每个选中会话在数据连接上另开 **exec 通道**（manager.monitor_handle
//! 懒建立第二条 SSH 连接；失败按会话报错，不影响其他会话），不复用终端 shell 通道。
//!
//! 输出读取用手动 `channel.wait()` 消息循环而非 make_reader()：russh 的 ChannelRx
//! 会丢弃非 Data 消息（channels/io/rx.rs `_ =>` 分支）且 Eof 后 receiver 关闭、
//! ExitStatus 全丢，无法分离 stdout/stderr。
//! - `ChannelMsg::Data` → Stdout 块；
//! - `ChannelMsg::ExtendedData { ext: 1 }` → Stderr 块（RFC 4254：1=stderr）；
//! - `ChannelMsg::ExitStatus` → 记录退出码（服务端未上报则 None，前端不着色）；
//! - `ChannelMsg::Eof` → 继续等（exit-status 可能在其后）；`None` → 通道关闭结束。

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use futures::future::join_all;
use russh::client::Handle as RusshHandle;
use russh::ChannelMsg;
use serde::{Deserialize, Serialize};
use tauri::{ipc::Channel, State};

use crate::ssh::client::SshHandler;
use crate::ssh::manager::SessionManager;
use crate::store::{dao, Db};
use crate::templates;

/// 批量执行 chunk 类型（PLAN §2.5 FrontEvent::Batch: Stdout|Stderr|Exit）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BatchKind {
    Stdout,
    Stderr,
    Exit,
}

/// 批量执行流式 chunk（Channel 载荷，camelCase）。
/// Exit.text：正常退出 = 退出码字符串（"0"/"1"/…）；执行失败 = 错误消息；
/// 服务端未上报退出码 = 空串。前端判定：text 可 parse 为 i32 → 按退出码着色，
/// 否则按错误显示。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchChunk {
    pub session_id: String,
    pub kind: BatchKind,
    pub text: String,
}

/// run_template 聚合返回：每会话完整结果（直接返回，不流式）。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionOutcome {
    pub session_id: String,
    pub session_name: String,
    /// 退出码；None = 会话未执行（error）或服务端未上报。
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    /// 会话级错误（连接失败/命令未接受等）；执行成功为 None。
    pub error: Option<String>,
}

// ---- CRUD（模板 / 快捷命令 / 历史）----

#[tauri::command]
pub async fn list_templates(db: State<'_, Db>) -> Result<Vec<dao::Template>, String> {
    db.list_templates().await.map_err(|e| format!("{e:#}"))
}

#[tauri::command]
pub async fn save_template(
    db: State<'_, Db>,
    input: dao::TemplateInput,
) -> Result<dao::Template, String> {
    db.save_template(&input).await.map_err(|e| format!("{e:#}"))
}

#[tauri::command]
pub async fn delete_template(db: State<'_, Db>, id: String) -> Result<(), String> {
    db.delete_template(&id).await.map_err(|e| format!("{e:#}"))
}

#[tauri::command]
pub async fn list_quick(db: State<'_, Db>) -> Result<Vec<dao::QuickCmd>, String> {
    db.list_quick().await.map_err(|e| format!("{e:#}"))
}

#[tauri::command]
pub async fn save_quick(
    db: State<'_, Db>,
    input: dao::QuickCmdInput,
) -> Result<dao::QuickCmd, String> {
    db.save_quick(&input).await.map_err(|e| format!("{e:#}"))
}

#[tauri::command]
pub async fn delete_quick(db: State<'_, Db>, id: String) -> Result<(), String> {
    db.delete_quick(&id).await.map_err(|e| format!("{e:#}"))
}

#[tauri::command]
pub async fn list_history(
    db: State<'_, Db>,
    session_id: Option<String>,
    limit: Option<i64>,
) -> Result<Vec<dao::HistoryItem>, String> {
    let limit = limit.unwrap_or(100).clamp(1, 500);
    db.list_history(session_id.as_deref(), limit)
        .await
        .map_err(|e| format!("{e:#}"))
}

/// 显式发送记录（P4.5 补全输入框）：用户经命令输入框提交命令时入库。
/// 空命令忽略（dao 层兜底）；同会话最近相同命令去重。
#[tauri::command]
pub async fn add_history(
    db: State<'_, Db>,
    session_id: Option<String>,
    cmd: String,
) -> Result<(), String> {
    db.add_history(session_id.as_deref(), &cmd)
        .await
        .map_err(|e| format!("{e:#}"))
}

// ---- 执行核心 ----

/// 阶段一：并发解析数据连接句柄（懒建立；known_hosts 未确认 → HOSTKEY 错误）。
/// 必须在命令内完成（State 有效期），返回 (sid, 结果) 与选择顺序一致。
async fn resolve_handles(
    db: &Db,
    mgr: &SessionManager,
    session_ids: &[String],
) -> Vec<(String, Result<(dao::Session, Arc<RusshHandle<SshHandler>>), String>)> {
    let futs = session_ids.iter().map(|sid| {
        let sid = sid.clone();
        async move {
            let session = match db.get_session(&sid).await {
                Ok(Some(s)) => s,
                Ok(None) => return Err(format!("会话不存在：{sid}")),
                Err(e) => return Err(format!("{e:#}")),
            };
            match mgr.monitor_handle(&session).await {
                Ok(handle) => Ok((session, handle)),
                Err(e) => Err(e.frontend_message()),
            }
        }
    });
    join_all(futs)
        .await
        .into_iter()
        .zip(session_ids.iter().cloned())
        .map(|(r, sid)| (sid, r))
        .collect()
}

/// 在数据连接句柄上执行命令：手动 wait() 消息循环，输出按消息经 push 推给前端。
/// 返回 (exit_code, stdout 全量, stderr 全量, error)。
async fn exec_streaming(
    handle: &RusshHandle<SshHandler>,
    command: &str,
    mut push: impl FnMut(BatchKind, String),
) -> (Option<i32>, String, String, Option<String>) {
    let mut channel = match handle.channel_open_session().await {
        Ok(c) => c,
        Err(e) => {
            return (
                None,
                String::new(),
                String::new(),
                Some(format!("打开 exec 通道失败：{e}")),
            )
        }
    };
    if let Err(e) = channel.exec(false, command).await {
        return (
            None,
            String::new(),
            String::new(),
            Some(format!("发送 exec 请求失败：{e}")),
        );
    }
    let mut stdout = String::new();
    let mut stderr = String::new();
    let mut exit_code = None;
    while let Some(msg) = channel.wait().await {
        match msg {
            ChannelMsg::Data { data } => {
                let text = String::from_utf8_lossy(&data).into_owned();
                stdout.push_str(&text);
                push(BatchKind::Stdout, text);
            }
            ChannelMsg::ExtendedData { data, ext } if ext == 1 => {
                let text = String::from_utf8_lossy(&data).into_owned();
                stderr.push_str(&text);
                push(BatchKind::Stderr, text);
            }
            ChannelMsg::ExitStatus { exit_status } => {
                exit_code = Some(exit_status as i32);
            }
            ChannelMsg::Eof => {} // exit-status 可能在 eof 之后，继续等通道关闭
            _ => {}
        }
    }
    (exit_code, stdout, stderr, None)
}

/// 单会话执行：exec_streaming + 历史入库（成功失败都入——用户确实执行过该命令；
/// dao 对同会话最近相同命令去重）。`push` 为 batch_exec 的流式 chunk 通道；
/// run_template 传 None（直接返回模式，不流式）。
async fn run_one(
    db: Db,
    handle: Arc<RusshHandle<SshHandler>>,
    session_id: String,
    session_name: String,
    command: String,
    push: Option<Channel<BatchChunk>>,
) -> SessionOutcome {
    let (exit_code, stdout, stderr, error) = exec_streaming(
        &handle,
        &command,
        |kind, text| {
            if let Some(ch) = &push {
                let _ = ch.send(BatchChunk {
                    session_id: session_id.clone(),
                    kind,
                    text,
                });
            }
        },
    )
    .await;
    // Exit chunk：退出码字符串（正常）/ 错误消息（执行失败）/ 空串（服务端未上报）
    let exit_text = match (&error, exit_code) {
        (Some(e), _) => e.clone(),
        (None, Some(c)) => c.to_string(),
        (None, None) => String::new(),
    };
    if let Some(ch) = &push {
        let _ = ch.send(BatchChunk {
            session_id: session_id.clone(),
            kind: BatchKind::Exit,
            text: exit_text,
        });
    }
    let _ = db.add_history(Some(&session_id), &command).await;
    SessionOutcome {
        session_id,
        session_name,
        exit_code,
        stdout,
        stderr,
        error,
    }
}

// ---- 批量执行 / 模板执行 ----

/// 批量执行（PLAN §2.5/§3.8）：对每个选中会话各开 exec 通道（不复用终端 shell
/// 通道）并发执行，经 Channel<BatchChunk> 流式推送 stdout/stderr/exit。
/// 已知局限：无单会话超时/取消（服务端挂起会阻塞该任务，属 P4 范围外）。
#[tauri::command]
pub async fn batch_exec(
    db: State<'_, Db>,
    mgr: State<'_, SessionManager>,
    session_ids: Vec<String>,
    command: String,
    on_result: Channel<BatchChunk>,
) -> Result<(), String> {
    let command = command.trim().to_string();
    if command.is_empty() {
        return Err("命令不能为空".into());
    }
    if session_ids.is_empty() {
        return Ok(()); // 未选会话：视为成功（前端无结果可显）
    }
    // 阶段一：命令内解析句柄（State 有效期）；失败会话立即推 Exit 错误 chunk
    let resolved = resolve_handles(db.inner(), mgr.inner(), &session_ids).await;
    // 阶段二：成功会话并发 exec（拥有数据：Db clone + Arc 句柄 + Channel clone）
    let mut tasks = Vec::new();
    for (sid, item) in resolved {
        match item {
            Ok((session, handle)) => {
                tasks.push(run_one(
                    db.inner().clone(),
                    handle,
                    session.id.clone(),
                    session.name.clone(),
                    command.clone(),
                    Some(on_result.clone()),
                ));
            }
            Err(err) => {
                let _ = on_result.send(BatchChunk {
                    session_id: sid,
                    kind: BatchKind::Exit,
                    text: err,
                });
            }
        }
    }
    join_all(tasks).await;
    Ok(())
}

/// 模板执行（PLAN §2.5/§4.1）：渲染占位符参数 → 与 batch_exec 同路径并发执行 →
/// 聚合直接返回（不流式）。模板不存在/必填参数缺失/渲染为空 → Err。
#[tauri::command]
pub async fn run_template(
    db: State<'_, Db>,
    mgr: State<'_, SessionManager>,
    template_id: String,
    session_ids: Vec<String>,
    params: HashMap<String, String>,
) -> Result<Vec<SessionOutcome>, String> {
    if session_ids.is_empty() {
        return Err("请至少选择一个会话".into());
    }
    // 模板加载（小表：列表直接过滤，无需单查）
    let tpl = db
        .list_templates()
        .await
        .map_err(|e| format!("{e:#}"))?
        .into_iter()
        .find(|t| t.id == template_id)
        .ok_or_else(|| format!("模板不存在：{template_id}"))?;
    // 参数化渲染：必填缺失/占位符未定义 → Err（前端在参数弹窗提示）
    let values: BTreeMap<String, String> = params.into_iter().collect();
    let command = templates::prepare(&tpl.body, tpl.params_json.as_deref(), &values)
        .map_err(|e| format!("{e:#}"))?;
    let command = command.trim().to_string();
    if command.is_empty() {
        return Err("模板渲染结果为空命令".into());
    }
    // 并发执行 + 历史入库（与 batch_exec 同路径；无流式，聚合返回）
    let resolved = resolve_handles(db.inner(), mgr.inner(), &session_ids).await;
    let mut outcomes = Vec::new();
    let mut tasks = Vec::new();
    for (sid, item) in resolved {
        match item {
            Ok((session, handle)) => {
                tasks.push(run_one(
                    db.inner().clone(),
                    handle,
                    session.id.clone(),
                    session.name.clone(),
                    command.clone(),
                    None,
                ));
            }
            Err(err) => {
                // 解析失败的会话也产出 outcome（sessionName 回退 sid）
                outcomes.push(SessionOutcome {
                    session_id: sid.clone(),
                    session_name: sid,
                    exit_code: None,
                    stdout: String::new(),
                    stderr: String::new(),
                    error: Some(err),
                });
            }
        }
    }
    outcomes.extend(join_all(tasks).await);
    Ok(outcomes)
}

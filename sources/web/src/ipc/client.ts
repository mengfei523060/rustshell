// IPC 类型化封装（PLAN §2.5）：与后端 command 一一对应。
// P0：app_info；P1.2：会话树 CRUD；P1.3：凭据；P1.4：连接核心；P1.5：终端。
import { invoke, Channel } from "@tauri-apps/api/core";

export interface AppInfo {
  name: string;
  version: string;
  platform: string;
  arch: string;
}

export const appInfo = () => invoke<AppInfo>("app_info");

// ---- P1.2 会话树 ----

export type AuthType = "password" | "key" | "keyboard_interactive" | "agent";

export interface Session {
  id: string;
  name: string;
  groupId: string | null;
  host: string;
  port: number;
  userName: string;
  authType: AuthType;
  keyPath: string | null;
  proxyJson: string | null;
  /** 兼容模式（PLAN §299）：老服务器追加遗留算法（v3 迁移列，老会话默认 false） */
  insecureCompat: boolean;
  /** v4：agent 认证 socket 路径（authType=agent 时非空） */
  agentSocket: string | null;
  /** v4：选定密钥 SHA256 指纹（null = agent 首把） */
  agentFingerprint: string | null;
  sortOrder: number;
  createdAt: number;
  updatedAt: number;
}

export interface Group {
  id: string;
  name: string;
  sortOrder: number;
}

/** 会话草稿：id 缺省/空 = 新建；否则按 id 更新（对应后端 save_session）。 */
export interface SessionDraft {
  id?: string | null;
  name: string;
  groupId?: string | null;
  host: string;
  port?: number | null;
  userName: string;
  authType: AuthType;
  keyPath?: string | null;
  proxyJson?: string | null;
  /** 兼容模式开关（缺省 false） */
  insecureCompat?: boolean;
  /** v4：agent socket 路径（authType=agent 时必填） */
  agentSocket?: string | null;
  /** v4：选定密钥 SHA256 指纹（null/缺省 = agent 首把） */
  agentFingerprint?: string | null;
}

export const listSessions = () => invoke<Session[]>("list_sessions");
export const listGroups = () => invoke<Group[]>("list_groups");
export const saveSession = (draft: SessionDraft) =>
  invoke<Session>("save_session", { draft });
export const deleteSession = (id: string) =>
  invoke<void>("delete_session", { id });
export const reorderSessions = (ids: string[]) =>
  invoke<void>("reorder_sessions", { ids });
export const saveGroup = (id: string | null, name: string) =>
  invoke<Group>("save_group", { id, name });
export const deleteGroup = (id: string) => invoke<void>("delete_group", { id });
export const reorderGroups = (ids: string[]) =>
  invoke<void>("reorder_groups", { ids });

// ---- P1.3 凭据（系统钥匙串）----
// 密码经 set_credential 一次性写入钥匙串；读取接口只暴露是否存在，密码本体不回传前端。

export const setCredential = (sessionId: string, password: string) =>
  invoke<void>("set_credential", { sessionId, password });
export const clearCredential = (sessionId: string) =>
  invoke<void>("clear_credential", { sessionId });
export const hasCredential = (sessionId: string) =>
  invoke<boolean>("has_credential", { sessionId });

// ---- P6.1 代理凭据（PLAN §3.9：密码入钥匙串 `{id}:proxy`，不回传前端）----

export const setProxyCredential = (sessionId: string, password: string) =>
  invoke<void>("set_proxy_credential", { sessionId, password });
export const clearProxyCredential = (sessionId: string) =>
  invoke<void>("clear_proxy_credential", { sessionId });

// ---- P1.5 终端 ----
// 输入主路径是 `rustshell://stdin/<id>` 事件（见 lib/bridge.ts）；
// term_write 为兜底。term_open 幂等（已连接只补订阅）。

export const termOpen = (sessionId: string) =>
  invoke<void>("term_open", { sessionId });
export const termWrite = (sessionId: string, data: number[]) =>
  invoke<void>("term_write", { sessionId, data });
export const termResize = (sessionId: string, cols: number, rows: number) =>
  invoke<void>("term_resize", { sessionId, cols, rows });
/** 补拉会话当前状态（listener 注册前发射的 ready 事件会错过）。 */
export const sessionState = (sessionId: string) =>
  invoke<string>("session_state", { sessionId });
export const termClose = (sessionId: string) =>
  invoke<void>("term_close", { sessionId });

// ---- P1.4 连接核心 ----
// 错误消息契约：SSH 类错误带 `[机器码]` 前缀（lib/errors.ts parseError 分类）。

/** 与后端 ConnState 对应（ssh/manager.rs） */
export type ConnState =
  | "Disconnected"
  | "Connecting"
  | "Authenticated"
  | "Ready"
  | "Closed"
  | { Error: { message: string } }
  | { Reconnecting: { attempt: number } };

/** ConnState → 用户可见文本（serde camelCase 对象变体展开）。 */
export function connStateText(c: ConnState): string {
  if (typeof c === "string") return c;
  if ("Error" in c) return `Error: ${c.Error.message}`;
  if ("Reconnecting" in c) return `Reconnecting(${c.Reconnecting.attempt})`;
  return String(c);
}

/** 与后端 HostKeyInfo 对应 */
export interface HostKeyInfo {
  known: boolean;
  pending: boolean;
  fingerprint: string | null;
  algorithm: string | null;
}

/** 与后端 TestResult 对应（ssh/manager.rs） */
export interface TestResult {
  ok: boolean;
  latencyMs: number;
  error: string | null;
  hostKey: HostKeyInfo;
}

/** 与后端 TestDraft 对应：sessionId 或草稿字段二选一 */
export interface TestDraft {
  sessionId?: string | null;
  host?: string | null;
  port?: number | null;
  userName?: string | null;
  authType?: AuthType | null;
  keyPath?: string | null;
  /** 一次性密码（向导「测试」按钮）：不落盘、不回显 */
  password?: string | null;
  /** P6.1 代理配置 JSON（草稿探测用；已保存会话后端从 DB 读） */
  proxyJson?: string | null;
  /** 代理密码（草稿探测一次性传入；已保存会话后端从钥匙串读） */
  proxyPassword?: string | null;
  /** 兼容模式（草稿探测用；已保存会话后端从 DB 读） */
  insecureCompat?: boolean;
  /** v4：agent socket 路径（草稿探测用；已保存会话后端从 DB 读） */
  agentSocket?: string | null;
  /** v4：选定密钥 SHA256 指纹（草稿探测用；已保存会话后端从 DB 读） */
  agentFingerprint?: string | null;
}

/** agent 内单把密钥（对应后端 ssh/agent.rs AgentKeyInfo） */
export interface AgentKeyInfo {
  fingerprint: string;
  comment: string;
  certificate: boolean;
}

/** 一个可达 agent 及其持有密钥（对应后端 ssh/agent.rs AgentInfo） */
export interface AgentInfo {
  socket: string;
  /** 发现来源：env / launchctl / launchd / gpg */
  source: string;
  keys: AgentKeyInfo[];
}

export const sshAgentList = () => invoke<AgentInfo[]>("ssh_agent_list");

export const testConnection = (draft: TestDraft) =>
  invoke<TestResult>("test_connection", { draft });
export const connectSession = (id: string) =>
  invoke<ConnState>("connect_session", { id });
export const disconnectSession = (id: string) =>
  invoke<void>("disconnect_session", { id });
export const reconnectSession = (id: string) =>
  invoke<ConnState>("reconnect_session", { id });
export const connStates = () =>
  invoke<Record<string, ConnState>>("conn_states");
export const confirmHostKey = (host: string, port: number) =>
  invoke<void>("confirm_host_key", { host, port });
export const rejectHostKey = (host: string, port: number) =>
  invoke<void>("reject_host_key", { host, port });
export const pendingHostKey = (host: string, port: number) =>
  invoke<HostKeyInfo | null>("pending_host_key", { host, port });

// ---- P2.1/P2.2 SFTP（数据连接 + 文件操作）----
// 数据连接懒建立：文件面板打开时先 sftpOpen；操作命令要求已建立。
// 数据连接状态事件名 rustshell://data/<id>（lib/bridge.ts listenData）。

export const sftpOpen = (id: string) => invoke<ConnState>("sftp_open", { id });
export const sftpState = (id: string) =>
  invoke<ConnState>("sftp_state", { id });
export const sftpClose = (id: string) => invoke<void>("sftp_close", { id });

/** 与后端 sftp::ops::FileEntry 对应 */
export interface FileEntry {
  name: string;
  path: string;
  isDir: boolean;
  isSymlink: boolean;
  size: number | null;
  /** Unix 权限位（rwxrwxrwx） */
  permissions: number | null;
  /** 修改时间（Unix 秒） */
  modified: number | null;
}

/** 列目录（P2.4：force=true 手动刷新，强制绕过/失效后端 LRU 缓存）。 */
export const sftpList = (id: string, path: string, force = false) =>
  invoke<FileEntry[]>("sftp_list", { id, path, force });
/** 用户主目录绝对路径（FileBrowser 初始目录） */
export const sftpCwd = (id: string) => invoke<string>("sftp_cwd", { id });
export const sftpStat = (id: string, path: string) =>
  invoke<FileEntry>("sftp_stat", { id, path });
export const sftpMkdir = (id: string, path: string) =>
  invoke<void>("sftp_mkdir", { id, path });
export const sftpRemove = (id: string, path: string, isDir: boolean) =>
  invoke<void>("sftp_remove", { id, path, isDir });
export const sftpRename = (id: string, from: string, to: string) =>
  invoke<void>("sftp_rename", { id, from, to });

// ---- P2.3 传输队列（上传/下载/队列管理）----
// 进度事件名 rustshell://transfer（与后端 sftp/transfer.rs TRANSFER_EVENT 一致）。

export const TRANSFER_EVENT = "rustshell://transfer";

/** 与后端 TransferTask 对应（serde camelCase） */
export interface TransferTask {
  id: string;
  seq: number;
  sessionId: string;
  kind: "Upload" | "Download" | "PackUpload" | "PackDownload";
  /** 上传 = 本地路径；下载 = 远端路径 */
  src: string;
  /** 上传 = 远端目标全路径；下载 = 本地目标全路径 */
  dst: string;
  totalBytes: number;
  doneBytes: number;
  status: "Queued" | "Running" | "Paused" | "Done" | "Failed" | "Cancelled";
  error: string | null;
}

/** 与后端 ProgressEvent 对应（kind: progress|done|failed|cancelled） */
export interface ProgressEvent {
  taskId: string;
  kind: "progress" | "done" | "failed" | "cancelled";
  done: number;
  total: number;
  speedBps: number;
  error: string | null;
}

/** 下载入队（remote 目录递归展开）→ 任务 id 列表。 */
export const sftpDownload = (
  sessionId: string,
  remote: string,
  localDir: string,
) => invoke<string[]>("sftp_download", { sessionId, remote, localDir });

/** 上传入队（localPaths 中目录递归展开）→ 任务 id 列表。 */
export const sftpUpload = (
  sessionId: string,
  localPaths: string[],
  remoteDir: string,
) => invoke<string[]>("sftp_upload", { sessionId, localPaths, remoteDir });

export const transferList = () => invoke<TransferTask[]>("transfer_list");
export const transferCancel = (taskId: string) =>
  invoke<void>("transfer_cancel", { taskId });
export const transferRetry = (taskId: string) =>
  invoke<string[]>("transfer_retry", { taskId });
/** P5.4 暂停/恢复（chunk 边界生效；返回更新后的任务快照） */
export const transferPause = (taskId: string) =>
  invoke<TransferTask>("transfer_pause", { taskId });
export const transferResume = (taskId: string) =>
  invoke<TransferTask>("transfer_resume", { taskId });

/** 打包下载入队（远端目录 tar.gz 流式打包到本地目录）→ 任务 id 列表。 */
export const packDownload = (
  sessionId: string,
  remoteDir: string,
  localDir: string,
) => invoke<string[]>("pack_download", { sessionId, remoteDir, localDir });

/** 打包上传入队（本地目录打包 tar.gz 解压到远端目录）→ 任务 id 列表。 */
export const packUpload = (
  sessionId: string,
  localDir: string,
  remoteDir: string,
) => invoke<string[]>("pack_upload", { sessionId, localDir, remoteDir });

// ---- P2.6 目录跟随集成钩子（PLAN §2.5 install_integration + 卸载/状态扩展）----

/** 集成状态（后端 IntegrationInfo，camelCase） */
export interface IntegrationInfo {
  /** rc 文件中是否已有标记块 */
  installed: boolean;
  /** 实际（探测或指定）shell */
  shell: string;
  /** rc 文件路径 */
  path: string;
}

/** 查询安装状态（探测 shell + 标记块检查） */
export const integrationStatus = (id: string) =>
  invoke<IntegrationInfo>("integration_status", { id });

/** 安装钩子（幂等；shell 缺省/auto=自动探测 bash/zsh/fish） */
export const integrationInstall = (id: string, shell?: string) =>
  invoke<IntegrationInfo>("integration_install", { id, shell: shell ?? null });

/** 卸载钩子（bash/zsh 移除标记块；fish 删除专用文件） */
export const integrationUninstall = (id: string, shell?: string) =>
  invoke<IntegrationInfo>("integration_uninstall", { id, shell: shell ?? null });

// ---- P3.1/P3.3 监控（PLAN §2.5：monitor_start 走 Channel<MonitorEvent> 推送）----

/** 内存信息（后端 MemInfo，camelCase） */
export interface MemInfo {
  totalKb: number;
  availableKb: number;
  swapTotalKb: number;
  swapFreeKb: number;
}

/** 网卡速率（差分后，B/s） */
export interface NicRate {
  iface: string;
  rxBps: number;
  txBps: number;
}

/** 磁盘 usage（df -P -l 行） */
export interface DiskUsage {
  filesystem: string;
  mount: string;
  sizeKb: number;
  usedKb: number;
  availKb: number;
  percent: number;
}

/** 负载（/proc/loadavg） */
export interface LoadAvg {
  l1: number;
  l5: number;
  l15: number;
  running: number;
  total: number;
}

/** 进程行（ps 回退链解析结果；缺失字段为 null） */
export interface ProcRow {
  pid: number;
  cpu: number | null;
  mem: number | null;
  rssKb: number | null;
  command: string;
}

/** 端口/连接行（ss/netstat 回退链解析结果） */
export interface PortRow {
  proto: string;
  local: string;
  state: string;
  process: string;
}

/** 一轮采样的前端指标（后端 SampleMetrics；首样本 cpu/net 为 null/空） */
/** GPU 瞬时指标（sysfs amdgpu/intel 或 nvidia-smi；主机无 GPU 信息时为 null）。 */
export interface GpuInfo {
  busyPercent: number | null;
  vramUsedKb: number | null;
  vramTotalKb: number | null;
}

export interface SampleMetrics {
  tsMs: number;
  cpuPercent: number | null;
  mem: MemInfo | null;
  memUsedPercent: number | null;
  netRates: NicRate[];
  disks: DiskUsage[];
  load: LoadAvg | null;
  uptimeSecs: number | null;
  procs: ProcRow[];
  ports: PortRow[];
  gpu: GpuInfo | null;
}

/** 监控事件（后端 MonitorEvent，#[serde(tag = "type")]） */
export type MonitorEvent =
  | { type: "Sample"; point: SampleMetrics }
  | { type: "Status"; status: "sampling" | "stopped" | "error" };

/** 开始（或重启）采样：返回环形缓冲历史快照；后续经 Channel 逐轮推送。 */
export const monitorStart = (
  sessionId: string,
  intervalMs: number | null,
  onData: Channel<MonitorEvent>,
) => invoke<SampleMetrics[]>("monitor_start", { sessionId, intervalMs, onData });

/** 停止采样（幂等；标签页不可见时亦调用）。 */
export const monitorStop = (sessionId: string) =>
  invoke<void>("monitor_stop", { sessionId });

/** 历史快照（旧 → 新）；面板重开/刷新时回放。 */
export const monitorHistory = (sessionId: string) =>
  invoke<SampleMetrics[]>("monitor_history", { sessionId });

/** 清空历史（重置图表）。 */
export const monitorClear = (sessionId: string) =>
  invoke<void>("monitor_clear", { sessionId });

// ---- P3.5 网络诊断（PLAN §2.5：ping_start 走 Channel<PingEvent> 推送）----

/** Ping 事件（后端 PingEvent；PLAN §2.5 FrontEvent::Ping 契约）。 */
export interface PingEvent {
  /** 会话 id（无会话时 = 目标 host）。 */
  sessionId: string;
  /** 本次 RTT（ms）；超时行为 null。 */
  rttMs: number | null;
  /** 累计丢包率（0-100）；尚无任何包时为 null。 */
  loss: number | null;
  /** 序号（Unix=icmp_seq；Windows=回包/超时计数）。 */
  seq: number;
}

/**
 * 开始（或重启）持续 ping。
 * - 传 sessionId：后端自动解析 host。
 * - 传 host（无 sessionId）：直接 ping 该主机。
 * 每解析出一行 ping 输出即推一条 PingEvent（回包 rttMs 有值，超时为 null）。
 */
export const pingStart = (
  sessionId: string | null,
  host: string | null,
  onData: Channel<PingEvent>,
) => invoke<void>("ping_start", { sessionId, host, onData });

/** 停止 ping（幂等）。 */
export const pingStop = (sessionId: string) =>
  invoke<void>("ping_stop", { sessionId });

// ---- P3.6 路由追踪（PLAN §2.5：traceroute_once 单次语义）----

/** 单跳（后端 TraceHop）。 */
export interface TraceHop {
  /** 跳号（1 起）。 */
  hop: number;
  /** 反向 DNS 主机名（仅 Unix traceroute；不可解析/Windows → null）。 */
  host: string | null;
  /** IP（超时行可能为 null）。 */
  ip: string | null;
  /** 3 个探测的 RTT（ms）；null = 该探测超时。 */
  rtts: (number | null)[];
}

/** 一次 traceroute 结果（后端 TraceResult）。 */
export interface TraceResult {
  host: string;
  hops: TraceHop[];
  /** traceroute/tracert 均不可用。 */
  unavailable: boolean;
  error: string | null;
}

/**
 * 单次路由追踪。
 * - 传 sessionId：后端自动解析 host。
 * - 传 host（无 sessionId）：直接追踪该主机。
 * - maxHops 默认 30（后端 clamp 1..=60）。
 */
export const tracerouteOnce = (
  sessionId: string | null,
  host: string | null,
  maxHops?: number | null,
) => invoke<TraceResult>("traceroute_once", { sessionId, host, maxHops });

// ---- P4 命令系统（PLAN §2.5/§3.8：模板/快捷命令 CRUD、批量执行、历史）----

/** 模板占位符定义（params_json 数组元素；后端 TemplateParam）。 */
export interface TemplateParam {
  name: string;
  /** 默认值（null = 无默认；选填且无默认 → 渲染为空串） */
  default: string | null;
  required: boolean;
}

/** 命令模板（后端 dao::Template，camelCase）。 */
export interface Template {
  id: string;
  name: string;
  /** 命令正文，含 {占位符}；$/{{/}} 转义 */
  body: string;
  /** 占位符定义 JSON（TemplateParam[] 序列化；null = 无占位符） */
  paramsJson: string | null;
}

/** 模板创建/更新输入（id 缺省/空 = 新建）。 */
export interface TemplateInput {
  id?: string | null;
  name: string;
  body: string;
  paramsJson?: string | null;
}

/** 快捷命令（后端 dao::QuickCmd）。 */
export interface QuickCmd {
  id: string;
  title: string;
  body: string;
  sortOrder: number;
}

/** 快捷命令创建/更新输入（id 缺省/空 = 新建，排末尾）。 */
export interface QuickCmdInput {
  id?: string | null;
  title: string;
  body: string;
}

/** 历史命令行（后端 dao::HistoryItem）。 */
export interface HistoryItem {
  id: number;
  sessionId: string | null;
  cmd: string;
  /** Unix 毫秒 */
  ts: number;
}

/** 批量执行 chunk 类型（后端 BatchKind；serde camelCase → 小写）。 */
export type BatchKind = "stdout" | "stderr" | "exit";

/** 批量执行流式 chunk（后端 BatchChunk；Channel 载荷）。
 * exit.text：退出码字符串（正常）/错误消息（失败）/空串（服务端未上报）。
 * 前端判定：text 可 parse 为 i32 → 按退出码着色，否则按错误显示。 */
export interface BatchChunk {
  sessionId: string;
  kind: BatchKind;
  text: string;
}

/** run_template 聚合返回：每会话完整结果（后端 SessionOutcome）。 */
export interface SessionOutcome {
  sessionId: string;
  sessionName: string;
  /** None = 会话未执行（error）或服务端未上报 */
  exitCode: number | null;
  stdout: string;
  stderr: string;
  error: string | null;
}

export const listTemplates = () => invoke<Template[]>("list_templates");
export const saveTemplate = (input: TemplateInput) =>
  invoke<Template>("save_template", { input });
export const deleteTemplate = (id: string) =>
  invoke<void>("delete_template", { id });

export const listQuick = () => invoke<QuickCmd[]>("list_quick");
export const saveQuick = (input: QuickCmdInput) =>
  invoke<QuickCmd>("save_quick", { input });
export const deleteQuick = (id: string) => invoke<void>("delete_quick", { id });

export const listHistory = (sessionId?: string | null, limit?: number) =>
  invoke<HistoryItem[]>("list_history", { sessionId, limit });

/** 显式发送记录（P4.5 补全输入框）：用户经命令输入框提交命令时入库。 */
export const addHistory = (sessionId: string | null, cmd: string) =>
  invoke<void>("add_history", { sessionId, cmd });

/**
 * 批量执行：对每个选中会话各开 exec 通道并发执行，经 Channel 流式推送
 * stdout/stderr/exit chunk（PLAN §3.8「所有机器 df -h」类运维动作）。
 */
export const batchExec = (
  sessionIds: string[],
  command: string,
  onResult: Channel<BatchChunk>,
) => invoke<void>("batch_exec", { sessionIds, command, onResult });

/** 模板执行：渲染占位符 → 并发执行 → 聚合直接返回（不流式）。 */
export const runTemplate = (
  templateId: string,
  sessionIds: string[],
  params: Record<string, string>,
) => invoke<SessionOutcome[]>("run_template", { templateId, sessionIds, params });

// ---- P6.2/P6.3 设置与外观 ----

/** 读单个设置键（不存在 → null）。 */
export const settingsGet = (key: string) =>
  invoke<string | null>("settings_get", { key });

/** 写单个设置键（存在即覆写）。 */
export const settingsSet = (key: string, value: string) =>
  invoke<void>("settings_set", { key, value });

/** 全量设置键值（设置中心启动加载）。 */
export const settingsAll = () =>
  invoke<Record<string, string>>("settings_all");

// ---- P6.8 日志与排障 ----

/** 日志目录路径（展示用）。 */
export const logDir = () => invoke<string>("log_dir");
/** 一键导出最新日志到用户选择路径（保存框选出的）。 */
export const exportLogs = (savePath: string) =>
  invoke<string>("export_logs", { savePath });

// ---- P6.12 关窗确认 ----

/** 关窗请求事件名（有活动连接时后端拦截关窗并发出；payload = 活动连接数）。 */
export const CLOSE_REQUEST_EVENT = "rustshell://close-request";

/** 关窗确认：前端已确认「断开并退出」，后端解除拦截并退出应用。 */
export const confirmClose = () => invoke<void>("confirm_close");

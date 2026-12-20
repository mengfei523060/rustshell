// IPC 类型化封装（PLAN §2.5）：与后端 command 一一对应。
// P0：app_info；P1.2：会话树 CRUD；P1.3：凭据；P1.4：连接核心；P1.5：终端。
import { invoke } from "@tauri-apps/api/core";

export interface AppInfo {
  name: string;
  version: string;
  platform: string;
  arch: string;
}

export const appInfo = () => invoke<AppInfo>("app_info");

// ---- P1.2 会话树 ----

export type AuthType = "password" | "key" | "keyboard_interactive";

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

// ---- P1.5 终端 ----
// 输入主路径是 `rustshell://stdin/<id>` 事件（见 lib/bridge.ts）；
// term_write 为兜底。term_open 幂等（已连接只补订阅）。

export const termOpen = (sessionId: string) =>
  invoke<void>("term_open", { sessionId });
export const termWrite = (sessionId: string, data: number[]) =>
  invoke<void>("term_write", { sessionId, data });
export const termResize = (sessionId: string, cols: number, rows: number) =>
  invoke<void>("term_resize", { sessionId, cols, rows });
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
}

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

// 事件桥（PLAN §2.5）：与后端 ssh/events.rs 一一对应。
// - 后端 → 前端：`rustshell://session/<id>`，载荷为带 type 标签的结构化事件
// - 前端 → 后端：`rustshell://stdin/<id>`，载荷 { data: number[] }（原始字节）
export const EVENT_PREFIX = "rustshell://";

export const sessionEventName = (sessionId: string) =>
  `${EVENT_PREFIX}session/${sessionId}`;
export const stdinEventName = (sessionId: string) =>
  `${EVENT_PREFIX}stdin/${sessionId}`;

/** 后端 SessionEvent（#[serde(tag = "type")]）的 TS 镜像。 */
export type SessionEvent =
  | { type: "Output"; data: string }
  | { type: "Status"; status: ConnStatus }
  | { type: "Exit"; status: number | null };

/** 与后端 ConnState 推送字符串一致（manager.rs emit_status）。 */
export type ConnStatus = "connecting" | "ready" | "error" | "closed";

export const STATUS_TEXT: Record<ConnStatus, string> = {
  connecting: "连接中…",
  ready: "已连接",
  error: "连接错误",
  closed: "已断开",
};

/** stdin 事件载荷：原始字节数组（serde Vec<u8> ↔ JSON number[]）。 */
export interface StdinPayload {
  data: number[];
}

/** 字符串 → 字节数组（xterm onData → 后端 StdinEvent）。 */
export function encodeStdin(text: string): StdinPayload {
  return { data: Array.from(new TextEncoder().encode(text)) };
}
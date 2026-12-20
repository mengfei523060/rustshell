// 错误分类与中文文案表（P1.8，PLAN §1.8「错误码 → 中文文案表」）。
//
// 契约：后端 SshError::frontend_message() 产出 `[机器码] 中文消息`
// （src-tauri/src/ssh/client.rs；单测 error_classification_table /
// frontend_message_carries_code_prefix 锁定格式）。本表按机器码分类，
// 无前缀时按键词兜底（老消息或非 SSH 错误，如 DB/钥匙串错误）。
//
// ⚠️ 文案同步：兜底关键词依赖后端 thiserror 文案片段，
// 改后端 client.rs 文案必须同步改这里（Rust 单测会先红）。

export type ErrorSeverity = "info" | "warning" | "error" | "security";

export interface ErrorInfo {
  /** 机器码（CONNECT / AUTH / HOSTKEY_* / OTHER） */
  code: string;
  /** 分类标题（中文） */
  title: string;
  /** 详细信息（后端原始消息，去掉前缀） */
  detail: string;
  /** 展示严重级：info=流程提示 warning=需注意 error=失败 security=安全告警 */
  severity: ErrorSeverity;
  /** 用户可操作的建议文案 */
  hint: string;
}

/** 文案表：机器码 → 标题/严重级/建议（与后端 zh_title 同表） */
const TABLE: Record<string, { title: string; severity: ErrorSeverity; hint: string }> = {
  CONNECT: {
    title: "连接失败",
    severity: "error",
    hint: "请检查主机地址、端口、网络连通性，或稍后重试",
  },
  // P6.4：TCP 层 errno 细分（后端 net_errno_kind 分类；码不可改）
  CONNECT_NO_ROUTE: {
    title: "主机不可达",
    severity: "error",
    hint: "目标主机无路由或不可达：请确认目标虚拟机/主机已开机、与本机能互通（同一网段或路由可达）后重试；macOS 上若仅本应用不可达，检查 系统设置 → 隐私与安全性 → 本地网络 中本应用的开关（重新构建后可能需重新授权）",
  },
  CONNECT_REFUSED: {
    title: "连接被拒绝",
    severity: "error",
    hint: "目标端口拒绝连接：请确认 sshd 正在运行、端口正确，或防火墙未拦截",
  },
  CONNECT_TIMEOUT: {
    title: "连接超时",
    severity: "error",
    hint: "连接超时：请检查防火墙/网络质量，或稍后重试",
  },
  AUTH: {
    title: "认证失败",
    severity: "error",
    hint: "请检查用户名/密码/私钥是否正确，或联系服务器管理员",
  },
  HOSTKEY_UNKNOWN: {
    title: "主机密钥未知",
    severity: "warning",
    hint: "strict 模式下拒绝连接；可在设置中调整主机密钥策略",
  },
  HOSTKEY_PENDING: {
    title: "首次连接，待确认指纹",
    severity: "info",
    hint: "请核对服务器指纹后确认；确认后写入 known_hosts",
  },
  HOSTKEY_CHANGED: {
    title: "主机密钥变更警告",
    severity: "security",
    hint: "疑似中间人攻击！请通过其他渠道核对服务器指纹，确认变更合法后再更新 known_hosts",
  },
  OTHER: {
    title: "连接错误",
    severity: "error",
    hint: "请查看详细信息",
  },
};

/** 无前缀消息的兜底关键词（顺序即优先级；与后端文案片段对应） */
const KEYWORD_FALLBACK: Array<{ pattern: RegExp; code: string }> = [
  { pattern: /疑似中间人攻击|主机密钥不匹配/, code: "HOSTKEY_CHANGED" },
  { pattern: /等待用户确认|首次连接/, code: "HOSTKEY_PENDING" },
  { pattern: /strict 模式拒绝/, code: "HOSTKEY_UNKNOWN" },
  { pattern: /认证失败|私钥加载失败|keyboard-interactive/, code: "AUTH" },
];

const CODE_RE = /^\[([A-Z_]+)\]\s*/;

/**
 * 解析后端错误消息 → 分类信息。
 * 优先 `[CODE]` 前缀；无前缀按关键词兜底；都不中 → OTHER。
 */
export function parseError(message: string): ErrorInfo {
  const m = CODE_RE.exec(message);
  let code: string;
  let detail: string;
  if (m) {
    code = m[1];
    detail = message.slice(m[0].length);
  } else {
    const hit = KEYWORD_FALLBACK.find((k) => k.pattern.test(message));
    code = hit ? hit.code : "OTHER";
    detail = message;
  }
  const t = TABLE[code] ?? TABLE.OTHER;
  return { code, title: t.title, detail, severity: t.severity, hint: t.hint };
}

/** 单行摘要：`标题：详情`（状态栏/标签提示用） */
export function errorSummary(message: string): string {
  const e = parseError(message);
  return e.detail ? `${e.title}：${e.detail}` : e.title;
}
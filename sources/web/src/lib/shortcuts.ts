// 快捷键自定义系统（P6.13，仿 FinalShell「Every shortcut can be changed」）：
// - 动作 → 组合键映射存设置中心（settings 键 "shortcuts"，JSON）；
// - 组合键规范串：token 按 ctrl/alt/shift/mod 顺序 + 键名（小写或特殊键名）；
// - mod 在 macOS 匹配 Meta、其余平台匹配 Ctrl；
// - 必需键（复制/粘贴/刷新等 shell 与系统保留）拒绝绑定并说明；
// - 分发器在 App 级 window keydown 监听，经 registerShortcutHandler 注册的
//   处理器执行；编辑类目标（input/textarea/contenteditable）上无修饰键组合跳过。
import { useEffect } from "react";

export type ShortcutAction =
  | "closeTab"
  | "nextTab"
  | "prevTab"
  | "terminalSearch";

export const ACTION_LABELS: Record<ShortcutAction, string> = {
  closeTab: "关闭当前标签",
  nextTab: "下一个标签",
  prevTab: "上一个标签",
  terminalSearch: "终端内搜索",
};

export const ACTION_ORDER: ShortcutAction[] = [
  "terminalSearch",
  "closeTab",
  "nextTab",
  "prevTab",
];

/** 保留组合键（shell/系统必需）：拒绝绑定，与 FinalShell 行为一致。 */
export const REQUIRED_COMBOS: Record<string, string> = {
  "mod+c": "复制（终端/编辑器必需）",
  "mod+v": "粘贴（终端/编辑器必需）",
  "ctrl+c": "发送 SIGINT（终端必需）",
  "ctrl+v": "粘贴（部分终端必需）",
  "ctrl+r": "反向搜索/刷新（终端必需）",
  "mod+r": "重新加载（开发必需）",
};

const TOKEN_ORDER = ["ctrl", "alt", "shift", "mod"] as const;

/** 平台判定（macOS 用 Meta 作 mod；其余 Ctrl）。 */
export const isMac = (): boolean =>
  typeof navigator !== "undefined" && /mac|iphone|ipad/i.test(navigator.platform);

/** 从 KeyboardEvent 生成规范组合键串；纯修饰键按下返回 null。 */
export function comboFromEvent(e: KeyboardEvent): string | null {
  const key = e.key.toLowerCase();
  if (["control", "alt", "shift", "meta"].includes(key)) return null;
  const tokens: string[] = [];
  if (e.ctrlKey) tokens.push("ctrl");
  if (e.altKey) tokens.push("alt");
  if (e.shiftKey) tokens.push("shift");
  if (isMac() ? e.metaKey : e.ctrlKey && !e.metaKey) {
    // mac：Meta=mod；其余平台：Ctrl=mod（Meta 单独视为 mod 亦兼容）
    if (isMac() || e.ctrlKey) tokens.push("mod");
  }
  if (!isMac() && e.metaKey && !e.ctrlKey) tokens.push("mod");
  tokens.push(key);
  // 去重保序（ctrl 同时是 ctrl 与 mod 时不重复）
  const uniq = [...new Set(tokens)];
  uniq.sort((a, b) => {
    const ia = TOKEN_ORDER.indexOf(a as (typeof TOKEN_ORDER)[number]);
    const ib = TOKEN_ORDER.indexOf(b as (typeof TOKEN_ORDER)[number]);
    if (ia === -1 && ib === -1) return 0;
    if (ia === -1) return 1;
    if (ib === -1) return -1;
    return ia - ib;
  });
  return uniq.join("+");
}

/** 判断事件是否匹配规范组合键串。 */
export function matchCombo(e: KeyboardEvent, combo: string): boolean {
  const parts = combo.split("+");
  const key = parts[parts.length - 1];
  const mods = parts.slice(0, -1);
  if (e.key.toLowerCase() !== key) return false;
  const need = new Set(mods);
  const mac = isMac();
  const hasCtrl = e.ctrlKey;
  const hasMeta = e.metaKey;
  // mod 语义：mac=Meta，其余=Ctrl；兼容另一平台按下 Meta/Ctrl
  const modOk = need.has("mod") ? (mac ? hasMeta || hasCtrl : hasCtrl || hasMeta) : true;
  const ctrlOk = need.has("ctrl") ? hasCtrl : !hasCtrl;
  const altOk = need.has("alt") ? e.altKey : !e.altKey;
  const shiftOk = need.has("shift") ? e.shiftKey : !e.shiftKey;
  // mac 上 Ctrl 默认不算「多余修饰」（系统组合少）；其余平台 Meta 不算多余
  const extraCtrl = !need.has("ctrl") && !need.has("mod") && hasCtrl && !mac;
  const extraMeta = !need.has("mod") && hasMeta && mac ? false : !need.has("mod") && hasMeta && !mac;
  return (
    modOk && ctrlOk && altOk && shiftOk && !extraCtrl && !extraMeta
  );
}

/** 必需键校验：返回保留原因（可绑定则 null）。 */
export function requiredReason(combo: string): string | null {
  const norm = combo
    .split("+")
    .sort((a, b) => {
      const ia = TOKEN_ORDER.indexOf(a as (typeof TOKEN_ORDER)[number]);
      const ib = TOKEN_ORDER.indexOf(b as (typeof TOKEN_ORDER)[number]);
      if (ia === -1) return 1;
      if (ib === -1) return -1;
      return ia - ib;
    })
    .join("+");
  return REQUIRED_COMBOS[norm] ?? null;
}

/** 展示用组合键（mac 符号化：⌘⌃⌥）。 */
export function displayCombo(combo: string): string {
  if (!isMac()) return combo.toUpperCase().replace(/\+/g, "+");
  return combo
    .split("+")
    .map((t) =>
      t === "mod"
        ? "⌘"
        : t === "ctrl"
          ? "⌃"
          : t === "alt"
            ? "⌥"
            : t === "shift"
              ? "⇧"
              : t.length === 1
                ? t.toUpperCase()
                : t,
    )
    .join("");
}

/** 各平台默认绑定。 */
export function defaultShortcuts(): Record<ShortcutAction, string> {
  return isMac()
    ? {
        terminalSearch: "mod+f",
        closeTab: "mod+w",
        nextTab: "mod+]",
        prevTab: "mod+[",
      }
    : {
        terminalSearch: "ctrl+shift+f",
        closeTab: "ctrl+shift+w",
        nextTab: "ctrl+tab",
        prevTab: "ctrl+shift+tab",
      };
}

// —— 处理器注册表（模块级；组件 effect 注册/注销）——
const handlers = new Map<ShortcutAction, (e: KeyboardEvent) => void>();

export function registerShortcutHandler(
  action: ShortcutAction,
  fn: (e: KeyboardEvent) => void,
): () => void {
  handlers.set(action, fn);
  return () => {
    if (handlers.get(action) === fn) handlers.delete(action);
  };
}

/** React 便捷 hook：组件挂载期注册处理器。 */
export function useShortcut(
  action: ShortcutAction,
  fn: (e: KeyboardEvent) => void,
): void {
  useEffect(() => {
    // eslint-disable-next-line react-hooks/exhaustive-deps
    return registerShortcutHandler(action, fn);
  }, [action]);
}

/** 目标是否编辑类元素（无修饰键组合在其上不触发，避免打字误触）。 */
function isEditableTarget(e: KeyboardEvent): boolean {
  const t = e.target as HTMLElement | null;
  if (!t || !t.tagName) return false;
  const tag = t.tagName.toLowerCase();
  return (
    tag === "input" ||
    tag === "textarea" ||
    tag === "select" ||
    t.isContentEditable
  );
}

/**
 * App 级分发：匹配活动会话组合键则执行处理器。
 * 返回是否消费了事件（消费即 preventDefault）。
 */
export function dispatchShortcut(
  e: KeyboardEvent,
  combos: Record<string, string>,
): boolean {
  for (const action of ACTION_ORDER) {
    const combo = combos[action];
    if (!combo || requiredReason(combo)) continue;
    if (!matchCombo(e, combo)) continue;
    // 编辑类目标上仅含修饰键以外的纯键组合跳过
    const hasMod = combo.split("+").some((t) => t !== combo.split("+").pop());
    if (isEditableTarget(e) && !hasMod) continue;
    const fn = handlers.get(action);
    if (!fn) continue;
    e.preventDefault();
    fn(e);
    return true;
  }
  return false;
}
// 设置中心状态（P6.2/P6.3，PLAN §3.10/§506-507）：主题 + 终端字体 + 采样间隔 +
// 传输并发。持久化走后端 settings 键值表（ipc/settings.rs settings_get/set/all），
// 约定键与后端模块注释一致：
//   theme / terminal.fontSize / terminal.lineHeight / terminal.fontFamily /
//   monitor.intervalSec / transfer.concurrency / customThemes（导入主题列表）
// 主题 JSON 自包含（含自定义主题），导入导出即整份 JSON。
import { create } from "zustand";
import * as api from "../ipc/client";
import {
  BUILTIN_THEMES,
  normalizeTheme,
  applyThemeCss,
  type Theme,
} from "../lib/themes";
import { parseError } from "../lib/errors";
import {
  ACTION_ORDER,
  defaultShortcuts,
  requiredReason,
  type ShortcutAction,
} from "../lib/shortcuts";

/** 默认终端字体栈（与 xterm 初始值一致）。 */
export const DEFAULT_FONT_FAMILY =
  'ui-monospace, "SF Mono", Menlo, Consolas, "Courier New", monospace';

/** 字号/行距/并发/采样间隔取值范围（与 SettingsPanel UI 一致）。 */
export const FONT_SIZE_RANGE: [number, number] = [8, 28];
export const LINE_HEIGHT_RANGE: [number, number] = [1.0, 2.0];
export const CONCURRENCY_RANGE: [number, number] = [1, 10];
export const INTERVAL_RANGE: [number, number] = [1, 60]; // 秒

function clamp(n: number, [lo, hi]: [number, number]): number {
  if (!Number.isFinite(n)) return lo;
  return Math.min(hi, Math.max(lo, n));
}

interface SettingsState {
  /** 当前主题（默认 catppuccin-mocha） */
  theme: Theme;
  /** 导入的自定义主题（持久化 customThemes） */
  customThemes: Theme[];
  fontSize: number;
  lineHeight: number;
  fontFamily: string;
  /** 监控采样间隔（秒；monitor.intervalSec → monitor store intervalMs） */
  monitorIntervalSec: number;
  /** 传输队列并发（transfer.concurrency；重启生效，UI 注记） */
  transferConcurrency: number;
  /** 快捷键映射（P6.13；settings 键 "shortcuts"，JSON 对象） */
  shortcuts: Record<ShortcutAction, string>;
  /** 是否已完成首次加载（App mount 时调 load） */
  loaded: boolean;
  /** 设置面板是否展开 */
  open: boolean;
  error: string | null;

  setOpen: (open: boolean) => void;
  /** 首次加载：读全部设置键 + 应用主题 CSS + 同步监控间隔。 */
  load: () => Promise<void>;
  /** 应用主题（CSS 变量 + 持久化）。 */
  setTheme: (t: Theme) => Promise<void>;
  /** 导入主题 JSON 字符串：校验 → 入 customThemes → 立即应用。返回主题名。 */
  importTheme: (json: string) => Promise<string>;
  /** 删除自定义主题（当前正用则先回退默认）。 */
  removeCustomTheme: (name: string) => Promise<void>;
  setFontSize: (n: number) => Promise<void>;
  setLineHeight: (n: number) => Promise<void>;
  setFontFamily: (s: string) => Promise<void>;
  /** 采样间隔（秒）：持久化 + 立即同步监控 store（采样中自动重启）。 */
  setMonitorIntervalSec: (n: number) => Promise<void>;
  setTransferConcurrency: (n: number) => Promise<void>;
  /** 自定义快捷键：校验（必需键拒绝）→ 持久化整份映射。返回错误（成功 null）。 */
  setShortcut: (action: ShortcutAction, combo: string) => Promise<string | null>;
}

/** 安全解析设置键中的 JSON（失败 → null）。 */
function parseJson<T>(s: string | null | undefined): T | null {
  if (!s) return null;
  try {
    return JSON.parse(s) as T;
  } catch {
    return null;
  }
}

async function persist(key: string, value: string): Promise<string | null> {
  try {
    await api.settingsSet(key, value);
    return null;
  } catch (e) {
    return parseError(String(e)).detail;
  }
}

export const useSettings = create<SettingsState>((set, get) => ({
  theme: BUILTIN_THEMES[0],
  customThemes: [],
  fontSize: 13,
  lineHeight: 1.2,
  fontFamily: DEFAULT_FONT_FAMILY,
  monitorIntervalSec: 3,
  transferConcurrency: 3,
  shortcuts: defaultShortcuts(),
  loaded: false,
  open: false,
  error: null,

  setOpen: (open) => set({ open }),

  load: async () => {
    if (get().loaded) return; // 幂等
    try {
      const all = await api.settingsAll();
      const patch: Partial<SettingsState> = {};
      // 主题（完整 JSON）
      const themeRaw = parseJson<unknown>(all.theme);
      if (themeRaw) {
        try {
          patch.theme = normalizeTheme(themeRaw);
        } catch {
          // 损坏的主题 JSON：保留默认
        }
      }
      // 自定义主题列表
      const customs = parseJson<unknown[]>(all.customThemes);
      if (Array.isArray(customs)) {
        const list: Theme[] = [];
        for (const c of customs) {
          try {
            list.push(normalizeTheme(c));
          } catch {
            // 跳过损坏项
          }
        }
        patch.customThemes = list;
      }
      // 终端字体
      const fs = Number(all["terminal.fontSize"]);
      if (Number.isFinite(fs)) patch.fontSize = clamp(fs, FONT_SIZE_RANGE);
      const lh = Number(all["terminal.lineHeight"]);
      if (Number.isFinite(lh)) patch.lineHeight = clamp(lh, LINE_HEIGHT_RANGE);
      if (all["terminal.fontFamily"]) {
        patch.fontFamily = all["terminal.fontFamily"];
      }
      // 采样间隔（秒）
      const iv = Number(all["monitor.intervalSec"]);
      if (Number.isFinite(iv)) {
        patch.monitorIntervalSec = clamp(iv, INTERVAL_RANGE);
      }
      // 传输并发
      const cc = Number(all["transfer.concurrency"]);
      if (Number.isFinite(cc)) {
        patch.transferConcurrency = clamp(cc, CONCURRENCY_RANGE);
      }
      // 快捷键映射（P6.13）：逐动作校验，非法/缺失/必需键 → 平台默认
      const scRaw = parseJson<Record<string, unknown>>(all.shortcuts);
      if (scRaw && typeof scRaw === "object") {
        const defs = defaultShortcuts();
        const merged = { ...defs };
        for (const action of ACTION_ORDER) {
          const v = scRaw[action];
          if (typeof v === "string" && v && !requiredReason(v)) {
            merged[action] = v;
          }
        }
        patch.shortcuts = merged;
      }
      patch.loaded = true;
      set(patch);
      // 应用主题 CSS + 同步监控间隔（monitor store 采样中会自动以新间隔重启）
      applyThemeCss(get().theme);
      void syncMonitorInterval(get().monitorIntervalSec);
    } catch (e) {
      set({ loaded: true, error: parseError(String(e)).detail });
    }
  },

  setTheme: async (t) => {
    set({ theme: t });
    applyThemeCss(t);
    const err = await persist("theme", JSON.stringify(t));
    if (err) set({ error: err });
  },

  importTheme: async (json) => {
    const t = normalizeTheme(parseJsonOrThrow(json));
    const customs = [...get().customThemes.filter((c) => c.name !== t.name), t];
    set({ customThemes: customs });
    const err = await persist("customThemes", JSON.stringify(customs));
    if (err) set({ error: err });
    await get().setTheme(t); // 导入即应用
    return t.name;
  },

  removeCustomTheme: async (name) => {
    const customs = get().customThemes.filter((c) => c.name !== name);
    set({ customThemes: customs });
    const err = await persist("customThemes", JSON.stringify(customs));
    if (err) set({ error: err });
    // 删除的是当前主题 → 回退默认
    if (get().theme.name === name) await get().setTheme(BUILTIN_THEMES[0]);
  },

  setFontSize: async (n) => {
    const v = clamp(Math.round(n), FONT_SIZE_RANGE);
    set({ fontSize: v });
    const err = await persist("terminal.fontSize", String(v));
    if (err) set({ error: err });
  },

  setLineHeight: async (n) => {
    const v = clamp(Math.round(n * 10) / 10, LINE_HEIGHT_RANGE);
    set({ lineHeight: v });
    const err = await persist("terminal.lineHeight", String(v));
    if (err) set({ error: err });
  },

  setFontFamily: async (s) => {
    const v = s.trim() || DEFAULT_FONT_FAMILY;
    set({ fontFamily: v });
    const err = await persist("terminal.fontFamily", v);
    if (err) set({ error: err });
  },

  setMonitorIntervalSec: async (n) => {
    const v = clamp(Math.round(n), INTERVAL_RANGE);
    set({ monitorIntervalSec: v });
    const err = await persist("monitor.intervalSec", String(v));
    if (err) set({ error: err });
    await syncMonitorInterval(v);
  },

  setTransferConcurrency: async (n) => {
    const v = clamp(Math.round(n), CONCURRENCY_RANGE);
    set({ transferConcurrency: v });
    const err = await persist("transfer.concurrency", String(v));
    if (err) set({ error: err });
  },

  setShortcut: async (action, combo) => {
    const reason = requiredReason(combo);
    if (reason) return `该组合键被保留：${reason}`;
    const next = { ...get().shortcuts, [action]: combo };
    set({ shortcuts: next });
    const err = await persist("shortcuts", JSON.stringify(next));
    if (err) set({ error: err });
    return err;
  },
}));

function parseJsonOrThrow(json: string): unknown {
  try {
    return JSON.parse(json);
  } catch {
    throw new Error("主题 JSON 解析失败（非法 JSON）");
  }
}

/** 采样间隔同步到监控 store（懒导入避免循环依赖：monitor 不依赖 settings）。 */
async function syncMonitorInterval(sec: number): Promise<void> {
  const { useMonitor } = await import("./monitor");
  useMonitor.getState().setIntervalMs(sec * 1000);
}
// P6.2 主题系统（PLAN §3.10）：主题 JSON schema + 12 套内置配色 + 归一化/映射工具。
//
// 主题 schema（PLAN §375 最小集 {name,bg,fg,cursor,accent,ansi[16]} 的超集——
// 导入导出兼容最小集，缺失的派生字段由 normalizeTheme 兜底）：
//   panel/fgDim/border/ok/err/warn 驱动 CSS 变量（侧栏/表格/状态联动），
//   bg/fg/cursor/ansi[16] 驱动 xterm.js theme（终端联动）。
//
// 内置主题文件在 web/themes/*.json（静态导入，无运行时 fetch）。
import catppuccinMocha from "../../themes/catppuccin-mocha.json";
import catppuccinLatte from "../../themes/catppuccin-latte.json";
import tokyoNight from "../../themes/tokyo-night.json";
import dracula from "../../themes/dracula.json";
import gruvboxDark from "../../themes/gruvbox-dark.json";
import oneDark from "../../themes/one-dark.json";
import nord from "../../themes/nord.json";
import solarizedDark from "../../themes/solarized-dark.json";
import solarizedLight from "../../themes/solarized-light.json";
import monokai from "../../themes/monokai.json";
import githubDark from "../../themes/github-dark.json";
import ayuMirage from "../../themes/ayu-mirage.json";

export interface Theme {
  name: string;
  /** 主背景（CSS --bg + xterm background） */
  bg: string;
  /** 面板背景（侧栏/表格，CSS --bg-panel） */
  panel: string;
  fg: string;
  fgDim: string;
  border: string;
  accent: string;
  /** 语义色（CSS --ok/--err/--warn；状态点/进度条/错误文案） */
  ok: string;
  err: string;
  warn: string;
  cursor: string;
  /** xterm 16 色 ansi（0-7 正常，8-15 高亮） */
  ansi: string[];
}

/** 12 套内置配色（深色为主 + 2 套浅色；顺序即设置界面展示顺序）。 */
export const BUILTIN_THEMES: Theme[] = [
  catppuccinMocha as Theme,
  catppuccinLatte as Theme,
  tokyoNight as Theme,
  dracula as Theme,
  gruvboxDark as Theme,
  oneDark as Theme,
  nord as Theme,
  solarizedDark as Theme,
  solarizedLight as Theme,
  monokai as Theme,
  githubDark as Theme,
  ayuMirage as Theme,
];

const HEX_RE = /^#[0-9a-fA-F]{6}$/;

/** 导入主题 JSON 归一化：校验必需字段，缺失派生字段兜底；非法即抛错。 */
export function normalizeTheme(raw: unknown): Theme {
  if (typeof raw !== "object" || raw === null) {
    throw new Error("主题 JSON 必须是对象");
  }
  const r = raw as Record<string, unknown>;
  const str = (v: unknown): string | null =>
    typeof v === "string" && HEX_RE.test(v) ? v.toLowerCase() : null;
  const name = typeof r.name === "string" && r.name.trim() ? r.name.trim() : "导入主题";
  const bg = str(r.bg);
  const fg = str(r.fg);
  if (!bg || !fg) {
    throw new Error("主题 JSON 缺少必需字段：bg / fg（#rrggbb 十六进制）");
  }
  const ansiRaw = Array.isArray(r.ansi) ? r.ansi : [];
  const ansi: string[] = [];
  for (let i = 0; i < 16; i++) {
    ansi.push(str(ansiRaw[i]) ?? fg);
  }
  // 派生字段兜底：ok/err/warn 优先取显式值，否则取 ansi 绿/红/黄
  return {
    name,
    bg,
    panel: str(r.panel) ?? bg,
    fg,
    fgDim: str(r.fgDim) ?? fg,
    border: str(r.border) ?? bg,
    accent: str(r.accent) ?? ansi[4],
    ok: str(r.ok) ?? ansi[2],
    err: str(r.err) ?? ansi[1],
    warn: str(r.warn) ?? ansi[3],
    cursor: str(r.cursor) ?? fg,
    ansi,
  };
}

/** Theme → xterm.js ITheme（TerminalView 用；selection 用 accent 半透明）。 */
export function toXtermTheme(t: Theme): Record<string, string> {
  return {
    background: t.bg,
    foreground: t.fg,
    cursor: t.cursor,
    cursorAccent: t.bg,
    selectionBackground: `${t.accent}55`,
    black: t.ansi[0],
    red: t.ansi[1],
    green: t.ansi[2],
    yellow: t.ansi[3],
    blue: t.ansi[4],
    magenta: t.ansi[5],
    cyan: t.ansi[6],
    white: t.ansi[7],
    brightBlack: t.ansi[8],
    brightRed: t.ansi[9],
    brightGreen: t.ansi[10],
    brightYellow: t.ansi[11],
    brightBlue: t.ansi[12],
    brightMagenta: t.ansi[13],
    brightCyan: t.ansi[14],
    brightWhite: t.ansi[15],
  };
}

const CSS_VAR_MAP: Array<[string, (t: Theme) => string]> = [
  ["--bg", (t) => t.bg],
  ["--bg-panel", (t) => t.panel],
  ["--fg", (t) => t.fg],
  ["--fg-dim", (t) => t.fgDim],
  ["--accent", (t) => t.accent],
  ["--border", (t) => t.border],
  ["--ok", (t) => t.ok],
  ["--err", (t) => t.err],
  ["--warn", (t) => t.warn],
];

/** 应用主题到 CSS 变量（documentElement 内联样式，覆盖 styles.css :root 默认值）。 */
export function applyThemeCss(t: Theme): void {
  const root = document.documentElement;
  for (const [name, get] of CSS_VAR_MAP) {
    root.style.setProperty(name, get(t));
  }
  root.style.colorScheme = isLight(t) ? "light" : "dark";
}

/** 粗略亮度判断（YIQ 亮度 > 140 视为浅色主题——影响原生滚动条配色）。 */
function isLight(t: Theme): boolean {
  const hex = t.bg.replace("#", "");
  const r = parseInt(hex.slice(0, 2), 16);
  const g = parseInt(hex.slice(2, 4), 16);
  const b = parseInt(hex.slice(4, 6), 16);
  return 0.299 * r + 0.587 * g + 0.114 * b > 140;
}
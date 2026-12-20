// 文件面板状态（P2.2，PLAN §5 2.2）：当前目录/条目/排序/数据连接状态。
// 单面板模型：绑定当前激活会话；切换会话时重新绑定（重开数据连接 + 载入主目录）。
// P2.4：目录 LRU 缓存在后端（sftp_list force 参数）+ 进入目录后预取子目录（§3.6）。
// OSC 7 cwd 联动在 P2.5 接入（terminals store 已留 cwd 字段）。
import { create } from "zustand";
import * as api from "../ipc/client";
import type { ConnState, FileEntry } from "../ipc/client";
import { parseError } from "../lib/errors";

export type SortKey = "name" | "size" | "modified";

interface FilesState {
  /** 面板绑定的会话（null = 未绑定/无激活会话） */
  sessionId: string | null;
  /** 面板是否展开（App 布局用） */
  open: boolean;
  /** 当前目录绝对路径（null = 未载入） */
  cwd: string | null;
  /** 目录栈（上级导航用；栈顶 = 当前） */
  history: string[];
  entries: FileEntry[];
  loading: boolean;
  /** 已解析的用户可见错误（parseError 后） */
  error: string | null;
  sortKey: SortKey;
  sortAsc: boolean;
  /** 数据连接状态（sftp_open/sftp_state） */
  dataConn: ConnState | null;
  /** P2.5：OSC 7 跟随开关（终端 cd → 文件面板跳转；FinalShell 同屏形态） */
  follow: boolean;

  setOpen: (open: boolean) => void;
  setFollow: (follow: boolean) => void;
  /** P2.5：OSC 7 跟随入口——绑定同会话 + 跟随开 + 数据连接就绪 + cwd 变化才跳转 */
  followCwd: (sessionId: string, cwd: string) => Promise<void>;
  /** 绑定会话：建数据连接 → 载入主目录。sessionId=null 解绑。 */
  bind: (sessionId: string | null) => Promise<void>;
  /** 载入目录（进入子目录/后退/刷新统一入口；force=手动刷新，绕过缓存） */
  loadDir: (path: string, force?: boolean) => Promise<void>;
  up: () => Promise<void>;
  refresh: () => Promise<void>;
  /** 在当前目录创建文件夹 */
  mkdir: (name: string) => Promise<void>;
  remove: (entry: FileEntry) => Promise<void>;
  rename: (entry: FileEntry, newName: string) => Promise<void>;
  setSort: (key: SortKey) => void;
}

/** POSIX 路径拼接（服务器侧一律 POSIX；本地平台差异不影响）。 */
export function joinPath(dir: string, name: string): string {
  const base = dir.endsWith("/") ? dir.slice(0, -1) : dir;
  return `${base}/${name}`;
}

/** 上级目录（"/var/log" → "/var"；"/var" → "/"）。 */
export function parentPath(dir: string): string {
  const idx = dir.replace(/\/+$/, "").lastIndexOf("/");
  if (idx <= 0) return "/";
  return dir.slice(0, idx);
}

/** P2.4：预取兄弟目录（§3.6）。进入目录后后台拉取前 N 个子目录（非 force，
 * 结果进后端 LRU 缓存；失败静默——预取只是加速，不影响主流程）。 */
function prefetchDirs(sessionId: string, entries: FileEntry[], limit = 8): void {
  const dirs = entries.filter((e) => e.isDir);
  for (const e of dirs.slice(0, limit)) {
    void api.sftpList(sessionId, e.path).catch(() => {});
  }
}

/** 排序：目录优先，再按 key；null 值（size/modified 可能缺省）排最后。 */
export function sortEntries(
  entries: FileEntry[],
  key: SortKey,
  asc: boolean,
): FileEntry[] {
  const dir = asc ? 1 : -1;
  return [...entries].sort((a, b) => {
    if (a.isDir !== b.isDir) return a.isDir ? -1 : 1;
    let cmp = 0;
    if (key === "name") {
      cmp = a.name.localeCompare(b.name, "zh-CN", { numeric: true });
    } else if (key === "size") {
      cmp = (a.size ?? -1) - (b.size ?? -1);
    } else {
      cmp = (a.modified ?? 0) - (b.modified ?? 0);
    }
    return cmp * dir;
  });
}

export const useFiles = create<FilesState>((set, get) => ({
  sessionId: null,
  open: false,
  cwd: null,
  history: [],
  entries: [],
  loading: false,
  error: null,
  sortKey: "name",
  sortAsc: true,
  dataConn: null,
  follow: true,

  setOpen: (open) => set({ open }),

  setFollow: (follow) => set({ follow }),

  followCwd: async (sessionId, cwd) => {
    const s = get();
    if (!s.follow) return; // 用户关闭跟随
    if (s.sessionId !== sessionId) return; // 面板绑定的是别的会话
    if (s.dataConn !== "Ready") return; // 数据连接未就绪：不强制建立，等面板打开再说
    if (s.cwd === cwd) return; // 已在该目录（避免重复 loadDir 压栈）
    await get().loadDir(cwd);
  },

  bind: async (sessionId) => {
    if (sessionId === null) {
      set({
        sessionId: null,
        cwd: null,
        history: [],
        entries: [],
        error: null,
        dataConn: null,
      });
      return;
    }
    if (get().sessionId === sessionId && get().cwd !== null) return; // 已绑定
    set({ sessionId, cwd: null, history: [], entries: [], error: null });
    try {
      const conn = await api.sftpOpen(sessionId);
      set({ dataConn: conn });
      const home = await api.sftpCwd(sessionId);
      await get().loadDir(home);
    } catch (e) {
      set({ error: parseError(String(e)).detail });
    }
  },

  loadDir: async (path, force = false) => {
    const { sessionId } = get();
    if (!sessionId) return;
    set({ loading: true, error: null });
    try {
      const entries = await api.sftpList(sessionId, path, force);
      set((s) => ({
        entries,
        cwd: path,
        history:
          s.history[s.history.length - 1] === path
            ? s.history // 重复载入不压栈（刷新）
            : [...s.history, path],
        loading: false,
        dataConn: "Ready",
      }));
      // P2.4：预取兄弟目录（§3.6）——后台预热子目录列表，进入时秒开。
      prefetchDirs(sessionId, entries);
    } catch (e) {
      set({ loading: false, error: parseError(String(e)).detail });
    }
  },

  up: async () => {
    const { history } = get();
    if (history.length <= 1) return; // 已在根（主目录）
    const next = history.slice(0, -1);
    const target = next[next.length - 1];
    // 先截栈再载入：loadDir 发现目标已是栈顶 → 不重复压栈，栈状态自洽。
    set({ history: next });
    await get().loadDir(target);
  },

  refresh: async () => {
    const { cwd } = get();
    // 手动刷新：force=true → 后端失效本条缓存后重取（§3.6）。
    if (cwd) await get().loadDir(cwd, true);
  },

  mkdir: async (name) => {
    const { sessionId, cwd } = get();
    if (!sessionId || !cwd || !name.trim()) return;
    try {
      await api.sftpMkdir(sessionId, joinPath(cwd, name.trim()));
      await get().refresh();
    } catch (e) {
      set({ error: parseError(String(e)).detail });
    }
  },

  remove: async (entry) => {
    const { sessionId } = get();
    if (!sessionId) return;
    if (!window.confirm(`删除 ${entry.isDir ? "目录" : "文件"}「${entry.name}」？`)) {
      return;
    }
    try {
      await api.sftpRemove(sessionId, entry.path, entry.isDir);
      await get().refresh();
    } catch (e) {
      set({ error: parseError(String(e)).detail });
    }
  },

  rename: async (entry, newName) => {
    const { sessionId, cwd } = get();
    if (!sessionId || !cwd || !newName.trim() || newName.trim() === entry.name) {
      return;
    }
    try {
      await api.sftpRename(sessionId, entry.path, joinPath(cwd, newName.trim()));
      await get().refresh();
    } catch (e) {
      set({ error: parseError(String(e)).detail });
    }
  },

  setSort: (key) =>
    set((s) =>
      s.sortKey === key
        ? { sortAsc: !s.sortAsc }
        : { sortKey: key, sortAsc: true },
    ),
}));

// up() 需要"载入但不压栈"的变体：直接复用 loadDir 后修栈（loadDir 对已存在
// 栈顶去重，后退目标不在栈顶会压栈——故这里手动重置栈后载入）。
// 为保持 loadDir 语义单一，up 的实现改为：先截栈，再载入目标（loadDir 会把
// 目标压回栈顶——正好等于截栈后的状态），无需额外方法。
export {};
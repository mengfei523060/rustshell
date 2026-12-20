// 终端标签状态（P1.6；P1.7 扩展为保活注册表）。
// 关标签 = term_close（断开）；切标签暂不保活（P1.7 做 xterm 实例注册表）。
import { create } from "zustand";
import * as api from "../ipc/client";
import type { ConnStatus } from "../lib/bridge";

export interface TermTab {
  sessionId: string;
  name: string;
  status: ConnStatus;
  /** OSC 7 上报的远端 cwd（P2 FileBrowser 联动用） */
  cwd: string | null;
}

interface TerminalsState {
  tabs: TermTab[];
  activeId: string | null;
  /** 打开（或激活）终端标签；重复打开只激活。 */
  openTab: (sessionId: string, name: string) => void;
  /** 关闭标签并断开后端连接（幂等）。 */
  closeTab: (sessionId: string) => Promise<void>;
  setActive: (sessionId: string) => void;
  setStatus: (sessionId: string, status: ConnStatus) => void;
  setCwd: (sessionId: string, cwd: string) => void;
}

export const useTerminals = create<TerminalsState>((set, get) => ({
  tabs: [],
  activeId: null,

  openTab: (sessionId, name) => {
    const { tabs } = get();
    if (tabs.some((t) => t.sessionId === sessionId)) {
      set({ activeId: sessionId });
      return;
    }
    set({
      tabs: [...tabs, { sessionId, name, status: "connecting", cwd: null }],
      activeId: sessionId,
    });
  },

  closeTab: async (sessionId) => {
    const { tabs } = get();
    const idx = tabs.findIndex((t) => t.sessionId === sessionId);
    if (idx < 0) return;
    const next = tabs.filter((t) => t.sessionId !== sessionId);
    // 先切焦点再断开，避免已卸载的视图再收到事件
    const activeId =
      get().activeId === sessionId
        ? next.length > 0
          ? next[Math.min(idx, next.length - 1)].sessionId
          : null
        : get().activeId;
    set({ tabs: next, activeId });
    try {
      await api.termClose(sessionId);
    } catch {
      // 断开失败忽略（后端幂等；会话可能已不存在）
    }
  },

  setActive: (sessionId) => {
    if (get().tabs.some((t) => t.sessionId === sessionId)) {
      set({ activeId: sessionId });
    }
  },

  setStatus: (sessionId, status) =>
    set((s) => ({
      tabs: s.tabs.map((t) =>
        t.sessionId === sessionId ? { ...t, status } : t,
      ),
    })),

  setCwd: (sessionId, cwd) =>
    set((s) => ({
      tabs: s.tabs.map((t) =>
        t.sessionId === sessionId ? { ...t, cwd } : t,
      ),
    })),
}));
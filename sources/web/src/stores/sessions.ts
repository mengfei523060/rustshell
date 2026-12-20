// 会话树状态（P1.2）：zustand。变更成功后整体 reload（数据量小，简单可靠）。
import { create } from "zustand";
import * as api from "../ipc/client";
import type { Group, Session, SessionDraft } from "../ipc/client";

interface SessionsState {
  sessions: Session[];
  groups: Group[];
  loading: boolean;
  error: string | null;
  load: () => Promise<void>;
  /** 返回保存后的会话行（含后端生成的 id），失败返回 null */
  saveSession: (draft: SessionDraft) => Promise<Session | null>;
  removeSession: (id: string) => Promise<boolean>;
  reorder: (ids: string[]) => Promise<boolean>;
  /** 返回保存后的分组（新建或重命名后的完整行），失败返回 null */
  saveGroup: (id: string | null, name: string) => Promise<Group | null>;
  removeGroup: (id: string) => Promise<boolean>;
  reorderGroups: (ids: string[]) => Promise<boolean>;
}

export const useSessions = create<SessionsState>((set, get) => ({
  sessions: [],
  groups: [],
  loading: false,
  error: null,

  load: async () => {
    set({ loading: true, error: null });
    try {
      const [sessions, groups] = await Promise.all([
        api.listSessions(),
        api.listGroups(),
      ]);
      set({ sessions, groups, loading: false });
    } catch (e) {
      set({ error: String(e), loading: false });
    }
  },

  saveSession: async (draft) => {
    try {
      const s = await api.saveSession(draft);
      await get().load();
      return s;
    } catch (e) {
      set({ error: String(e) });
      return null;
    }
  },

  removeSession: async (id) => {
    try {
      await api.deleteSession(id);
      await get().load();
      return true;
    } catch (e) {
      set({ error: String(e) });
      return false;
    }
  },

  reorder: async (ids) => {
    try {
      await api.reorderSessions(ids);
      await get().load();
      return true;
    } catch (e) {
      set({ error: String(e) });
      return false;
    }
  },

  saveGroup: async (id, name) => {
    try {
      const g = await api.saveGroup(id, name);
      await get().load();
      return g;
    } catch (e) {
      set({ error: String(e) });
      return null;
    }
  },

  removeGroup: async (id) => {
    try {
      await api.deleteGroup(id);
      await get().load();
      return true;
    } catch (e) {
      set({ error: String(e) });
      return false;
    }
  },

  reorderGroups: async (ids) => {
    try {
      await api.reorderGroups(ids);
      await get().load();
      return true;
    } catch (e) {
      set({ error: String(e) });
      return false;
    }
  },
}));
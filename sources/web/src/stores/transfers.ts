// 传输队列状态（P2.3，PLAN §2.5）：任务表 + 进度事件订阅。
// 后端 TransferManager 为唯一事实源；本 store 只做镜像 + 事件增量更新。
// 事件名 rustshell://transfer（与后端 sftp/transfer.rs TRANSFER_EVENT 一致）。
import { create } from "zustand";
import * as api from "../ipc/client";
import type { ProgressEvent, TransferTask } from "../ipc/client";
import { parseError } from "../lib/errors";

interface TransfersState {
  /** 任务镜像（按 seq 升序；后端 list() 返回序） */
  tasks: TransferTask[];
  /** 各任务实时速度（B/s；仅事件携带，任务快照无此字段） */
  speeds: Record<string, number>;
  /** 面板是否展开（App 布局用） */
  open: boolean;
  error: string | null;

  setOpen: (open: boolean) => void;
  /** 全量刷新（打开面板/重连后） */
  refresh: () => Promise<void>;
  /** 应用一条进度事件（增量更新镜像） */
  applyEvent: (ev: ProgressEvent) => void;
  cancel: (taskId: string) => Promise<void>;
  retry: (taskId: string) => Promise<void>;
  /** P5.4 暂停任务（chunk 边界生效；进度保留，返回快照增量更新镜像） */
  pause: (taskId: string) => Promise<void>;
  /** P5.4 恢复暂停的任务 */
  resume: (taskId: string) => Promise<void>;
  /** 下载入队（目录递归展开由后端完成）；成功即展开面板 */
  download: (sessionId: string, remote: string, localDir: string) => Promise<void>;
  /** 上传入队（localPaths 中目录递归展开由后端完成） */
  upload: (sessionId: string, localPaths: string[], remoteDir: string) => Promise<void>;
  /** 清空已完成/失败/取消的终态任务（仅前端镜像；后端记录保留） */
  clearFinished: () => void;
}

export const useTransfers = create<TransfersState>((set, get) => ({
  tasks: [],
  speeds: {},
  open: false,
  error: null,

  setOpen: (open) => set({ open }),

  refresh: async () => {
    try {
      const tasks = await api.transferList();
      set({ tasks, error: null });
    } catch (e) {
      set({ error: parseError(String(e)).detail });
    }
  },

  applyEvent: (ev) => {
    set((s) => {
      const idx = s.tasks.findIndex((t) => t.id === ev.taskId);
      if (idx < 0) return s; // 未知任务（后端已清理？）忽略
      const tasks = [...s.tasks];
      const prev = tasks[idx];
      const status =
        ev.kind === "done"
          ? "Done"
          : ev.kind === "failed"
            ? "Failed"
            : ev.kind === "cancelled"
              ? "Cancelled"
              : prev.status;
      tasks[idx] = {
        ...prev,
        doneBytes: ev.done,
        status,
        error: ev.kind === "failed" ? ev.error : null,
      };
      return {
        tasks,
        speeds: { ...s.speeds, [ev.taskId]: ev.speedBps },
      };
    });
  },

  cancel: async (taskId) => {
    try {
      await api.transferCancel(taskId);
    } catch (e) {
      set({ error: parseError(String(e)).detail });
    }
  },

  retry: async (taskId) => {
    try {
      await api.transferRetry(taskId);
      await get().refresh();
    } catch (e) {
      set({ error: parseError(String(e)).detail });
    }
  },

  pause: async (taskId) => {
    try {
      const task = await api.transferPause(taskId);
      // 暂停不发事件：用后端返回的快照直接更新镜像
      set((s) => ({ tasks: s.tasks.map((t) => (t.id === taskId ? task : t)) }));
    } catch (e) {
      set({ error: parseError(String(e)).detail });
    }
  },

  resume: async (taskId) => {
    try {
      const task = await api.transferResume(taskId);
      set((s) => ({ tasks: s.tasks.map((t) => (t.id === taskId ? task : t)) }));
    } catch (e) {
      set({ error: parseError(String(e)).detail });
    }
  },

  download: async (sessionId, remote, localDir) => {
    try {
      await api.sftpDownload(sessionId, remote, localDir);
      set({ open: true, error: null });
      await get().refresh();
    } catch (e) {
      set({ error: parseError(String(e)).detail });
    }
  },

  upload: async (sessionId, localPaths, remoteDir) => {
    try {
      await api.sftpUpload(sessionId, localPaths, remoteDir);
      set({ open: true, error: null });
      await get().refresh();
    } catch (e) {
      set({ error: parseError(String(e)).detail });
    }
  },

  clearFinished: () =>
    set((s) => ({
      tasks: s.tasks.filter(
        (t) =>
          t.status === "Queued" ||
          t.status === "Running" ||
          t.status === "Paused", // P5.4：暂停中任务非终态，保留
      ),
    })),
}));

/** 速度格式化（B/s → 人类可读；<1KiB 显示 B）。 */
export function formatSpeed(bps: number): string {
  if (bps <= 0) return "—";
  if (bps < 1024) return `${bps.toFixed(0)} B/s`;
  if (bps < 1024 * 1024) return `${(bps / 1024).toFixed(1)} KiB/s`;
  return `${(bps / 1024 / 1024).toFixed(1)} MiB/s`;
}

/** 路径取 basename（POSIX 与本地平台分隔符都处理）。 */
export function baseName(p: string): string {
  const idx = Math.max(p.lastIndexOf("/"), p.lastIndexOf("\\"));
  return idx >= 0 ? p.slice(idx + 1) : p;
}
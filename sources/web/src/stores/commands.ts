// 命令系统状态（P4，PLAN §3.8）：模板/快捷命令/历史镜像 + 批量执行（Channel 接线）
// + 广播到终端（P4.4，stdin 事件路径）。
// 后端为唯一事实源：CRUD 经 IPC 后全量刷新；批量执行每次调用新建 Channel
// （非常驻接线），chunk 按 sessionId 分组进聚合视图。
import { create } from "zustand";
import { Channel } from "@tauri-apps/api/core";
import { emit } from "@tauri-apps/api/event";
import * as api from "../ipc/client";
import type {
  BatchChunk,
  HistoryItem,
  QuickCmdInput,
  TemplateInput,
} from "../ipc/client";
import { encodeStdin, stdinEventName } from "../lib/bridge";
import { parseError } from "../lib/errors";
import { useSessions } from "./sessions";

/** 批量执行聚合视图：单会话流式输出（按会话分组卡片）。 */
export interface SessionOutput {
  sessionId: string;
  sessionName: string;
  stdout: string;
  stderr: string;
  /** 退出码（null = 未上报/执行失败） */
  exitCode: number | null;
  /** Exit chunk 原文：退出码字符串 / 错误消息 / 空串 */
  exitText: string;
  /** 已结束（收到 Exit chunk） */
  done: boolean;
  /** 会话级错误（exit 文本非退出码时） */
  error: string | null;
}

interface CommandsState {
  templates: api.Template[];
  quicks: api.QuickCmd[];
  history: HistoryItem[];
  error: string | null;

  /** 命令面板展开（App 底部区分栏；与文件/监控互斥） */
  open: boolean;
  /** 快捷命令抽屉展开（App 右侧浮层） */
  quickOpen: boolean;

  // ---- 批量执行 ----
  /** 批量执行进行中（exec 按钮禁用；invoke 返回 = 全部会话结束） */
  batchRunning: boolean;
  /** 聚合视图：sessionId → 流式输出 */
  batchOutputs: Record<string, SessionOutput>;
  /** 卡片显示顺序 = 会话产生顺序 */
  batchOrder: string[];

  setOpen: (open: boolean) => void;
  setQuickOpen: (open: boolean) => void;

  refresh: () => Promise<void>;
  refreshHistory: (sessionId?: string | null) => Promise<void>;

  saveTemplate: (input: TemplateInput) => Promise<void>;
  deleteTemplate: (id: string) => Promise<void>;
  saveQuick: (input: QuickCmdInput) => Promise<void>;
  deleteQuick: (id: string) => Promise<void>;

  /** 批量执行（exec 通道流式）：每次新建 Channel，chunk 按 sessionId 分组 */
  batchExec: (sessionIds: string[], command: string) => Promise<void>;
  /** 模板执行（聚合直接返回）：结果写入同一聚合视图（先清空旧结果） */
  runTemplate: (
    templateId: string,
    sessionIds: string[],
    params: Record<string, string>,
  ) => Promise<void>;
  clearBatch: () => void;

  /** 广播到终端（P4.4）：命令+\n 写入各会话 shell 通道（与终端输入同路径）。
   * 仅对已开 shell 通道的会话有效——调用方应过滤已打开的终端标签。 */
  broadcast: (command: string, sessionIds: string[]) => void;
}

/** 会话名查询（未知 sid 回退显示 id）。 */
function sessionName(sid: string): string {
  return (
    useSessions.getState().sessions.find((s) => s.id === sid)?.name ?? sid
  );
}

/** Exit chunk 文本 → {exitCode, error}：可 parse 为整数 = 退出码；否则错误消息。 */
function parseExitText(text: string): { exitCode: number | null; error: string | null } {
  if (!text) return { exitCode: null, error: null };
  const code = Number.parseInt(text, 10);
  if (!Number.isNaN(code) && String(code) === text.trim()) {
    return { exitCode: code, error: null };
  }
  return { exitCode: null, error: text };
}

export const useCommands = create<CommandsState>((set, get) => ({
  templates: [],
  quicks: [],
  history: [],
  error: null,
  open: false,
  quickOpen: false,
  batchRunning: false,
  batchOutputs: {},
  batchOrder: [],

  setOpen: (open) => set({ open }),
  setQuickOpen: (quickOpen) => set({ quickOpen }),

  refresh: async () => {
    try {
      const [templates, quicks] = await Promise.all([
        api.listTemplates(),
        api.listQuick(),
      ]);
      set({ templates, quicks, error: null });
    } catch (e) {
      set({ error: parseError(String(e)).detail });
    }
  },

  refreshHistory: async (sessionId = null) => {
    try {
      set({ history: await api.listHistory(sessionId, 100), error: null });
    } catch (e) {
      set({ error: parseError(String(e)).detail });
    }
  },

  saveTemplate: async (input) => {
    try {
      await api.saveTemplate(input);
      await get().refresh();
    } catch (e) {
      set({ error: parseError(String(e)).detail });
    }
  },

  deleteTemplate: async (id) => {
    try {
      await api.deleteTemplate(id);
      await get().refresh();
    } catch (e) {
      set({ error: parseError(String(e)).detail });
    }
  },

  saveQuick: async (input) => {
    try {
      await api.saveQuick(input);
      await get().refresh();
    } catch (e) {
      set({ error: parseError(String(e)).detail });
    }
  },

  deleteQuick: async (id) => {
    try {
      await api.deleteQuick(id);
      await get().refresh();
    } catch (e) {
      set({ error: parseError(String(e)).detail });
    }
  },

  batchExec: async (sessionIds, command) => {
    if (get().batchRunning) return; // 单批互斥（后端无取消，防重复下发）
    const trimmed = command.trim();
    if (!trimmed || sessionIds.length === 0) return;
    // 每次调用新建 Channel（Tauri 侧据引用维持回调通道）
    const channel = new Channel<BatchChunk>();
    channel.onmessage = (chunk) => {
      set((s) => {
        const prev = s.batchOutputs[chunk.sessionId];
        const out: SessionOutput = prev ?? {
          sessionId: chunk.sessionId,
          sessionName: sessionName(chunk.sessionId),
          stdout: "",
          stderr: "",
          exitCode: null,
          exitText: "",
          done: false,
          error: null,
        };
        const next: SessionOutput = { ...out };
        if (chunk.kind === "stdout") next.stdout += chunk.text;
        else if (chunk.kind === "stderr") next.stderr += chunk.text;
        else {
          const { exitCode, error } = parseExitText(chunk.text);
          next.exitText = chunk.text;
          next.exitCode = exitCode;
          next.error = error;
          next.done = true;
        }
        return {
          batchOutputs: { ...s.batchOutputs, [chunk.sessionId]: next },
          batchOrder: prev
            ? s.batchOrder
            : [...s.batchOrder, chunk.sessionId],
        };
      });
    };
    set({ batchRunning: true, batchOutputs: {}, batchOrder: [], error: null });
    try {
      // invoke 返回 = 后端 join_all 全部完成（每会话必有 Exit chunk 或错误块）
      await api.batchExec(sessionIds, trimmed, channel);
    } catch (e) {
      set({ error: parseError(String(e)).detail });
    } finally {
      set({ batchRunning: false });
    }
  },

  runTemplate: async (templateId, sessionIds, params) => {
    try {
      const outcomes = await api.runTemplate(templateId, sessionIds, params);
      set((s) => {
        const outputs = { ...s.batchOutputs };
        let order = s.batchOrder;
        for (const o of outcomes) {
          const prev = outputs[o.sessionId];
          outputs[o.sessionId] = {
            sessionId: o.sessionId,
            sessionName: o.sessionName,
            stdout: o.stdout,
            stderr: o.stderr,
            exitCode: o.exitCode,
            exitText: o.error ?? (o.exitCode !== null ? String(o.exitCode) : ""),
            done: true,
            error: o.error,
          };
          if (!prev) order = [...order, o.sessionId];
        }
        return { batchOutputs: outputs, batchOrder: order, error: null };
      });
    } catch (e) {
      set({ error: parseError(String(e)).detail });
    }
  },

  clearBatch: () => set({ batchOutputs: {}, batchOrder: [] }),

  broadcast: (command, sessionIds) => {
    const trimmed = command.trim();
    if (!trimmed) return;
    for (const id of sessionIds) {
      // 与终端输入同路径：rustshell://stdin/<id> 事件 → manager.push_stdin → shell 通道
      void emit(stdinEventName(id), encodeStdin(`${trimmed}\n`));
    }
  },
}));
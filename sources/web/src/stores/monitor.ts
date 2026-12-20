// 监控采样状态（P3.3，PLAN §3.1/§3.3）：Channel<MonitorEvent> 接线 + 环形镜像 + 可见性自动暂停。
// 后端 Sampler 为唯一事实源（ring.rs 环形缓冲 + MonitorEvent 推送）；
// 本 store 只做镜像：Sample 事件增量追加（上限与后端一致 1200 点），Status 事件同步状态机。
// 事件经 IPC Channel 推送（monitor_start 第三参），非 emit/broadcast——与传输队列
// （rustshell://transfer 事件）不同，Channel 随命令生命周期由 Tauri 管理。
import { create } from "zustand";
import { Channel } from "@tauri-apps/api/core";
import * as api from "../ipc/client";
import type { MonitorEvent, SampleMetrics } from "../ipc/client";
import { parseError } from "../lib/errors";

/** 前端镜像上限：与后端 ring.rs RING_CAPACITY 一致（3s 间隔 ≈ 1 小时）。 */
const RING_CAP = 1200;

export type MonitorStatus = "idle" | "sampling" | "stopped" | "error";

interface MonitorState {
  /** 当前采样会话（null = 未开始） */
  sessionId: string | null;
  status: MonitorStatus;
  /** 采样点镜像（旧 → 新；上限 RING_CAP，满覆最旧） */
  points: SampleMetrics[];
  /** 采样间隔（ms）；变更时若正在采样自动以新间隔重启 */
  intervalMs: number;
  error: string | null;
  /** 面板是否展开（App 布局用；与文件面板底部区互斥） */
  open: boolean;

  setOpen: (open: boolean) => void;
  setIntervalMs: (ms: number) => void;
  /** 开始采样（幂等：同会话重复调用无效果；换会话先停旧再启新）。 */
  start: (sessionId: string) => Promise<void>;
  /** 停止采样（幂等；标签页不可见/面板关闭时调用）。 */
  stop: () => Promise<void>;
  /** 全量刷新（面板重开后回放后端历史快照）。 */
  refresh: () => Promise<void>;
  /** 清空历史（重置图表）。 */
  clear: () => Promise<void>;
  /** 应用一条推送事件（增量更新镜像）。 */
  applyEvent: (ev: MonitorEvent) => void;
}

/** 当前 Channel（模块级持有：Tauri 侧据引用维持回调通道）。 */
let activeChannel: Channel<MonitorEvent> | null = null;
/** 可见性自动暂停标记（隐藏时停、恢复可见时自动重启）。 */
let autoPaused = false;

export const useMonitor = create<MonitorState>((set, get) => ({
  sessionId: null,
  status: "idle",
  points: [],
  intervalMs: 3000,
  error: null,
  open: false,

  setOpen: (open) => set({ open }),

  setIntervalMs: (ms) => {
    const { sessionId, status } = get();
    set({ intervalMs: ms });
    // 采样中变更间隔 → 以新间隔重启（后端 start 会取消旧任务）。
    if (status === "sampling" && sessionId) void get().start(sessionId);
  },

  start: async (sessionId) => {
    const st = get();
    if (st.sessionId === sessionId && st.status === "sampling") return; // 已在采样
    // 换会话：先停旧会话采样（忽略失败——旧会话可能已断开）。
    if (st.sessionId && st.sessionId !== sessionId) {
      await get().stop();
    }
    const channel = new Channel<MonitorEvent>();
    // 守卫：仅消费当前活跃 Channel 的推送（重启/换会话后旧 Channel 的迟到消息丢弃）。
    channel.onmessage = (ev) => {
      if (activeChannel === channel) get().applyEvent(ev);
    };
    activeChannel = channel;
    try {
      const history = await api.monitorStart(sessionId, st.intervalMs, channel);
      set({ sessionId, status: "sampling", points: history, error: null });
    } catch (e) {
      activeChannel = null;
      set({ sessionId, status: "error", error: parseError(String(e)).detail });
    }
  },

  stop: async () => {
    const { sessionId } = get();
    activeChannel = null; // 前端不再消费后续推送
    set({ status: "stopped" });
    if (!sessionId) return;
    try {
      await api.monitorStop(sessionId);
    } catch {
      // 会话已断开等场景：停止失败可接受，状态已置 stopped。
    }
  },

  refresh: async () => {
    const { sessionId } = get();
    if (!sessionId) return;
    try {
      const points = await api.monitorHistory(sessionId);
      set({ points, error: null });
    } catch (e) {
      set({ error: parseError(String(e)).detail });
    }
  },

  clear: async () => {
    const { sessionId } = get();
    if (!sessionId) return;
    try {
      await api.monitorClear(sessionId);
      set({ points: [] });
    } catch (e) {
      set({ error: parseError(String(e)).detail });
    }
  },

  applyEvent: (ev) => {
    if (ev.type === "Sample") {
      set((st) => {
        const points = [...st.points, ev.point];
        // 环形镜像：超过上限丢弃最旧（与后端 ring 行为一致）。
        if (points.length > RING_CAP) points.splice(0, points.length - RING_CAP);
        return { points };
      });
    } else {
      set({ status: ev.status === "error" ? "error" : ev.status });
    }
  },
}));

// ---- 可见性自动暂停（PLAN 3.3「标签页不可见时暂停该会话采样」）----
// WKWebView 窗口隐藏/最小化时 document.hidden=true → monitor_stop；
// 恢复可见 → 自动以原间隔重启（后端 ring 保留，历史连续）。
let visibilityBound = false;
function bindVisibility(): void {
  if (visibilityBound || typeof document === "undefined") return;
  visibilityBound = true;
  document.addEventListener("visibilitychange", () => {
    const st = useMonitor.getState();
    if (!st.sessionId) return;
    if (document.hidden) {
      if (st.status === "sampling") {
        autoPaused = true;
        void st.stop();
      }
    } else if (autoPaused) {
      autoPaused = false;
      void st.start(st.sessionId);
    }
  });
}
bindVisibility();
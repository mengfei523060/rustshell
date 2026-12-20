// ping 持续监控状态（P3.5，PLAN §3.5）：每会话一个 Channel<PingEvent> 接线。
// 后端 PingManager 为唯一事实源（系统 ping 子进程 + icmp_seq/超时行丢包检测）；
// 本 store 只做镜像：sessionId → 最新 {rttMs, loss, seq}，供会话树 RTT 徽标渲染。
// 生命周期与终端标签页绑定（App 层 sync）：标签开 → start，标签关 → stop。
import { create } from "zustand";
import { Channel } from "@tauri-apps/api/core";
import * as api from "../ipc/client";
import type { PingEvent } from "../ipc/client";

/** 单目标最新 ping 状态。 */
export interface PingState {
  /** 最近 RTT（ms）；最近一包超时 → null。 */
  rttMs: number | null;
  /** 累计丢包率（0-100）。 */
  loss: number | null;
  /** 最近序号。 */
  seq: number;
  /** 最近事件到达时间（ms）；UI 判活用。 */
  updatedAt: number;
}

interface PingStore {
  /** key（sessionId）→ 最新状态。 */
  pings: Record<string, PingState>;
  /** 2s 心跳（仅在有活跃 ping 时运行）：驱动「断线」徽标的时效判定重渲染。 */
  now: number;
  /** 与目标标签页集合对齐：缺失的启动、移除的停止（幂等）。 */
  sync: (ids: string[]) => void;
  start: (sessionId: string) => void;
  stop: (sessionId: string) => void;
  apply: (ev: PingEvent) => void;
}

/** 模块级 Channel 映射：Tauri 侧据引用维持回调通道，task 生命周期内持有。 */
const channels = new Map<string, Channel<PingEvent>>();
/** 心跳定时器（有活跃 ping 时运行；全部停止后清除）。 */
let tickTimer: ReturnType<typeof setInterval> | null = null;

export const usePing = create<PingStore>((set, get) => ({
  pings: {},
  now: Date.now(),

  sync: (ids) => {
    const wanted = new Set(ids);
    for (const id of wanted) {
      if (!channels.has(id)) get().start(id);
    }
    for (const id of [...channels.keys()]) {
      if (!wanted.has(id)) get().stop(id);
    }
  },

  start: (sessionId) => {
    if (channels.has(sessionId)) return; // 幂等：已在 ping
    const channel = new Channel<PingEvent>();
    channel.onmessage = (ev) => {
      // 守卫：仅当前 Channel 的消息生效（防重启后旧 Channel 迟到消息）
      if (channels.get(sessionId) !== channel) return;
      get().apply(ev);
    };
    channels.set(sessionId, channel);
    // 心跳：驱动断线判定（M3「ping 断线 10 秒内告警」）的重渲染
    if (!tickTimer) {
      tickTimer = setInterval(() => set({ now: Date.now() }), 2000);
    }
    api.pingStart(sessionId, null, channel).catch(() => {
      // 启动失败（会话不存在等）：清理 Channel，徽标静默不显示
      if (channels.get(sessionId) === channel) channels.delete(sessionId);
    });
  },

  stop: (sessionId) => {
    const ch = channels.get(sessionId);
    if (!ch) return; // 幂等
    channels.delete(sessionId);
    api.pingStop(sessionId).catch(() => {});
    if (channels.size === 0 && tickTimer) {
      clearInterval(tickTimer);
      tickTimer = null;
    }
    set((s) => {
      const pings = { ...s.pings };
      delete pings[sessionId];
      return { pings };
    });
  },

  apply: (ev) => {
    set((s) => ({
      pings: {
        ...s.pings,
        [ev.sessionId]: {
          rttMs: ev.rttMs,
          loss: ev.loss,
          seq: ev.seq,
          updatedAt: Date.now(),
        },
      },
    }));
  },
}));

// 编辑器状态（P5.1，PLAN §3.7）：当前打开的远程文件（会话/路径/快照）。
// 内容本体不进 store（Monaco 自持 model，避免大文本反复过 React 状态）；
// store 只存打开元数据 + 快照（mtime/size，保存冲突检测基线）。
import { create } from "zustand";

export interface EditorTarget {
  sessionId: string;
  path: string;
  name: string;
  /** 打开时快照（来自 FileEntry；读取成功后以 FileContent.mtime 校准） */
  mtime: number | null;
  size: number | null;
}

interface EditorState {
  target: EditorTarget | null;
  /** 打开（或切换）编辑目标；同目标重复打开 = 刷新快照语义由组件处理 */
  open: (t: EditorTarget) => void;
  close: () => void;
  /** 保存成功后更新快照（后端返回的最新 entry） */
  updateSnapshot: (mtime: number | null, size: number | null) => void;
}

export const useEditor = create<EditorState>((set) => ({
  target: null,
  open: (t) => set({ target: t }),
  close: () => set({ target: null }),
  updateSnapshot: (mtime, size) =>
    set((s) => (s.target ? { target: { ...s.target, mtime, size } } : s)),
}));
// CommandInput 补全输入框（P4.5，PLAN §3.8）：本地命令输入框（终端外）。
// 数据源 = 活动会话 history + 快捷命令 + 模板名；三源模糊匹配下拉（前缀>子串>顺序子序列）。
// 回车/选择 → 写入活动终端输入行（与 QuickBar 同路径，不自动回车，用户可改）
// + 历史入库（「显式发送」：api.add_history；批量/模板执行已由后端 run_one 入库）。
import { useEffect, useMemo, useRef, useState } from "react";
import { emit } from "@tauri-apps/api/event";
import * as api from "../../ipc/client";
import { useTerminals } from "../../stores/terminals";
import { useCommands } from "../../stores/commands";
import { encodeStdin, stdinEventName } from "../../lib/bridge";
import { parseError } from "../../lib/errors";
import PathPicker from "./PathPicker";

type Source = "history" | "quick" | "template";

interface CompletionItem {
  source: Source;
  /** 写入终端的文本 */
  value: string;
  /** 主显示 */
  label: string;
  /** 次级说明 */
  detail: string;
  /** 模糊匹配文本 */
  matchText: string;
}

const SOURCE_LABEL: Record<Source, string> = {
  history: "历史",
  quick: "快捷",
  template: "模板",
};

/** 模糊得分：前缀(3) > 子串(2) > 顺序子序列(1)；-1 = 不匹配。空查询 = 全匹配(1)。 */
function fuzzyScore(query: string, text: string): number {
  if (!query) return 1;
  const q = query.toLowerCase();
  const t = text.toLowerCase();
  if (t.startsWith(q)) return 3;
  if (t.includes(q)) return 2;
  let ti = 0;
  for (const ch of q) {
    const f = t.indexOf(ch, ti);
    if (f < 0) return -1;
    ti = f + 1;
  }
  return 1;
}

export default function CommandInput() {
  const activeId = useTerminals((s) => s.activeId);
  const activeName = useTerminals(
    (s) => s.tabs.find((t) => t.sessionId === s.activeId)?.name ?? null,
  );
  const quicks = useCommands((s) => s.quicks);
  const templates = useCommands((s) => s.templates);
  const storeError = useCommands((s) => s.error);
  const refresh = useCommands((s) => s.refresh);

  const [q, setQ] = useState("");
  const [focused, setFocused] = useState(false);
  const [sel, setSel] = useState(0);
  const [histories, setHistories] = useState<api.HistoryItem[]>([]);
  const [err, setErr] = useState<string | null>(null);
  const [pickerOpen, setPickerOpen] = useState(false);
  const boxRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);

  // 确保快捷/模板镜像已加载（命令面板未开时也要有数据）
  useEffect(() => {
    void refresh();
  }, [refresh]);

  // 活动会话 history（切会话重载；仅取近 50 条作补全源）
  useEffect(() => {
    if (!activeId) {
      setHistories([]);
      return;
    }
    let disposed = false;
    api
      .listHistory(activeId, 50)
      .then((h) => {
        if (!disposed) setHistories(h);
      })
      .catch((e) => {
        if (!disposed) setErr(parseError(String(e)).detail);
      });
    return () => {
      disposed = true;
    };
  }, [activeId]);

  // 三源候选 → 去重（history 优先）→ 模糊过滤 → 得分排序 → 前 8
  const candidates = useMemo<CompletionItem[]>(() => {
    const items: CompletionItem[] = [];
    for (const h of histories) {
      items.push({
        source: "history",
        value: h.cmd,
        label: h.cmd,
        detail: new Date(h.ts).toLocaleString(),
        matchText: h.cmd,
      });
    }
    for (const qc of quicks) {
      items.push({
        source: "quick",
        value: qc.body,
        label: qc.title,
        detail: qc.body,
        matchText: `${qc.title} ${qc.body}`,
      });
    }
    for (const t of templates) {
      items.push({
        source: "template",
        value: t.body,
        label: t.name,
        detail: t.body,
        matchText: `${t.name} ${t.body}`,
      });
    }
    // 按写入文本去重（history > quick > template，保留先到者）
    const seen = new Set<string>();
    const uniq = items.filter((it) => {
      if (seen.has(it.value)) return false;
      seen.add(it.value);
      return true;
    });
    const scored = uniq
      .map((it) => ({ it, score: fuzzyScore(q, it.matchText) }))
      .filter((x) => x.score > 0);
    scored.sort((a, b) => b.score - a.score);
    return scored.slice(0, 8).map((x) => x.it);
  }, [q, histories, quicks, templates]);

  // 候选/查询变化 → 重置高亮
  useEffect(() => {
    setSel(0);
  }, [q, candidates.length]);

  // 点击外部 → 收起下拉
  useEffect(() => {
    const onDown = (e: MouseEvent) => {
      if (boxRef.current && !boxRef.current.contains(e.target as Node)) {
        setFocused(false);
      }
    };
    window.addEventListener("mousedown", onDown);
    return () => window.removeEventListener("mousedown", onDown);
  }, []);

  /** 提交：写入活动终端输入行（不自动回车）+ 历史入库（显式发送）。 */
  const commit = (item: CompletionItem | null) => {
    const text = (item ? item.value : q).trim();
    if (!text || !activeId) return;
    void emit(stdinEventName(activeId), encodeStdin(text));
    api
      .addHistory(activeId, text)
      .catch((e) => setErr(parseError(String(e)).detail));
    setQ("");
    setFocused(false);
    inputRef.current?.focus();
  };

  const onKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === "ArrowDown") {
      e.preventDefault();
      setSel((s) => Math.min(s + 1, candidates.length - 1));
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      setSel((s) => Math.max(s - 1, 0));
    } else if (e.key === "Enter") {
      e.preventDefault();
      if (!e.nativeEvent.isComposing) commit(candidates[sel] ?? null);
    } else if (e.key === "Escape") {
      setFocused(false);
    }
  };

  const showDrop = focused && candidates.length > 0;
  const disabled = !activeId;

  /** PathPicker 回填：追加到当前输入（cat <Tab> 流程），无内容时直接填入。 */
  const onPickPath = (path: string) => {
    setQ((prev) => (prev.trim() ? prev.replace(/\s+$/, "") + " " + path : path));
    inputRef.current?.focus();
  };

  return (
    <>
    <div className="cmdinput-bar" ref={boxRef}>
      <span className="cmdinput-label" title={activeId ? `目标：${activeName}` : ""}>
        {activeId ? "命令" : "命令（无活动会话）"}
      </span>
      <div className="cmdinput-box">
        <input
          ref={inputRef}
          className="cmdinput-input"
          value={q}
          disabled={disabled}
          placeholder={
            disabled
              ? "先双击左侧会话打开终端"
              : "输入命令补全（历史/快捷/模板），回车写入终端"
          }
          onChange={(e) => setQ(e.target.value)}
          onFocus={() => setFocused(true)}
          onKeyDown={onKeyDown}
        />
        {/* P4.6 PathPicker：调出远程路径浏览，选中回填输入框 */}
        <button
          className="cmdinput-path-btn"
          disabled={disabled}
          title="浏览远程路径（选中回填输入框）"
          onClick={() => setPickerOpen(true)}
        >
          📁
        </button>
        {showDrop && (
          <div className="cmdinput-drop" role="listbox">
            {candidates.map((it, i) => (
              <div
                key={`${it.source}:${it.value}`}
                className={`cmdinput-item${i === sel ? " sel" : ""}`}
                role="option"
                aria-selected={i === sel}
                onMouseEnter={() => setSel(i)}
                onMouseDown={(e) => {
                  e.preventDefault(); // 防 input 失焦先于点击
                  commit(it);
                }}
              >
                <span className={`cmdinput-src cmdinput-src-${it.source}`}>
                  {SOURCE_LABEL[it.source]}
                </span>
                <span className="cmdinput-text" title={it.label}>
                  {it.label}
                </span>
                <span className="cmdinput-detail" title={it.detail}>
                  {it.detail}
                </span>
              </div>
            ))}
          </div>
        )}
      </div>
      {(err || storeError) && (
        <span className="cmdinput-err">{err ?? storeError}</span>
      )}
    </div>
    {pickerOpen && activeId && (
      <PathPicker sessionId={activeId} onSelect={onPickPath} onClose={() => setPickerOpen(false)} />
    )}
    </>
  );
}
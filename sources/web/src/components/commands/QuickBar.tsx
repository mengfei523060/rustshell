// 快捷命令抽屉（P4，PLAN §3.8）：右侧浮层；点击命令 → 填入当前终端输入行
// （与终端输入同路径：rustshell://stdin/<id> 事件，不自动回车，可修改后再回车）。
import { useEffect, useState } from "react";
import { emit } from "@tauri-apps/api/event";
import { useTerminals } from "../../stores/terminals";
import { useCommands } from "../../stores/commands";
import { encodeStdin, stdinEventName } from "../../lib/bridge";
import type { QuickCmd } from "../../ipc/client";

export default function QuickBar() {
  const {
    quicks,
    quickOpen,
    setQuickOpen,
    refresh,
    saveQuick,
    deleteQuick,
    error,
  } = useCommands();
  const activeId = useTerminals((s) => s.activeId);
  const tabs = useTerminals((s) => s.tabs);
  const activeName = tabs.find((t) => t.sessionId === activeId)?.name ?? null;

  const [editing, setEditing] = useState<QuickCmd | "new" | null>(null);
  const [title, setTitle] = useState("");
  const [body, setBody] = useState("");
  const [formError, setFormError] = useState<string | null>(null);

  // 打开时刷新镜像（命令系统面板可能也在用，数据小，重复拉取无妨）
  useEffect(() => {
    if (quickOpen) void refresh();
  }, [quickOpen, refresh]);

  // Esc 关闭
  useEffect(() => {
    if (!quickOpen) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setQuickOpen(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [quickOpen, setQuickOpen]);

  if (!quickOpen) return null;

  const insert = (q: QuickCmd) => {
    if (!activeId) return;
    void emit(stdinEventName(activeId), encodeStdin(q.body));
  };

  const startEdit = (q: QuickCmd | null) => {
    setFormError(null);
    if (q === null) {
      setEditing("new");
      setTitle("");
      setBody("");
    } else {
      setEditing(q);
      setTitle(q.title);
      setBody(q.body);
    }
  };

  const save = async () => {
    if (!title.trim() || !body.trim()) {
      setFormError("标题与命令正文不能为空");
      return;
    }
    await saveQuick({
      id: editing && editing !== "new" ? editing.id : null,
      title: title.trim(),
      body: body.trim(),
    });
    setEditing(null);
  };

  const remove = async (q: QuickCmd) => {
    if (!window.confirm(`删除快捷命令「${q.title}」？`)) return;
    await deleteQuick(q.id);
  };

  return (
    <div className="quick-mask" onClick={() => setQuickOpen(false)}>
      <div className="quick-bar" onClick={(e) => e.stopPropagation()}>
        <div className="modal-title">
          <span className="grow">快捷命令</span>
          <button
            className="tool-btn"
            onClick={() => startEdit(null)}
            title="新建快捷命令"
          >
            新建
          </button>
          <button
            className="tool-btn"
            onClick={() => setQuickOpen(false)}
            title="关闭（Esc）"
          >
            ×
          </button>
        </div>

        {!activeId && (
          <div className="file-error">先打开终端标签，才能把命令填入输入行</div>
        )}
        {error && <div className="file-error">{error}</div>}

        {editing ? (
          <div className="quick-form">
            <label className="cmd-field">
              标题
              <input
                className="cmd-input"
                value={title}
                onChange={(e) => setTitle(e.target.value)}
              />
            </label>
            <label className="cmd-field">
              命令正文
              <textarea
                className="cmd-textarea"
                rows={3}
                value={body}
                placeholder="df -h"
                onChange={(e) => setBody(e.target.value)}
              />
            </label>
            {formError && <div className="file-error">{formError}</div>}
            <div className="modal-actions">
              <button className="tool-btn" onClick={() => setEditing(null)}>
                取消
              </button>
              <button className="tool-btn primary" onClick={() => void save()}>
                保存
              </button>
            </div>
          </div>
        ) : (
          <div className="quick-list">
            {quicks.length === 0 && (
              <div className="file-empty">暂无快捷命令，点「新建」添加</div>
            )}
            {quicks.map((q) => (
              <div key={q.id} className="quick-item">
                <button
                  className="quick-item-main"
                  disabled={!activeId}
                  title={activeId ? `填入 ${activeName ?? activeId} 的输入行` : "先打开终端"}
                  onClick={() => insert(q)}
                >
                  <span className="quick-item-title">{q.title}</span>
                  <code className="quick-item-body">{q.body}</code>
                </button>
                <div className="quick-item-ops">
                  <button className="cmd-link" onClick={() => startEdit(q)}>
                    编辑
                  </button>
                  <button className="cmd-link" onClick={() => void remove(q)}>
                    删除
                  </button>
                </div>
              </div>
            ))}
          </div>
        )}
      </div>
    </div>
  );
}
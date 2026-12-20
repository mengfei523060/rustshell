// 命令系统面板（P4，PLAN §3.8）：批量执行（exec 通道流式聚合）+ 广播到终端
// + 模板管理/执行 + 快捷命令 CRUD。底部区分栏，与文件/监控互斥（App 控制）。
// 数据流：stores/commands.ts（后端镜像 + Channel 接线）；本组件只做展示与表单。
import { useEffect, useMemo, useRef, useState } from "react";
import { useSessions } from "../../stores/sessions";
import { useTerminals } from "../../stores/terminals";
import { useCommands, type SessionOutput } from "../../stores/commands";
import type { Template, TemplateParam } from "../../ipc/client";

type Mode = "exec" | "broadcast";

/** 模板参数弹窗待执行状态 */
interface PendingRun {
  template: Template;
  params: TemplateParam[];
  values: Record<string, string>;
}

/** 模板编辑弹窗状态（id 缺省 = 新建） */
interface TemplateDraft {
  id?: string;
  name: string;
  body: string;
  paramsJson: string;
}

/** paramsJson → TemplateParam[]；非法 JSON 或非数组 → null */
function parseParams(json: string | null): TemplateParam[] | null {
  if (!json || !json.trim()) return null;
  try {
    const v: unknown = JSON.parse(json);
    if (!Array.isArray(v)) return null;
    const out: TemplateParam[] = [];
    for (const item of v) {
      if (typeof item !== "object" || item === null) return null;
      const o = item as Record<string, unknown>;
      if (typeof o.name !== "string" || !o.name) return null;
      out.push({
        name: o.name,
        default: typeof o.default === "string" ? o.default : null,
        required: o.required === true,
      });
    }
    return out;
  } catch {
    return null;
  }
}

/** 退出码徽章 → CSS 类与文案 */
function exitBadge(out: SessionOutput): { cls: string; text: string } {
  if (out.error) return { cls: "cmd-exit-danger", text: "错误" };
  if (out.exitCode === null) {
    return out.done
      ? { cls: "cmd-exit-warn", text: "未上报" }
      : { cls: "cmd-exit-run", text: "执行中…" };
  }
  return out.exitCode === 0
    ? { cls: "cmd-exit-ok", text: "exit 0" }
    : { cls: "cmd-exit-warn", text: `exit ${out.exitCode}` };
}

export default function CommandPanel() {
  const {
    templates,
    quicks,
    error,
    batchRunning,
    batchOutputs,
    batchOrder,
    refresh,
    saveTemplate,
    deleteTemplate,
    batchExec,
    runTemplate,
    clearBatch,
    broadcast,
  } = useCommands();
  const sessions = useSessions((s) => s.sessions);
  const tabs = useTerminals((s) => s.tabs);

  const [mode, setMode] = useState<Mode>("exec");
  const [cmd, setCmd] = useState("");
  // 会话多选（默认全选；会话列表变化时保留仍存在的勾选）
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [templateId, setTemplateId] = useState("");
  const [draft, setDraft] = useState<TemplateDraft | null>(null);
  const [draftError, setDraftError] = useState<string | null>(null);
  const [pendingRun, setPendingRun] = useState<PendingRun | null>(null);
  const resultsRef = useRef<HTMLDivElement>(null);

  // 首次挂载拉取模板/快捷命令镜像
  useEffect(() => {
    void refresh();
  }, [refresh]);

  // 默认全选 + 清理已删除会话的勾选
  useEffect(() => {
    setSelected((prev) => {
      const ids = new Set(sessions.map((s) => s.id));
      if (prev.size === 0) return ids; // 初始/清空后 → 全选
      const next = new Set([...prev].filter((id) => ids.has(id)));
      return next.size === prev.size ? prev : next;
    });
  }, [sessions]);

  // 流式输出增长 → 滚动到底部
  useEffect(() => {
    const el = resultsRef.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [batchOutputs, batchOrder]);

  const openTabIds = useMemo(() => new Set(tabs.map((t) => t.sessionId)), [tabs]);
  const selectedList = useMemo(
    () => sessions.filter((s) => selected.has(s.id)),
    [sessions, selected],
  );

  const toggle = (id: string) =>
    setSelected((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });

  // ---- 执行 ----
  const doExec = () => {
    const trimmed = cmd.trim();
    if (!trimmed || batchRunning) return;
    if (mode === "exec") {
      if (selectedList.length === 0) return;
      void batchExec(
        selectedList.map((s) => s.id),
        trimmed,
      );
    } else {
      // 广播：仅对已打开 shell 通道的标签有效
      broadcast(
        trimmed,
        selectedList
          .filter((s) => openTabIds.has(s.id))
          .map((s) => s.id),
      );
    }
  };

  // ---- 模板 ----
  const currentTemplate = templates.find((t) => t.id === templateId) ?? null;

  const runSelectedTemplate = () => {
    if (!currentTemplate || selectedList.length === 0) return;
    const params = parseParams(currentTemplate.paramsJson);
    if (params === null) {
      // 无占位符（或 JSON 非法——后端会再校验）→ 直接执行
      void runTemplate(
        currentTemplate.id,
        selectedList.map((s) => s.id),
        {},
      );
      return;
    }
    const values: Record<string, string> = {};
    for (const p of params) values[p.name] = p.default ?? "";
    setPendingRun({ template: currentTemplate, params, values });
  };

  const confirmPendingRun = () => {
    if (!pendingRun) return;
    // 必填校验
    for (const p of pendingRun.params) {
      if (p.required && !(pendingRun.values[p.name] ?? "").trim()) {
        setPendingRun(null);
        useCommands.setState({
          error: `模板参数 ${p.name} 为必填项`,
        });
        return;
      }
    }
    void runTemplate(
      pendingRun.template.id,
      selectedList.map((s) => s.id),
      pendingRun.values,
    );
    setPendingRun(null);
  };

  const openDraft = (t: Template | null) => {
    setDraftError(null);
    setDraft(
      t
        ? { id: t.id, name: t.name, body: t.body, paramsJson: t.paramsJson ?? "" }
        : { name: "", body: "", paramsJson: "" },
    );
  };

  const saveDraft = async () => {
    if (!draft) return;
    if (!draft.name.trim() || !draft.body.trim()) {
      setDraftError("名称与命令正文不能为空");
      return;
    }
    if (draft.paramsJson.trim() && parseParams(draft.paramsJson) === null) {
      setDraftError("参数定义须为 JSON 数组：[{\"name\":\"host\",\"default\":\"...\",\"required\":true}]");
      return;
    }
    await saveTemplate({
      id: draft.id ?? null,
      name: draft.name.trim(),
      body: draft.body,
      paramsJson: draft.paramsJson.trim() ? draft.paramsJson : null,
    });
    setDraft(null);
  };

  const removeTemplate = async () => {
    if (!currentTemplate) return;
    if (!window.confirm(`删除模板「${currentTemplate.name}」？`)) return;
    await deleteTemplate(currentTemplate.id);
    setTemplateId("");
  };

  const broadcastOpenCount = selectedList.filter((s) => openTabIds.has(s.id)).length;

  return (
    <div className="cmd-pane">
      <div className="cmd-toolbar">
        <span className="panel-title">命令系统</span>
        <div className="cmd-mode" role="group" aria-label="执行模式">
          <button
            className={`tool-btn${mode === "exec" ? " active" : ""}`}
            onClick={() => setMode("exec")}
            title="对选中会话各开 exec 通道并发执行（流式聚合）"
          >
            批量执行
          </button>
          <button
            className={`tool-btn${mode === "broadcast" ? " active" : ""}`}
            onClick={() => setMode("broadcast")}
            title="命令+\n 写入选中会话的终端输入（仅已打开的标签）"
          >
            广播到终端
          </button>
        </div>
        <input
          className="cmd-input"
          value={cmd}
          placeholder={
            mode === "exec" ? "命令（对所有选中会话并发执行）" : "命令（写入选中终端，自动回车）"
          }
          onChange={(e) => setCmd(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.nativeEvent.isComposing) doExec();
          }}
        />
        <button
          className="tool-btn primary"
          disabled={
            batchRunning ||
            !cmd.trim() ||
            selectedList.length === 0 ||
            (mode === "broadcast" && broadcastOpenCount === 0)
          }
          title={
            mode === "broadcast" && broadcastOpenCount === 0
              ? "选中会话均未打开终端标签"
              : undefined
          }
          onClick={doExec}
        >
          {mode === "exec" ? "执行" : "广播"}
        </button>
        <button
          className="tool-btn"
          disabled={batchRunning && mode === "exec"}
          title="清空聚合结果"
          onClick={clearBatch}
        >
          清空
        </button>
      </div>

      <div className="cmd-sessions">
        <span className="cmd-sessions-label">
          会话（{selectedList.length}/{sessions.length}）
        </span>
        <button
          className="cmd-link"
          onClick={() => setSelected(new Set(sessions.map((s) => s.id)))}
        >
          全选
        </button>
        <button
          className="cmd-link"
          onClick={() =>
            setSelected(new Set(sessions.map((s) => s.id).filter((id) => !selected.has(id))))
          }
        >
          反选
        </button>
        <button className="cmd-link" onClick={() => setSelected(new Set())}>
          清空
        </button>
        <div className="cmd-session-chips">
          {sessions.length === 0 && <span className="cmd-none">暂无会话</span>}
          {sessions.map((s) => (
            <label
              key={s.id}
              className={`cmd-chip${selected.has(s.id) ? " on" : ""}${
                openTabIds.has(s.id) ? " open" : ""
              }`}
              title={
                openTabIds.has(s.id) ? `${s.name}（终端已打开）` : `${s.name}（未打开）`
              }
            >
              <input
                type="checkbox"
                checked={selected.has(s.id)}
                onChange={() => toggle(s.id)}
              />
              {s.name}
            </label>
          ))}
        </div>
      </div>

      <div className="cmd-templates">
        <span className="cmd-sessions-label">模板</span>
        <select
          className="mon-interval"
          value={templateId}
          onChange={(e) => setTemplateId(e.target.value)}
        >
          <option value="">— 选择模板 —</option>
          {templates.map((t) => (
            <option key={t.id} value={t.id}>
              {t.name}
            </option>
          ))}
        </select>
        <button
          className="tool-btn"
          disabled={!currentTemplate || selectedList.length === 0 || batchRunning}
          title="渲染占位符后对选中会话并发执行（聚合返回）"
          onClick={runSelectedTemplate}
        >
          运行
        </button>
        <button className="tool-btn" title="新建模板" onClick={() => openDraft(null)}>
          新建
        </button>
        <button
          className="tool-btn"
          disabled={!currentTemplate}
          title="编辑当前选中模板"
          onClick={() => openDraft(currentTemplate)}
        >
          编辑
        </button>
        <button
          className="tool-btn"
          disabled={!currentTemplate}
          title="删除当前选中模板"
          onClick={() => void removeTemplate()}
        >
          删除
        </button>
        <span className="grow" />
        <span className="cmd-none">
          快捷命令 {quicks.length} 条（右侧抽屉）
        </span>
      </div>

      {error && <div className="file-error">{error}</div>}

      <div className="cmd-results" ref={resultsRef}>
        {batchOrder.length === 0 ? (
          <div className="file-empty">
            {batchRunning ? "执行中…" : "选择会话与命令后执行，结果按会话聚合显示"}
          </div>
        ) : (
          <div className="cmd-cards">
            {batchOrder.map((sid) => {
              const out = batchOutputs[sid];
              if (!out) return null;
              const badge = exitBadge(out);
              return (
                <div key={sid} className="cmd-card">
                  <div className="cmd-card-head">
                    <span className="cmd-card-name" title={sid}>
                      {out.sessionName}
                    </span>
                    <span className={`cmd-exit ${badge.cls}`}>{badge.text}</span>
                  </div>
                  {out.stdout && (
                    <pre className="cmd-out">{out.stdout}</pre>
                  )}
                  {out.stderr && (
                    <pre className="cmd-err">{out.stderr}</pre>
                  )}
                  {out.error && <div className="cmd-err-msg">{out.error}</div>}
                  {!out.stdout && !out.stderr && !out.error && out.done && (
                    <div className="cmd-none">（无输出）</div>
                  )}
                </div>
              );
            })}
          </div>
        )}
      </div>

      {/* 模板编辑弹窗 */}
      {draft && (
        <div className="modal-mask" onClick={() => setDraft(null)}>
          <div className="modal" onClick={(e) => e.stopPropagation()}>
            <div className="modal-title">{draft.id ? "编辑模板" : "新建模板"}</div>
            <label className="cmd-field">
              名称
              <input
                className="cmd-input"
                value={draft.name}
                onChange={(e) => setDraft({ ...draft, name: e.target.value })}
              />
            </label>
            <label className="cmd-field">
              命令正文（{"{占位符}"} 参数化；{"{"}{"}"} 为字面量大括号）
              <textarea
                className="cmd-textarea"
                rows={4}
                value={draft.body}
                placeholder="df -h {mount}"
                onChange={(e) => setDraft({ ...draft, body: e.target.value })}
              />
            </label>
            <label className="cmd-field">
              {'参数定义 JSON（可空；如 [{"name":"mount","default":"/","required":true}]）'}
              <textarea
                className="cmd-textarea cmd-mono"
                rows={3}
                value={draft.paramsJson}
                onChange={(e) => setDraft({ ...draft, paramsJson: e.target.value })}
              />
            </label>
            {draftError && <div className="file-error">{draftError}</div>}
            <div className="modal-actions">
              <button className="tool-btn" onClick={() => setDraft(null)}>
                取消
              </button>
              <button className="tool-btn primary" onClick={() => void saveDraft()}>
                保存
              </button>
            </div>
          </div>
        </div>
      )}

      {/* 模板参数弹窗 */}
      {pendingRun && (
        <div className="modal-mask" onClick={() => setPendingRun(null)}>
          <div className="modal" onClick={(e) => e.stopPropagation()}>
            <div className="modal-title">
              运行模板「{pendingRun.template.name}」
            </div>
            <div className="cmd-none">
              将对 {selectedList.length} 个会话执行：
              {pendingRun.template.body}
            </div>
            {pendingRun.params.map((p) => (
              <label key={p.name} className="cmd-field">
                {p.name}
                {p.required && <span className="cmd-required">（必填）</span>}
                <input
                  className="cmd-input"
                  value={pendingRun.values[p.name] ?? ""}
                  placeholder={p.default ?? ""}
                  onChange={(e) =>
                    setPendingRun({
                      ...pendingRun,
                      values: { ...pendingRun.values, [p.name]: e.target.value },
                    })
                  }
                />
              </label>
            ))}
            <div className="modal-actions">
              <button className="tool-btn" onClick={() => setPendingRun(null)}>
                取消
              </button>
              <button className="tool-btn primary" onClick={confirmPendingRun}>
                运行
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
// RemoteEditor 远程文件编辑器（P5.1，PLAN §3.7）：模态框（复用 .modal-mask，
// 大尺寸变体 .editor-modal）+ Monaco 懒加载（MonacoBox 动态 import，本地 monaco
// 离线可用）。打开 = sftp_read_file（10MB 限流/二进制拒开）；保存 =
// sftp_write_file（mtime+size 冲突检测 + 临时文件 rename 原子替换）；
// 冲突 → 覆盖写入 / 重新加载 / 另存为 / 取消。Cmd/Ctrl+S 保存。
import { lazy, Suspense, useCallback, useEffect, useRef, useState } from "react";
import type { editor as MonacoEditor } from "monaco-editor";
import * as api from "../../ipc/client";
import { useEditor } from "../../stores/editor";
import { parseError } from "../../lib/errors";

const Monaco = lazy(() => import("./MonacoBox"));

/** 扩展名/文件名 → Monaco 语言（basic-languages 全量内置；未知 → plaintext）。 */
const EXT_LANG: Record<string, string> = {
  ts: "typescript", tsx: "typescript", js: "javascript", jsx: "javascript",
  mjs: "javascript", cjs: "javascript", json: "json", jsonc: "json",
  css: "css", scss: "scss", less: "less", html: "html", htm: "html",
  md: "markdown", markdown: "markdown", py: "python",
  sh: "shell", bash: "shell", zsh: "shell", yml: "yaml", yaml: "yaml",
  ini: "ini", conf: "ini", toml: "ini", xml: "xml", svg: "xml",
  c: "c", h: "c", cpp: "cpp", cc: "cpp", hpp: "cpp", go: "go",
  rs: "rust", java: "java", sql: "sql", lua: "lua", perl: "perl", ruby: "ruby",
};
const NAME_LANG: Record<string, string> = {
  ".bashrc": "shell", ".bash_profile": "shell", ".profile": "shell",
  ".zshrc": "shell", ".zprofile": "shell", Dockerfile: "dockerfile",
  Makefile: "plaintext", crontab: "shell",
};

export function languageFor(path: string): string {
  const name = path.split("/").pop() ?? path;
  if (NAME_LANG[name]) return NAME_LANG[name];
  const dot = name.lastIndexOf(".");
  if (dot <= 0) return "plaintext";
  return EXT_LANG[name.slice(dot + 1).toLowerCase()] ?? "plaintext";
}

function fmtSize(n: number | null): string {
  if (n === null) return "—";
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  return `${(n / 1024 / 1024).toFixed(1)} MB`;
}
function fmtMtime(t: number | null): string {
  if (t === null) return "—";
  return new Date(t * 1000).toLocaleString();
}

export default function RemoteEditor() {
  const target = useEditor((s) => s.target);
  const closeStore = useEditor((s) => s.close);
  const openStore = useEditor((s) => s.open);
  const updateSnapshot = useEditor((s) => s.updateSnapshot);

  const [loading, setLoading] = useState(false);
  const [loadErr, setLoadErr] = useState<string | null>(null);
  const [saveErr, setSaveErr] = useState<string | null>(null);
  const [conflict, setConflict] = useState<string | null>(null);
  const [dirty, setDirty] = useState(false);
  const [saving, setSaving] = useState(false);
  const [savedAt, setSavedAt] = useState<string | null>(null);
  const [snap, setSnap] = useState<{ mtime: number | null; size: number | null }>({
    mtime: null,
    size: null,
  });
  const [saveAsOpen, setSaveAsOpen] = useState(false);
  const [saveAsValue, setSaveAsValue] = useState("");

  const editorRef = useRef<MonacoEditor.IStandaloneCodeEditor | null>(null);
  const valueRef = useRef<string>("");
  // 受控 value + nonce 重载（同内容重新加载也强制重置 model）
  const [loaded, setLoaded] = useState<{ text: string; nonce: number }>({
    text: "",
    nonce: 0,
  });

  /** 读取文件（打开/重新加载共用）。 */
  const loadFile = useCallback(
    async (t: { sessionId: string; path: string }) => {
      setLoading(true);
      setLoadErr(null);
      setSaveErr(null);
      setConflict(null);
      setDirty(false);
      setSavedAt(null);
      try {
        const fc = await api.sftpReadFile(t.sessionId, t.path);
        valueRef.current = fc.content;
        // 触发受控 value 更新（Monaco model 重置为服务器最新）
        setLoaded({ text: fc.content, nonce: Date.now() });
        setSnap({ mtime: fc.mtime, size: fc.size });
        updateSnapshot(fc.mtime, fc.size);
      } catch (e) {
        setLoadErr(parseError(String(e)).detail);
      } finally {
        setLoading(false);
      }
    },
    [updateSnapshot],
  );

  // 目标变化 → 读取
  useEffect(() => {
    if (target) void loadFile(target);
  }, [target, loadFile]);

  /** 保存。force=覆盖写入（跳过冲突检测）；newPath=另存为。 */
  const doSave = useCallback(
    async (opts: { force?: boolean; newPath?: string } = {}) => {
      if (!target || loading || loadErr) return;
      const editor = editorRef.current;
      const text = editor ? editor.getValue() : valueRef.current;
      setSaving(true);
      setSaveErr(null);
      setConflict(null);
      try {
        const path = opts.newPath ?? target.path;
        const force = opts.force || !!opts.newPath;
        const entry = await api.sftpWriteFile(
          target.sessionId,
          path,
          text,
          force ? null : snap.mtime,
          force ? null : snap.size,
        );
        valueRef.current = text;
        setDirty(false);
        setSnap({ mtime: entry.modified, size: entry.size });
        updateSnapshot(entry.modified, entry.size);
        setSavedAt(new Date().toLocaleTimeString());
        if (opts.newPath) {
          // 另存为成功 → 切换编辑目标到新路径并重载（快照对齐）
          const name = path.split("/").pop() ?? path;
          const next = { ...target, path, name };
          openStore(next);
          // target 变化触发 loadFile；此处无需手动调用
        }
      } catch (e) {
        const msg = String(e);
        if (msg.startsWith("[CONFLICT]")) {
          setConflict(msg.replace("[CONFLICT] ", ""));
        } else {
          setSaveErr(parseError(msg).detail);
        }
      } finally {
        setSaving(false);
      }
    },
    [target, loading, loadErr, snap, updateSnapshot, openStore],
  );

  // doSave 最新引用（Cmd+S 监听器不闭包过期状态）
  const doSaveRef = useRef(doSave);
  doSaveRef.current = doSave;

  // Cmd/Ctrl+S 全局保存（capture 阶段拦截 webview 默认「保存页面」）
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "s") {
        e.preventDefault();
        e.stopPropagation();
        void doSaveRef.current();
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, []);

  /** 关闭（脏数据确认）。 */
  const tryClose = () => {
    if (dirty && !window.confirm("有未保存的修改，确定关闭？")) return;
    closeStore();
  };

  /** 冲突 → 重新加载（放弃本地修改）。 */
  const reloadAfterConflict = () => {
    if (target) void loadFile(target);
  };

  /** 冲突 → 另存为：预填同目录 name.bak。 */
  const openSaveAs = () => {
    if (!target) return;
    setSaveAsValue(`${target.name}.bak`);
    setSaveAsOpen(true);
    setConflict(null);
  };
  const commitSaveAs = () => {
    if (!target || !saveAsValue.trim()) return;
    const dir = target.path.slice(0, target.path.lastIndexOf("/")) || "";
    const name = saveAsValue.trim();
    setSaveAsOpen(false);
    void doSave({ newPath: `${dir}/${name}` });
  };

  if (!target) return null;
  const lang = languageFor(target.path);

  return (
    <div className="modal-mask editor-mask">
      <div
        className="editor-modal"
        role="dialog"
        aria-label={`编辑 ${target.name}`}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="editor-head">
          <span className="editor-title" title={target.path}>
            📝 {target.name}
            {dirty && <span className="editor-dirty"> ●</span>}
          </span>
          <span className="grow" />
          {!conflict && (
            <>
              <button
                className="primary"
                disabled={loading || !!loadErr || saving || !dirty}
                onClick={() => void doSave()}
              >
                {saving ? "保存中…" : "保存"}
              </button>
              <button onClick={tryClose}>关闭</button>
            </>
          )}
        </div>

        {conflict && (
          <div className="editor-conflict">
            <div className="editor-conflict-msg">⚠️ {conflict}</div>
            <div className="editor-conflict-btns">
              <button className="primary" onClick={() => void doSave({ force: true })}>
                覆盖写入
              </button>
              <button onClick={reloadAfterConflict}>重新加载</button>
              <button onClick={openSaveAs}>另存为…</button>
              <button onClick={() => setConflict(null)}>取消（继续编辑）</button>
            </div>
          </div>
        )}

        {saveAsOpen && (
          <div className="editor-saveas">
            <span>另存为：</span>
            <input
              autoFocus
              value={saveAsValue}
              onChange={(e) => setSaveAsValue(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") commitSaveAs();
                if (e.key === "Escape") setSaveAsOpen(false);
              }}
            />
            <button className="primary" onClick={commitSaveAs}>
              保存
            </button>
            <button onClick={() => setSaveAsOpen(false)}>取消</button>
          </div>
        )}

        <div className="editor-body">
          {loading && <div className="editor-loading">读取中…</div>}
          {!loading && loadErr && (
            <div className="editor-loaderr">
              <div>❌ {loadErr}</div>
              <button onClick={tryClose}>关闭</button>
            </div>
          )}
          {!loading && !loadErr && (
            <Suspense fallback={<div className="editor-loading">加载编辑器…</div>}>
              <Monaco
                height="100%"
                language={lang}
                theme="vs-dark"
                value={loaded.text}
                onChange={() => setDirty(true)}
                onMount={(ed) => {
                  editorRef.current = ed;
                }}
                options={{
                  fontSize: 13,
                  minimap: { enabled: false },
                  scrollBeyondLastLine: false,
                  renderWhitespace: "selection",
                  automaticLayout: true,
                  tabSize: 4,
                }}
              />
            </Suspense>
          )}
        </div>

        <div className="editor-status">
          <span>
            {lang} · {fmtSize(snap.size)} · mtime {fmtMtime(snap.mtime)}
            {savedAt && ` · 已保存 ${savedAt}`}
          </span>
          <span className="grow" />
          {saveErr && <span className="editor-saveerr">❌ {saveErr}</span>}
          <span className="editor-hint">Cmd/Ctrl+S 保存</span>
        </div>
      </div>
    </div>
  );
}
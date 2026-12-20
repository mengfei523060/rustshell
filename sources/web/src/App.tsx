import { useEffect, useState } from "react";
import { appInfo, type AppInfo } from "./ipc/client";
import SessionTree from "./components/session/SessionTree";
import TerminalView from "./components/terminal/TerminalView";
import { useSessions } from "./stores/sessions";
import { useTerminals } from "./stores/terminals";
import { STATUS_TEXT } from "./lib/bridge";
import "./styles.css";

// 四区布局（PLAN §2.4）：Sidebar（会话树 P1.2）│ TabBar（终端标签 P1.6）│ 工作区 │ StatusBar。
export default function App() {
  const [info, setInfo] = useState<AppInfo | null>(null);
  const [error, setError] = useState<string | null>(null);
  const sessionCount = useSessions((s) => s.sessions.length);
  const storeError = useSessions((s) => s.error);
  const tabs = useTerminals((s) => s.tabs);
  const activeId = useTerminals((s) => s.activeId);
  const setActive = useTerminals((s) => s.setActive);
  const closeTab = useTerminals((s) => s.closeTab);
  const active = tabs.find((t) => t.sessionId === activeId) ?? null;

  useEffect(() => {
    appInfo()
      .then(setInfo)
      .catch((e) => setError(String(e)));
  }, []);

  return (
    <div className="app">
      <aside className="sidebar">
        <div className="panel-title">会话</div>
        <SessionTree />
      </aside>
      <div className="main">
        <nav className="tabbar">
          {tabs.length === 0 && <span className="tab active">欢迎</span>}
          {tabs.map((t) => (
            <span
              key={t.sessionId}
              className={`tab${t.sessionId === activeId ? " active" : ""}`}
              onClick={() => setActive(t.sessionId)}
              title={`${t.name} · ${STATUS_TEXT[t.status]}`}
            >
              {t.name}
              <span
                className={`tab-dot dot-${t.status}`}
                aria-hidden="true"
              />
              <button
                className="tab-close"
                title="关闭标签（断开连接）"
                onClick={(e) => {
                  e.stopPropagation();
                  void closeTab(t.sessionId);
                }}
              >
                ×
              </button>
            </span>
          ))}
        </nav>
        <section className={`workspace${active ? " workspace-term" : ""}`}>
          {active ? (
            <TerminalView key={active.sessionId} sessionId={active.sessionId} />
          ) : (
            <>
              <h1>RustShell</h1>
              <p>
                类 FinalShell 的 SSH 终端 + SFTP + 监控 · 开发中（P1.6
                终端视图）· 在左侧双击会话打开终端
              </p>
              {info && (
                <pre className="ipc-result">
                  IPC 往返成功：{info.name} v{info.version} · {info.platform}/
                  {info.arch}
                </pre>
              )}
              {error && <pre className="ipc-error">IPC 失败：{error}</pre>}
            </>
          )}
        </section>
      </div>
      <footer className="statusbar">
        <span>
          {info ? `${info.platform}/${info.arch}` : "连接后端…"} · 会话{" "}
          {sessionCount}
        </span>
        <span className="grow" />
        {active && (
          <span className={`status-conn conn-${active.status}`}>
            {active.name}：{STATUS_TEXT[active.status]}
            {active.cwd ? ` · ${active.cwd}` : ""}
          </span>
        )}
        {(storeError || error) && <span className="status-err">存储/IPC 异常</span>}
        <span>P1.6 · PLAN v1.1</span>
      </footer>
    </div>
  );
}
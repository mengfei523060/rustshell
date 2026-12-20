import { useEffect, useState } from "react";
import { appInfo, type AppInfo } from "./ipc/client";
import SessionTree from "./components/session/SessionTree";
import { useSessions } from "./stores/sessions";
import "./styles.css";

// 四区布局（PLAN §2.4）：Sidebar（会话树 P1.2）│ TabBar │ 工作区 │ StatusBar。
export default function App() {
  const [info, setInfo] = useState<AppInfo | null>(null);
  const [error, setError] = useState<string | null>(null);
  const sessionCount = useSessions((s) => s.sessions.length);
  const storeError = useSessions((s) => s.error);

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
          <span className="tab active">欢迎</span>
        </nav>
        <section className="workspace">
          <h1>RustShell</h1>
          <p>类 FinalShell 的 SSH 终端 + SFTP + 监控 · 开发中（P1.2 会话树）</p>
          {info && (
            <pre className="ipc-result">
              IPC 往返成功：{info.name} v{info.version} · {info.platform}/{info.arch}
            </pre>
          )}
          {error && <pre className="ipc-error">IPC 失败：{error}</pre>}
        </section>
      </div>
      <footer className="statusbar">
        <span>
          {info ? `${info.platform}/${info.arch}` : "连接后端…"} · 会话 {sessionCount}
        </span>
        <span className="grow" />
        {(storeError || error) && <span className="status-err">存储/IPC 异常</span>}
        <span>P1.2 · PLAN v1.1</span>
      </footer>
    </div>
  );
}
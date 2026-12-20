import { useEffect, useState } from "react";
import { appInfo, type AppInfo } from "./ipc/client";
import "./styles.css";

// P0 步骤 0.4：四区布局骨架（Sidebar │ TabBar │ 工作区 │ StatusBar）+ IPC 往返测试。
// 完整布局按 PLAN §2.4 在 P1+ 逐区实现。
export default function App() {
  const [info, setInfo] = useState<AppInfo | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    appInfo()
      .then(setInfo)
      .catch((e) => setError(String(e)));
  }, []);

  return (
    <div className="app">
      <aside className="sidebar">
        <div className="panel-title">会话</div>
        <div className="placeholder">（P1：会话树 / 文件夹分组）</div>
      </aside>
      <div className="main">
        <nav className="tabbar">
          <span className="tab active">欢迎</span>
        </nav>
        <section className="workspace">
          <h1>RustShell</h1>
          <p>类 FinalShell 的 SSH 终端 + SFTP + 监控 · 开发中（P0 骨架）</p>
          {info && (
            <pre className="ipc-result">
              IPC 往返成功：{info.name} v{info.version} · {info.platform}/{info.arch}
            </pre>
          )}
          {error && <pre className="ipc-error">IPC 失败：{error}</pre>}
        </section>
      </div>
      <footer className="statusbar">
        <span>{info ? `${info.platform}/${info.arch}` : "连接后端…"}</span>
        <span className="grow" />
        <span>P0 骨架 · PLAN v1.1</span>
      </footer>
    </div>
  );
}

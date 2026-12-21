import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { confirm as dialogConfirm } from "@tauri-apps/plugin-dialog";
import {
  appInfo,
  TRANSFER_EVENT,
  CLOSE_REQUEST_EVENT,
  confirmClose,
  type AppInfo,
  type ProgressEvent,
} from "./ipc/client";
import SessionTree from "./components/session/SessionTree";
import TerminalView from "./components/terminal/TerminalView";
import FileBrowser from "./components/files/FileBrowser";
import MonitorPanel from "./components/monitor/MonitorPanel";
import ServerStatusCard from "./components/monitor/ServerStatusCard";
import CommandPanel from "./components/commands/CommandPanel";
import QuickBar from "./components/commands/QuickBar";
import CommandInput from "./components/commands/CommandInput";
import SplitPane from "./components/layout/SplitPane";
import TransferPanel from "./components/transfers/TransferPanel";
import RemoteEditor from "./components/editor/RemoteEditor";
import SettingsPanel from "./components/settings/SettingsPanel";
import { useSessions } from "./stores/sessions";
import { useTerminals } from "./stores/terminals";
import { useFiles } from "./stores/files";
import { useTransfers } from "./stores/transfers";
import { useMonitor } from "./stores/monitor";
import { usePing } from "./stores/ping";
import { useCommands } from "./stores/commands";
import { useSettings } from "./stores/settings";
import { STATUS_TEXT } from "./lib/bridge";
import { dispatchShortcut, registerShortcutHandler } from "./lib/shortcuts";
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

  // P2.5：OSC 7 跟随——激活标签的 cwd 变化 → 文件面板跳转（开关在 FileBrowser 工具栏）。
  const activeCwd = active?.cwd ?? null;
  useEffect(() => {
    if (activeId && activeCwd) void useFiles.getState().followCwd(activeId, activeCwd);
  }, [activeId, activeCwd]);
  const filesOpen = useFiles((s) => s.open);
  const setFilesOpen = useFiles((s) => s.setOpen);
  const bindFiles = useFiles((s) => s.bind);
  const transfersOpen = useTransfers((s) => s.open);
  const setTransfersOpen = useTransfers((s) => s.setOpen);
  const applyTransferEvent = useTransfers((s) => s.applyEvent);
  const monitorOpen = useMonitor((s) => s.open);
  const setMonitorOpen = useMonitor((s) => s.setOpen);
  // P4 命令系统：命令面板（底部区，与文件/监控互斥）+ 快捷命令抽屉（右侧浮层，独立）
  const commandsOpen = useCommands((s) => s.open);
  const setCommandsOpen = useCommands((s) => s.setOpen);
  const quickOpen = useCommands((s) => s.quickOpen);
  const setQuickOpen = useCommands((s) => s.setQuickOpen);
  // P6.2/P6.3：设置中心（主题/字体/采样间隔/传输并发）
  const settingsOpen = useSettings((s) => s.open);
  const setSettingsOpen = useSettings((s) => s.setOpen);
  const settingsLoad = useSettings((s) => s.load);
  const pingSync = usePing((s) => s.sync);

  useEffect(() => {
    appInfo()
      .then(setInfo)
      .catch((e) => setError(String(e)));
    // P6.2/P6.3：启动加载设置（主题 CSS/字体/采样间隔同步；幂等）
    void settingsLoad();
  }, [settingsLoad]);

  // 传输进度事件订阅（P2.3）：rustshell://transfer → transfers store 镜像更新
  useEffect(() => {
    let unlisten: (() => void) | null = null;
    let disposed = false;
    void listen<ProgressEvent>(TRANSFER_EVENT, (e) => applyTransferEvent(e.payload)).then(
      (f) => {
        if (disposed) f();
        else unlisten = f;
      },
    );
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [applyTransferEvent]);

  // 文件面板绑定当前激活会话（P2.2 懒数据连接；无激活会话则解绑）
  useEffect(() => {
    void bindFiles(activeId);
  }, [activeId, bindFiles]);

  // P6.12 关窗确认：有活动连接时用户关窗 → 后端拦截并发出请求 →
  // 弹确认「断开并退出」；确认则后端解除拦截退出，取消则窗口保持。
  useEffect(() => {
    let unlisten: (() => void) | null = null;
    let disposed = false;
    void listen<number>(CLOSE_REQUEST_EVENT, (e) => {
      const n = e.payload;
      void dialogConfirm(
        `有 ${n} 个活动连接，关闭将断开它们并退出 RustShell。\n确定关闭吗？`,
        { title: "关闭 RustShell", kind: "warning" },
      ).then((ok) => {
        if (ok) void confirmClose();
      });
    }).then((f) => {
      if (disposed) f();
      else unlisten = f;
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  // P6.17 菜单栏「文件 → 新建会话」：后端菜单事件转 DOM 事件，
  // 由 SessionTree 监听打开创建对话框（对话框状态在 SessionTree 内部）。
  useEffect(() => {
    let unlisten: (() => void) | null = null;
    let disposed = false;
    void listen("rustshell://menu-new-session", () => {
      window.dispatchEvent(new CustomEvent("rustshell-menu-new-session"));
    }).then((f) => {
      if (disposed) f();
      else unlisten = f;
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  // P3.5：ping 生命周期绑定终端标签页（标签开 → 启动持续 ping，标签关 → 停止；
  // sync 幂等：集合对齐，新增启动、移除停止）。会话树节点据此渲染 RTT 徽标。
  useEffect(() => {
    pingSync(tabs.map((t) => t.sessionId));
  }, [tabs, pingSync]);

  // P6.10：侧栏状态卡自动采样——活动标签终端 ready 后自动启动一次监控
  // （每会话仅一次，用户手动停止后不强制重启）；切换活动标签时若采样器
  // 仍在运行则跟随切换（单采样器语义，与 monitor store 一致）。
  const autoMonitored = useRef<Set<string>>(new Set());
  useEffect(() => {
    if (!activeId || active?.status !== "ready") return;
    const m = useMonitor.getState();
    if (m.sessionId === activeId) return;
    if (!autoMonitored.current.has(activeId)) {
      autoMonitored.current.add(activeId);
      void m.start(activeId);
      return;
    }
    if (m.status === "sampling") void m.start(activeId);
  }, [activeId, active]);

  // P6.13 快捷键系统：App 级 window keydown 分发（组合键可在设置中心自定义，
  // 必需键保留不可绑定）；标签动作处理器在此注册，终端搜索由 TerminalView 注册。
  useEffect(() => {
    const offs = [
      registerShortcutHandler("closeTab", () => {
        const st = useTerminals.getState();
        if (st.activeId) void st.closeTab(st.activeId);
      }),
      registerShortcutHandler("nextTab", () => {
        const st = useTerminals.getState();
        if (st.tabs.length < 2 || !st.activeId) return;
        const i = st.tabs.findIndex((t) => t.sessionId === st.activeId);
        if (i >= 0) st.setActive(st.tabs[(i + 1) % st.tabs.length].sessionId);
      }),
      registerShortcutHandler("prevTab", () => {
        const st = useTerminals.getState();
        if (st.tabs.length < 2 || !st.activeId) return;
        const i = st.tabs.findIndex((t) => t.sessionId === st.activeId);
        if (i >= 0) st.setActive(st.tabs[(i - 1 + st.tabs.length) % st.tabs.length].sessionId);
      }),
    ];
    const onKey = (e: KeyboardEvent) => {
      dispatchShortcut(e, useSettings.getState().shortcuts);
    };
    window.addEventListener("keydown", onKey);
    return () => {
      offs.forEach((off) => off());
      window.removeEventListener("keydown", onKey);
    };
  }, []);

  // 文件面板布局（P2.7）：打开时终端/文件垂直分屏（SplitPane 可拖比例+持久化），
  // 关闭时工作区独占。workspace 内容两处复用，提取为变量。
  const workspace = (
    <section className={`workspace${tabs.length > 0 ? " workspace-term" : ""}`}>
      {tabs.length > 0 ? (
        // P1.7 多标签保活：所有已打开终端保持挂载（xterm 实例/scrollback/连接不丢），
        // 非激活面板 display:none 隐藏；重新激活时 ResizeObserver → fit → PTY window-change。
        // 关标签才卸载（term_close 断开）。
        tabs.map((t) => (
          <div
            key={t.sessionId}
            className={`term-pane${t.sessionId === activeId ? " active" : ""}`}
          >
            <TerminalView sessionId={t.sessionId} />
          </div>
        ))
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
  );

  return (
    <div className="app">
      <aside className="sidebar">
        <ServerStatusCard activeId={activeId} />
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
          <span className="grow" />
          <button
            className={`tool-btn file-toggle${transfersOpen ? " active" : ""}`}
            title="传输队列"
            aria-pressed={transfersOpen}
            onClick={() => setTransfersOpen(!transfersOpen)}
          >
            传输
          </button>
          <button
            className={`tool-btn file-toggle${filesOpen ? " active" : ""}`}
            disabled={!active}
            title="切换文件面板（SFTP）"
            aria-pressed={filesOpen}
            onClick={() => {
              setFilesOpen(!filesOpen);
              if (!filesOpen) setMonitorOpen(false); // 底部区互斥：文件与监控不同时展开
              if (!filesOpen) setCommandsOpen(false);
            }}
          >
            文件
          </button>
          <button
            className={`tool-btn file-toggle${monitorOpen ? " active" : ""}`}
            disabled={!active}
            title="切换资源监控面板"
            aria-pressed={monitorOpen}
            onClick={() => {
              setMonitorOpen(!monitorOpen);
              if (!monitorOpen) setFilesOpen(false); // 底部区互斥
              if (!monitorOpen) setCommandsOpen(false);
            }}
          >
            监控
          </button>
          <button
            className={`tool-btn file-toggle${commandsOpen ? " active" : ""}`}
            title="切换命令系统面板（批量执行/模板/广播）"
            aria-pressed={commandsOpen}
            onClick={() => {
              setCommandsOpen(!commandsOpen);
              if (!commandsOpen) {
                setMonitorOpen(false); // 底部区互斥
                setFilesOpen(false);
              }
            }}
          >
            命令
          </button>
          <button
            className={`tool-btn file-toggle${quickOpen ? " active" : ""}`}
            title="切换快捷命令抽屉（点击填入当前终端）"
            aria-pressed={quickOpen}
            onClick={() => setQuickOpen(!quickOpen)}
          >
            快捷
          </button>
          <button
            className={`tool-btn file-toggle${settingsOpen ? " active" : ""}`}
            title="设置中心（主题/终端/监控/传输）"
            aria-pressed={settingsOpen}
            onClick={() => setSettingsOpen(!settingsOpen)}
          >
            设置
          </button>
        </nav>
        {/* P4.5 命令补全输入框：三源模糊补全，回车写入活动终端（终端外本地输入） */}
        <CommandInput />
        {monitorOpen && active ? (
          <SplitPane
            storageKey="rustshell.layout.split"
            defaultBottom={240}
            top={workspace}
            bottom={<MonitorPanel />}
          />
        ) : filesOpen && active ? (
          <SplitPane
            storageKey="rustshell.layout.split"
            defaultBottom={240}
            top={workspace}
            bottom={<FileBrowser />}
          />
        ) : commandsOpen ? (
          <SplitPane
            storageKey="rustshell.layout.split"
            defaultBottom={240}
            top={workspace}
            bottom={<CommandPanel />}
          />
        ) : (
          workspace
        )}
      </div>
      <TransferPanel />
      <QuickBar />
      <RemoteEditor />
      <SettingsPanel />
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
        <span>P6 · PLAN v1.1</span>
      </footer>
    </div>
  );
}

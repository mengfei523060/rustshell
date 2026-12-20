// 终端视图（P1.6，PLAN §2.5）：xterm.js + FitAddon。
// 数据流：
//   输出：后端 read_loop → `rustshell://session/<id>` Output → term.write
//   输入：term.onData → `rustshell://stdin/<id>` 事件 → manager.push_stdin → SSH 通道
//   尺寸：FitAddon 自适应 → onResize → term_resize IPC（PTY window-change）
//   cwd：OSC 7 → 标签 cwd（P2 FileBrowser 联动）
// 卸载只解绑监听、销毁实例，不断开连接（保活语义 P1.7 完善）；关标签才 term_close。
import { useEffect, useRef, useState } from "react";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import { emit, listen, type UnlistenFn } from "@tauri-apps/api/event";
import "@xterm/xterm/css/xterm.css";
import { pendingHostKey, termOpen, termResize, sessionState } from "../../ipc/client";
import { parseError } from "../../lib/errors";
import { useSessions } from "../../stores/sessions";
import { HostKeyConfirmDialog, type HostKeyPrompt } from "../session/HostKeyConfirmDialog";
import {
  encodeStdin,
  sessionEventName,
  stdinEventName,
  type ConnStatus,
  type SessionEvent,
} from "../../lib/bridge";
import { useTerminals } from "../../stores/terminals";
import { useSettings } from "../../stores/settings";
import { toXtermTheme } from "../../lib/themes";

export default function TerminalView({ sessionId }: { sessionId: string }) {
  const containerRef = useRef<HTMLDivElement>(null);
  const [error, setError] = useState<string | null>(null);
  const setStatusStore = useTerminals((s) => s.setStatus);
  const setCwdStore = useTerminals((s) => s.setCwd);
  /** P1.4：首连指纹确认框（term_open 返回 HOSTKEY_PENDING 时弹出） */
  const [hkPrompt, setHkPrompt] = useState<HostKeyPrompt | null>(null);
  /** 指纹确认后重试连接（effect 内 start 的引用） */
  const startRef = useRef<(() => void) | null>(null);
  /** P6.2：终端实例引用（设置联动 setOptions 用） */
  const termRef = useRef<Terminal | null>(null);
  const fitRef = useRef<FitAddon | null>(null);

  // P6.2/P6.3：主题与字体设置（创建时用初值；变更经下方 effect 联动，不重建终端）
  const theme = useSettings((s) => s.theme);
  const fontSize = useSettings((s) => s.fontSize);
  const lineHeight = useSettings((s) => s.lineHeight);
  const fontFamily = useSettings((s) => s.fontFamily);

  // 设置变更 → 实时应用到已创建终端（theme/font 联动，PLAN §3.10）
  // 注：@xterm/xterm 5.x 无 setOptions（旧 xterm API），options 对象可直接改。
  useEffect(() => {
    const term = termRef.current;
    if (!term) return;
    term.options.theme = toXtermTheme(theme);
    term.options.fontSize = fontSize;
    term.options.lineHeight = lineHeight;
    term.options.fontFamily = fontFamily;
    // 字号/行距改变网格尺寸 → 重新 fit + 上报 PTY
    try {
      fitRef.current?.fit();
    } catch {
      // 忽略：ResizeObserver 会再 fit
    }
  }, [theme, fontSize, lineHeight, fontFamily]);

  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;
    let disposed = false;
    let unlisten: UnlistenFn | null = null;

    // P6.2：创建即用当前设置（变更经上方 effect 联动，不重建终端）
    const st0 = useSettings.getState();
    const term = new Terminal({
      scrollback: 20000, // PLAN：运维长历史（默认 1000 不够）
      fontSize: st0.fontSize,
      lineHeight: st0.lineHeight,
      fontFamily: st0.fontFamily,
      cursorBlink: true,
      theme: toXtermTheme(st0.theme),
    });
    termRef.current = term;
    const fit = new FitAddon();
    fitRef.current = fit;
    term.loadAddon(fit);
    term.open(container);
    try {
      fit.fit();
    } catch {
      // 容器尚无尺寸（极端情况）：ResizeObserver 首次回调会再 fit
    }

    // 输入：onData 字符串 → UTF-8 字节 → stdin 事件
    const dataDisp = term.onData((data) => {
      void emit(stdinEventName(sessionId), encodeStdin(data));
    });

    // 尺寸：fit 改变 cols/rows → PTY window-change
    const resizeDisp = term.onResize(({ cols, rows }) => {
      termResize(sessionId, cols, rows).catch(() => {
        // 未连接时忽略（term_open 后 resize 会补齐）
      });
    });

    // OSC 7：远端上报 cwd（file://host/path）
    term.parser.registerOscHandler(7, (data) => {
      try {
        const url = new URL(data);
        if (url.protocol === "file:") setCwdStore(sessionId, url.pathname);
      } catch {
        // 非法 URL 忽略
      }
      return true;
    });

    const start = () => {
      void (async () => {
      try {
        setError(null);
        await termOpen(sessionId);
        if (disposed) return;
        if (unlisten) void unlisten();
        unlisten = await listen<SessionEvent>(
          sessionEventName(sessionId),
          (ev) => {
            const p = ev.payload;
            if (p.type === "Output") {
              term.write(p.data);
            } else if (p.type === "Status") {
              setStatusStore(sessionId, p.status as ConnStatus);
            } else if (p.type === "Exit") {
              const code = p.status != null ? `，退出码 ${p.status}` : "";
              term.write(`\r\n\x1b[90m── 远端 shell 已退出${code} ──\x1b[0m\r\n`);
              setStatusStore(sessionId, "closed");
            }
          },
        );
        // 补拉当前状态：ready 事件可能在 listener 注册前（term_open 期间）发射，
        // 错过会让状态栏/页脚永停「连接中…」。
        try {
          const st = await sessionState(sessionId);
          if (!disposed) setStatusStore(sessionId, st as ConnStatus);
        } catch {
          // 补拉失败忽略：后续状态事件仍会驱动
        }
      } catch (e) {
        if (disposed) return;
        const msg = String(e);
        const info = parseError(msg);
        if (info.code === "HOSTKEY_PENDING") {
          // 首连待确认指纹：取暂存公钥 → 弹确认框 → 确认后重试 term_open
          const sess = useSessions
            .getState()
            .sessions.find((s) => s.id === sessionId);
          const hk = sess
            ? await pendingHostKey(sess.host, sess.port)
            : null;
          if (!disposed && hk?.pending && hk.fingerprint && hk.algorithm) {
            setHkPrompt({
              host: sess!.host,
              port: sess!.port,
              fingerprint: hk.fingerprint,
              algorithm: hk.algorithm,
            });
            return;
          }
        }
        if (!disposed) {
          setError(String(e));
          setStatusStore(sessionId, "error");
        }
      }
      })();
    };
    startRef.current = start;
    start();

    const ro = new ResizeObserver(() => {
      if (!disposed) {
        try {
          fit.fit();
        } catch {
          // 忽略：下次回调重试
        }
      }
    });
    ro.observe(container);

    return () => {
      disposed = true;
      ro.disconnect();
      dataDisp.dispose();
      resizeDisp.dispose();
      void unlisten?.();
      term.dispose();
      termRef.current = null;
      fitRef.current = null;
    };
  }, [sessionId, setStatusStore, setCwdStore]);

  return (
    <div className="terminal-wrap">
      {error && (
        <div
          className={`terminal-error${
            parseError(error).severity === "security" ? " security" : ""
          }`}
        >
          <strong>{parseError(error).title}</strong>
          <span className="terminal-error-detail">{parseError(error).detail}</span>
          <span className="terminal-error-hint">（{parseError(error).hint}）</span>
        </div>
      )}
      <div className="terminal-host" ref={containerRef} />
      {hkPrompt && (
        <HostKeyConfirmDialog
          prompt={hkPrompt}
          onConfirmed={() => startRef.current?.()}
          onClose={() => setHkPrompt(null)}
        />
      )}
    </div>
  );
}

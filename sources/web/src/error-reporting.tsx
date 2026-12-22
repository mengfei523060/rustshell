// 前端异常插桩（黑屏治理）：ErrorBoundary 兜底 + 全局捕获上报后端日志。
// 背景：无 ErrorBoundary 时 render 期异常会整树卸载 React，界面只剩纯黑且静默；
// 经 report_client_error 上报后 rustshell.log 可取到完整堆栈，可诊断、可复现。
import { Component, type ErrorInfo, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";

/** 上报前端异常到后端日志（rustshell.log）；IPC 不可用时仅 console。 */
export function reportClientError(source: string, message: string): void {
  const text = `[${source}] ${message}`.slice(0, 4000);
  console.error(text);
  void invoke("report_client_error", { message: text }).catch(() => {});
}

/** 捕获未处理异常与未处理 Promise 拒绝（补 ErrorBoundary 未覆盖的非 render 路径）。 */
export function installGlobalErrorReporting(): void {
  window.addEventListener("error", (e) => {
    reportClientError(
      "window.onerror",
      `${e.message} @ ${e.filename ?? "?"}:${e.lineno ?? 0}:${e.colno ?? 0}`,
    );
  });
  window.addEventListener("unhandledrejection", (e) => {
    const r = (e as PromiseRejectionEvent).reason;
    reportClientError(
      "unhandledrejection",
      r instanceof Error ? `${r.message}\n${r.stack ?? ""}` : String(r),
    );
  });
}

/** React render 期异常兜底：以可读错误页 + 重载入口替代「整树卸载黑屏」。 */
export class ErrorBoundary extends Component<{ children: ReactNode }, { error: Error | null }> {
  override state: { error: Error | null } = { error: null };

  static getDerivedStateFromError(error: Error): { error: Error } {
    return { error };
  }

  override componentDidCatch(error: Error, info: ErrorInfo): void {
    reportClientError(
      "react.render",
      `${error.message}\n${error.stack ?? ""}\ncomponentStack: ${info.componentStack ?? ""}`,
    );
  }

  render(): ReactNode {
    const { error } = this.state;
    if (!error) return this.props.children;
    return (
      <div style={{ padding: 32, color: "#e6e6f0", background: "#16161d", height: "100vh", fontFamily: "monospace" }}>
        <h1 style={{ fontSize: 18 }}>界面异常</h1>
        <p style={{ fontSize: 13, lineHeight: 1.7 }}>
          前端渲染期出现异常，已暂停界面以避免进一步误操作。错误已写入日志（设置 → 日志 → 导出最新日志）。
        </p>
        <pre style={{ fontSize: 12, whiteSpace: "pre-wrap", background: "#0d0d12", padding: 12, borderRadius: 6 }}>
          {error.message}
        </pre>
        <button
          onClick={() => window.location.reload()}
          style={{ fontSize: 13, padding: "6px 16px", cursor: "pointer" }}
        >
          重载界面
        </button>
      </div>
    );
  }
}

// 传输面板（P2.3，PLAN §2.5；P5.4 暂停/恢复 + 失败筛选）：任务列表 +
// 进度/速度 + 取消/重试/暂停/恢复。
// 右侧抽屉（复用 QuickBar 的 .quick-mask/.quick-bar 样式，与快捷抽屉一致）；
// 数据源 = transfers store 镜像，
// 进度由 App 级事件订阅（rustshell://transfer）增量驱动。
import { useEffect, useState } from "react";
import type { TransferTask } from "../../ipc/client";
import { formatSpeed, useTransfers } from "../../stores/transfers";

const STATUS_TEXT: Record<TransferTask["status"], string> = {
  Queued: "排队中",
  Running: "传输中",
  Paused: "已暂停",
  Done: "完成",
  Failed: "失败",
  Cancelled: "已取消",
};

/** P5.4 列表筛选：全部 / 进行中（排队+传输+暂停）/ 已结束（失败+取消+完成）。 */
type Filter = "all" | "active" | "ended";
const FILTER_TEXT: Record<Filter, string> = {
  all: "全部",
  active: "进行中",
  ended: "已结束",
};
function inFilter(t: TransferTask, f: Filter): boolean {
  switch (f) {
    case "active":
      return (
        t.status === "Queued" ||
        t.status === "Running" ||
        t.status === "Paused"
      );
    case "ended":
      return (
        t.status === "Done" ||
        t.status === "Failed" ||
        t.status === "Cancelled"
      );
    default:
      return true;
  }
}

/** 任务类型徽标：方向箭头 + 标题（P5.2 打包传输用 📦 前缀区分）。 */
function kindBadge(kind: TransferTask["kind"]): { icon: string; title: string } {
  switch (kind) {
    case "Upload":
      return { icon: "↑", title: "上传" };
    case "Download":
      return { icon: "↓", title: "下载" };
    case "PackUpload":
      return { icon: "📦↑", title: "打包上传" };
    case "PackDownload":
      return { icon: "📦↓", title: "打包下载" };
    default:
      // 防御：线格式一旦再漂移，徽标退化为占位符而不是整树渲染崩溃（黑屏事故教训）。
      return { icon: "•", title: String(kind) };
  }
}

/** 进度条百分比（total=0 时按 0 处理，避免除零）。 */
export function percent(t: TransferTask): number {
  if (t.totalBytes <= 0) return t.status === "Done" ? 100 : 0;
  return Math.min(100, Math.round((t.doneBytes / t.totalBytes) * 100));
}

export default function TransferPanel() {
  const open = useTransfers((s) => s.open);
  const setOpen = useTransfers((s) => s.setOpen);
  const tasks = useTransfers((s) => s.tasks);
  const speeds = useTransfers((s) => s.speeds);
  const error = useTransfers((s) => s.error);
  const cancel = useTransfers((s) => s.cancel);
  const retry = useTransfers((s) => s.retry);
  const pause = useTransfers((s) => s.pause);
  const resume = useTransfers((s) => s.resume);
  const refresh = useTransfers((s) => s.refresh);
  const clearFinished = useTransfers((s) => s.clearFinished);
  const [filter, setFilter] = useState<Filter>("all");

  // 打开时全量刷新（镜像可能落后：如面板关闭期间任务完成）
  useEffect(() => {
    if (open) void refresh();
  }, [open, refresh]);

  // Esc 关闭
  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setOpen(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, setOpen]);

  if (!open) return null;

  const activeCount = tasks.filter((t) => inFilter(t, "active")).length;
  const visible = tasks.filter((t) => inFilter(t, filter));

  return (
    <div className="quick-mask" onClick={() => setOpen(false)}>
      <div
        className="quick-bar transfer-bar"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="modal-title">
          传输队列{activeCount > 0 && `（${activeCount} 个进行中）`}
        </div>
        <div className="transfer-filters">
          {(Object.keys(FILTER_TEXT) as Filter[]).map((f) => (
            <button
              key={f}
              className={`tool-btn filter-chip ${filter === f ? "on" : ""}`}
              onClick={() => setFilter(f)}
            >
              {FILTER_TEXT[f]}
            </button>
          ))}
        </div>
        {visible.length === 0 && (
          <p className="transfer-empty">
            {tasks.length === 0 ? "暂无传输任务" : "该筛选下暂无任务"}
          </p>
        )}
        <div className="transfer-list">
          {visible.map((t) => {
            const pct = percent(t);
            const active = t.status === "Queued" || t.status === "Running";
            const paused = t.status === "Paused";
            const badge = kindBadge(t.kind);
            return (
              <div key={t.id} className="transfer-row">
                <span
                  className={`transfer-dir ${
                    t.kind === "Upload" || t.kind === "PackUpload" ? "up" : "down"
                  }`}
                  title={badge.title}
                >
                  {badge.icon}
                </span>
                <div className="transfer-main">
                  <div className="transfer-name" title={t.kind === "Upload" || t.kind === "PackUpload" ? t.src : t.dst}>
                    {t.kind === "Upload" || t.kind === "PackUpload" ? t.src : t.dst}
                  </div>
                  <div className="transfer-progress">
                    <div className="bar">
                      <div
                        className={`fill fill-${t.status.toLowerCase()}`}
                        style={{ width: `${pct}%` }}
                      />
                    </div>
                    <span className="transfer-meta">
                      {pct}% · {formatSpeed(speeds[t.id] ?? 0)} ·{" "}
                      <span className={`tstatus ts-${t.status.toLowerCase()}`}>
                        {STATUS_TEXT[t.status] ?? t.status}
                      </span>
                      {t.error && (
                        <span className="transfer-err" title={t.error}>
                          {" "}
                          {t.error}
                        </span>
                      )}
                    </span>
                  </div>
                </div>
                <div className="transfer-ops">
                  {active && (
                    <button
                      className="tool-btn"
                      title="暂停（chunk 边界生效，进度保留）"
                      onClick={() => void pause(t.id)}
                    >
                      暂停
                    </button>
                  )}
                  {paused && (
                    <button
                      className="tool-btn"
                      title="从断点继续传输"
                      onClick={() => void resume(t.id)}
                    >
                      恢复
                    </button>
                  )}
                  {(active || paused) && (
                    <button
                      className="tool-btn"
                      title="取消（chunk 边界生效）"
                      onClick={() => void cancel(t.id)}
                    >
                      取消
                    </button>
                  )}
                  {(t.status === "Failed" || t.status === "Cancelled") && (
                    <button
                      className="tool-btn"
                      title="以原参数重新入队"
                      onClick={() => void retry(t.id)}
                    >
                      重试
                    </button>
                  )}
                </div>
              </div>
            );
          })}
        </div>
        {error && <p className="form-err">{error}</p>}
        <div className="modal-actions">
          <button onClick={clearFinished} disabled={tasks.length === 0}>
            清空已结束
          </button>
          <button className="primary" onClick={() => setOpen(false)}>
            关闭
          </button>
        </div>
      </div>
    </div>
  );
}

// 资源监控面板（P3.3 基础版，PLAN §3.4 完整版含 ECharts 四联曲线）。
// 数据流：monitor store（Channel 推送镜像）→ 最新点卡片 + 进程/端口表。
// 生命周期：面板挂载 → start(activeId)；卸载/切换会话 → stop（后端 ring 保留历史）。
import { useEffect } from "react";
import { useTerminals } from "../../stores/terminals";
import { useMonitor, type MonitorStatus } from "../../stores/monitor";
import type { SampleMetrics } from "../../ipc/client";
import MonitorCharts from "./MonitorCharts";

const STATUS_TEXT: Record<MonitorStatus, string> = {
  idle: "未开始",
  sampling: "采样中",
  stopped: "已暂停",
  error: "异常",
};

const INTERVALS = [
  { ms: 3000, label: "3s" },
  { ms: 5000, label: "5s" },
  { ms: 10000, label: "10s" },
];

/** B/s → 人类可读速率 */
function fmtRate(bps: number): string {
  if (bps >= 1024 * 1024) return `${(bps / 1024 / 1024).toFixed(1)} MB/s`;
  if (bps >= 1024) return `${(bps / 1024).toFixed(1)} KB/s`;
  return `${bps.toFixed(0)} B/s`;
}

/** KB → 人类可读容量 */
function fmtKb(kb: number): string {
  if (kb >= 1024 * 1024) return `${(kb / 1024 / 1024).toFixed(1)} GB`;
  if (kb >= 1024) return `${(kb / 1024).toFixed(0)} MB`;
  return `${kb.toFixed(0)} KB`;
}

/** 秒 → 运行时长 */
function fmtUptime(secs: number): string {
  const d = Math.floor(secs / 86400);
  const h = Math.floor((secs % 86400) / 3600);
  const m = Math.floor((secs % 3600) / 60);
  if (d > 0) return `${d}天 ${h}小时`;
  if (h > 0) return `${h}小时 ${m}分`;
  return `${m}分`;
}

/** 百分比 → 告警色级（与服务器告警阈值风格一致：85 红 / 60 黄） */
function pctClass(p: number | null | undefined): string {
  if (p == null) return "";
  if (p >= 85) return " mon-danger";
  if (p >= 60) return " mon-warn";
  return " mon-ok";
}

export default function MonitorPanel() {
  const activeId = useTerminals((s) => s.activeId);
  const { sessionId, status, points, intervalMs, error, setIntervalMs, start, stop, clear } =
    useMonitor();

  // 挂载/切换会话 → 启动采样；卸载 → 暂停（历史保留在后端 ring，重开回放）。
  useEffect(() => {
    if (activeId) void start(activeId);
    return () => {
      void stop();
    };
  }, [activeId, start, stop]);

  const latest: SampleMetrics | null = points.length > 0 ? points[points.length - 1] : null;
  const totalRx = latest ? latest.netRates.reduce((a, r) => a + r.rxBps, 0) : 0;
  const totalTx = latest ? latest.netRates.reduce((a, r) => a + r.txBps, 0) : 0;
  const memUsed =
    latest && latest.mem ? latest.mem.totalKb - latest.mem.availableKb : null;
  const topDisk =
    latest && latest.disks.length > 0
      ? latest.disks.reduce((a, d) => (d.percent > a.percent ? d : a))
      : null;
  const procs = latest
    ? [...latest.procs]
        .sort((a, b) => (b.cpu ?? -1) - (a.cpu ?? -1) || (b.rssKb ?? 0) - (a.rssKb ?? 0))
        .slice(0, 8)
    : [];

  return (
    <div className="monitor-pane">
      <div className="monitor-toolbar">
        <span className="panel-title">资源监控</span>
        <span className={`mon-dot mon-${status}`} aria-hidden="true" />
        <span className="mon-status">{STATUS_TEXT[status]}</span>
        {sessionId === activeId && (
          <span className="mon-hint">
            {points.length} 点 · 最新 {latest ? new Date(latest.tsMs).toLocaleTimeString() : "—"}
          </span>
        )}
        <span className="grow" />
        <select
          className="mon-interval"
          value={intervalMs}
          title="采样间隔"
          onChange={(e) => setIntervalMs(Number(e.target.value))}
        >
          {INTERVALS.map((it) => (
            <option key={it.ms} value={it.ms}>
              {it.label}
            </option>
          ))}
        </select>
        <button
          className="tool-btn"
          disabled={!activeId || status === "sampling"}
          title="暂停采样（历史保留）"
          onClick={() => void stop()}
        >
          暂停
        </button>
        <button
          className="tool-btn"
          disabled={!activeId || status === "sampling"}
          title="以当前间隔开始采样"
          onClick={() => activeId && void start(activeId)}
        >
          继续
        </button>
        <button className="tool-btn" title="清空历史（重置图表）" onClick={() => void clear()}>
          清空
        </button>
      </div>

      {error && <div className="file-error">{error}</div>}

      {!latest ? (
        <div className="file-empty">
          {activeId ? "等待首个采样点…" : "打开终端连接会话后显示监控"}
        </div>
      ) : (
        <div className="mon-scroll">
          <MonitorCharts points={points} />
          <div className="mon-cards">
            <div className="mon-card">
              <div className="mon-card-label">CPU</div>
              <div className={`mon-card-value${pctClass(latest.cpuPercent)}`}>
                {latest.cpuPercent == null ? "—" : `${latest.cpuPercent.toFixed(1)}%`}
              </div>
              <div className="mon-card-sub">双字段差分（首轮无值）</div>
            </div>
            <div className="mon-card">
              <div className="mon-card-label">内存</div>
              <div className={`mon-card-value${pctClass(latest.memUsedPercent)}`}>
                {latest.memUsedPercent == null ? "—" : `${latest.memUsedPercent.toFixed(1)}%`}
              </div>
              <div className="mon-card-sub">
                {memUsed != null && latest.mem
                  ? `${fmtKb(memUsed)} / ${fmtKb(latest.mem.totalKb)}`
                  : "—"}
              </div>
            </div>
            <div className="mon-card">
              <div className="mon-card-label">网络</div>
              <div className="mon-card-value mon-net">
                ↓{fmtRate(totalRx)} ↑{fmtRate(totalTx)}
              </div>
              <div className="mon-card-sub">
                {latest.netRates.map((r) => r.iface).join(" ") || "—"}
              </div>
            </div>
            <div className="mon-card">
              <div className="mon-card-label">负载</div>
              <div className="mon-card-value">
                {latest.load ? latest.load.l1.toFixed(2) : "—"}
              </div>
              <div className="mon-card-sub">
                {latest.load
                  ? `${latest.load.l1.toFixed(2)} ${latest.load.l5.toFixed(2)} ${latest.load.l15.toFixed(2)} · ${latest.load.running}/${latest.load.total}`
                  : "—"}
              </div>
            </div>
            <div className="mon-card">
              <div className="mon-card-label">运行时间</div>
              <div className="mon-card-value">
                {latest.uptimeSecs != null ? fmtUptime(latest.uptimeSecs) : "—"}
              </div>
              <div className="mon-card-sub">/proc/uptime</div>
            </div>
            <div className="mon-card">
              <div className="mon-card-label">磁盘（最高）</div>
              <div className={`mon-card-value${pctClass(topDisk?.percent)}`}>
                {topDisk ? `${topDisk.percent}%` : "—"}
              </div>
              <div className="mon-card-sub">{topDisk ? topDisk.mount : "—"}</div>
            </div>
          </div>

          <div className="mon-tables">
            <div className="mon-table-wrap">
              <div className="panel-title">进程 Top（按 CPU）</div>
              <table className="file-table mon-table">
                <thead>
                  <tr>
                    <th>PID</th>
                    <th>CPU%</th>
                    <th>MEM%</th>
                    <th>RSS</th>
                    <th>命令</th>
                  </tr>
                </thead>
                <tbody>
                  {procs.map((p) => (
                    <tr key={p.pid}>
                      <td>{p.pid}</td>
                      <td>{p.cpu == null ? "—" : p.cpu.toFixed(1)}</td>
                      <td>{p.mem == null ? "—" : p.mem.toFixed(1)}</td>
                      <td>{p.rssKb == null ? "—" : fmtKb(p.rssKb)}</td>
                      <td className="cell-name" title={p.command}>
                        {p.command}
                      </td>
                    </tr>
                  ))}
                  {procs.length === 0 && (
                    <tr>
                      <td colSpan={5} className="mon-none">
                        无进程数据
                      </td>
                    </tr>
                  )}
                </tbody>
              </table>
            </div>
            <div className="mon-table-wrap">
              <div className="panel-title">监听端口 / 连接（前 30）</div>
              <table className="file-table mon-table">
                <thead>
                  <tr>
                    <th>协议</th>
                    <th>本地地址</th>
                    <th>状态</th>
                    <th>进程</th>
                  </tr>
                </thead>
                <tbody>
                  {latest.ports.slice(0, 30).map((p, i) => (
                    <tr key={`${p.proto}-${p.local}-${i}`}>
                      <td>{p.proto}</td>
                      <td className="cell-name">{p.local}</td>
                      <td>{p.state || "—"}</td>
                      <td className="cell-name" title={p.process}>
                        {p.process || "—"}
                      </td>
                    </tr>
                  ))}
                  {latest.ports.length === 0 && (
                    <tr>
                      <td colSpan={4} className="mon-none">
                        无端口数据（ss/netstat 均不可用或无输出）
                      </td>
                    </tr>
                  )}
                </tbody>
              </table>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

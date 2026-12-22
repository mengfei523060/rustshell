// 侧栏服务器状态卡（P6.10，仿 FinalShell 左栏顶部状态区）：
// 活动会话的主机/运行时长/延迟 + CPU/GPU/内存/交换/网络/硬盘 摘要 + 迷你曲线
// （m06703：新增 GPU，行集 CPU/内存/交换/网络；m00184：加回硬盘行，取使用率最高挂载点；load 行仍移除）。
// 数据源 = monitor store 镜像的最新采样点（与 MonitorPanel 同源）+ ping store 的 RTT；
// 采样由 App 层「终端 ready 后自动启动、跟随活动标签」驱动（见 App.tsx）。
import { useMemo } from "react";
import { useSessions } from "../../stores/sessions";
import { useMonitor } from "../../stores/monitor";
import { usePing } from "../../stores/ping";
import type { SampleMetrics } from "../../ipc/client";

/** 容量（输入 KB）→ 人类可读。阈值与除数必须对齐：≥1TB / ≥1GB / ≥1MB / 否则 K。 */
function fmtKb(kb: number): string {
  if (kb >= 1024 * 1024 * 1024) return `${(kb / 1024 / 1024 / 1024).toFixed(1)}T`;
  if (kb >= 1024 * 1024) return `${(kb / 1024 / 1024).toFixed(1)}G`;
  if (kb >= 1024) return `${(kb / 1024).toFixed(1)}M`;
  return `${Math.round(kb)}K`;
}

/** 速率（B/s）→ 人类可读（1.4K / 123K / 1.2M）。 */
function fmtBps(b: number): string {
  if (b >= 1024 * 1024) return `${(b / 1024 / 1024).toFixed(1)}M`;
  if (b >= 1024) return `${(b / 1024).toFixed(1)}K`;
  return `${Math.round(b)}`;
}

/** 运行时长（秒）→「410 天」/「3 天 4 小时」/「4 小时 12 分」/「32 分」。 */
function fmtUptime(secs: number): string {
  const d = Math.floor(secs / 86400);
  const h = Math.floor((secs % 86400) / 3600);
  const m = Math.floor((secs % 3600) / 60);
  if (d > 0) return `${d} 天${h > 0 ? ` ${h} 小时` : ""}`;
  if (h > 0) return `${h} 小时 ${m} 分`;
  return `${m} 分`;
}

/** 迷你曲线（内联 SVG，无第三方依赖）：null 点跳过；max 缺省取数据峰值。 */
function Spark({
  data,
  color,
  max,
}: {
  data: (number | null)[];
  color: string;
  max?: number;
}) {
  const pts = useMemo(() => {
    const vals = data.filter((v): v is number => v != null);
    if (vals.length < 2) return "";
    const hi = max ?? Math.max(...vals, 1);
    const W = 100;
    const H = 20;
    const out: string[] = [];
    data.forEach((v, i) => {
      if (v == null) return;
      const x = (i / (data.length - 1)) * W;
      const y = H - 1 - Math.min(v / hi, 1) * (H - 2);
      out.push(`${x.toFixed(1)},${y.toFixed(1)}`);
    });
    return out.join(" ");
  }, [data, max]);
  if (!pts) return <span className="sc-spark sc-spark-empty" aria-hidden="true" />;
  return (
    <svg className="sc-spark" viewBox="0 0 100 20" preserveAspectRatio="none" aria-hidden="true">
      <polyline points={pts} fill="none" strokeWidth="1.5" style={{ stroke: color }} />
    </svg>
  );
}

/** 百分比条（阈值着色：<60 ok、<85 warn、其余 err）。 */
function PctBar({ pct }: { pct: number }) {
  const cls = pct < 60 ? "ok" : pct < 85 ? "warn" : "err";
  return (
    <span className="sc-bar" aria-hidden="true">
      <span className={`sc-bar-fill ${cls}`} style={{ width: `${Math.min(pct, 100)}%` }} />
    </span>
  );
}

interface RowProps {
  label: string;
  value: string;
  extra?: React.ReactNode;
  spark?: React.ReactNode;
}

function Row({ label, value, extra, spark }: RowProps) {
  return (
    // 两行布局：第一行标签+数值+附加信息，第二行 sparkline 独占（对齐数值列）
    <div className="sc-rowgrp">
      <div className="sc-row">
        <span className="sc-label">{label}</span>
        <span className="sc-value">{value}</span>
        {extra}
      </div>
      {spark ? <div className="sc-spark-row">{spark}</div> : null}
    </div>
  );
}

/** 最近 N 点序列提取（尾窗）。 */
function tail(points: SampleMetrics[], n: number, pick: (p: SampleMetrics) => number | null): (number | null)[] {
  return points.slice(-n).map(pick);
}

export default function ServerStatusCard({ activeId }: { activeId: string | null }) {
  const sessions = useSessions((s) => s.sessions);
  const monitorSessionId = useMonitor((s) => s.sessionId);
  const monitorStatus = useMonitor((s) => s.status);
  const points = useMonitor((s) => s.points);
  const start = useMonitor((s) => s.start);
  const ping = usePing((s) => (activeId ? s.pings[activeId] : undefined));

  const session = sessions.find((s) => s.id === activeId) ?? null;
  // 布局一致性：未连接时也渲染同一条状态区（分隔线样式），避免侧栏结构跳变
  if (!activeId || !session) {
    return (
      <div className="status-card sc-idle">未连接 · 双击左侧会话打开终端</div>
    );
  }

  const live = monitorSessionId === activeId;
  const latest = live && points.length > 0 ? points[points.length - 1] : null;
  // 硬盘行口径：使用率最高的挂载点（与 MonitorPanel「磁盘（最高）」一致）
  const topDisk =
    latest && latest.disks.length > 0
      ? latest.disks.reduce((a, d) => (d.percent > a.percent ? d : a))
      : null;

  const copyHost = () => {
    void navigator.clipboard?.writeText(session.host).catch(() => {
      // 回退：临时 textarea + execCommand（WebView 剪贴板权限受限时）
      const ta = document.createElement("textarea");
      ta.value = session.host;
      document.body.appendChild(ta);
      ta.select();
      document.execCommand("copy");
      ta.remove();
    });
  };

  // 延迟显示：有 ping → RTT；ping 超时（rttMs null 但已有包）→ 超时；无 ping → —
  const latency = ping
    ? ping.rttMs != null
      ? `${ping.rttMs.toFixed(1)}ms`
      : ping.seq > 0
        ? "超时"
        : "—"
    : "—";

  return (
    <div className="status-card" title={live ? "" : "监控未在本标签启动"}>
      <div className="sc-head">
        <button className="sc-host" onClick={copyHost} title="复制主机地址">
          {session.host}
        </button>
        <span className="sc-port">:{session.port}</span>
        <span className="sc-user">{session.userName}</span>
      </div>

      {latest ? (
        <>
          <div className="sc-sub">
            <span>
              Up {latest.uptimeSecs != null ? fmtUptime(latest.uptimeSecs) : "—"}
            </span>
            <span className="sc-latency">{latency}</span>
          </div>

          <Row
            label="CPU"
            value={latest.cpuPercent != null ? `${latest.cpuPercent.toFixed(0)}%` : "—"}
            spark={<Spark data={tail(points, 60, (p) => p.cpuPercent)} color="var(--accent)" max={100} />}
          />

          <Row
            label="GPU"
            value={
              latest.gpu?.busyPercent != null ? `${latest.gpu.busyPercent.toFixed(0)}%` : "—"
            }
            extra={
              latest.gpu && latest.gpu.vramTotalKb != null && latest.gpu.vramTotalKb > 0 ? (
                <span className="sc-dim">
                  {fmtKb(latest.gpu.vramUsedKb ?? 0)}/{fmtKb(latest.gpu.vramTotalKb)}
                </span>
              ) : (
                <span className="sc-dim">无显卡信息</span>
              )
            }
            spark={
              <Spark
                data={tail(points, 60, (p) => p.gpu?.busyPercent ?? null)}
                color="#bf5af2"
                max={100}
              />
            }
          />

          {latest.mem ? (
            <div className="sc-mem">
              <Row
                label="内存"
                value={
                  latest.memUsedPercent != null
                    ? `${latest.memUsedPercent.toFixed(0)}%`
                    : "—"
                }
                extra={
                  <span className="sc-dim">
                    {fmtKb(latest.mem.totalKb - latest.mem.availableKb)}/
                    {fmtKb(latest.mem.totalKb)}
                  </span>
                }
                spark={
                  <Spark
                    data={tail(points, 60, (p) => p.memUsedPercent)}
                    color="var(--warn)"
                    max={100}
                  />
                }
              />
              {latest.memUsedPercent != null && <PctBar pct={latest.memUsedPercent} />}
              <div className="sc-row sc-swap">
                <span className="sc-label">交换</span>
                <span className="sc-value">
                  {latest.mem.swapTotalKb > 0
                    ? `${(((latest.mem.swapTotalKb - latest.mem.swapFreeKb) /
                        latest.mem.swapTotalKb) *
                        100).toFixed(0)}%`
                    : "—"}
                </span>
                <span className="sc-dim">
                  {latest.mem.swapTotalKb > 0
                    ? `${fmtKb(latest.mem.swapTotalKb - latest.mem.swapFreeKb)}/${fmtKb(
                        latest.mem.swapTotalKb,
                      )}`
                    : "无交换分区"}
                </span>
              </div>
            </div>
          ) : null}

          {latest.netRates.length > 0 ? (
            <Row
              label="网络"
              value={`↓${fmtBps(
                latest.netRates.reduce((a, r) => a + r.rxBps, 0),
              )} ↑${fmtBps(latest.netRates.reduce((a, r) => a + r.txBps, 0))}`}
              extra={
                <span className="sc-dim sc-iface">{latest.netRates[0]?.iface}</span>
              }
              spark={
                <Spark
                  data={tail(points, 60, (p) =>
                    p.netRates.reduce((a, r) => a + r.rxBps, 0),
                  )}
                  color="var(--ok)"
                />
              }
            />
          ) : null}

          {topDisk ? (
            <Row
              label="硬盘"
              value={`${topDisk.percent}%`}
              extra={
                <span className="sc-dim">
                  {fmtKb(topDisk.usedKb)}/{fmtKb(topDisk.sizeKb)} {topDisk.mount}
                </span>
              }
              spark={
                <Spark
                  data={tail(points, 60, (p) =>
                    p.disks.length
                      ? Math.max(...p.disks.map((d) => d.percent))
                      : null,
                  )}
                  color="var(--fg-dim)"
                  max={100}
                />
              }
            />
          ) : null}

        </>
      ) : (
        <div className="sc-empty">
          <span className="sc-dim">
            {monitorStatus === "sampling" && monitorSessionId !== activeId
              ? "监控在其他标签运行"
              : "监控未启动"}
          </span>
          {monitorStatus !== "sampling" && (
            <button className="tool-btn sc-start" onClick={() => void start(activeId)}>
              启动监控
            </button>
          )}
        </div>
      )}
    </div>
  );
}

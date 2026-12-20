// TraceDialog：路由追踪模态（P3.6，PLAN §3.5 traceroute_once）
//
// - 从会话树右键「路由追踪」打开，host 预填会话地址（可改）
// - tracerouteOnce 结果表格：跳号 / 主机名 / IP / 3×RTT；超时探测显示 "*"
// - 运行中显示提示；traceroute 不可用 → 警示框（PLAN：两者都失败则标记不可用）
import { useEffect, useRef, useState } from "react";
import { tracerouteOnce, TraceResult } from "../../ipc/client";

export interface TraceDialogProps {
  open: boolean;
  host: string;
  onClose: () => void;
}

/** RTT 显示格式：<10ms 两位小数，<100ms 一位，否则取整。 */
function formatRtt(ms: number): string {
  if (ms < 10) return `${ms.toFixed(2)}ms`;
  if (ms < 100) return `${ms.toFixed(1)}ms`;
  return `${Math.round(ms)}ms`;
}

export function TraceDialog({ open, host: initialHost, onClose }: TraceDialogProps) {
  const [host, setHost] = useState(initialHost);
  const [running, setRunning] = useState(false);
  const [result, setResult] = useState<TraceResult | null>(null);
  const [error, setError] = useState<string | null>(null);
  // 单调递增的运行序号：关闭后旧响应到达时丢弃（stale guard）
  const runSeq = useRef(0);

  useEffect(() => {
    if (open) {
      setHost(initialHost);
      runSeq.current += 1;
      void run(initialHost, runSeq.current);
    }
  }, [open, initialHost]);

  const run = async (h: string, seq: number) => {
    setRunning(true);
    setError(null);
    setResult(null);
    try {
      const r = await tracerouteOnce(null, h.trim() || null);
      if (seq !== runSeq.current) return;
      setResult(r);
    } catch (e) {
      if (seq !== runSeq.current) return;
      setError(String(e));
    } finally {
      if (seq === runSeq.current) setRunning(false);
    }
  };

  if (!open) return null;

  const noHops = result && !result.unavailable && result.hops.length === 0;

  return (
    <div className="modal-mask" onClick={onClose}>
      <div className="modal trace-modal" onClick={(e) => e.stopPropagation()}>
        <div className="modal-title">路由追踪 — {initialHost}</div>

        <div className="form-grid">
          <label className="span2">
            目标主机
            <input
              value={host}
              onChange={(e) => setHost(e.target.value)}
              disabled={running}
              placeholder="主机名或 IP"
            />
          </label>
        </div>

        {running && <div className="trace-running">正在追踪…（最多 30 跳，可能需要数十秒）</div>}
        {error && <div className="form-err">{error}</div>}

        {result?.unavailable && (
          <div className="form-err">
            traceroute 不可用：{result.error ?? "未找到 traceroute/tracert 命令"}
            <div className="form-err-hint">
              macOS/Linux 需系统自带 traceroute；Windows 需 tracert（系统自带）。
            </div>
          </div>
        )}

        {noHops && !running && <div className="trace-empty">未解析到任何跳（目标不可达或输出格式未知）。</div>}

        {result && !result.unavailable && result.hops.length > 0 && (
          <table className="trace-table">
            <thead>
              <tr>
                <th>跳</th>
                <th>主机名</th>
                <th>IP</th>
                <th>RTT ×3</th>
              </tr>
            </thead>
            <tbody>
              {result.hops.map((h) => (
                <tr key={h.hop} className={h.rtts.every((r) => r === null) ? "trace-timeout" : ""}>
                  <td>{h.hop}</td>
                  <td className="trace-host" title={h.host ?? ""}>
                    {h.host ?? "—"}
                  </td>
                  <td>{h.ip ?? "*"}</td>
                  <td>
                    {h.rtts.map((r, i) => (
                      <span key={i} className="trace-rtt">
                        {r === null ? "*" : formatRtt(r)}
                      </span>
                    ))}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        )}

        <div className="modal-actions">
          <button onClick={onClose}>{running ? "后台等待" : "关闭"}</button>
          <button
            className="primary"
            disabled={running || host.trim() === ""}
            onClick={() => {
              runSeq.current += 1;
              void run(host, runSeq.current);
            }}
          >
            {running ? "追踪中…" : "重新追踪"}
          </button>
        </div>
      </div>
    </div>
  );
}
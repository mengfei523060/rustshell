// 服务器指纹确认对话框（P1.4 收尾，PLAN §3.2 首连流程）：
// 展示 host:port + 指纹 + 算法；确认 → confirmHostKey（写 known_hosts）；
// 拒绝 → rejectHostKey（丢弃暂存公钥）。仅 AcceptNew 策略首连时出现。
import { useState } from "react";
import { confirmHostKey, rejectHostKey } from "../../ipc/client";

export interface HostKeyPrompt {
  host: string;
  port: number;
  fingerprint: string;
  algorithm: string;
}

export function HostKeyConfirmDialog({
  prompt,
  onConfirmed,
  onClose,
}: {
  prompt: HostKeyPrompt;
  /** 确认后回调（调用方决定后续，如重连/重试测试） */
  onConfirmed?: () => void;
  onClose: () => void;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function confirm() {
    setBusy(true);
    setError(null);
    try {
      await confirmHostKey(prompt.host, prompt.port);
      onConfirmed?.();
      onClose();
    } catch (e) {
      setError(String(e));
      setBusy(false);
    }
  }

  async function reject() {
    setBusy(true);
    setError(null);
    try {
      await rejectHostKey(prompt.host, prompt.port);
      onClose();
    } catch (e) {
      setError(String(e));
      setBusy(false);
    }
  }

  return (
    <div className="modal-mask" role="dialog" aria-label="确认服务器指纹">
      <div className="modal">
        <div className="modal-title">首次连接：确认服务器指纹</div>
        <p className="hostkey-target">
          {prompt.host}:{prompt.port}
        </p>
        <p className="hostkey-warn">
          无法验证此服务器的身份。请通过其他可信渠道核对指纹是否一致；
          若不一致，可能存在中间人攻击，请选择「拒绝」。
        </p>
        <dl className="hostkey-fingerprint">
          <dt>算法</dt>
          <dd>{prompt.algorithm}</dd>
          <dt>指纹</dt>
          <dd className="mono">{prompt.fingerprint}</dd>
        </dl>
        {error && <div className="form-err">{error}</div>}
        <div className="modal-actions">
          <button onClick={reject} disabled={busy}>
            拒绝
          </button>
          <button className="primary" onClick={confirm} disabled={busy} autoFocus>
            {busy ? "处理中…" : "确认并保存"}
          </button>
        </div>
      </div>
    </div>
  );
}
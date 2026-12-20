// 目录跟随集成对话框（P2.6，PLAN §3.3 集成层）：安装/卸载远端 shell 钩子，
// 使远端 cd 时发 OSC 7 → 本地文件面板跟随跳转（配合工具栏「跟随」开关）。
// 模态复用 .modal-mask/.modal-sm 样式；状态/错误经 parseError 归一。
import { useCallback, useEffect, useState } from "react";
import * as api from "../../ipc/client";
import { parseError } from "../../lib/errors";

interface Props {
  sessionId: string;
  open: boolean;
  onClose: () => void;
}

const SHELL_OPTIONS = [
  { value: "auto", label: "自动探测" },
  { value: "bash", label: "bash（~/.bashrc）" },
  { value: "zsh", label: "zsh（~/.zshrc）" },
  { value: "fish", label: "fish（conf.d/rustshell.fish）" },
];

export default function IntegrationDialog({ sessionId, open, onClose }: Props) {
  const [info, setInfo] = useState<api.IntegrationInfo | null>(null);
  const [shell, setShell] = useState("auto");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    try {
      setInfo(await api.integrationStatus(sessionId));
      setError(null);
    } catch (e) {
      setError(parseError(String(e)).detail);
    }
  }, [sessionId]);

  useEffect(() => {
    if (!open) return;
    void refresh();
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, refresh, onClose]);

  if (!open) return null;

  const act = async (fn: () => Promise<api.IntegrationInfo>) => {
    setBusy(true);
    setError(null);
    try {
      setInfo(await fn());
    } catch (e) {
      setError(parseError(String(e)).detail);
    } finally {
      setBusy(false);
    }
  };

  const chosen = shell === "auto" ? undefined : shell;

  return (
    <div className="modal-mask" onClick={onClose}>
      <div
        className="modal modal-sm integration-modal"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="modal-title">目录跟随集成（OSC 7）</div>

        <div className="integration-status">
          {info === null && !error && "查询中…"}
          {info !== null && (
            info.installed ? (
              <span className="integration-on">
                已安装：{info.shell} · {info.path}
              </span>
            ) : (
              <span>
                未安装（探测到 {info.shell} · {info.path}）
              </span>
            )
          )}
        </div>

        <label className="integration-row">
          Shell
          <select
            value={shell}
            disabled={busy}
            onChange={(e) => setShell(e.target.value)}
          >
            {SHELL_OPTIONS.map((o) => (
              <option key={o.value} value={o.value}>
                {o.label}
              </option>
            ))}
          </select>
        </label>

        <p className="integration-hint">
          向远端 rc 文件写入带标记的幂等钩子块（重复安装不会重复追加；可一键卸载）。
          安装后自动在当前终端 source 对应 rc 生效（终端未开则下次启动 shell 生效）；配合工具栏「跟随」开关，
          终端 <code>cd</code> 时文件面板自动跳转。
        </p>

        {error && <div className="file-error">{error}</div>}

        <div className="modal-actions">
          <button
            className="primary"
            disabled={busy}
            onClick={() =>
              void act(() => api.integrationInstall(sessionId, chosen))
            }
          >
            安装钩子
          </button>
          <button
            disabled={busy || !info?.installed}
            onClick={() =>
              void act(() => api.integrationUninstall(sessionId, chosen))
            }
          >
            卸载
          </button>
          <button disabled={busy} onClick={onClose}>
            关闭
          </button>
        </div>
      </div>
    </div>
  );
}
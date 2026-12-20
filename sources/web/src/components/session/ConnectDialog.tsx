// 连接向导（P1.2，PLAN §5 步骤 1.2）：主机/端口/用户/认证方式/密钥选择。
// 密码字段在 P1.3 接入 keyring（set_credential）后启用——当前禁用并提示。
import { useEffect, useState } from "react";
import type { AuthType, Session } from "../../ipc/client";
import { useSessions } from "../../stores/sessions";

export interface ConnectDialogProps {
  open: boolean;
  /** null = 新建；非 null = 编辑 */
  initial: Session | null;
  /** 新建时的默认分组（从分组右键"新建会话"进入） */
  defaultGroupId?: string | null;
  onClose: () => void;
}

interface FormState {
  name: string;
  groupId: string; // "" = 未分组
  host: string;
  port: string;
  userName: string;
  authType: AuthType;
  keyPath: string;
}

const emptyForm = (defaultGroupId?: string | null): FormState => ({
  name: "",
  groupId: defaultGroupId ?? "",
  host: "",
  port: "22",
  userName: "",
  authType: "password",
  keyPath: "",
});

const fromSession = (s: Session): FormState => ({
  name: s.name,
  groupId: s.groupId ?? "",
  host: s.host,
  port: String(s.port),
  userName: s.userName,
  authType: s.authType,
  keyPath: s.keyPath ?? "",
});

export default function ConnectDialog({
  open,
  initial,
  defaultGroupId,
  onClose,
}: ConnectDialogProps) {
  const groups = useSessions((s) => s.groups);
  const saveSession = useSessions((s) => s.saveSession);
  const [form, setForm] = useState<FormState>(emptyForm(defaultGroupId));
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);

  useEffect(() => {
    if (open) {
      setForm(initial ? fromSession(initial) : emptyForm(defaultGroupId));
      setErr(null);
    }
  }, [open, initial, defaultGroupId]);

  if (!open) return null;

  const set = <K extends keyof FormState>(k: K, v: FormState[K]) =>
    setForm((f) => ({ ...f, [k]: v }));

  const submit = async () => {
    if (!form.name.trim()) return setErr("请填写会话名称");
    if (!form.host.trim()) return setErr("请填写主机地址");
    if (!form.userName.trim()) return setErr("请填写用户名");
    const port = Number(form.port || 22);
    if (!Number.isInteger(port) || port < 1 || port > 65535)
      return setErr("端口须为 1–65535 的整数");
    if (form.authType === "key" && !form.keyPath.trim())
      return setErr("公钥认证需要填写私钥文件路径");

    setBusy(true);
    setErr(null);
    const ok = await saveSession({
      id: initial?.id ?? null,
      name: form.name.trim(),
      groupId: form.groupId || null,
      host: form.host.trim(),
      port,
      userName: form.userName.trim(),
      authType: form.authType,
      keyPath: form.authType === "key" ? form.keyPath.trim() : null,
      proxyJson: initial?.proxyJson ?? null,
    });
    setBusy(false);
    if (ok) onClose();
    else setErr("保存失败，详见状态栏错误信息");
  };

  return (
    <div className="modal-mask" onClick={onClose}>
      <div className="modal" onClick={(e) => e.stopPropagation()}>
        <div className="modal-title">
          {initial ? "编辑会话" : "新建连接"}
        </div>
        <div className="form-grid">
          <label>
            名称<span className="req">*</span>
            <input
              value={form.name}
              onChange={(e) => set("name", e.target.value)}
              placeholder="例如：生产机-01"
              autoFocus
            />
          </label>
          <label>
            分组
            <select
              value={form.groupId}
              onChange={(e) => set("groupId", e.target.value)}
            >
              <option value="">（未分组）</option>
              {groups.map((g) => (
                <option key={g.id} value={g.id}>
                  {g.name}
                </option>
              ))}
            </select>
          </label>
          <label>
            主机<span className="req">*</span>
            <input
              value={form.host}
              onChange={(e) => set("host", e.target.value)}
              placeholder="IP 或域名"
            />
          </label>
          <label>
            端口
            <input
              value={form.port}
              onChange={(e) => set("port", e.target.value)}
              inputMode="numeric"
            />
          </label>
          <label>
            用户名<span className="req">*</span>
            <input
              value={form.userName}
              onChange={(e) => set("userName", e.target.value)}
              placeholder="root"
            />
          </label>
          <label>
            认证方式
            <select
              value={form.authType}
              onChange={(e) => set("authType", e.target.value as AuthType)}
            >
              <option value="password">密码</option>
              <option value="key">公钥</option>
              <option value="keyboard_interactive">Keyboard Interactive</option>
            </select>
          </label>
          {form.authType === "key" && (
            <label>
              私钥文件<span className="req">*</span>
              <input
                value={form.keyPath}
                onChange={(e) => set("keyPath", e.target.value)}
                placeholder="~/.ssh/id_ed25519"
              />
            </label>
          )}
          <label className="span2">
            密码
            <input
              type="password"
              disabled
              placeholder="P1.3 接入系统钥匙串后启用（密码不落库）"
            />
          </label>
        </div>
        {err && <div className="form-err">{err}</div>}
        <div className="modal-actions">
          <button onClick={onClose} disabled={busy}>
            取消
          </button>
          <button className="primary" onClick={submit} disabled={busy}>
            {busy ? "保存中…" : "保存"}
          </button>
        </div>
      </div>
    </div>
  );
}
// 连接向导（P1.2/P1.3，PLAN §5 步骤 1.2/1.3）：主机/端口/用户/认证方式/密钥选择。
// P1.3：密码只进系统钥匙串（set_credential 一次性写入），绝不落库、绝不回显。
import { useEffect, useState } from "react";
import { hasCredential, setCredential, type AuthType, type Session } from "../../ipc/client";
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
  /** 仅存在于本次表单提交；编辑时永不回填（钥匙串密码不回显） */
  password: string;
}

const emptyForm = (defaultGroupId?: string | null): FormState => ({
  name: "",
  groupId: defaultGroupId ?? "",
  host: "",
  port: "22",
  userName: "",
  authType: "password",
  keyPath: "",
  password: "",
});

const fromSession = (s: Session): FormState => ({
  name: s.name,
  groupId: s.groupId ?? "",
  host: s.host,
  port: String(s.port),
  userName: s.userName,
  authType: s.authType,
  keyPath: s.keyPath ?? "",
  password: "",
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
  /** 编辑已有会话时：钥匙串里是否已存密码（仅存在性，不回显内容） */
  const [hasPwd, setHasPwd] = useState(false);

  useEffect(() => {
    if (open) {
      setForm(initial ? fromSession(initial) : emptyForm(defaultGroupId));
      setErr(null);
      setHasPwd(false);
      if (initial) {
        hasCredential(initial.id)
          .then(setHasPwd)
          .catch(() => setHasPwd(false));
      }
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
    const saved = await saveSession({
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
    if (!saved) {
      setBusy(false);
      setErr("保存失败，详见状态栏错误信息");
      return;
    }
    // P1.3：密码只进钥匙串。留空 = 保留已存密码（编辑时）；新建时留空则无密码。
    if (form.password && form.authType !== "key") {
      try {
        await setCredential(saved.id, form.password);
      } catch (e) {
        setBusy(false);
        setErr(`会话已保存，但密码写入钥匙串失败：${String(e)}`);
        return;
      }
    }
    setBusy(false);
    onClose();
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
          {form.authType !== "key" && (
            <label className="span2">
              密码
              <input
                type="password"
                value={form.password}
                onChange={(e) => set("password", e.target.value)}
                placeholder={
                  hasPwd
                    ? "已存密码（留空保持不变；输入新密码则覆盖）"
                    : "只存系统钥匙串，不落库、不回显"
                }
                autoComplete="new-password"
              />
            </label>
          )}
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
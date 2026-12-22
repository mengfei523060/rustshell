// 连接向导（P1.2/P1.3/P1.4/P6.1，PLAN §5 步骤 1.2/1.3/1.4 + §3.9 代理）：
// 主机/端口/用户/认证方式/密钥选择 + 代理（SOCKS5/HTTP CONNECT）。
// P1.3：密码只进系统钥匙串（set_credential 一次性写入），绝不落库、绝不回显。
// P6.1：代理配置 JSON 落库（proxy_json）；代理密码只进钥匙串（`{id}:proxy`），绝不回显。
// P1.4：「测试连接」探测（含首连指纹确认框）；「保存并连接」直连并打开终端标签。
import { useEffect, useState } from "react";
import {
  connectSession,
  hasCredential,
  pendingHostKey,
  setCredential,
  setProxyCredential,
  clearProxyCredential,
  testConnection,
  sshAgentList,
  type AuthType,
  type Session,
  type TestResult,
  type AgentInfo,
} from "../../ipc/client";
import { errorSummary, parseError } from "../../lib/errors";
import { useSessions } from "../../stores/sessions";
import { useTerminals } from "../../stores/terminals";
import { HostKeyConfirmDialog, type HostKeyPrompt } from "./HostKeyConfirmDialog";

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
  // ---- P6.1 代理（PLAN §3.9）----
  proxyEnabled: boolean;
  proxyKind: "socks5" | "http";
  proxyHost: string;
  proxyPort: string;
  /** 代理用户名（可空 = 无认证） */
  proxyUser: string;
  /** 代理密码：仅存在于本次表单提交，永不回填 */
  proxyPass: string;
  /** 兼容模式（PLAN §299）：老服务器追加 SHA1 kex/CBC/DSA 等遗留算法 */
  insecureCompat: boolean;
  /** v4：SSH agent 认证 socket 路径（authType=agent 时必填） */
  agentSocket: string;
  /** v4：选定签名密钥 SHA256 指纹（空 = agent 首把） */
  agentFingerprint: string;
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
  proxyEnabled: false,
  proxyKind: "socks5",
  proxyHost: "",
  proxyPort: "1080",
  proxyUser: "",
  proxyPass: "",
  insecureCompat: false,
  agentSocket: "",
  agentFingerprint: "",
});

/** 解析会话 proxy_json 到表单（编辑回填；损坏 JSON 静默忽略） */
type ProxyForm = Pick<
  FormState,
  "proxyEnabled" | "proxyKind" | "proxyHost" | "proxyPort" | "proxyUser"
>;
const NO_PROXY: ProxyForm = {
  proxyEnabled: false,
  proxyKind: "socks5",
  proxyHost: "",
  proxyPort: "1080",
  proxyUser: "",
};
const parseProxyJson = (json: string | null): ProxyForm => {
  if (!json) return NO_PROXY;
  try {
    const p = JSON.parse(json) as {
      kind?: string;
      host?: string;
      port?: number;
      username?: string;
    };
    if (!p.host) return NO_PROXY;
    return {
      proxyEnabled: true,
      proxyKind: p.kind === "http" ? "http" : "socks5",
      proxyHost: p.host,
      proxyPort: String(p.port ?? 1080),
      proxyUser: p.username ?? "",
    };
  } catch {
    return NO_PROXY;
  }
};

/** 表单 → proxy_json（禁用/未填返回 null = 不用代理） */
const buildProxyJson = (f: FormState): string | null => {
  if (!f.proxyEnabled || !f.proxyHost.trim()) return null;
  const port = Number(f.proxyPort || 1080);
  if (!Number.isInteger(port) || port < 1 || port > 65535) return null;
  const cfg: Record<string, unknown> = {
    kind: f.proxyKind,
    host: f.proxyHost.trim(),
    port,
  };
  if (f.proxyUser.trim()) cfg.username = f.proxyUser.trim();
  return JSON.stringify(cfg);
};

const fromSession = (s: Session): FormState => ({
  name: s.name,
  groupId: s.groupId ?? "",
  host: s.host,
  port: String(s.port),
  userName: s.userName,
  authType: s.authType,
  keyPath: s.keyPath ?? "",
  password: "",
  insecureCompat: s.insecureCompat,
  agentSocket: s.agentSocket ?? "",
  agentFingerprint: s.agentFingerprint ?? "",
  ...parseProxyJson(s.proxyJson),
  proxyPass: "",
});

/** 测试结果展示状态 */
type TestView =
  | { kind: "idle" }
  | { kind: "busy" }
  | { kind: "ok"; latencyMs: number }
  | { kind: "fail"; message: string };

export default function ConnectDialog({
  open,
  initial,
  defaultGroupId,
  onClose,
}: ConnectDialogProps) {
  const groups = useSessions((s) => s.groups);
  const saveSession = useSessions((s) => s.saveSession);
  const openTab = useTerminals((s) => s.openTab);
  const [form, setForm] = useState<FormState>(emptyForm(defaultGroupId));
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  /** 编辑已有会话时：钥匙串里是否已存密码（仅存在性，不回显内容） */
  const [hasPwd, setHasPwd] = useState(false);
  // ---- P1.4：测试连接 / 指纹确认 / 保存并连接 ----
  const [testView, setTestView] = useState<TestView>({ kind: "idle" });
  const [hostKeyPrompt, setHostKeyPrompt] = useState<HostKeyPrompt | null>(null);
  /** 指纹确认后要恢复的动作（重新测试 or 保存并连接） */
  const [resumeAfterConfirm, setResumeAfterConfirm] = useState<
    "test" | "saveAndConnect" | null
  >(null);
  /** 保存并连接流程中已保存的会话（指纹确认后直接重连用） */
  const [pendingConnect, setPendingConnect] = useState<Session | null>(null);
  /** agent 认证选择器数据：null = 未加载；[] = 无可达 agent */
  const [agents, setAgents] = useState<AgentInfo[] | null>(null);

  /** 枚举可达 SSH agent（打开对话框且选 agent 认证时加载） */
  const loadAgents = async () => {
    try {
      setAgents(await sshAgentList());
    } catch (e) {
      setAgents([]);
      setErr(errorSummary(String(e)));
    }
  };

  // v4：选 agent 认证且未加载过时拉取 agent 列表
  useEffect(() => {
    if (open && form.authType === "agent" && agents === null) void loadAgents();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, form.authType]);

  /** 签名密钥候选：仅选定 socket 的密钥；未选 socket 时列全部 */
  const visibleAgents = form.agentSocket.trim()
    ? (agents ?? []).filter((a) => a.socket === form.agentSocket.trim())
    : (agents ?? []);

  useEffect(() => {
    if (open) {
      setForm(initial ? fromSession(initial) : emptyForm(defaultGroupId));
      setErr(null);
      setHasPwd(false);
      setTestView({ kind: "idle" });
      setHostKeyPrompt(null);
      setPendingConnect(null);
      setResumeAfterConfirm(null);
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

  /** 校验表单（必填项）；ok=false 带错误文案，ok=true 带端口 */
  const validate = (): { ok: true; port: number } | { ok: false; error: string } => {
    if (!form.name.trim()) return { ok: false, error: "请填写会话名称" };
    if (!form.host.trim()) return { ok: false, error: "请填写主机地址" };
    if (!form.userName.trim()) return { ok: false, error: "请填写用户名" };
    const port = Number(form.port || 22);
    if (!Number.isInteger(port) || port < 1 || port > 65535)
      return { ok: false, error: "端口须为 1–65535 的整数" };
    if (form.authType === "key" && !form.keyPath.trim())
      return { ok: false, error: "公钥认证需要填写私钥文件路径" };
    if (form.authType === "agent" && !form.agentSocket.trim())
      return { ok: false, error: "SSH agent 认证需要选择 agent socket" };
    // P6.1 代理校验（启用时必填项）
    if (form.proxyEnabled) {
      if (!form.proxyHost.trim()) return { ok: false, error: "请填写代理主机地址" };
      const pport = Number(form.proxyPort || 0);
      if (!Number.isInteger(pport) || pport < 1 || pport > 65535)
        return { ok: false, error: "代理端口须为 1–65535 的整数" };
    }
    return { ok: true, port };
  };

  /** 组装探测草稿：已保存会话传 sessionId（密码/代理密码走钥匙串）；新会话传字段+一次性密码 */
  const testDraft = () => ({
    sessionId: initial?.id ?? null,
    host: form.host.trim(),
    port: Number(form.port || 22),
    userName: form.userName.trim(),
    authType: form.authType,
    keyPath: form.authType === "key" ? form.keyPath.trim() : null,
    password: form.password || null,
    proxyJson: buildProxyJson(form),
    proxyPassword: form.proxyPass || null,
    insecureCompat: form.insecureCompat,
    agentSocket: form.authType === "agent" ? form.agentSocket.trim() : null,
    agentFingerprint:
      form.authType === "agent" && form.agentFingerprint.trim()
        ? form.agentFingerprint.trim()
        : null,
  });

  /** 展示测试结果；首连 pending → 弹指纹确认框 */
  const showTestResult = async (r: TestResult) => {
    if (r.ok) {
      setTestView({ kind: "ok", latencyMs: r.latencyMs });
      return;
    }
    if (r.hostKey.pending && r.hostKey.fingerprint && r.hostKey.algorithm) {
      setTestView({ kind: "idle" });
      setHostKeyPrompt({
        host: form.host.trim(),
        port: Number(form.port || 22),
        fingerprint: r.hostKey.fingerprint,
        algorithm: r.hostKey.algorithm,
      });
      return;
    }
    setTestView({ kind: "fail", message: r.error ?? "未知错误" });
  };

  const runTest = async () => {
    const v = validate();
    if (!v.ok) return setErr(v.error);
    setErr(null);
    setTestView({ kind: "busy" });
    try {
      const r = await testConnection(testDraft());
      await showTestResult(r);
    } catch (e) {
      setTestView({ kind: "fail", message: String(e) });
    }
  };

  /** 保存会话 + 凭据（返回 saved session 或 null） */
  const persist = async (): Promise<Session | null> => {
    const v = validate();
    if (!v.ok) {
      setErr(v.error);
      return null;
    }
    const port = v.port;
    setErr(null);
    const proxyJson = buildProxyJson(form);
    const saved = await saveSession({
      id: initial?.id ?? null,
      name: form.name.trim(),
      groupId: form.groupId || null,
      host: form.host.trim(),
      port,
      userName: form.userName.trim(),
      authType: form.authType,
      keyPath: form.authType === "key" ? form.keyPath.trim() : null,
      proxyJson,
      insecureCompat: form.insecureCompat,
      agentSocket: form.authType === "agent" ? form.agentSocket.trim() : null,
      agentFingerprint:
        form.authType === "agent" && form.agentFingerprint.trim()
          ? form.agentFingerprint.trim()
          : null,
    });
    if (!saved) {
      setErr("保存失败，详见状态栏错误信息");
      return null;
    }
    // P1.3：密码只进钥匙串。留空 = 保留已存密码（编辑时）；新建时留空则无密码。
    if (form.password && form.authType !== "key" && form.authType !== "agent") {
      try {
        await setCredential(saved.id, form.password);
      } catch (e) {
        setErr(`会话已保存，但密码写入钥匙串失败：${String(e)}`);
        return null;
      }
    }
    // P6.1：代理密码只进钥匙串（`{id}:proxy`）。
    // 填了新密码 → 覆盖；启用代理但留空 → 保留已存；关闭代理 → 清理旧条目。
    try {
      if (form.proxyEnabled && form.proxyUser.trim()) {
        if (form.proxyPass) await setProxyCredential(saved.id, form.proxyPass);
      } else if (!proxyJson) {
        await clearProxyCredential(saved.id);
      }
    } catch (e) {
      setErr(`会话已保存，但代理密码写入钥匙串失败：${String(e)}`);
      return null;
    }
    return saved;
  };

  const submit = async () => {
    setBusy(true);
    const saved = await persist();
    setBusy(false);
    if (saved) onClose();
  };

  /** 保存并连接（P1.4）：保存 → connect →（首连指纹确认 → 重试）→ 打开终端标签 */
  const saveAndConnect = async () => {
    setBusy(true);
    const saved = await persist();
    if (!saved) {
      setBusy(false);
      return;
    }
    try {
      await connectSession(saved.id);
      openTab(saved.id, saved.name);
      onClose();
    } catch (e) {
      const msg = String(e);
      const info = parseError(msg);
      if (info.code === "HOSTKEY_PENDING") {
        // 首连待确认：取暂存指纹 → 弹确认框 → 用户确认后重试
        const hk = await pendingHostKey(saved.host, saved.port);
        setBusy(false);
        if (hk?.pending && hk.fingerprint && hk.algorithm) {
          setPendingConnect(saved);
          setResumeAfterConfirm("saveAndConnect");
          setHostKeyPrompt({
            host: saved.host,
            port: saved.port,
            fingerprint: hk.fingerprint,
            algorithm: hk.algorithm,
          });
        } else {
          setErr(msg);
        }
        return;
      }
      setBusy(false);
      setErr(msg);
    }
  };

  /** 指纹确认框确认后的恢复动作 */
  const onHostKeyConfirmed = async () => {
    const action = resumeAfterConfirm;
    setResumeAfterConfirm(null);
    if (action === "test") {
      await runTest();
    } else if (action === "saveAndConnect") {
      const sess = pendingConnect;
      if (!sess) {
        setErr("会话状态丢失，请重新保存并连接");
        return;
      }
      setBusy(true);
      try {
        await connectSession(sess.id);
        openTab(sess.id, sess.name);
        setPendingConnect(null);
        onClose();
      } catch (e) {
        setErr(String(e));
      } finally {
        setBusy(false);
      }
    }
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
              <option value="agent">SSH Agent</option>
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
          {form.authType === "agent" && (
            <div className="span2 agent-picker">
              <div className="row">
                <label>
                  agent socket<span className="req">*</span>
                  <select
                    value={form.agentSocket}
                    onChange={(e) => set("agentSocket", e.target.value)}
                  >
                    <option value="">（自动发现）</option>
                    {(agents ?? []).map((a) => (
                      <option key={a.socket} value={a.socket}>
                        {a.socket}（{a.source}）
                      </option>
                    ))}
                  </select>
                </label>
                <button type="button" className="ghost" onClick={() => void loadAgents()}>
                  刷新
                </button>
              </div>
              <label>
                签名密钥
                <select
                  value={form.agentFingerprint}
                  onChange={(e) => set("agentFingerprint", e.target.value)}
                >
                  <option value="">（首把）</option>
                  {visibleAgents.flatMap((a) =>
                    a.keys.map((k) => (
                      <option key={`${a.socket}|${k.fingerprint}`} value={k.fingerprint}>
                        {k.fingerprint} {k.comment}
                        {k.certificate ? "（证书）" : ""}
                      </option>
                    )),
                  )}
                </select>
              </label>
              {agents !== null && agents.length === 0 && (
                <p className="hint">
                  未发现可达 agent：需 ssh-agent 已启动（ssh-add），或 gpg-agent 开启
                  enable-ssh-support。
                </p>
              )}
            </div>
          )}
          {form.authType !== "key" && form.authType !== "agent" && (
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
          {/* P6.1 代理（PLAN §3.9）：配置 JSON 落库，密码只进钥匙串 */}
          <label className="span2 proxy-toggle">
            <input
              type="checkbox"
              checked={form.proxyEnabled}
              onChange={(e) => set("proxyEnabled", e.target.checked)}
            />
            使用代理（SOCKS5 / HTTP CONNECT）
          </label>
          {form.proxyEnabled && (
            <>
              <label>
                代理类型
                <select
                  value={form.proxyKind}
                  onChange={(e) =>
                    set("proxyKind", e.target.value as "socks5" | "http")
                  }
                >
                  <option value="socks5">SOCKS5</option>
                  <option value="http">HTTP CONNECT</option>
                </select>
              </label>
              <label>
                代理端口
                <input
                  value={form.proxyPort}
                  onChange={(e) => set("proxyPort", e.target.value)}
                  inputMode="numeric"
                  placeholder={form.proxyKind === "http" ? "3128" : "1080"}
                />
              </label>
              <label className="span2">
                代理主机<span className="req">*</span>
                <input
                  value={form.proxyHost}
                  onChange={(e) => set("proxyHost", e.target.value)}
                  placeholder="如 127.0.0.1（本地代理）或代理服务器地址"
                />
              </label>
              <label>
                代理用户名
                <input
                  value={form.proxyUser}
                  onChange={(e) => set("proxyUser", e.target.value)}
                  placeholder="（可空 = 无认证）"
                />
              </label>
              <label>
                代理密码
                <input
                  type="password"
                  value={form.proxyPass}
                  onChange={(e) => set("proxyPass", e.target.value)}
                  placeholder={
                    initial?.proxyJson
                      ? "已存代理密码（留空保持不变）"
                      : "只存系统钥匙串，不落库、不回显"
                  }
                  autoComplete="new-password"
                />
              </label>
            </>
          )}
          {/* PLAN §299 兼容模式：老服务器（CentOS 7 时代）算法协商失败时开启 */}
          <label className="span2 proxy-toggle">
            <input
              type="checkbox"
              checked={form.insecureCompat}
              onChange={(e) => set("insecureCompat", e.target.checked)}
            />
            兼容模式（老服务器：追加 SHA1/CBC/DSA 等遗留算法）
          </label>
        </div>
        {err && <div className="form-err">{err}</div>}
        {testView.kind === "ok" && (
          <div className="form-ok">连接成功（{testView.latencyMs} ms）</div>
        )}
        {testView.kind === "fail" && (
          <div className={`form-err${parseError(testView.message).severity === "security" ? " security" : ""}`}>
            <strong>{parseError(testView.message).title}</strong>
            <span className="form-err-detail">{testView.message}</span>
            <div className="form-err-hint">{parseError(testView.message).hint}</div>
          </div>
        )}
        <div className="modal-actions">
          <button onClick={onClose} disabled={busy}>
            取消
          </button>
          <button
            onClick={runTest}
            disabled={busy || testView.kind === "busy"}
          >
            {testView.kind === "busy" ? "测试中…" : "测试连接"}
          </button>
          <button onClick={submit} disabled={busy}>
            {busy ? "保存中…" : "保存"}
          </button>
          <button className="primary" onClick={saveAndConnect} disabled={busy}>
            {busy ? "连接中…" : "保存并连接"}
          </button>
        </div>
      </div>
      {hostKeyPrompt && (
        <HostKeyConfirmDialog
          prompt={hostKeyPrompt}
          onConfirmed={onHostKeyConfirmed}
          onClose={() => {
            setHostKeyPrompt(null);
            setResumeAfterConfirm(null);
          }}
        />
      )}
    </div>
  );
}

// 会话树（P1.2，PLAN §5 步骤 1.2）：树/文件夹分组、右键 CRUD、拖拽排序。
// 交互约定：
// - 双击会话 = 打开终端标签（P1.6）；双击分组 = 折叠/展开
// - 右键：空白处（新建会话/新建分组）、分组（新建会话/重命名/删除）、会话（打开终端/编辑/删除）
// - 拖拽：会话 → 分组头（移入分组）；会话 → 会话（排序 + 移入目标分组）；分组 → 分组（排序）
// - 注意：WKWebView 不支持 window.prompt，重命名用内联模态框
import { useEffect, useRef, useState } from "react";
import type { Session } from "../../ipc/client";
import { useSessions } from "../../stores/sessions";
import { useTerminals } from "../../stores/terminals";
import { usePing } from "../../stores/ping";
import ConnectDialog from "./ConnectDialog";
import { TraceDialog } from "./TraceDialog";

type MenuTarget =
  | { kind: "blank" }
  | { kind: "group"; id: string }
  | { kind: "session"; id: string };

type DialogState =
  | { mode: "edit"; session: Session }
  | { mode: "create"; groupId: string | null }
  | { mode: "rename-group"; groupId: string; name: string }
  | null;

// P6.17 菜单栏「新建会话」事件名（App.tsx 将后端 tauri 事件转为此 DOM 事件）
const MENU_NEW_SESSION_EVENT = "rustshell-menu-new-session";

interface DragState {
  kind: "session" | "group";
  id: string;
}

const COLLAPSE_KEY = "rustshell.tree.collapsed";

function loadCollapsed(): Set<string> {
  try {
    return new Set(JSON.parse(localStorage.getItem(COLLAPSE_KEY) ?? "[]"));
  } catch {
    return new Set();
  }
}

export default function SessionTree() {
  const { sessions, groups, loading, error, load, removeSession, removeGroup, reorder, reorderGroups, saveSession, saveGroup } =
    useSessions();
  const openTab = useTerminals((s) => s.openTab);
  const pings = usePing((s) => s.pings);
  const pingNow = usePing((s) => s.now); // 2s 心跳：驱动「断线」时效判定重渲染
  const [menu, setMenu] = useState<{ x: number; y: number; target: MenuTarget } | null>(null);
  const [dialog, setDialog] = useState<DialogState>(null);
  const [traceFor, setTraceFor] = useState<Session | null>(null); // P3.6 路由追踪目标
  const [collapsed, setCollapsed] = useState<Set<string>>(loadCollapsed);
  const [dropHint, setDropHint] = useState<string | null>(null); // 高亮目标行 id
  const dragRef = useRef<DragState | null>(null);

  useEffect(() => {
    load();
  }, [load]);

  useEffect(() => {
    const close = () => setMenu(null);
    window.addEventListener("click", close);
    window.addEventListener("contextmenu", close, true); // 右键别处时先关旧菜单
    return () => {
      window.removeEventListener("click", close);
      window.removeEventListener("contextmenu", close, true);
    };
  }, []);

  // P6.17 菜单栏「文件 → 新建会话」→ 打开创建对话框
  useEffect(() => {
    const onCreate = () => setDialog({ mode: "create", groupId: null });
    window.addEventListener(MENU_NEW_SESSION_EVENT, onCreate);
    return () => window.removeEventListener(MENU_NEW_SESSION_EVENT, onCreate);
  }, []);

  const toggleCollapsed = (id: string) => {
    setCollapsed((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      localStorage.setItem(COLLAPSE_KEY, JSON.stringify([...next]));
      return next;
    });
  };

  const openMenu = (e: React.MouseEvent, target: MenuTarget) => {
    e.preventDefault();
    e.stopPropagation();
    setMenu({ x: e.clientX, y: e.clientY, target });
  };

  // 菜单项点击（区分具体项）

  const onMenuItem = async (action: string) => {
    if (!menu) return;
    const t = menu.target;
    setMenu(null);
    if (t.kind === "blank") {
      if (action === "new-session") setDialog({ mode: "create", groupId: null });
      else if (action === "new-group") startGroupRename(null);
      return;
    }
    if (t.kind === "group") {
      const g = groups.find((x) => x.id === t.id);
      if (!g) return;
      if (action === "new-session") setDialog({ mode: "create", groupId: g.id });
      else if (action === "rename") setDialog({ mode: "rename-group", groupId: g.id, name: g.name });
      else if (action === "delete") {
        if (window.confirm(`删除分组「${g.name}」？其下会话将保留（移入未分组）。`)) {
          await removeGroup(g.id);
        }
      }
      return;
    }
    if (t.kind === "session") {
      const s = sessions.find((x) => x.id === t.id);
      if (!s) return;
      if (action === "open-terminal") openTab(s.id, s.name);
      else if (action === "edit") setDialog({ mode: "edit", session: s });
      else if (action === "traceroute") setTraceFor(s); // P3.6 路由追踪
      else if (action === "delete") {
        if (window.confirm(`删除会话「${s.name}」？（钥匙串条目 P1.3 起同步清理）`)) {
          await removeSession(s.id);
        }
      }
    }
  };

  const startGroupRename = async (existing: { id: string; name: string } | null) => {
    if (existing) {
      setDialog({ mode: "rename-group", groupId: existing.id, name: existing.name });
      return;
    }
    // 新建分组：直接用"新建分组"占位名创建，再弹重命名
    const g = await saveGroup(null, "新建分组");
    if (g) setDialog({ mode: "rename-group", groupId: g.id, name: g.name });
  };

  // ---- 拖拽 ----

  const onDragStart = (e: React.DragEvent, kind: "session" | "group", id: string) => {
    dragRef.current = { kind, id };
    e.dataTransfer.effectAllowed = "move";
    e.dataTransfer.setData("text/plain", id);
  };

  const onDragEnd = () => {
    dragRef.current = null;
    setDropHint(null);
  };

  const allowDrop = (e: React.DragEvent, hintId: string | null) => {
    if (!dragRef.current) return;
    e.preventDefault();
    e.dataTransfer.dropEffect = "move";
    setDropHint(hintId);
  };

  const dropOnGroup = async (e: React.DragEvent, groupId: string) => {
    e.preventDefault();
    e.stopPropagation();
    const d = dragRef.current;
    setDropHint(null);
    dragRef.current = null;
    if (!d) return;
    if (d.kind === "session") {
      const s = sessions.find((x) => x.id === d.id);
      if (!s || s.groupId === groupId) return;
      await saveSession({
        id: s.id,
        name: s.name,
        groupId,
        host: s.host,
        port: s.port,
        userName: s.userName,
        authType: s.authType,
        keyPath: s.keyPath,
        proxyJson: s.proxyJson,
      });
    } else if (d.kind === "group" && d.id !== groupId) {
      const ids = groups.map((g) => g.id).filter((id) => id !== d.id);
      const idx = ids.indexOf(groupId);
      ids.splice(idx < 0 ? ids.length : idx, 0, d.id);
      await reorderGroups(ids);
    }
  };

  const dropOnSession = async (e: React.DragEvent, targetId: string) => {
    e.preventDefault();
    e.stopPropagation();
    const d = dragRef.current;
    setDropHint(null);
    dragRef.current = null;
    if (!d || d.kind !== "session" || d.id === targetId) return;
    const dragged = sessions.find((x) => x.id === d.id);
    const target = sessions.find((x) => x.id === targetId);
    if (!dragged || !target) return;

    // 跨组拖拽：先移动分组，再全局排序
    if (dragged.groupId !== target.groupId) {
      await saveSession({
        id: dragged.id,
        name: dragged.name,
        groupId: target.groupId,
        host: dragged.host,
        port: dragged.port,
        userName: dragged.userName,
        authType: dragged.authType,
        keyPath: dragged.keyPath,
        proxyJson: dragged.proxyJson,
      });
    }
    const ids = sessions.map((s) => s.id).filter((id) => id !== d.id);
    const idx = ids.indexOf(targetId);
    ids.splice(idx < 0 ? ids.length : idx, 0, d.id);
    await reorder(ids);
  };

  const dropOnUngrouped = async (e: React.DragEvent) => {
    e.preventDefault();
    setDropHint(null);
    const d = dragRef.current;
    setDropHint(null);
    dragRef.current = null;
    if (!d || d.kind !== "session") return;
    const s = sessions.find((x) => x.id === d.id);
    if (!s || s.groupId === null) return;
    await saveSession({
      id: s.id,
      name: s.name,
      groupId: null,
      host: s.host,
      port: s.port,
      userName: s.userName,
      authType: s.authType,
      keyPath: s.keyPath,
      proxyJson: s.proxyJson,
    });
  };

  // ---- 渲染 ----

  const grouped = groups.map((g) => ({
    group: g,
    items: sessions.filter((s) => s.groupId === g.id),
  }));
  const ungrouped = sessions.filter((s) => s.groupId === null);

  const renderSession = (s: Session) => {
    const ping = pings[s.id];
    // RTT 徽标（PLAN §3.5）：超时/丢包红色告警，正常按延迟分档着色
    let badge: { text: string; cls: string; title: string } | null = null;
    if (ping) {
      const stale = pingNow - ping.updatedAt > 10_000; // 10s 无事件 → 断线告警（M3）
      if (stale) {
        badge = { text: "断线", cls: "mon-danger", title: "超过 10 秒未收到 ping 响应" };
      } else if (ping.rttMs === null) {
        badge = { text: "超时", cls: "mon-danger", title: "最近一包超时" };
      } else {
        const ms = Math.round(ping.rttMs);
        const cls = ms < 100 ? "mon-ok" : ms < 300 ? "mon-warn" : "mon-danger";
        const loss = ping.loss && ping.loss > 0 ? ` · 丢包${Math.round(ping.loss)}%` : "";
        badge = { text: `${ms}ms${loss}`, cls, title: `RTT ${ms}ms · 丢包率 ${ping.loss ?? 0}%` };
      }
    }
    return (
      <div
        key={s.id}
        className={`tree-item${dropHint === s.id ? " drop-hint" : ""}`}
        draggable
        onDragStart={(e) => onDragStart(e, "session", s.id)}
        onDragEnd={onDragEnd}
        onDragOver={(e) => allowDrop(e, s.id)}
        onDrop={(e) => dropOnSession(e, s.id)}
        onDoubleClick={() => openTab(s.id, s.name)}
        onContextMenu={(e) => openMenu(e, { kind: "session", id: s.id })}
        title={`${s.userName}@${s.host}:${s.port}`}
      >
        <span className="tree-icon">🖥</span>
        <span className="tree-label">{s.name}</span>
        {badge && (
          <span className={`tree-rtt ${badge.cls}`} title={badge.title}>
            {badge.text}
          </span>
        )}
      </div>
    );
  };

  return (
    <div
      className="tree-root"
      onContextMenu={(e) => openMenu(e, { kind: "blank" })}
      onDragOver={(e) => {
        if (dragRef.current?.kind === "session") e.preventDefault();
      }}
      onDrop={dropOnUngrouped}
    >
      <div className="tree-toolbar">
        <button title="新建会话" onClick={() => setDialog({ mode: "create", groupId: null })}>
          ＋会话
        </button>
        <button title="新建分组" onClick={() => startGroupRename(null)}>
          ＋分组
        </button>
        {loading && <span className="tree-loading">载入中…</span>}
        {error && <span className="tree-error" title={error}>⚠ 存储错误</span>}
      </div>

      {grouped.map(({ group, items }) => (
        <div key={group.id} className="tree-group">
          <div
            className={`tree-group-header${dropHint === group.id ? " drop-hint" : ""}`}
            draggable
            onDragStart={(e) => onDragStart(e, "group", group.id)}
            onDragEnd={onDragEnd}
            onDragOver={(e) => allowDrop(e, group.id)}
            onDrop={(e) => dropOnGroup(e, group.id)}
            onDoubleClick={() => toggleCollapsed(group.id)}
            onContextMenu={(e) => openMenu(e, { kind: "group", id: group.id })}
          >
            <span className="tree-chevron">{collapsed.has(group.id) ? "▸" : "▾"}</span>
            <span className="tree-icon">🗂</span>
            <span className="tree-label">{group.name}</span>
            <span className="tree-count">{items.length}</span>
          </div>
          {!collapsed.has(group.id) && (
            <div
              className="tree-children"
              onDragOver={(e) => allowDrop(e, group.id)}
              onDrop={(e) => dropOnGroup(e, group.id)}
            >
              {items.length === 0 && <div className="tree-empty">（拖会话到这里）</div>}
              {items.map(renderSession)}
            </div>
          )}
        </div>
      ))}

      <div
        className={`tree-ungrouped${dropHint === "__ungrouped__" ? " drop-hint" : ""}`}
        onDragOver={(e) => allowDrop(e, "__ungrouped__")}
        onDrop={dropOnUngrouped}
      >
        {groups.length > 0 && <div className="tree-group-header static">未分组</div>}
        {ungrouped.map(renderSession)}
      </div>

      {grouped.length === 0 && ungrouped.length === 0 && !loading && (
        <div className="tree-placeholder">
          暂无会话
          <br />
          点击右上角「＋会话」或右键空白处新建
        </div>
      )}

      {/* 右键菜单 */}
      {menu && (
        <div
          className="ctx-menu"
          style={{ left: menu.x, top: menu.y }}
          onClick={(e) => e.stopPropagation()}
        >
          {menu.target.kind === "blank" && (
            <>
              <div className="ctx-item" onClick={() => onMenuItem("new-session")}>
                新建会话
              </div>
              <div className="ctx-item" onClick={() => onMenuItem("new-group")}>
                新建分组
              </div>
            </>
          )}
          {menu.target.kind === "group" && (
            <>
              <div className="ctx-item" onClick={() => onMenuItem("new-session")}>
                在此新建会话
              </div>
              <div className="ctx-item" onClick={() => onMenuItem("rename")}>
                重命名分组…
              </div>
              <div className="ctx-item danger" onClick={() => onMenuItem("delete")}>
                删除分组
              </div>
            </>
          )}
          {menu.target.kind === "session" && (
            <>
              <div className="ctx-item" onClick={() => onMenuItem("open-terminal")}>
                打开终端
              </div>
              <div className="ctx-item" onClick={() => onMenuItem("traceroute")}>
                路由追踪
              </div>
              <div className="ctx-item" onClick={() => onMenuItem("edit")}>
                编辑…
              </div>
              <div className="ctx-item danger" onClick={() => onMenuItem("delete")}>
                删除会话
              </div>
            </>
          )}
        </div>
      )}

      {/* 编辑/新建会话 */}
      <ConnectDialog
        open={dialog?.mode === "edit" || dialog?.mode === "create"}
        initial={dialog?.mode === "edit" ? dialog.session : null}
        defaultGroupId={dialog?.mode === "create" ? dialog.groupId : null}
        onClose={() => setDialog(null)}
      />

      {/* 路由追踪（P3.6） */}
      <TraceDialog
        open={traceFor !== null}
        host={traceFor?.host ?? ""}
        onClose={() => setTraceFor(null)}
      />

      {/* 重命名分组（WKWebView 无 window.prompt，内联模态） */}
      {dialog?.mode === "rename-group" && (
        <RenameGroupDialog
          initialName={dialog.name}
          onCancel={() => setDialog(null)}
          onSubmit={async (name) => {
            const g = await saveGroup(dialog.groupId, name);
            setDialog(null);
            return g !== null;
          }}
        />
      )}
    </div>
  );
}

function RenameGroupDialog({
  initialName,
  onCancel,
  onSubmit,
}: {
  initialName: string;
  onCancel: () => void;
  onSubmit: (name: string) => Promise<boolean>;
}) {
  const [name, setName] = useState(initialName);
  const [busy, setBusy] = useState(false);

  const submit = async () => {
    if (!name.trim()) return;
    setBusy(true);
    await onSubmit(name.trim());
    setBusy(false);
  };

  return (
    <div className="modal-mask" onClick={onCancel}>
      <div className="modal modal-sm" onClick={(e) => e.stopPropagation()}>
        <div className="modal-title">重命名分组</div>
        <input
          className="rename-input"
          value={name}
          onChange={(e) => setName(e.target.value)}
          onKeyDown={(e) => e.key === "Enter" && submit()}
          autoFocus
        />
        <div className="modal-actions">
          <button onClick={onCancel} disabled={busy}>
            取消
          </button>
          <button className="primary" onClick={submit} disabled={busy || !name.trim()}>
            确定
          </button>
        </div>
      </div>
    </div>
  );
}

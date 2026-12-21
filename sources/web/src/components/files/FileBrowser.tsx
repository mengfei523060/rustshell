// 文件面板（P2.2/P2.3，PLAN §2.5/§5）：路径面包屑 + 目录表格 + 排序 + 右键菜单
// （下载/重命名/删除）+ 新建文件夹 + 上传按钮 + 拖拽上传。数据连接由
// stores/files.bind 建立（懒）。P2.4 目录缓存、P2.5 OSC 7 联动在此追加。
import { useEffect, useMemo, useRef, useState } from "react";
import { open as dialogOpen } from "@tauri-apps/plugin-dialog";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { connStateText, type FileEntry } from "../../ipc/client";
import * as api from "../../ipc/client";
import {
  sortEntries,
  useFiles,
  type SortKey,
} from "../../stores/files";
import { useTransfers } from "../../stores/transfers";
import IntegrationDialog from "./IntegrationDialog";

/** 权限位 → rwxrwxrwx 字符串（低 9 位）。 */
export function formatPerms(p: number | null): string {
  if (p === null) return "—";
  const bits = "rwxrwxrwx";
  let out = "";
  for (let i = 0; i < 9; i++) {
    out += p & (1 << (8 - i)) ? bits[i] : "-";
  }
  return out;
}

/** 字节数 → 人类可读（1024 进制；<1024 显示 B）。 */
export function formatSize(size: number | null, isDir: boolean): string {
  if (isDir) return "—";
  if (size === null) return "—";
  if (size < 1024) return `${size} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let v = size / 1024;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v.toFixed(v >= 100 ? 0 : 1)} ${units[i]}`;
}

/** Unix 秒 → 本地时间字符串（null 显示 —）。 */
export function formatTime(ts: number | null): string {
  if (ts === null || ts <= 0) return "—";
  const d = new Date(ts * 1000);
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(
    d.getHours(),
  )}:${pad(d.getMinutes())}`;
}

interface CtxMenu {
  x: number;
  y: number;
  entry: FileEntry;
}

export default function FileBrowser() {
  const cwd = useFiles((s) => s.cwd);
  const entries = useFiles((s) => s.entries);
  const loading = useFiles((s) => s.loading);
  const error = useFiles((s) => s.error);
  const sortKey = useFiles((s) => s.sortKey);
  const sortAsc = useFiles((s) => s.sortAsc);
  const dataConn = useFiles((s) => s.dataConn);
  const history = useFiles((s) => s.history);
  const follow = useFiles((s) => s.follow);
  const setFollow = useFiles((s) => s.setFollow);
  const {
    loadDir,
    up,
    refresh,
    mkdir,
    remove,
    rename,
    setSort,
  } = useFiles();

  const [newName, setNewName] = useState("");
  const [integOpen, setIntegOpen] = useState(false);
  const [renaming, setRenaming] = useState<string | null>(null);
  const [renameValue, setRenameValue] = useState("");
  const [ctx, setCtx] = useState<CtxMenu | null>(null);
  const renameInput = useRef<HTMLInputElement>(null);
  const sessionId = useFiles((s) => s.sessionId);
  const download = useTransfers((s) => s.download);
  const upload = useTransfers((s) => s.upload);
  const [dragging, setDragging] = useState(false);
  // m06775：显示隐藏文件开关（点开头），持久化到 localStorage。
  const [showHidden, setShowHidden] = useState<boolean>(
    () => localStorage.getItem("rustshell.filepanel.showHidden") === "1",
  );
  const toggleShowHidden = () => {
    const next = !showHidden;
    setShowHidden(next);
    localStorage.setItem("rustshell.filepanel.showHidden", next ? "1" : "0");
  };
  // cwd 快照（拖拽回调闭包用；避免每次换目录重注册 webview 监听）
  const cwdRef = useRef(cwd);
  cwdRef.current = cwd;

  const visibleEntries = useMemo(
    () =>
      showHidden ? entries : entries.filter((e) => !e.name.startsWith(".")),
    [entries, showHidden],
  );
  const sorted = useMemo(
    () => sortEntries(visibleEntries, sortKey, sortAsc),
    [visibleEntries, sortKey, sortAsc],
  );

  // 右键菜单：点击任意处关闭
  useEffect(() => {
    if (!ctx) return;
    const close = () => setCtx(null);
    window.addEventListener("click", close);
    return () => window.removeEventListener("click", close);
  }, [ctx]);

  // 内联重命名：进入编辑时聚焦
  useEffect(() => {
    if (renaming !== null) renameInput.current?.focus();
  }, [renaming]);

  const crumbs = useMemo(() => {
    if (!cwd) return [] as { name: string; path: string }[];
    const parts = cwd.split("/").filter(Boolean);
    const out: { name: string; path: string }[] = [];
    let acc = "";
    for (const p of parts) {
      acc += `/${p}`;
      out.push({ name: p, path: acc });
    }
    return out;
  }, [cwd]);

  const canUp = history.length > 1;

  const submitNew = () => {
    const name = newName.trim();
    if (!name) return;
    setNewName("");
    void mkdir(name);
  };

  const commitRename = (entry: FileEntry) => {
    const value = renameValue.trim();
    setRenaming(null);
    if (value && value !== entry.name) void rename(entry, value);
  };

  // 拖拽上传（P2.3）：Tauri webview 拖拽事件（webview 内 HTML5 dataTransfer 不可用）。
  // drop 的 paths 为本地绝对路径；目录由后端递归展开。
  useEffect(() => {
    if (!sessionId) return;
    let unlisten: (() => void) | null = null;
    let disposed = false;
    void getCurrentWebview()
      .onDragDropEvent((e) => {
        const p = e.payload;
        if (p.type === "enter") setDragging(true);
        else if (p.type === "leave") setDragging(false);
        else if (p.type === "drop") {
          setDragging(false);
          const dir = cwdRef.current;
          if (dir && p.paths.length > 0) {
            void upload(sessionId, p.paths, dir);
          }
        }
      })
      .then((f) => {
        if (disposed) f();
        else unlisten = f;
      });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [sessionId, upload]);

  /** 上传按钮：本地文件多选 → 入队到当前目录。 */
  const pickUpload = async () => {
    if (!sessionId || !cwd) return;
    try {
      const paths = await dialogOpen({ multiple: true, directory: false });
      const list = paths === null ? [] : Array.isArray(paths) ? paths : [paths];
      if (list.length > 0) void upload(sessionId, list, cwd);
    } catch {
      /* 用户取消/对话框错误：静默 */
    }
  };

  /** 右键下载：选本地目录 → 入队（目录递归展开由后端完成）。 */
  const pickDownload = async (entry: FileEntry) => {
    if (!sessionId) return;
    try {
      const dir = await dialogOpen({ directory: true });
      if (typeof dir === "string" && dir) void download(sessionId, entry.path, dir);
    } catch {
      /* 用户取消 */
    }
  };

  /** 右键打包下载（目录条目）：选本地目录 → 远端 tar.gz 流式打包入队（P5.2）。 */
  const pickPackDownload = async (entry: FileEntry) => {
    if (!sessionId || !entry.isDir) return;
    try {
      const dir = await dialogOpen({ directory: true });
      if (typeof dir === "string" && dir) void api.packDownload(sessionId, entry.path, dir);
    } catch {
      /* 用户取消 */
    }
  };

  /** 右键打包上传（目录条目）：选本地目录 → 打包解压到该远端目录（P5.2）。 */
  const pickPackUpload = async (entry: FileEntry) => {
    if (!sessionId || !entry.isDir) return;
    try {
      const dir = await dialogOpen({ directory: true });
      if (typeof dir === "string" && dir) void api.packUpload(sessionId, dir, entry.path);
    } catch {
      /* 用户取消 */
    }
  };

  return (
    <div className={`file-pane${dragging ? " drag-over" : ""}`}>
      {dragging && (
        <div className="drag-overlay">松开以上传到 {cwd ?? "…"}</div>
      )}
      <div className="file-toolbar">
        <button
          className="tool-btn"
          disabled={!canUp || loading}
          title="上级目录"
          onClick={() => void up()}
        >
          ↑
        </button>
        <nav className="crumbs" title={cwd ?? ""}>
          <span
            className="crumb"
            onClick={() => cwd && void loadDir("/")}
            role="link"
          >
            /
          </span>
          {crumbs.map((c) => (
            <span key={c.path} className="crumb">
              <span className="crumb-sep">/</span>
              <span
                className="crumb-item"
                role="link"
                onClick={() => void loadDir(c.path)}
              >
                {c.name}
              </span>
            </span>
          ))}
        </nav>
        <span className="grow" />
        {dataConn && dataConn !== "Ready" && (
          <span className="file-conn">数据连接：{connStateText(dataConn)}</span>
        )}
        <button
          className="tool-btn"
          onClick={toggleShowHidden}
          title="切换隐藏文件（点开头）的显示"
        >
          {showHidden ? "隐藏隐藏文件" : "显示隐藏文件"}
        </button>
        <input
          className="file-new"
          placeholder="新建文件夹…"
          value={newName}
          onChange={(e) => setNewName(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") submitNew();
            if (e.key === "Escape") setNewName("");
          }}
        />
        <button className="tool-btn" disabled={loading} onClick={submitNew}>
          新建
        </button>
        <button
          className="tool-btn"
          disabled={loading || !cwd}
          onClick={() => void pickUpload()}
          title="上传文件/文件夹到当前目录"
        >
          上传
        </button>
        <button className="tool-btn" disabled={loading} onClick={() => void refresh()} title="刷新（强制失效目录缓存）">
          ⟳
        </button>
        <button
          className={"tool-btn" + (follow ? " active" : "")}
          onClick={() => setFollow(!follow)}
          title="OSC 7 跟随：终端 cd 时文件面板自动跳转"
        >
          跟随
        </button>
        <button
          className="tool-btn"
          disabled={!sessionId}
          onClick={() => setIntegOpen(true)}
          title="安装/卸载远端 shell 钩子（cd 发 OSC 7）"
        >
          集成
        </button>
      </div>

      {error && <div className="file-error">{error}</div>}

      <div className="file-table-wrap">
        <table className="file-table">
          <thead>
            <tr>
              <SortHeader
                label="名称"
                k="name"
                sortKey={sortKey}
                sortAsc={sortAsc}
                onSort={setSort}
              />
              <SortHeader
                label="大小"
                k="size"
                sortKey={sortKey}
                sortAsc={sortAsc}
                onSort={setSort}
              />
              <th>权限</th>
              <SortHeader
                label="修改时间"
                k="modified"
                sortKey={sortKey}
                sortAsc={sortAsc}
                onSort={setSort}
              />
            </tr>
          </thead>
          <tbody>
            {sorted.map((e) => (
              <tr
                key={e.path}
                className={e.isDir ? "is-dir" : ""}
                onDoubleClick={() => {
                  if (e.isDir) void loadDir(e.path);
                }}
                onContextMenu={(ev) => {
                  ev.preventDefault();
                  setCtx({ x: ev.clientX, y: ev.clientY, entry: e });
                }}
              >
                <td className="cell-name">
                  <span className="file-icon">{e.isDir ? "📁" : "📄"}</span>
                  {renaming === e.path ? (
                    <input
                      ref={renameInput}
                      className="rename-input"
                      value={renameValue}
                      onChange={(ev) => setRenameValue(ev.target.value)}
                      onBlur={() => commitRename(e)}
                      onKeyDown={(ev) => {
                        if (ev.key === "Enter") commitRename(e);
                        if (ev.key === "Escape") setRenaming(null);
                      }}
                      onClick={(ev) => ev.stopPropagation()}
                    />
                  ) : (
                    e.name
                  )}
                </td>
                <td>{formatSize(e.size, e.isDir)}</td>
                <td className="cell-perms">{formatPerms(e.permissions)}</td>
                <td>{formatTime(e.modified)}</td>
              </tr>
            ))}
            {sorted.length === 0 && !loading && (
              <tr>
                <td colSpan={4} className="file-empty">
                  {cwd === null
                    ? dataConn === "Ready"
                      ? "（空目录 · 终端未上报路径）"
                      : "连接中…"
                    : "（空目录）"}
                </td>
              </tr>
            )}
          </tbody>
        </table>
      </div>

      {ctx && (
        <div
          className="ctx-menu"
          style={{ left: ctx.x, top: ctx.y }}
          onClick={(e) => e.stopPropagation()}
        >
          <div
            onClick={() => {
              void pickDownload(ctx.entry);
              setCtx(null);
            }}
          >
            下载
          </div>
          {ctx.entry.isDir && (
            <div
              onClick={() => {
                void pickPackDownload(ctx.entry);
                setCtx(null);
              }}
            >
              📦 打包下载
            </div>
          )}
          {ctx.entry.isDir && (
            <div
              onClick={() => {
                void pickPackUpload(ctx.entry);
                setCtx(null);
              }}
            >
              📦 打包上传到此处
            </div>
          )}
          <div
            onClick={() => {
              setRenaming(ctx.entry.path);
              setRenameValue(ctx.entry.name);
              setCtx(null);
            }}
          >
            重命名
          </div>
          <div
            className="ctx-danger"
            onClick={() => {
              void remove(ctx.entry);
              setCtx(null);
            }}
          >
            删除
          </div>
        </div>
      )}
      {sessionId && (
        <IntegrationDialog
          sessionId={sessionId}
          open={integOpen}
          onClose={() => setIntegOpen(false)}
        />
      )}
    </div>
  );
}

function SortHeader({
  label,
  k,
  sortKey,
  sortAsc,
  onSort,
}: {
  label: string;
  k: SortKey;
  sortKey: SortKey;
  sortAsc: boolean;
  onSort: (k: SortKey) => void;
}) {
  const active = sortKey === k;
  return (
    <th
      className={active ? "sort-active" : ""}
      onClick={() => onSort(k)}
      title="点击排序"
    >
      {label}
      {active ? (sortAsc ? " ▲" : " ▼") : ""}
    </th>
  );
}

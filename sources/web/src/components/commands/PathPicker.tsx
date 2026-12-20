// PathPicker 远程路径浏览（P4.6，PLAN §5 表 4.6）：命令输入框旁调出，
// 复用 FileBrowser 数据层（sftp_list IPC + FileEntry），独立本地状态，
// 不干扰主面板 useFiles store。选中 → onSelect(path) 回填命令输入框。
import { useCallback, useEffect, useState } from "react";
import * as api from "../../ipc/client";
import { parseError } from "../../lib/errors";

interface Props {
  sessionId: string;
  /** 初始路径（缺省 "/"） */
  initialPath?: string;
  onSelect: (path: string) => void;
  onClose: () => void;
}

export default function PathPicker({ sessionId, initialPath, onSelect, onClose }: Props) {
  const [cwd, setCwd] = useState(initialPath && initialPath.startsWith("/") ? initialPath : "/");
  const [entries, setEntries] = useState<api.FileEntry[]>([]);
  const [stack, setStack] = useState<string[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [selected, setSelected] = useState<string | null>(null);

  const load = useCallback(
    (path: string) => {
      setLoading(true);
      setError(null);
      setSelected(null);
      api
        .sftpList(sessionId, path, false)
        .then((list) => {
          // 目录优先，名称排序（与主面板一致的直觉）
          setEntries([...list].sort((a, b) => Number(b.isDir) - Number(a.isDir) || a.name.localeCompare(b.name)));
        })
        .catch((e) => setError(parseError(String(e)).detail))
        .finally(() => setLoading(false));
    },
    [sessionId],
  );

  useEffect(() => {
    load(cwd);
  }, [cwd, load]);

  const enter = (path: string) => {
    setStack((s) => [...s, cwd]);
    setCwd(path);
  };
  const back = () => {
    setStack((s) => {
      if (s.length === 0) return s;
      setCwd(s[s.length - 1]);
      return s.slice(0, -1);
    });
  };
  const up = () => {
    if (cwd === "/") return;
    const parent = cwd.slice(0, cwd.lastIndexOf("/")) || "/";
    enter(parent);
  };
  const jump = (idx: number) => {
    // 面包屑：点击第 idx 段（0 = "/"）
    const segs = cwd.split("/").filter(Boolean);
    const target = "/" + segs.slice(0, idx + 1).join("/");
    if (target !== cwd) enter(target);
  };

  // 选择：高亮文件，或无高亮时选当前目录
  const confirm = () => {
    if (selected) {
      onSelect(selected.startsWith("/") ? selected : `${cwd === "/" ? "" : cwd}/${selected}`);
    } else {
      onSelect(cwd);
    }
    onClose();
  };

  const segs = cwd.split("/").filter(Boolean);

  return (
    <div className="modal-mask" onClick={onClose}>
      <div className="modal modal-sm pathpicker" onClick={(e) => e.stopPropagation()}>
        <div className="modal-title">选择远程路径</div>
        <div className="pathpicker-nav">
          <button disabled={stack.length === 0} onClick={back} title="返回上一目录">
            ←
          </button>
          <button disabled={cwd === "/"} onClick={up} title="上级目录">
            ↑
          </button>
          <div className="pathpicker-crumbs" title={cwd}>
            <span className="pathpicker-crumb" onClick={() => enter("/")}>
              /
            </span>
            {segs.map((s, i) => (
              <span key={i}>
                <span className="pathpicker-sep">/</span>
                <span className="pathpicker-crumb" onClick={() => jump(i)}>
                  {s}
                </span>
              </span>
            ))}
          </div>
        </div>
        <div className="pathpicker-list">
          {error && <div className="pathpicker-err">{error}</div>}
          {loading && !error && <div className="pathpicker-empty">加载中…</div>}
          {!loading && !error && entries.length === 0 && <div className="pathpicker-empty">（空目录）</div>}
          {cwd !== "/" && !loading && (
            <div className="pathpicker-row" onClick={up} onDoubleClick={up}>
              <span className="pathpicker-icon">↑</span>
              <span className="pathpicker-name">..</span>
            </div>
          )}
          {entries.map((e) => (
            <div
              key={e.path}
              className={`pathpicker-row${selected === e.name ? " sel" : ""}`}
              onClick={() => !e.isDir && setSelected(e.name)}
              onDoubleClick={() => {
                if (e.isDir) enter(e.path.startsWith("/") ? e.path : `${cwd === "/" ? "" : cwd}/${e.name}`);
                else {
                  onSelect(e.path.startsWith("/") ? e.path : `${cwd === "/" ? "" : cwd}/${e.name}`);
                  onClose();
                }
              }}
              title={e.isDir ? "双击进入" : "双击选择"}
            >
              <span className="pathpicker-icon">{e.isDir ? "📁" : "📄"}</span>
              <span className="pathpicker-name">{e.name}</span>
            </div>
          ))}
        </div>
        <div className="modal-actions">
          <button onClick={onClose}>取消</button>
          <button className="primary" onClick={confirm}>
            {selected ? "选择此文件" : "选择当前目录"}
          </button>
        </div>
      </div>
    </div>
  );
}
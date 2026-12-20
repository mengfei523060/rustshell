// 垂直分屏容器（P2.7，PLAN §5 2.7「终端上/SFTP 下可拖比例，布局持久化」）：
// 上 pane 弹性填充（flex:1），下 pane 固定高度（拖拽分隔条调整），
// 高度按 storageKey 持久化到 localStorage（会话恢复 §3.9 的基础之一）。
// 指针捕获保证拖出元素外仍跟随；pointerup 时落盘。
import {
  useCallback,
  useRef,
  useState,
  type PointerEvent as ReactPointerEvent,
  type ReactNode,
} from "react";

interface Props {
  /** localStorage 键（不同分屏可用不同键）。 */
  storageKey: string;
  /** 无持久化记录时的默认下 pane 高度（px）。 */
  defaultBottom: number;
  /** 下 pane 最小高度（px）。 */
  minBottom?: number;
  top: ReactNode;
  bottom: ReactNode;
}

export default function SplitPane({
  storageKey,
  defaultBottom,
  minBottom = 100,
  top,
  bottom,
}: Props) {
  const [bottomH, setBottomH] = useState<number>(() => {
    const raw = localStorage.getItem(storageKey);
    const n = raw === null ? NaN : Number(raw);
    return Number.isFinite(n) && n > 0 ? n : defaultBottom;
  });
  const rootRef = useRef<HTMLDivElement>(null);
  const draggingRef = useRef(false);

  const onPointerDown = useCallback((e: ReactPointerEvent<HTMLDivElement>) => {
    e.preventDefault();
    draggingRef.current = true;
    e.currentTarget.setPointerCapture(e.pointerId);
  }, []);

  const onPointerMove = useCallback(
    (e: ReactPointerEvent<HTMLDivElement>) => {
      if (!draggingRef.current || !rootRef.current) return;
      const rect = rootRef.current.getBoundingClientRect();
      const h = rect.bottom - e.clientY;
      const max = rect.height - minBottom - 40; // 上 pane 至少留 40px
      setBottomH(Math.max(minBottom, Math.min(max, h)));
    },
    [minBottom],
  );

  const onPointerUp = useCallback(
    (e: ReactPointerEvent<HTMLDivElement>) => {
      if (!draggingRef.current) return;
      draggingRef.current = false;
      e.currentTarget.releasePointerCapture(e.pointerId);
      setBottomH((h) => {
        localStorage.setItem(storageKey, String(Math.round(h)));
        return h;
      });
    },
    [storageKey],
  );

  return (
    <div className="split-pane" ref={rootRef}>
      <div className="split-top">{top}</div>
      <div
        className="split-divider"
        role="separator"
        aria-orientation="horizontal"
        title="拖拽调整文件面板高度"
        onPointerDown={onPointerDown}
        onPointerMove={onPointerMove}
        onPointerUp={onPointerUp}
      />
      <div className="split-bottom" style={{ height: bottomH }}>
        {bottom}
      </div>
    </div>
  );
}
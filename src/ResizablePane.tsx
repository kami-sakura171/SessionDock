import { useEffect, useRef, useState, type ReactNode } from "react";

type Props = { children: ReactNode; side: "left" | "right" };

export default function ResizablePane({ children, side }: Props) {
  const right = side === "right";
  const DEFAULT_WIDTH = right ? 460 : 224;
  const MIN_WIDTH = right ? 320 : 180;
  const storageKey = right ? "drawerWidth" : "sidebarWidth";
  const label = right ? "调整预览宽度" : "调整侧边栏宽度";
  function maxWidth() { return right ? Math.max(MIN_WIDTH, window.innerWidth - 520) : Math.max(MIN_WIDTH, Math.min(480, window.innerWidth - 420)); }
  function savedWidth() {
    try {
      const value = Number(localStorage.getItem(storageKey));
      return Number.isFinite(value) && value >= MIN_WIDTH ? (right ? value : Math.min(value, 480)) : DEFAULT_WIDTH;
    } catch { return DEFAULT_WIDTH; }
  }
  function clampWidth(value: number) { return Math.max(MIN_WIDTH, Math.min(value, maxWidth())); }
  function saveWidth(value: number) {
    try { localStorage.setItem(storageKey, String(value)); } catch { /* 不影响拖动 */ }
  }
  const [preferredWidth, setWidth] = useState(savedWidth);
  const [maximum, setMaximum] = useState(maxWidth);
  const [dragging, setDragging] = useState(false);
  const drag = useRef<{ id: number; x: number; width: number; next: number } | null>(null);
  const frame = useRef<number | null>(null);
  const width = Math.min(preferredWidth, maximum);
  const resize = (value: number) => {
    const next = clampWidth(value);
    setWidth(next);
    saveWidth(next);
  };
  const cancelFrame = () => {
    if (frame.current !== null) window.cancelAnimationFrame(frame.current);
    frame.current = null;
  };
  const finishDrag = () => {
    cancelFrame();
    if (!drag.current) return;
    resize(drag.current.next);
    drag.current = null;
    setDragging(false);
  };

  useEffect(() => {
    const onResize = () => setMaximum(maxWidth());
    window.addEventListener("resize", onResize);
    return () => {
      window.removeEventListener("resize", onResize);
      cancelFrame();
      // 折叠或卸载时保留最后一次移动，不在卸载后更新 React 状态。
      if (drag.current) saveWidth(clampWidth(drag.current.next));
      drag.current = null;
    };
  }, []);

  return <div className={`resizable-pane ${right ? "preview-pane" : "sidebar-pane"}${dragging ? " dragging" : ""}`} style={{ width }}>
    {children}
    <div className="pane-resizer" role="separator" tabIndex={0} aria-label={label}
      aria-orientation="vertical" aria-valuemin={MIN_WIDTH} aria-valuemax={maximum} aria-valuenow={width}
      aria-controls={right ? "session-preview" : "session-sidebar"} title="拖动调整宽度，双击恢复默认"
      onPointerDown={(event) => {
        if (event.button !== 0 || drag.current) return;
        event.preventDefault();
        event.currentTarget.setPointerCapture(event.pointerId);
        drag.current = { id: event.pointerId, x: event.clientX, width, next: width };
        setDragging(true);
      }}
      onPointerMove={(event) => {
        const start = drag.current;
        if (start?.id !== event.pointerId) return;
        start.next = start.width + (event.clientX - start.x) * (right ? -1 : 1);
        // 高频移动只覆盖目标宽度，每帧最多提交一次布局更新。
        if (frame.current === null) frame.current = window.requestAnimationFrame(() => {
          frame.current = null;
          if (drag.current) setWidth(clampWidth(drag.current.next));
        });
      }}
      onPointerUp={(event) => {
        if (drag.current?.id !== event.pointerId) return;
        finishDrag();
        event.currentTarget.releasePointerCapture(event.pointerId);
      }}
      onLostPointerCapture={finishDrag}
      onPointerCancel={finishDrag}
      onDoubleClick={() => resize(DEFAULT_WIDTH)}
      onKeyDown={(event) => {
        if (!["ArrowLeft", "ArrowRight", "Home", "End", "Enter"].includes(event.key)) return;
        event.preventDefault();
        const step = event.shiftKey ? 40 : 10;
        resize(event.key === "Home" ? MIN_WIDTH : event.key === "End" ? maximum : event.key === "Enter" ? DEFAULT_WIDTH : width + (event.key === "ArrowRight" ? step : -step) * (right ? -1 : 1));
      }}
    />
  </div>;
}

import { lazy, memo, Suspense, useEffect, useRef, useState } from "react";
import type { MessageProps } from "./messageLinks";

const Markdown = lazy(() => import("./Markdown"));

/** 远处消息保留轻量占位；进入阅读区域才执行 Markdown/公式/高亮。 */
export default memo(function MessageContent(props: MessageProps) {
  const { text } = props;
  const host = useRef<HTMLDivElement>(null);
  const [visible, setVisible] = useState(false);

  useEffect(() => {
    const element = host.current;
    if (!element) return;
    if (typeof IntersectionObserver === "undefined") { setVisible(true); return; }
    const observer = new IntersectionObserver((entries) => {
      if (entries.some((entry) => entry.isIntersecting)) {
        setVisible(true);
        observer.disconnect();
      }
    }, { root: element.closest(".drawer-body"), rootMargin: "600px 0px" });
    observer.observe(element);
    return () => observer.disconnect();
  }, []);

  const placeholder = <div className="md" style={{ whiteSpace: "pre-wrap", maxHeight: 230, overflow: "hidden" }}>{text.slice(0, 1600)}</div>;
  return (
    <div ref={host} style={!visible ? { minHeight: Math.min(230, 24 * Math.min(10, text.length / 40 + 1)) } : undefined}>
      {visible ? <Suspense fallback={placeholder}><Markdown {...props} /></Suspense> : placeholder}
    </div>
  );
});

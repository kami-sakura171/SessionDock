import { memo, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { marked } from "marked";
import DOMPurify from "dompurify";
import hljs from "highlight.js/lib/common";
import katex from "katex";
import "katex/dist/katex.min.css";
import { openExternalUrl, openMessagePath } from "./api";
import { classifyLink, findAnchor, prepareAnchor, type MessageProps } from "./messageLinks";
import { scrollWithin } from "./conversationScroll";

/** 折叠高度阈值（约 10 行文本），超出后默认仅展示前 10 行，点击展开为滚动窗口查看全文 */
const FOLD_HEIGHT_PX = 230;
/** 超长代码块跳过 highlight.js 分词，避免数十万字符语法高亮阻塞渲染 */
const HLJS_MAX = 30000;

const escapeHtml = (s: string) =>
  s.replace(/[&<>]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;" }[c] as string));

/** 表格包一层横向滚动容器；不能在 renderer 里调 base.table，marked v18 依赖 this.parser */
const wrapTables = (html: string) =>
  html.replace(/<table>/g, '<div class="table-scroll"><table>').replace(/<\/table>/g, "</table></div>");

const renderer = {
  /** 代码块：带语言标签和复制按钮 */
  code({ text, lang }: { text: string; lang?: string }) {
    const language = (lang || "").split(/\s+/)[0].toLowerCase();
    const clean = text.replace(/^\n+/, "").replace(/\s+$/, "");
    const known = language && clean.length <= HLJS_MAX && hljs.getLanguage(language);
    const body = known
      ? hljs.highlight(clean, { language, ignoreIllegals: true }).value
      : escapeHtml(clean);
    const label = language || "text";
    return (
      `<div class="codeblock">` +
      `<div class="codebar"><span class="lang">${escapeHtml(label)}</span>` +
      `<button class="copy" type="button">复制</button></div>` +
      `<pre><code class="hljs">${body}</code></pre>` +
      `</div>`
    );
  },
};

/**
 * CommonMark 的强调闭合规则要求「右翼」：当 `**` 前面是标点、后面紧跟汉字时，
 * 会被判定为不能闭合，于是 `**粗体**中文` 原样输出。
 * 中文写作里这种边界极常见，这里用行内扩展放宽为：只要匹配到成对的 ** 就加粗。
 */
const strongCJK: any = {
  name: "strongCJK",
  level: "inline",
  start(src: string) {
    const i = src.indexOf("**");
    return i < 0 ? undefined : i;
  },
  tokenizer(src: string) {
    const m = /^\*\*([^*\n]+?)\*\*/.exec(src);
    if (!m) return undefined;
    return { type: "strong", raw: m[0], tokens: this.lexer.inlineTokens(m[1]) };
  },
};

marked.use({ gfm: true, breaks: true, renderer, extensions: [strongCJK] } as any);

/**
 * marked 会把 `\[` `\(` 当转义符吃掉反斜杠，导致定界符在 DOM 里已经变成 `[` `(`，
 * KaTeX 再也认不出来。所以必须在解析之前把公式抽出来换成占位符，解析完再回填 HTML。
 * 代码块与行内代码里的 `$` / 反斜杠不参与提取。
 */
const MATH_RE = /(\$\$[\s\S]+?\$\$|\\\[[\s\S]+?\\\]|\\\([\s\S]+?\\\)|\$(?!\$)[^$\n]+?\$)/g;

function extractMath(input: string): { text: string; store: string[] } {
  const store: string[] = [];
  // 按代码段切开，只处理非代码部分
  const segments = input.split(/(```[\s\S]*?```|`[^`\n]*`)/);
  const text = segments
    .map((seg) => {
      if (seg.startsWith("```") || (seg.startsWith("`") && seg.endsWith("`") && seg.length > 1)) return seg;
      return seg.replace(MATH_RE, (m) => {
        const display = m.startsWith("$$") || m.startsWith("\\[");
        const tex = m
          .replace(/^\$\$/, "")
          .replace(/^\$/, "")
          .replace(/^\\\[/, "")
          .replace(/^\\\(/, "")
          .replace(/\$\$$/, "")
          .replace(/\$$/, "")
          .replace(/\\\]$/, "")
          .replace(/\\\)$/, "")
          .trim();
        try {
          const html = katex.renderToString(tex, { displayMode: display, throwOnError: false });
          store.push(html);
          return `CSMMATHTOKEN${store.length - 1}END`;
        } catch {
          return m;
        }
      });
    })
    .join("");
  return { text, store };
}

let purifier: typeof DOMPurify | undefined;
function sanitizeMessage(parsed: string, store: string[]) {
  if (!purifier) {
    purifier = DOMPurify(window);
    purifier.addHook("beforeSanitizeAttributes", prepareAnchor);
  }
  const body = purifier.sanitize(parsed, {
    RETURN_DOM: true,
    FORBID_TAGS: ["style", "iframe", "form", "script", "area", "base"],
  });
  // 仅在文本节点回填公式，避免把 KaTeX HTML 插入链接属性。
  if (store.length) {
    const walker = document.createTreeWalker(body, NodeFilter.SHOW_TEXT);
    const nodes: Text[] = [];
    while (walker.nextNode()) nodes.push(walker.currentNode as Text);
    for (const node of nodes) {
      if (!node.data.includes("CSMMATHTOKEN")) continue;
      const template = document.createElement("template");
      template.innerHTML = escapeHtml(node.data).replace(/CSMMATHTOKEN(\d+)END/g, (_, i) => store[Number(i)] ?? "");
      node.replaceWith(template.content);
    }
  }
  return body.innerHTML;
}

const Markdown = memo(function Markdown({ text, cwd, flash }: MessageProps) {
  const ref = useRef<HTMLDivElement>(null);
  const foldRef = useRef<HTMLDivElement>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  const lineCount = useMemo(() => (text ? text.split(/\r?\n/).length : 0), [text]);
  const [needsFold, setNeedsFold] = useState(() => lineCount > 10);
  const [expanded, setExpanded] = useState(false);

  useEffect(() => {
    setExpanded(false);
    setNeedsFold(lineCount > 10);
    if (scrollRef.current) scrollRef.current.scrollTop = 0;
  }, [text, lineCount]);

  useEffect(() => {
    if (!expanded) return;
    const onOutsideClick = (e: PointerEvent) => {
      if (foldRef.current && !foldRef.current.contains(e.target as Node)) {
        setExpanded(false);
        if (scrollRef.current) scrollRef.current.scrollTop = 0;
      }
    };
    document.addEventListener("pointerdown", onOutsideClick, true);
    return () => document.removeEventListener("pointerdown", onOutsideClick, true);
  }, [expanded]);

  const html = useMemo(() => {
    if (!text) return "";
    let raw = "";
    try {
      const { text: protectedText, store } = extractMath(text);
      const parsed = wrapTables(marked.parse(protectedText, { async: false }) as string);
      // 先净化 Markdown（占位符是纯字母数字，不会被破坏），再回填 KaTeX 生成的 HTML，
      // 避免 DOMPurify 把 MathML 节点洗掉
      raw = sanitizeMessage(parsed, store);
    } catch {
      raw = escapeHtml(text);
    }
    return raw;
  }, [text]);

  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const check = () => {
      setNeedsFold(el.scrollHeight > FOLD_HEIGHT_PX);
    };
    check();
    if (typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(check);
    ro.observe(el);
    return () => ro.disconnect();
  }, [html]);

  async function follow(href: string) {
    const dest = classifyLink(href);
    try {
      switch (dest.kind) {
        case "blocked":
          return flash?.(dest.reason);
        case "external":
          return await openExternalUrl(dest.url);
        case "local":
          if (await openMessagePath(dest.path, cwd) === "revealed") flash?.("为安全起见，已在文件管理器中定位该文件");
          return;
        case "anchor": {
          const target = ref.current && findAnchor(ref.current, dest.name);
          if (!target) return flash?.("本条消息中未找到该锚点");
          if (needsFold) setExpanded(true);
          requestAnimationFrame(() => {
            if (!ref.current?.contains(target)) return;
            if (scrollRef.current) scrollWithin(scrollRef.current, target, "start");
            const drawer = ref.current.closest<HTMLElement>(".drawer-body");
            if (drawer) scrollWithin(drawer, target, "nearest");
          });
        }
      }
    } catch (error) {
      flash?.("打开链接失败：" + (error instanceof Error ? error.message : String(error)));
    }
  }

  // 代码块复制按钮 & 链接：事件委托，避免给每个块单独挂 handler
  function activate(e: React.MouseEvent | React.KeyboardEvent) {
    const target = e.target as Element;
    const link = target.closest("a[data-link]");
    if (link) {
      e.preventDefault();
      if ("button" in e && e.button !== (e.type === "auxclick" ? 1 : 0)) return;
      void follow(link.getAttribute("data-link") ?? "");
      return;
    }
    if (e.type !== "click" || !target.classList.contains("copy")) return;
    const code = target.closest(".codeblock")?.querySelector("code")?.textContent ?? "";
    navigator.clipboard.writeText(code);
    target.textContent = "已复制";
    setTimeout(() => { target.textContent = "复制"; }, 1200);
  }

  return (
    <div
      ref={foldRef}
      className={needsFold ? `md-fold ${expanded ? "expanded" : ""}` : undefined}
    >
      <div className={needsFold ? "md-fold-scroll" : undefined} ref={scrollRef}>
        <div className="md" ref={ref}
          onClick={activate} onAuxClick={activate}
          onKeyDown={e => { if (e.key === "Enter" && !e.repeat) activate(e); }}
          dangerouslySetInnerHTML={{ __html: html }} />
      </div>
      {needsFold && (
        <div className="md-fold-bar">
          <button
            type="button"
            className="md-fold-toggle"
            onClick={() => {
              setExpanded((v) => {
                if (v && scrollRef.current) scrollRef.current.scrollTop = 0;
                return !v;
              });
            }}
            title={expanded ? "收起为前 10 行预览" : `展开并滚动查看全部（共 ${lineCount.toLocaleString()} 行 / ${text.length.toLocaleString()} 字符）`}
            aria-label={expanded ? "收起" : "展开查看全部"}
          >
            <span className="md-fold-meta">
              {lineCount > 10 ? `共 ${lineCount.toLocaleString()} 行` : `共 ${text.length.toLocaleString()} 字符`}
            </span>
            <svg
              viewBox="0 0 16 16"
              width="14"
              height="14"
              fill="none"
              stroke="currentColor"
              strokeWidth="1.8"
              strokeLinecap="round"
              strokeLinejoin="round"
            >
              {expanded ? <path d="M4 10l4-4 4 4" /> : <path d="M4 6l4 4 4-4" />}
            </svg>
          </button>
        </div>
      )}
    </div>
  );
});

export default Markdown;

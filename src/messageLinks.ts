export type MessageProps = {
  text: string;
  cwd?: string | null;
  flash?: (message: string) => void;
};

// 在净化器过滤 file: 和盘符之前保存原始目标；永不把它写回可导航的属性。
export function prepareAnchor(node: Element) {
  if (node.localName !== "a") return;
  const href = node.getAttribute("href") ?? node.getAttribute("xlink:href");
  node.removeAttribute("data-link");
  node.removeAttribute("target");
  node.removeAttribute("href");
  node.removeAttribute("xlink:href");
  if (href === null) return;
  node.setAttribute("data-link", href);
  node.setAttribute("role", "link");
  node.setAttribute("tabindex", "0");
}

type Destination =
  | { kind: "external"; url: string }
  | { kind: "local"; path: string }
  | { kind: "anchor"; name: string }
  | { kind: "blocked"; reason: string };

const invalid = { kind: "blocked", reason: "链接格式无效" } as const;
const control = /[\x00-\x1f\x7f]/;
const drive = /^[a-z]:[\\/]/i;

/** 只解析原始属性；a.href 会把相对路径解析成应用自己的地址。 */
export function classifyLink(raw: string): Destination {
  const value = raw.trim();
  if (!value || control.test(raw) || /%(?![\da-f]{2})/i.test(value)) return invalid;
  try {
    if (value.startsWith("#")) {
      const name = decodeURIComponent(value.slice(1));
      return name ? { kind: "anchor", name } : invalid;
    }
    const web = /^www\./i.test(value) ? "https://" + value : value;
    if (/^https?:/i.test(web)) {
      if (!/^https?:\/\/[^/\\\s]/i.test(web) || web.includes("\\")) return invalid;
      const url = new URL(web);
      if (!url.hostname || url.hostname === "www.") return invalid;
      return { kind: "external", url: url.href };
    }
    if (/^(mailto|tel):/i.test(value)) {
      const url = new URL(value);
      if (url.host || /^(mailto|tel):\/\//i.test(value) || /%00/i.test(value)) return invalid;
      if (url.protocol === "tel:") {
        const number = decodeURIComponent(value.slice(4));
        if (!/\d/.test(number) || !/^\+?[\d(). *#-]+(;ext=\d+)?$/i.test(number)) return invalid;
      } else if (!url.pathname && !url.search) return invalid;
      return { kind: "external", url: url.href };
    }

    // file: 只接受本机绝对路径，拒绝远程主机、UNC 和设备路径。
    const file = /^file:/i.test(value);
    let path = value.split(/[?#]/, 1)[0];
    if (file) {
      path = path.replace(/^file:\/\/([a-z]:\/)/i, "file:///$1");
      if (!/^file:(?:\/\/(?:localhost)?)?\/(?![\/\\])/i.test(path)) return invalid;
      path = path.replace(/^file:(?:\/\/(?:localhost)?)?/i, "");
    }
    path = decodeURIComponent(path);
    // 不能先剥离数字后缀，否则 tel 以外的 scheme:123 会被误判成文件。
    if (!drive.test(path) && /^[a-z][a-z\d+.-]*:/i.test(path)
      && !/^[^:]+\.[^:]+:\d+(?::\d+)?$/i.test(path)) {
      return { kind: "blocked", reason: "不支持此链接协议" };
    }
    path = path.replace(/:\d+(?::\d+)?$/, "");
    if (/^\/[a-z]:[\\/]/i.test(path)) path = path.slice(1);
    if (!path || control.test(path) || /^[\\/]{2}|^\\/.test(path)) return invalid;
    if (!drive.test(path) && path.includes(":")) {
      return { kind: "blocked", reason: "不支持此链接协议" };
    }
    return { kind: "local", path };
  } catch {
    return invalid;
  }
}

export function findAnchor(root: HTMLElement, name: string) {
  const slug = (s: string) => s.trim().toLowerCase().replace(/[^\p{L}\p{N}\p{M}_\s-]/gu, "").replace(/\s+/g, "-");
  const key = slug(name);
  return [...root.querySelectorAll<HTMLElement>("[id], a[name]")].find(
    el => el.id === name || el.getAttribute("name") === name
  ) ?? [...root.querySelectorAll<HTMLElement>("h1,h2,h3,h4,h5,h6")].find(
    el => key && slug(el.textContent ?? "") === key
  );
}

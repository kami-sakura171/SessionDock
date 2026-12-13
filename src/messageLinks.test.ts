import { expect, it, vi } from "vitest";
import { marked } from "marked";
import { classifyLink, findAnchor, prepareAnchor } from "./messageLinks";
import { invoke } from "@tauri-apps/api/core";
import { installExternalLinkHandler, openMessagePath } from "./api";
import { openUrl } from "@tauri-apps/plugin-opener";

vi.mock("@tauri-apps/api/core", async original => ({ ...await original<typeof import("@tauri-apps/api/core")>(), invoke: vi.fn() }));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: vi.fn().mockResolvedValue(undefined) }));

it.each([
  ["HTTP://Example.com", "http://example.com/"],
  ["https://example.com/one?q=a#L4", "https://example.com/one?q=a#L4"],
  ["www.example.com/doc", "https://www.example.com/doc"],
  ["mailto:me@test.com?subject=hi", "mailto:me@test.com?subject=hi"],
  ["tel:+123456", "tel:+123456"],
])("opens %s externally", (raw, url) => {
  expect(classifyLink(raw)).toEqual({ kind: "external", url });
});

it.each([
  ["file://C:/dir/file.txt", "C:/dir/file.txt"],
  ["file:///C:/a%20b/%E6%B5%8B.ts#L12", "C:/a b/测.ts"],
  ["file://localhost/home/me/one.rs#L10-L20", "/home/me/one.rs"],
  ["file:///tmp/a%23b%2520.md:4:9", "/tmp/a#b%20.md"],
  ["C:\\work\\x.ts:123", "C:\\work\\x.ts"],
  ["/D:/work/test.py:10:2", "D:/work/test.py"],
  ["/tmp/foo", "/tmp/foo"],
  ["./src/one.ts:4:5", "./src/one.ts"],
  ["README.md#heading", "README.md"],
  ["src/", "src/"],
])("decodes %s once and removes source locations", (raw, path) => {
  expect(classifyLink(raw)).toEqual({ kind: "local", path });
});

it("handles marked's encoded Windows separators", () => {
  const html = marked.parse("[doc](C:\\work\\a.md:3)", { async: false });
  expect(classifyLink(html.match(/href="([^"]+)"/)![1])).toEqual({ kind: "local", path: "C:\\work\\a.md" });
});

it.each(["", "#", "%", "http:", "https:///x", "http://[", "mailto:", "tel:bad",
  "file://server/share", "file:relative", "\\\\host\\path", "//host/path", "%5C%5Chost%5Cx",
  "file:///tmp/%00", "file:///tmp/%E0", "conversation://x", "vscode://file/x",
  "javascript:alert(1)", "javascript:123", "java\nscript:x", "data:text/html,x", "vbscript:x",
  "custom:123", "custom:foo", "javascript%3Aalert(1)"])("blocks %s", raw => {
  expect(classifyLink(raw).kind).toBe("blocked");
});

it("matches only headings and explicit targets inside the provided bubble", () => {
  const heading = { textContent: "一 Intro!" };
  const explicit = { id: "exact", getAttribute: () => null };
  const root = { querySelectorAll: (selector: string) => selector.startsWith("h1") ? [heading] : [explicit] } as unknown as HTMLElement;
  expect(classifyLink("#%E4%B8%80-intro")).toEqual({ kind: "anchor", name: "一-intro" });
  expect(findAnchor(root, "一-intro")).toBe(heading);
  expect(findAnchor(root, "exact")).toBe(explicit);
  expect(findAnchor(root, "missing")).toBeUndefined();
});

it("cancels click and auxclick globally, leaving Markdown dispatch to the bubble", () => {
  const handlers: Record<string, (event: unknown) => void> = {};
  vi.stubGlobal("document", { addEventListener: (key: string, cb: typeof handlers[string]) => { handlers[key] = cb; } });
  try {
    installExternalLinkHandler();
    const preventDefault = vi.fn();
    for (const [name, handler] of Object.entries(handlers)) {
      for (const href of ["https://example.org", "conversation://x", "#foo", "file:///x"]) {
        const link = { getAttribute: () => href, closest: () => true };
        handler({ target: { closest: () => link }, preventDefault, button: name === "click" ? 0 : 1 });
      }
    }
    expect(preventDefault).toHaveBeenCalledTimes(8);
    expect(openUrl).not.toHaveBeenCalled();
    handlers.click({ target: { closest: () => ({ closest: () => null, getAttribute: () => "https://example.org" }) }, preventDefault, button: 0 });
    expect(openUrl).toHaveBeenCalledWith("https://example.org/");
  } finally {
    vi.unstubAllGlobals();
  }
});


it("replaces real targets with inert, keyboard-accessible data before sanitizing", () => {
  const attrs = new Map([["href", "file:///C:/test.txt"], ["target", "_blank"], ["data-link", "spoofed"]]);
  const anchor = {
    localName: "a",
    getAttribute: (key: string) => attrs.get(key) ?? null,
    setAttribute: (key: string, value: string) => attrs.set(key, value),
    removeAttribute: (key: string) => attrs.delete(key),
  } as unknown as Element;
  prepareAnchor(anchor);
  expect(Object.fromEntries(attrs)).toEqual({ "data-link": "file:///C:/test.txt", tabindex: "0", role: "link" });
  attrs.set("xlink:href", "javascript:123");
  prepareAnchor(anchor);
  expect(attrs.has("xlink:href")).toBe(false);
  expect(classifyLink(attrs.get("data-link")!).kind).toBe("blocked");
  prepareAnchor(anchor);
  expect(attrs.has("data-link")).toBe(false);
});

it("passes a native cwd to the restricted command for file URI and Windows session metadata", async () => {
  for (const cwd of ["file:///C:/My%20Repo", "\\\\?\\C:\\My Repo"]) {
    await openMessagePath("src/main.ts", cwd);
    expect(invoke).toHaveBeenLastCalledWith("open_message_path", { path: "src/main.ts", cwd: "C:/My Repo" });
  }
  await openMessagePath("src/main.ts");
  expect(invoke).toHaveBeenLastCalledWith("open_message_path", { path: "src/main.ts", cwd: null });
});

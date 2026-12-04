import { act, create, type ReactTestRenderer } from "react-test-renderer";
import { afterEach, expect, it, vi } from "vitest";
import App from "./App";

vi.mock("./api", async (original) => ({ ...await original<typeof import("./api")>(), trashList: vi.fn().mockResolvedValue([]) }));
vi.mock("./MessageContent", () => ({ default: () => null }));
vi.mock("./useSessions", () => ({ useSessions: () => ({ sessions: [], platforms: [], loading: false, refreshing: false, refreshFeedback: "" }) }));
vi.mock("./useSessionPreview", () => ({ useSessionPreview: () => ({
  selected: { platform: "codex", id: "test", title: "测试会话", archived: false },
  messages: [{ role: "user", text: "第一轮" }, { role: "assistant", text: "回复" }, { role: "user", text: "最后一轮" }, { role: "assistant", text: "最后回复" }],
  loadingMsg: false,
}) }));

let renderer: ReactTestRenderer | undefined;
afterEach(() => { act(() => renderer?.unmount()); renderer = undefined; vi.unstubAllGlobals(); });

it("索引首末按钮定位用户轮次，只滚动正文；关闭预览时清理校准帧", async () => {
  const frames = new Map<number, FrameRequestCallback>();
  let id = 0;
  const storage = new Map<string, string>();
  vi.stubGlobal("localStorage", { getItem: (key: string) => storage.get(key) ?? null, setItem: (key: string, value: string) => storage.set(key, value) });
  vi.stubGlobal("window", {
    innerWidth: 1200, setTimeout: vi.fn(), clearTimeout: vi.fn(), addEventListener: vi.fn(), removeEventListener: vi.fn(),
    requestAnimationFrame: (cb: FrameRequestCallback) => { frames.set(++id, cb); return id; },
    cancelAnimationFrame: (key: number) => frames.delete(key),
  });
  const nodes = [0, 1, 2, 3].map((index) => ({
    getBoundingClientRect: () => ({ top: 100 + 14 + index * 300 - body.scrollTop, bottom: 200 + index * 300 - body.scrollTop }),
  }));
  const body = {
    scrollTop: 0, scrollHeight: 1200, clientHeight: 400, clientTop: 0,
    getBoundingClientRect: () => ({ top: 100 }), contains: (node: unknown) => nodes.includes(node as typeof nodes[number]),
    querySelector: (selector: string) => nodes[Number(/\d+/.exec(selector)![0])],
  };
  await act(async () => {
    renderer = create(<App />, { createNodeMock: (element) => element.props.className === "drawer-body" ? body : null });
  });
  act(() => renderer!.root.findByProps({ "aria-label": "跳到最后一条对话" }).props.onClick());
  expect(body.scrollTop).toBe(600);
  expect(frames.size).toBe(1);
  act(() => renderer!.root.findByProps({ "aria-label": "跳到第一条对话" }).props.onClick());
  expect(body.scrollTop).toBe(0);
  expect(frames.size).toBe(1);
  const pending = [...frames.values()];
  frames.clear();
  act(() => pending.forEach((cb) => cb(0)));
  expect(body.scrollTop).toBe(0);
  act(() => renderer!.root.findByProps({ "aria-label": "跳到最后一条对话" }).props.onClick());
  act(() => renderer!.unmount());
  expect(frames.size).toBe(0);
});

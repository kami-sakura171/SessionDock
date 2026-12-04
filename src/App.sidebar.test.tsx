import { act, create, type ReactTestRenderer } from "react-test-renderer";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import App from "./App";
import type { Session } from "./api";

vi.mock("./api", async (original) => ({
  ...await original<typeof import("./api")>(),
  trashList: vi.fn().mockResolvedValue([]),
}));
vi.mock("./useSessions", () => ({
  useSessions: () => ({
    sessions: fixtures, platforms: [
      { platform: "codex", label: "Codex", count: 1, error: null },
      { platform: "claude", label: "Claude Code", count: 1, error: null },
      { platform: "pi", label: "Pi", count: 1, error: null },
    ], loading: false, refreshing: false, refreshFeedback: "",
    setSessions: vi.fn(), load: vi.fn(), refresh: vi.fn(),
  }),
}));

const fixtures: Session[] = [
  { id: "1", platform: "codex", cwd: "C:/Work/Alpha", title: "Codex 对话", archived: false },
  { id: "2", platform: "claude", cwd: "c:\\work\\alpha\\", title: "Claude 对话", archived: true },
  { id: "3", platform: "pi", cwd: "D:/Else/Alpha", title: "另一目录对话", archived: false },
].map((session) => ({ project: "Alpha", path: "", messageCount: 1, createdAt: null, updatedAt: null, account: null, ...session }));

let renderer: ReactTestRenderer | undefined;
let storage: Map<string, string>;
beforeEach(() => {
  storage = new Map();
  vi.stubGlobal("localStorage", { getItem: (key: string) => storage.get(key) ?? null, setItem: (key: string, value: string) => storage.set(key, value) });
  vi.stubGlobal("window", { setTimeout: vi.fn(), clearTimeout: vi.fn(), addEventListener: vi.fn(), removeEventListener: vi.fn(), innerWidth: 1200 });
});
afterEach(() => {
  act(() => renderer?.unmount());
  renderer = undefined;
  vi.unstubAllGlobals();
});
async function mount() { await act(async () => { renderer = create(<App />); }); }
function clickMode(label: string) {
  const group = renderer!.root.findByProps({ "aria-label": "会话分组方式" });
  act(() => group.findAllByType("button").find((button) => button.children.includes(label))!.props.onClick());
}
function titles() { return renderer!.root.findByType("tbody").findAllByProps({ className: "t" }).map((cell) => cell.children[0]); }

it("主界面项目筛选包含不同平台，并与归档筛选组合；切回平台时恢复平台选择", async () => {
  await mount();
  act(() => renderer!.root.findByProps({ title: "Codex" }).props.onClick());
  expect(titles()).toEqual(["Codex 对话"]);
  clickMode("项目");
  act(() => renderer!.root.findByProps({ title: "C:/Work/Alpha\n2 个会话 · 2 个平台" }).props.onClick());
  expect(titles()).toEqual(["Codex 对话", "Claude 对话"]);
  act(() => renderer!.root.findByProps({ title: "按归档状态筛选" }).props.onChange({ target: { value: "archived" } }));
  expect(titles()).toEqual(["Claude 对话"]);
  act(() => renderer!.root.findByProps({ title: "按归档状态筛选" }).props.onChange({ target: { value: "all" } }));
  clickMode("平台");
  expect(titles()).toEqual(["Codex 对话"]);
});

it("折叠保留项目筛选，展开恢复侧栏；分组方式和折叠状态在重新挂载后保留", async () => {
  await mount();
  clickMode("项目");
  act(() => renderer!.root.findByProps({ title: "C:/Work/Alpha\n2 个会话 · 2 个平台" }).props.onClick());
  act(() => renderer!.root.findByProps({ "aria-label": "折叠侧边栏" }).props.onClick());
  expect(renderer!.root.findAllByType("aside")).toHaveLength(0);
  expect(titles()).toEqual(["Codex 对话", "Claude 对话"]);
  expect(storage.get("sidebarCollapsed")).toBe("true");
  act(() => renderer!.root.findByProps({ "aria-label": "展开侧边栏" }).props.onClick());
  expect(renderer!.root.findByProps({ title: "C:/Work/Alpha\n2 个会话 · 2 个平台" }).props["aria-pressed"]).toBe(true);
  act(() => renderer!.root.findByProps({ "aria-label": "折叠侧边栏" }).props.onClick());
  act(() => renderer!.unmount());
  await mount();
  expect(renderer!.root.findByProps({ "aria-label": "展开侧边栏" }).props["aria-expanded"]).toBe(false);
  act(() => renderer!.root.findByProps({ "aria-label": "展开侧边栏" }).props.onClick());
  expect(renderer!.root.findByProps({ "aria-label": "按项目筛选" })).toBeDefined();
});

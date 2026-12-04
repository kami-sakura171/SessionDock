import { act, create, type ReactTestRenderer } from "react-test-renderer";
import { afterEach, expect, it, vi } from "vitest";
import SessionSidebar from "./SessionSidebar";
import type { PlatformInfo } from "./api";
import type { ProjectGroup } from "./sessionProjects";

let renderer: ReactTestRenderer | undefined;
afterEach(() => { act(() => renderer?.unmount()); renderer = undefined; });
const platforms: PlatformInfo[] = [
  { platform: "codex", label: "Codex", count: 2, error: null }, { platform: "claude", label: "Claude Code", count: 1, error: null },
];
const groups: ProjectGroup[] = [{ key: "path:c:/work/alpha", label: "Alpha", path: "C:/Work/Alpha", count: 3, platforms: ["codex", "claude"] }];
const callbacks = () => ({ onModeChange: vi.fn(), onProjectChange: vi.fn(), onPlatformChange: vi.fn(), onOpenTrash: vi.fn() });

it("平台模式保留平台计数、选中状态和隔离区入口", () => {
  const handlers = callbacks();
  act(() => { renderer = create(<SessionSidebar {...handlers} mode="platform" platforms={platforms} projects={groups} platform="codex" project="all" total={3} trashCount={4} />); });
  const codex = renderer!.root.findByProps({ title: "Codex" });
  expect(codex.props["aria-pressed"]).toBe(true);
  const projectMode = renderer!.root.findAllByType("button").find((button) => button.children.includes("项目"))!;
  act(() => projectMode.props.onClick());
  expect(handlers.onModeChange).toHaveBeenCalledWith("project");
  const trash = renderer!.root.findAllByType("button").find((button) => button.findAllByProps({ className: "name" }).some((name) => name.children.includes("隔离区")))!;
  act(() => trash.props.onClick());
  expect(handlers.onOpenTrash).toHaveBeenCalledOnce();
});

it("项目模式显示项目目录和跨平台合计，点击后按项目键筛选", () => {
  const handlers = callbacks();
  act(() => { renderer = create(<SessionSidebar {...handlers} mode="project" platforms={platforms} projects={groups} platform="codex" project={groups[0].key} total={3} trashCount={0} />); });
  const project = renderer!.root.findByProps({ title: "C:/Work/Alpha\n3 个会话 · 2 个平台" });
  expect(project.props["aria-pressed"]).toBe(true);
  expect(project.findByProps({ className: "project-path" }).children).toEqual(["C:/Work/Alpha"]);
  act(() => project.props.onClick());
  expect(handlers.onProjectChange).toHaveBeenCalledWith(groups[0].key);
  const all = renderer!.root.findAllByType("button").find((button) => button.findAllByProps({ className: "name" }).some((name) => name.children.includes("全部")))!;
  act(() => all.props.onClick());
  expect(handlers.onProjectChange).toHaveBeenLastCalledWith("all");
  expect(handlers.onPlatformChange).not.toHaveBeenCalled();
});

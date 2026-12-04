import { describe, expect, it } from "vitest";
import type { Session } from "./api";
import { buildProjectIndex, filterSessions, normalizeProjectPath } from "./sessionProjects";

const session = (id: string, platform: string, cwd: string | null, project: string | null = "Alpha", archived = false): Session => ({
  id, platform, cwd, project, archived, title: `${platform}-${id}`, path: "", createdAt: null, updatedAt: null, messageCount: 1, account: null,
});

describe("跨平台项目分组", () => {
  it("Windows 大小写、斜杠、末尾分隔符和点目录不会拆成不同项目", () => {
    const values = ["C:\\Work\\Alpha\\", "c:/work/alpha", "C:/Work/./Beta/../Alpha", "\\\\?\\C:\\Work\\Alpha"];
    expect(new Set(values.map((value) => normalizeProjectPath(value)?.key)).size).toBe(1);
    const index = buildProjectIndex(values.map((value, i) => session(String(i), `agent${i}`, value)));
    expect(index.groups).toHaveLength(1);
    expect(index.groups[0].count).toBe(4);
    expect(index.groups[0].platforms).toHaveLength(4);
  });

  it("同名但不同目录的项目分开，只有名称且有歧义的会话单独归组", () => {
    const index = buildProjectIndex([
      session("1", "codex", "C:/Work/Alpha"), session("2", "claude", "D:/Work/Alpha"), session("3", "pi", null),
    ]);
    expect(index.groups).toHaveLength(3);
    expect(index.groups.map((group) => group.count)).toEqual([1, 1, 1]);
    expect(index.sessionKeys.get("pi:3")).toBe("name:alpha");
  });

  it("仅有项目名时，可并入唯一已知目录，并正确区分跨平台相同会话 ID", () => {
    const index = buildProjectIndex([session("same-id", "codex", "C:/Work/Alpha"), session("same-id", "claude", null)]);
    expect(index.groups).toHaveLength(1);
    expect(index.groups[0].count).toBe(2);
    expect(index.sessionKeys.get("codex:same-id")).toBe(index.sessionKeys.get("claude:same-id"));
  });

  it("支持项目字段中的完整目录、file URI 和 UNC 路径", () => {
    const index = buildProjectIndex([
      session("1", "codex", "C:/Work/中文项目", "中文项目"),
      session("2", "claude", null, "file:///C:/Work/%E4%B8%AD%E6%96%87%E9%A1%B9%E7%9B%AE"),
    ]);
    expect(index.groups).toHaveLength(1);
    expect(index.groups[0].label).toBe("中文项目");
    expect(normalizeProjectPath("\\\\Server\\Share\\Alpha\\")?.key).toBe(normalizeProjectPath("file://server/Share/Alpha")?.key);
    expect(normalizeProjectPath("\\\\?\\UNC\\Server\\Share\\Alpha")?.key).toBe(normalizeProjectPath("//server/share/alpha")?.key);
  });

  it("保留 POSIX 路径大小写，缺少项目信息的会话仍可查看", () => {
    const index = buildProjectIndex([
      session("1", "codex", "/home/user/Alpha"), session("2", "claude", "/home/user/alpha"),
      session("3", "hermes", null, null), session("4", "pi", "", ""),
    ]);
    expect(index.groups).toHaveLength(3);
    expect(index.groups.find((group) => group.key === "unknown")?.count).toBe(2);
    expect(normalizeProjectPath("not-an-absolute-path")).toBeNull();
  });

  it("项目按会话数量排序，刷新或移除会话后数量随之变化", () => {
    const sessions = [session("1", "codex", "C:/Work/Alpha"), session("2", "claude", "C:/Work/Alpha"), session("3", "pi", null, "Beta")];
    expect(buildProjectIndex(sessions).groups[0].count).toBe(2);
    const refreshed = buildProjectIndex(sessions.slice(2));
    expect(refreshed.groups).toHaveLength(1);
    expect(refreshed.groups[0].label).toBe("Beta");
    expect(buildProjectIndex([]).groups).toEqual([]);
  });
});

describe("项目、平台与现有筛选组合", () => {
  const sessions = [
    session("1", "codex", "C:/Work/Alpha"), session("2", "claude", "C:/Work/Alpha", "Alpha", true),
    session("3", "pi", "D:/Else/Alpha"),
  ];
  const projects = buildProjectIndex(sessions);
  const options = { mode: "project" as const, platform: "codex", project: "path:c:/work/alpha", projects, query: "", archive: "all" as const };

  it("项目模式跨平台查看，不叠加隐藏的平台选择", () => {
    expect(filterSessions(sessions, options).map((s) => s.platform)).toEqual(["codex", "claude"]);
    expect(filterSessions(sessions, { ...options, mode: "platform", platform: "pi" }).map((s) => s.platform)).toEqual(["pi"]);
  });

  it("项目筛选仍可与搜索、归档状态配合", () => {
    expect(filterSessions(sessions, { ...options, archive: "archived" }).map((s) => s.id)).toEqual(["2"]);
    expect(filterSessions(sessions, { ...options, query: "claude" }).map((s) => s.id)).toEqual(["2"]);
    expect(filterSessions(sessions, { ...options, archive: "unarchived", query: "claude" })).toEqual([]);
    expect(filterSessions(sessions, { ...options, project: "all" })).toHaveLength(3);
  });
});

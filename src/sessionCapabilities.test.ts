import { describe, expect, it } from "vitest";
import type { PlatformInfo, Session } from "./api";
import { canDeleteSession } from "./sessionCapabilities";

const gemini = { platform: "gemini", archived: true } as Session;
const claude = { platform: "claude", archived: true } as Session;

describe("平台删除能力", () => {
  it("旧启动快照或平台数据未到达时，已归档 Gemini 仍不可删除", () => {
    expect(canDeleteSession(gemini, [])).toBe(false);
    expect(canDeleteSession(gemini, [{ platform: "gemini" } as PlatformInfo])).toBe(false);
    expect(canDeleteSession(claude, [])).toBe(true);
  });

  it("混合批量选择只保留后端声明可删除的会话", () => {
    const platforms = [{ platform: "gemini", canDelete: false }, { platform: "claude", canDelete: true }] as PlatformInfo[];
    expect([gemini, claude].filter((s) => s.archived && canDeleteSession(s, platforms))).toEqual([claude]);
  });

  it("后端能力字段优先于兼容逻辑", () => {
    expect(canDeleteSession(claude, [{ platform: "claude", canDelete: false } as PlatformInfo])).toBe(false);
  });
});

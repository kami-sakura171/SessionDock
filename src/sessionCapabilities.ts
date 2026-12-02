import type { PlatformInfo, Session } from "./api";

/** 旧启动快照没有能力字段，Gemini 仍按首版仅浏览/导出/归档处理。 */
export function canDeleteSession(session: Session, platforms: PlatformInfo[]) {
  return platforms.find((p) => p.platform === session.platform)?.canDelete ?? session.platform !== "gemini";
}

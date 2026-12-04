import type { Session } from "./api";

export type ProjectGroup = {
  key: string;
  label: string;
  path: string | null;
  count: number;
  platforms: string[];
};
export type ProjectIndex = { groups: ProjectGroup[]; sessionKeys: Map<string, string> };
export type SidebarMode = "platform" | "project";

const sessionKey = (session: Session) => `${session.platform}:${session.id}`;
const nameKey = (name: string) => name.trim().toLowerCase();

/** 只做路径语法归一化，不假定不同磁盘或不同克隆目录是同一项目。 */
export function normalizeProjectPath(raw: string | null): { key: string; path: string; label: string } | null {
  if (!raw?.trim()) return null;
  let path = raw.trim();
  if (/^file:\/\//i.test(path)) {
    try {
      const url = new URL(path);
      path = decodeURIComponent(url.pathname);
      if (url.hostname && url.hostname !== "localhost") path = `//${url.hostname}${path}`;
      else path = path.replace(/^\/([a-z]:\/)/i, "$1");
    } catch { return null; }
  }
  path = path.replace(/\\/g, "/").replace(/^\/\/\?\/UNC\//i, "//").replace(/^\/\/\?\//, "");
  const drive = /^([a-z]):\//i.exec(path);
  const unc = path.startsWith("//");
  if (!drive && !unc && !path.startsWith("/")) return null;
  const prefix = drive ? `${drive[1].toUpperCase()}:/` : unc ? "//" : "/";
  const parts: string[] = [];
  for (const part of path.slice(drive ? 3 : unc ? 2 : 1).split("/")) {
    if (!part || part === ".") continue;
    if (part === "..") {
      if (parts.length > (unc ? 2 : 0)) parts.pop();
    } else parts.push(part);
  }
  path = prefix + parts.join("/");
  const identity = drive || unc ? path.toLowerCase() : path;
  return { key: `path:${identity}`, path, label: parts[parts.length - 1] || path };
}

export function buildProjectIndex(sessions: Session[]): ProjectIndex {
  const groups = new Map<string, ProjectGroup>();
  const aliases = new Map<string, Set<string>>();
  const sessionKeys = new Map<string, string>();
  const paths = new Map<string, ReturnType<typeof normalizeProjectPath>>();
  const alias = (name: string | null, key: string) => {
    if (!name?.trim()) return;
    const normalized = nameKey(name);
    if (!aliases.has(normalized)) aliases.set(normalized, new Set());
    aliases.get(normalized)!.add(key);
  };

  // 先收集有目录的项目，再为只有名字的平台寻找唯一匹配。
  for (const session of sessions) {
    const path = normalizeProjectPath(session.cwd) ?? normalizeProjectPath(session.project);
    paths.set(sessionKey(session), path);
    if (!path) continue;
    if (!groups.has(path.key)) groups.set(path.key, { ...path, count: 0, platforms: [] });
    alias(path.label, path.key);
    if (!normalizeProjectPath(session.project)) alias(session.project, path.key);
  }

  for (const session of sessions) {
    const path = paths.get(sessionKey(session));
    const name = session.project?.trim();
    const candidates = name ? aliases.get(nameKey(name)) : undefined;
    const key = path?.key ?? (candidates?.size === 1 ? [...candidates][0] : name ? `name:${nameKey(name)}` : "unknown");
    if (!groups.has(key)) groups.set(key, { key, label: name || "未识别项目", path: null, count: 0, platforms: [] });
    const group = groups.get(key)!;
    group.count++;
    if (!group.platforms.includes(session.platform)) group.platforms.push(session.platform);
    sessionKeys.set(sessionKey(session), key);
  }

  const collator = new Intl.Collator("zh-CN", { numeric: true, sensitivity: "base" });
  return {
    groups: [...groups.values()].sort((a, b) => b.count - a.count || collator.compare(a.label, b.label) || collator.compare(a.key, b.key)),
    sessionKeys,
  };
}

export function filterSessions(sessions: Session[], options: {
  mode: SidebarMode;
  platform: string;
  project: string;
  projects: ProjectIndex;
  query: string;
  archive: "all" | "archived" | "unarchived";
}) {
  const query = options.query.trim().toLowerCase();
  return sessions.filter((session) => {
    if (options.mode === "platform" && options.platform !== "all" && session.platform !== options.platform) return false;
    if (options.mode === "project" && options.project !== "all" && options.projects.sessionKeys.get(sessionKey(session)) !== options.project) return false;
    if (options.archive === "archived" && !session.archived) return false;
    if (options.archive === "unarchived" && session.archived) return false;
    return !query || [session.title, session.project, session.cwd].some((text) => text?.toLowerCase().includes(query));
  });
}

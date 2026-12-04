import type { PlatformInfo } from "./api";
import type { ProjectGroup, SidebarMode } from "./sessionProjects";

export const PLATFORM_COLOR: Record<string, string> = {
  codex: "#4a7392", claude: "#c15f3c", cursor: "#6b8a63", antigravity: "#8a6a9e",
  gemini: "#4285f4", hermes: "#a8823f", pi: "#6f7fa8", vscode: "#4f7d7a", kiro: "#a3607a", deepseek: "#4d6bfe",
};

export function SidebarIcon({ collapsed }: { collapsed: boolean }) {
  return <svg viewBox="0 0 20 20" width="17" height="17" aria-hidden="true" fill="none">
    <rect x="2.75" y="3" width="14.5" height="14" rx="2" stroke="currentColor" strokeWidth="1.5" />
    <path d="M5 3.75h3v12.5H5a1.5 1.5 0 0 1-1.5-1.5v-9.5A1.5 1.5 0 0 1 5 3.75Z" fill="currentColor" opacity={collapsed ? 0.35 : 1} />
    <path d="M8.5 3.75v12.5" stroke="currentColor" strokeWidth="1.25" />
  </svg>;
}

function FolderIcon() {
  return <svg className="project-icon" viewBox="0 0 18 18" width="15" height="15" aria-hidden="true" fill="none" stroke="currentColor" strokeWidth="1.25">
    <path d="M2.5 5A1.5 1.5 0 0 1 4 3.5h3l1.5 1.75H14A1.5 1.5 0 0 1 15.5 6.75V13A1.5 1.5 0 0 1 14 14.5H4A1.5 1.5 0 0 1 2.5 13Z" />
  </svg>;
}

type Props = {
  mode: SidebarMode;
  onModeChange: (mode: SidebarMode) => void;
  platforms: PlatformInfo[];
  projects: ProjectGroup[];
  platform: string;
  project: string;
  onPlatformChange: (platform: string) => void;
  onProjectChange: (project: string) => void;
  total: number;
  trashCount: number;
  onOpenTrash: () => void;
};

export default function SessionSidebar(props: Props) {
  const { mode, platforms, projects, platform, project, total } = props;
  const all = mode === "platform" ? platform === "all" : project === "all";
  return <aside className="sidebar" id="session-sidebar" aria-label="会话侧边栏">
    <div className="sidebar-heading">会话分组</div>
    <div className="sidebar-modes" role="group" aria-label="会话分组方式">
      <button type="button" aria-pressed={mode === "platform"} onClick={() => props.onModeChange("platform")}>平台</button>
      <button type="button" aria-pressed={mode === "project"} onClick={() => props.onModeChange("project")}>项目</button>
    </div>
    <div className="side-title">{mode === "platform" ? "平台" : `项目 · ${projects.length}`}</div>
    <nav className="sidebar-list" aria-label={mode === "platform" ? "按平台筛选" : "按项目筛选"}>
      <button type="button" className={`platform ${all ? "active" : ""}`} aria-pressed={all}
        onClick={() => mode === "platform" ? props.onPlatformChange("all") : props.onProjectChange("all")}>
        <span className="dot" style={{ background: "#c15f3c" }} />
        <span className="name">全部</span><span className="count">{total}</span>
      </button>
      {mode === "platform" ? platforms.filter((p) => p.count > 0 || p.platform === platform).map((p) =>
        <button type="button" key={p.platform} className={`platform ${platform === p.platform ? "active" : ""}`}
          aria-pressed={platform === p.platform} onClick={() => props.onPlatformChange(p.platform)}
          title={p.error ? `读取异常：${p.error}` : p.label}>
          <span className="dot" style={{ background: PLATFORM_COLOR[p.platform] ?? "#a89e8e" }} />
          <span className="name">{p.label}</span><span className="count">{p.count}</span>
        </button>
      ) : projects.map((group) =>
        <button type="button" key={group.key} className={`platform project-row ${project === group.key ? "active" : ""}`}
          aria-pressed={project === group.key} onClick={() => props.onProjectChange(group.key)}
          title={`${group.path || group.label}\n${group.count} 个会话 · ${group.platforms.length} 个平台`}>
          <FolderIcon />
          <span className="project-description"><span className="name">{group.label}</span>
            <span className="project-path">{group.path || (group.key === "unknown" ? "无项目名称或目录" : "未提供项目目录")}</span>
          </span>
          <span className="count">{group.count}</span>
        </button>
      )}
      {mode === "project" && projects.length === 0 && <div className="sidebar-empty">暂无项目会话</div>}
    </nav>
    <div className="sidebar-footer">
      <button type="button" className="platform" onClick={props.onOpenTrash}>
        <span className="dot" style={{ background: "#8a6a9e" }} />
        <span className="name">隔离区</span><span className="count">{props.trashCount}</span>
      </button>
    </div>
  </aside>;
}

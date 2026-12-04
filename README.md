# SessionDock

**Unified local session manager for AI coding agents (Tauri 2 + Rust + React).**  
**本机 AI 编程助手会话统一管理桌面应用（Tauri 2 + Rust + React）。**

[English](#english) | [中文](#中文)

---

<a id="english"></a>

## English

**SessionDock** is a lightweight desktop application built with **Tauri 2 (Rust)** and **React + TypeScript** for browsing, searching, exporting, archiving, and safely deleting local chat sessions across multiple AI coding agents.

### Supported Platforms (10)

| Platform | Local Data Source |
| :--- | :--- |
| **Codex** | `~/.codex` (`state_*.sqlite`, `thread_history_*.sqlite`, `rollout-*.jsonl`) |
| **Claude Code** | `~/.claude/projects` (`*.jsonl`) |
| **Cursor** | `%APPDATA%/Cursor/User/globalStorage/state.vscdb` |
| **Antigravity** | `~/.gemini/antigravity/brain` (`transcript/*.jsonl`) |
| **Gemini CLI** | `~/.gemini/tmp/*/chats/session-*.json` / `session-*.jsonl` |
| **DeepSeek Harness** | `~/.dsh/sessions` (`session.v4.jsonl.zstd`) |
| **Hermes** | `%LOCALAPPDATA%/hermes/state.db` |
| **Pi** | `~/.pi/agent/sessions` (`*.jsonl`) |
| **VS Code** | `%APPDATA%/Code/User/workspaceStorage/*/chatSessions` |
| **Kiro** | `%APPDATA%/Kiro/User/globalStorage/kiro.kiroagent` |

Gemini CLI supports browsing, searching, Markdown export, and local archiving. Quarantine deletion is not enabled yet; batch deletion skips Gemini sessions. JSON and JSONL histories are supported, including message patches and rewinds. The scanner honors `GEMINI_CLI_HOME` (sessions are then under `<GEMINI_CLI_HOME>/.gemini/tmp/`). Tool calls and thoughts are omitted from the preview, and attachments appear as placeholders. Subagent sessions are hidden.

Codex paginated histories follow the active rollout's `history_base` references and their byte/ordinal boundaries. The session count, preview, and Markdown export use the reconstructed history. Missing segments produce an explicit read error. Quarantine deletion refuses histories that inherit or are referenced by other segments. Manual refresh reports completion, session counts, and platform read failures.

### Key Features

- **Unified Session Browser**: Concurrently scan all supported AI coding agents via Rust (`rayon`), automatically hide platforms with 0 sessions, filter by platform or archive status, search by title/project/working directory, and freely resize table columns.
- **Rich Conversation Preview**:
  - Right-aligned user bubbles and left-aligned full-width assistant responses.
  - Markdown rendering with `highlight.js` syntax highlighting, one-click code copy, and `KaTeX` math formulas.
  - Floating turn index card & right-side minimap rail for accurate jumping in long conversations.
- **Markdown Export**: Copy Markdown directly or export single/batch sessions with the built-in themed file & folder picker.
- **Safe Archive & Quarantine Deletion**:
  - Enforces **archive-before-delete** to prevent accidental loss.
  - Deleted sessions are backed up to Quarantine (`%APPDATA%/session-dock/trash`) before removal from the original database/files, supporting one-click restore or permanent purge.
  - Checks running agent processes before modifying SQLite databases and respects Hermes gateway ledger triggers.
- **Lightweight & Fast**: Native Rust backend + system WebView2 (`~5 MB` NSIS installer), disk snapshot startup + background scanning, lazy-loaded Markdown/KaTeX chunks, `content-visibility: auto`, and GPU-composited splitter guide dragging.

### Download

Pre-built Windows installers are available on the [Releases](https://github.com/kami-sakura171/SessionDock/releases) page.

In-app downloads use the Windows system proxy and the mirror prefix currently entered in the update dialog. Temporary network failures are retried. If a download still fails, use “在浏览器中下载” or download the installer from Releases and install it over the existing version. On older versions, recheck for updates after changing the mirror prefix.

### Development & Build

```bash
npm install
npm run dev      # Start Vite dev server & Tauri
npm run build    # Type-check & build frontend assets
npm test         # Frontend regression tests
npm run dist     # Build Windows NSIS installer (GNU toolchain)
```

---

<a id="中文"></a>

## 中文

**SessionDock** 是一款基于 **Tauri 2（Rust）** 与 **React + TypeScript** 构建的轻量级桌面应用，用于统一浏览、搜索、导出、归档以及安全清理本机多个 AI 编程助手的本地对话记录。

### 支持平台（10 个）

| 平台 | 本地数据来源 |
| :--- | :--- |
| **Codex** | `~/.codex`（`state_*.sqlite`、`thread_history_*.sqlite`、`rollout-*.jsonl`） |
| **Claude Code** | `~/.claude/projects`（`*.jsonl`） |
| **Cursor** | `%APPDATA%/Cursor/User/globalStorage/state.vscdb` |
| **Antigravity** | `~/.gemini/antigravity/brain`（`transcript/*.jsonl`） |
| **Gemini CLI** | `~/.gemini/tmp/*/chats/session-*.json` / `session-*.jsonl` |
| **DeepSeek Harness** | `~/.dsh/sessions`（`session.v4.jsonl.zstd`） |
| **Hermes** | `%LOCALAPPDATA%/hermes/state.db` |
| **Pi** | `~/.pi/agent/sessions`（`*.jsonl`） |
| **VS Code** | `%APPDATA%/Code/User/workspaceStorage/*/chatSessions` |
| **Kiro** | `%APPDATA%/Kiro/User/globalStorage/kiro.kiroagent` |

Gemini CLI 支持浏览、搜索、Markdown 导出和本地归档，暂未启用隔离区删除，批量删除会跳过 Gemini 会话。同时兼容 JSON 和 JSONL 历史，包括消息补丁与回退；支持 `GEMINI_CLI_HOME`（会话位于 `<GEMINI_CLI_HOME>/.gemini/tmp/`）。预览省略工具调用和思考内容，附件显示为占位说明，默认隐藏子代理会话。

Codex 分页历史会从当前分段沿 `history_base` 读取，并遵守字节与记录序号边界，列表计数、预览和 Markdown 导出共用还原结果。缺少分段时会明确报错；包含继承关系或仍被其他分段引用的会话暂不允许移入隔离区。手动刷新完成后会显示会话数量及平台读取失败情况。

### 核心功能

- **多平台会话聚合**：通过 Rust + `rayon` 并发扫描本机 AI 编程助手会话，自动隐藏无会话的空平台，支持按平台、归档状态筛选，按标题/项目/目录搜索，以及自由拖拽调整表头列宽。
- **沉浸式预览阅读**：
  - 用户消息靠右气泡展示，助手回答靠左全宽排布。
  - 支持 Markdown 渲染、`highlight.js` 代码高亮与一键复制、`KaTeX` 数学公式。
  - 右侧常驻刻度轨与悬浮「对话索引」卡片，长会话中精确跳转定位。
- **Markdown 导出**：支持一键复制 Markdown，或通过自绘统一样式的路径选择弹窗进行单条导出与批量导出。
- **归档与隔离区安全删除**：
  - 遵循「仅已归档会话可删除」规则，防止误删重要对话。
  - 删除前先完整备份至本地隔离区（`%APPDATA%/session-dock/trash`），支持随时一键还原或彻底清空。
  - 操作平台 SQLite 数据库前自动检测对应客户端进程是否占用，并尊重 Hermes 网关运行账本保护规则。
- **轻量与流畅**：Rust 原生后端 + 系统 WebView2（安装包仅约 **5 MB**），启动快照秒开 + 后台并发扫描、`Markdown` 懒加载、`content-visibility: auto` 渲染优化及辅助线 GPU 拖拽。

### 下载安装

可在 [Releases](https://github.com/kami-sakura171/SessionDock/releases) 页面下载最新 Windows 安装包。

应用内下载会读取 Windows 系统代理，并使用更新窗口当前填写的镜像前缀；临时网络错误会自动重试。仍然失败时，可点「在浏览器中下载」，或从 Releases 手动下载安装包覆盖安装。旧版本修改镜像前缀后，需要先点「重新检查」再下载。

### 本地开发与打包

```bash
npm install
npm run dev      # 启动 Vite 开发服务器与 Tauri
npm run build    # TypeScript 类型检查与前端构建
npm test         # 前端回归测试
npm run dist     # 打包 Windows NSIS 安装包（GNU 工具链）
```

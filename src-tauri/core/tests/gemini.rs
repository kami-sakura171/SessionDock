//! Gemini 使用隔离目录与合成记录验证，不访问真实 CLI 数据或运行模型。
use serde_json::{json, Value};
use session_dock_core::{delete, sessions, store};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct Fixture {
    dir: PathBuf,
    previous: Vec<(&'static str, Option<std::ffi::OsString>)>,
    _guard: MutexGuard<'static, ()>,
}

impl Fixture {
    fn new() -> Self {
        let guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!(
            "sessiondock-gemini-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let previous = [
            "GEMINI_CLI_HOME",
            "SESSIONDOCK_DATA_DIR",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "CODEX_HOME",
            "HERMES_HOME",
            "CLAUDE_PROJECTS_DIR",
        ]
        .into_iter()
        .map(|key| (key, std::env::var_os(key)))
        .collect();
        std::env::set_var("GEMINI_CLI_HOME", &dir);
        std::env::set_var("SESSIONDOCK_DATA_DIR", dir.join("sessiondock-data"));
        std::env::set_var("USERPROFILE", &dir);
        std::env::set_var("APPDATA", dir.join("appdata"));
        std::env::set_var("LOCALAPPDATA", dir.join("local-appdata"));
        std::env::set_var("CODEX_HOME", dir.join("codex"));
        std::env::set_var("HERMES_HOME", dir.join("hermes"));
        std::env::set_var("CLAUDE_PROJECTS_DIR", dir.join("claude"));
        Self {
            dir,
            previous,
            _guard: guard,
        }
    }

    fn root(&self) -> PathBuf {
        self.dir.join(".gemini")
    }
    fn project(&self, name: &str) -> PathBuf {
        let project = self.root().join("tmp").join(name);
        fs::create_dir_all(project.join("chats")).unwrap();
        project
    }
    fn json(&self, project: &str, name: &str, record: Value) -> PathBuf {
        let file = self
            .project(project)
            .join("chats")
            .join(format!("session-{name}.json"));
        fs::write(&file, serde_json::to_vec(&record).unwrap()).unwrap();
        file
    }
    fn jsonl(&self, project: &str, name: &str, records: &[Value]) -> PathBuf {
        let file = self
            .project(project)
            .join("chats")
            .join(format!("session-{name}.jsonl"));
        let mut output = fs::File::create(&file).unwrap();
        for record in records {
            writeln!(output, "{record}").unwrap();
        }
        file
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        for (key, value) in &self.previous {
            match value {
                Some(value) => std::env::set_var(key, value),
                None => std::env::remove_var(key),
            }
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn metadata(id: &str, project: &str) -> Value {
    json!({"sessionId":id, "projectHash":project, "startTime":"2026-12-01T00:00:00Z", "lastUpdated":"2026-12-01T00:00:01Z"})
}
fn message(id: &str, kind: &str, text: &str) -> Value {
    json!({"id":id, "type":kind, "content":text, "timestamp":"2026-12-01T00:00:02Z"})
}
fn texts(id: &str) -> Vec<String> {
    sessions::read("gemini", id)
        .unwrap()
        .into_iter()
        .map(|m| m.text)
        .collect()
}
fn append(file: &Path, record: &Value) {
    writeln!(
        fs::OpenOptions::new().append(true).open(file).unwrap(),
        "{record}"
    )
    .unwrap();
}

#[test]
fn legacy_json_project_mapping_export_and_archive_leave_source_unchanged() {
    let fixture = Fixture::new();
    let mut record = metadata("session-1", "hash-1");
    record["summary"] = json!("修复 中文项目");
    record["messages"] = json!([
        message("u1", "user", "你好"),
        message("a1", "gemini", "**回复**")
    ]);
    let file = fixture.json("project-hash", "legacy", record);
    let project_path = fixture.dir.join("工作区").join("中文项目");
    fs::write(
        fixture.project("project-hash").join(".project_root"),
        project_path.to_string_lossy().as_bytes(),
    )
    .unwrap();
    let before = fs::read(&file).unwrap();
    let rows = sessions::gemini::list().unwrap();
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row.title, "修复 中文项目");
    assert_eq!(row.project.as_deref(), Some("中文项目"));
    assert_eq!(row.cwd.as_deref(), Some(project_path.to_str().unwrap()));
    assert_eq!(row.message_count, 2);
    assert_eq!(row.created_at, Some(1796083200000));
    // 元数据中的 lastUpdated 落后于消息时间时，使用最新消息时间。
    assert_eq!(row.updated_at, Some(1796083202000));
    assert_eq!(texts(&row.id), ["你好", "**回复**"]);
    let markdown = sessions::export_markdown("gemini", &row.id, &row.title).unwrap();
    assert!(markdown.contains("平台: Gemini CLI"));
    assert!(markdown.contains("### 👤 用户\n\n你好"));
    assert!(markdown.contains("### 🤖 助手\n\n**回复**"));
    store::set_archived("gemini", &row.id, true).unwrap();
    assert!(store::is_archived("gemini", &row.id));
    assert_eq!(sessions::gemini::list().unwrap()[0].id, row.id);
    assert_eq!(fs::read(file).unwrap(), before);
    assert!(sessions::ADAPTERS
        .iter()
        .any(|a| a.id == "gemini" && a.label == "Gemini CLI"));
}

#[test]
fn jsonl_replays_replacements_patches_removals_and_order_before_display() {
    let fixture = Fixture::new();
    fixture.jsonl("project", "patch", &[
        metadata("one", "project"), message("u1", "user", "first"), message("a1", "gemini", "old"),
        message("a1", "gemini", "replacement"), message("u2", "user", "next"), message("a2", "gemini", "remove me"),
        json!({"$patch":{"id":"a1","content":"updated"}}),
        json!({"$patch":{"updates":[{"id":"u2","content":[{"text":"revised"}]}],"removeIds":["a2"],"orderIds":["u2","a1","a1","missing"]}}),
        json!({"$set":{"summary":"patched title"}}),
    ]);
    let rows = sessions::gemini::list().unwrap();
    assert_eq!(rows[0].title, "patched title");
    assert_eq!(rows[0].message_count, 3);
    assert_eq!(texts(&rows[0].id), ["first", "revised", "updated"]);
}

#[test]
fn rewind_removes_target_and_later_messages_and_unknown_target_clears_history() {
    let fixture = Fixture::new();
    let file = fixture.jsonl(
        "project",
        "rewind",
        &[
            metadata("one", "project"),
            message("u1", "user", "keep"),
            message("a1", "gemini", "discard"),
            message("u2", "user", "also discard"),
            json!({"$rewindTo":"a1"}),
            message("a3", "gemini", "new answer"),
        ],
    );
    let id = sessions::gemini::list().unwrap()[0].id.clone();
    assert_eq!(texts(&id), ["keep", "new answer"]);
    append(&file, &json!({"$rewindTo":"not found"}));
    append(&file, &message("u3", "user", "new conversation"));
    assert_eq!(texts(&id), ["new conversation"]);
    assert_eq!(
        sessions::gemini::list().unwrap()[0].title,
        "new conversation"
    );
}

#[test]
fn set_messages_replaces_history_and_embedded_snapshot_is_supported() {
    let fixture = Fixture::new();
    let mut initial = metadata("one", "project");
    initial["messages"] = json!([message("u1", "user", "old embedded message")]);
    fixture.jsonl("project", "snapshot", &[
        initial, message("a1", "gemini", "old answer"),
        json!({"$set":{"messages":[message("u2", "user", "new question"),message("a2", "gemini", "new answer")]}}),
    ]);
    let rows = sessions::gemini::list().unwrap();
    assert_eq!(rows[0].title, "new question");
    assert_eq!(texts(&rows[0].id), ["new question", "new answer"]);
}

#[test]
fn text_parts_attachments_display_content_and_hidden_records() {
    let fixture = Fixture::new();
    fixture.jsonl("project", "parts", &[
        metadata("one", "project"),
        json!({"id":"u1","type":"user","content":"injected content","displayContent":["visible ",{"text":"question"},{"inlineData":{"mimeType":"image/png","data":"base64 secret"}}]}),
        json!({"id":"a1","type":"gemini","content":[{"thought":true,"text":"hidden reasoning"},{"text":"answer "},"continued",{"functionCall":{"name":"tool","args":{}}}]}),
        json!({"id":"a2","type":"gemini","content":[{"functionCall":{"name":"tool"}}],"thoughts":[{"description":"hidden"}],"toolCalls":[{"result":"hidden tool output"}]}),
        message("command", "user", "/help"), message("context", "user", "<session_context>hidden"),
        message("notice", "info", "notice"), message("error", "error", "error"),
    ]);
    let rows = sessions::gemini::list().unwrap();
    let text = texts(&rows[0].id);
    assert_eq!(rows[0].message_count, 2);
    assert!(text[0].starts_with("visible question"));
    assert!(text[0].contains("[附件]"));
    assert_eq!(text[1], "answer continued");
    assert!(!text.join(" ").contains("hidden"));
    assert!(!text.join(" ").contains("base64"));
}

#[test]
fn subagents_empty_files_bad_files_and_non_session_files_do_not_pollute_list() {
    let fixture = Fixture::new();
    fixture.jsonl(
        "project",
        "valid",
        &[metadata("valid", "project"), message("u1", "user", "valid")],
    );
    let mut child = metadata("child", "project");
    child["kind"] = json!("subagent");
    fixture.jsonl(
        "project",
        "child",
        &[child, message("u1", "user", "hidden child")],
    );
    fixture.jsonl("project", "empty", &[metadata("empty", "project")]);
    let bad = fixture
        .project("project")
        .join("chats")
        .join("session-corrupt.jsonl");
    fs::write(bad, "{bad json}\n").unwrap();
    fixture.json("project", "wrong-schema", json!({"sessionId":"wrong"}));
    fs::write(
        fixture
            .project("project")
            .join("chats")
            .join("checkpoint.json"),
        "{}",
    )
    .unwrap();
    let antigravity = fixture.root().join("antigravity").join("brain");
    fs::create_dir_all(&antigravity).unwrap();
    fs::write(antigravity.join("session-unrelated.json"), "{}").unwrap();
    let rows = sessions::gemini::list().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].title, "valid");
}

#[test]
fn trailing_partial_jsonl_record_is_tolerated_and_completion_invalidates_cache() {
    let fixture = Fixture::new();
    let file = fixture.jsonl(
        "project",
        "active",
        &[metadata("one", "project"), message("a1", "gemini", "old")],
    );
    fs::OpenOptions::new()
        .append(true)
        .open(&file)
        .unwrap()
        .write_all(b"{\"$patch\":{\"id\":\"a1\",\"content\":\"re")
        .unwrap();
    let id = sessions::gemini::list().unwrap()[0].id.clone();
    assert_eq!(texts(&id), ["old"]);
    fs::OpenOptions::new()
        .append(true)
        .open(&file)
        .unwrap()
        .write_all(b"vised\"}}\n")
        .unwrap();
    assert_eq!(texts(&id), ["revised"]);
}

#[test]
fn same_uuid_in_different_projects_is_distinct_and_migration_copies_are_deduplicated() {
    let fixture = Fixture::new();
    let mut legacy = metadata("same-uuid", "hash-a");
    legacy["messages"] = json!([message("u1", "user", "old copy")]);
    fixture.json("old-hash-folder", "one", legacy);
    let mut newer = metadata("same-uuid", "hash-a");
    newer["lastUpdated"] = json!("2026-12-02T00:00:00Z");
    fixture.jsonl(
        "new-slug",
        "two",
        &[newer, message("u1", "user", "new copy")],
    );
    fixture.jsonl(
        "other-project",
        "three",
        &[
            metadata("same-uuid", "hash-b"),
            message("u1", "user", "other project"),
        ],
    );
    let rows = sessions::gemini::list().unwrap();
    assert_eq!(rows.len(), 2);
    assert_ne!(rows[0].id, rows[1].id);
    assert!(rows.iter().any(|s| s.title == "new copy"));
    assert!(!rows.iter().any(|s| s.title == "old copy"));
}

#[test]
fn cache_reuses_unchanged_sessions_and_refreshes_project_mapping_and_removed_files() {
    let fixture = Fixture::new();
    let file = fixture.jsonl(
        "project-slug",
        "one",
        &[metadata("one", "hash"), message("u1", "user", "question")],
    );
    let path_a = fixture
        .dir
        .join("workspace-a")
        .to_string_lossy()
        .to_string();
    fs::write(
        fixture.root().join("projects.json"),
        json!({"projects":{path_a.clone():"project-slug"}}).to_string(),
    )
    .unwrap();
    assert_eq!(
        sessions::gemini::list().unwrap()[0].cwd.as_deref(),
        Some(path_a.as_str())
    );
    let cache = store::root().join("gemini-index.json");
    let modified = fs::metadata(&cache).unwrap().modified().unwrap();
    sessions::gemini::list().unwrap();
    assert_eq!(fs::metadata(&cache).unwrap().modified().unwrap(), modified);
    let path_b = fixture
        .dir
        .join("workspace-b")
        .to_string_lossy()
        .to_string();
    fs::write(
        fixture.project("project-slug").join(".project_root"),
        path_b.as_bytes(),
    )
    .unwrap();
    assert_eq!(
        sessions::gemini::list().unwrap()[0].cwd.as_deref(),
        Some(path_b.as_str())
    );
    fs::remove_file(file).unwrap();
    assert!(sessions::gemini::list().unwrap().is_empty());
    assert!(store::read_json_cache("gemini-index.json")["entries"]
        .as_object()
        .unwrap()
        .is_empty());
}

#[test]
fn missing_cli_directory_is_empty_and_untrusted_ids_cannot_read_arbitrary_paths() {
    let fixture = Fixture::new();
    assert!(sessions::gemini::list().unwrap().is_empty());
    let file = fixture.dir.join("keep.json");
    fs::write(&file, "keep").unwrap();
    assert!(sessions::gemini::read("../../keep.json").is_err());
    assert_eq!(fs::read_to_string(file).unwrap(), "keep");
}

#[test]
fn gemini_deletion_is_rejected_before_any_backup_or_source_mutation() {
    let fixture = Fixture::new();
    let file = fixture.jsonl(
        "project",
        "one",
        &[metadata("one", "project"), message("u1", "user", "keep")],
    );
    let row = sessions::gemini::list().unwrap().remove(0);
    store::set_archived("gemini", &row.id, true).unwrap();
    assert!(!delete::supports_deletion("gemini"));
    assert!(delete::supports_deletion("antigravity"));
    let before = fs::read(&file).unwrap();
    assert!(delete::remove("gemini", &row.id, &row)
        .unwrap_err()
        .contains("暂不支持"));
    assert_eq!(fs::read(file).unwrap(), before);
    assert!(store::list_trash().is_empty());
    assert!(!store::trash_root().exists());
}

#[test]
fn utf8_bom_is_supported_for_both_formats() {
    let fixture = Fixture::new();
    let mut record = metadata("json", "project");
    record["messages"] = json!([message("u1", "user", "JSON")]);
    let json = fixture.json("project", "bom-json", record);
    let jsonl = fixture.jsonl(
        "project",
        "bom-jsonl",
        &[metadata("jsonl", "project"), message("u1", "user", "JSONL")],
    );
    for file in [json, jsonl] {
        let mut bytes = vec![0xef, 0xbb, 0xbf];
        bytes.extend(fs::read(&file).unwrap());
        fs::write(file, bytes).unwrap();
    }
    assert_eq!(sessions::gemini::list().unwrap().len(), 2);
}

#[test]
fn default_home_global_payload_and_archive_use_the_registered_adapter() {
    let fixture = Fixture::new();
    std::env::remove_var("GEMINI_CLI_HOME");
    fixture.jsonl(
        "project",
        "global",
        &[metadata("one", "hash"), message("u1", "user", "question")],
    );
    let row = sessions::gemini::list().unwrap().remove(0);
    store::set_archived("gemini", &row.id, true).unwrap();
    let payload = sessions::list_all();
    let platform = payload
        .platforms
        .iter()
        .find(|p| p.platform == "gemini")
        .unwrap();
    assert_eq!(platform.label, "Gemini CLI");
    assert_eq!(platform.count, 1);
    assert!(!platform.can_delete);
    assert!(platform.error.is_none());
    let gemini = payload
        .sessions
        .iter()
        .find(|s| s.platform == "gemini")
        .unwrap();
    assert!(gemini.archived);
    assert_eq!(texts(&gemini.id), ["question"]);
    let value = serde_json::to_value(platform).unwrap();
    assert_eq!(value["canDelete"], false);
}

#[test]
fn existing_platform_snapshot_remains_deserializable() {
    let platform: sessions::PlatformInfo = serde_json::from_value(json!({
        "platform":"claude", "label":"Claude Code", "count":0, "error":null,
    }))
    .unwrap();
    assert!(platform.can_delete);
}

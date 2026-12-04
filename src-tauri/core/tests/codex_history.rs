//! Synthetic paginated histories; no access to real Codex files or processes.
use serde_json::{json, Value};
use session_dock_core::{sessions, store};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

static ENV: Mutex<()> = Mutex::new(());
struct Fixture {
    root: PathBuf,
    previous: Vec<(&'static str, Option<std::ffi::OsString>)>,
    _guard: MutexGuard<'static, ()>,
}
impl Fixture {
    fn new() -> Self {
        let guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
        let root = std::env::temp_dir().join(format!(
            "sessiondock-history-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(root.join("sessions")).unwrap();
        let previous = ["CODEX_HOME", "SESSIONDOCK_DATA_DIR"]
            .into_iter()
            .map(|key| (key, std::env::var_os(key)))
            .collect();
        std::env::set_var("CODEX_HOME", &root);
        std::env::set_var("SESSIONDOCK_DATA_DIR", root.join("data"));
        Self {
            root,
            previous,
            _guard: guard,
        }
    }
    fn write(&self, id: &str, records: &[Value]) -> PathBuf {
        let file = self
            .root
            .join("sessions")
            .join(format!("rollout-2026-12-01-thread-main_{id}.jsonl"));
        let mut writer = fs::File::create(&file).unwrap();
        for record in records {
            writeln!(writer, "{record}").unwrap();
        }
        file
    }
    fn index(&self, head: &Path, stale_count: usize) {
        let state = rusqlite::Connection::open(self.root.join("state_1.sqlite")).unwrap();
        state.execute_batch("create table threads(id text primary key, name text, title text, rollout_path text,
            created_at_ms integer, updated_at_ms integer, cwd text, archived integer);").unwrap();
        state.execute("insert into threads values('thread-main','主对话','主对话',?1,1795996800000,1795996800000,null,0)", [head.to_string_lossy().as_ref()]).unwrap();
        let history =
            rusqlite::Connection::open(self.root.join("thread_history_1.sqlite")).unwrap();
        history.execute_batch("create table thread_items(thread_id text, item_type text, item_json text, created_at_ms integer);").unwrap();
        for index in 0..stale_count {
            let (kind, body) = if index < 32 {
                (
                    "userMessage",
                    json!({"content":[{"type":"text","text":format!("stale-{index}")}]}),
                )
            } else {
                ("agentMessage", json!({"text":format!("stale-{index}")}))
            };
            history
                .execute(
                    "insert into thread_items values('thread-main',?1,?2,1795996800000)",
                    [kind, &body.to_string()],
                )
                .unwrap();
        }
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
        let _ = fs::remove_dir_all(&self.root);
    }
}
fn meta(ordinal: u64, base: Option<Value>) -> Value {
    json!({"type":"session_meta","ordinal":ordinal,"timestamp":"2026-12-01T00:00:00Z",
        "payload":{"id":"thread-main","session_id":"thread-main","source":"vscode","thread_source":"user",
            "history_mode":"paginated","history_base":base}})
}
fn message(ordinal: u64, role: &str, text: &str) -> Value {
    json!({"type":"response_item","ordinal":ordinal,"timestamp":"2026-12-04T00:00:00Z",
        "payload":{"type":"message","role":role,"content":[{"type":"text","text":text}]}})
}
fn prefix(file: &Path, lines: usize, id: &str) -> Value {
    let bytes = fs::read(file).unwrap();
    let mut end = 0;
    for _ in 0..lines {
        end += bytes[end..].iter().position(|b| *b == b'\n').unwrap() + 1;
    }
    let last: Value = serde_json::from_slice(
        bytes[..end]
            .split(|b| *b == b'\n')
            .filter(|s| !s.is_empty())
            .last()
            .unwrap(),
    )
    .unwrap();
    json!({"thread_id":id,"end_ordinal_exclusive":last["ordinal"].as_u64().unwrap()+1,"end_byte_offset":end})
}
fn texts() -> Vec<String> {
    sessions::codex::read("thread-main")
        .unwrap()
        .into_iter()
        .map(|m| m.text)
        .collect()
}

#[test]
fn ten_segments_override_79_stale_database_messages_and_obey_every_prefix() {
    let fixture = Fixture::new();
    let mut base = None;
    let mut head = PathBuf::new();
    for index in 0..10 {
        let ordinal = index * 3;
        let id = format!("page{index}");
        let mut records = vec![
            meta(ordinal, base),
            message(ordinal + 1, "user", &format!("question-{index}")),
            message(ordinal + 2, "assistant", &format!("answer-{index}")),
        ];
        if index != 9 {
            records.push(message(
                ordinal + 3,
                "assistant",
                "discarded branch after inherited cutoff",
            ));
        }
        head = fixture.write(&id, &records);
        base = Some(prefix(&head, 3, &id));
    }
    fixture.index(&head, 79);
    let expected: Vec<String> = (0..10)
        .flat_map(|n| [format!("question-{n}"), format!("answer-{n}")])
        .collect();
    assert_eq!(texts(), expected);
    let rows = sessions::codex::list().unwrap();
    assert_eq!(rows[0].message_count, 20);
    assert_eq!(rows[0].updated_at, Some(1796342400000));
    let export = sessions::export_markdown("codex", "thread-main", "test").unwrap();
    assert!(export.contains("question-0") && export.contains("answer-9"));
    assert!(!export.contains("stale-") && !export.contains("discarded branch"));
}

#[test]
fn repeated_text_timestamps_and_duplicate_ordinals_preserve_record_order() {
    let fixture = Fixture::new();
    let file = fixture.write(
        "head",
        &[
            meta(0, None),
            message(1, "user", "继续"),
            message(1, "assistant", "same"),
            message(2, "user", "继续"),
            message(3, "assistant", "same"),
        ],
    );
    fixture.index(&file, 0);
    assert_eq!(texts(), ["继续", "same", "继续", "same"]);
}

#[test]
fn byte_cutoff_uses_utf8_bytes_and_can_cross_archived_and_active_directories() {
    let fixture = Fixture::new();
    let base = fixture.write(
        "base",
        &[
            meta(0, None),
            message(1, "user", "中文🙂"),
            message(2, "assistant", "not inherited"),
        ],
    );
    let boundary = prefix(&base, 2, "base");
    fs::create_dir_all(fixture.root.join("archived_sessions")).unwrap();
    fs::rename(
        &base,
        fixture
            .root
            .join("archived_sessions")
            .join(base.file_name().unwrap()),
    )
    .unwrap();
    let head = fixture.write(
        "head",
        &[meta(2, Some(boundary)), message(3, "assistant", "current")],
    );
    fixture.index(&head, 0);
    assert_eq!(texts(), ["中文🙂", "current"]);
}

#[test]
fn unrelated_files_with_same_session_id_and_logical_thread_id_are_not_concatenated() {
    let fixture = Fixture::new();
    let base = fixture.write("base", &[meta(0, None), message(1, "user", "inherited")]);
    fixture.write(
        "other",
        &[meta(0, None), message(1, "assistant", "unrelated branch")],
    );
    let mut child_meta = meta(0, None);
    child_meta["payload"]["id"] = json!("guardian-id");
    child_meta["payload"]["thread_source"] = json!("guardian_review");
    fixture.write(
        "guardian",
        &[child_meta, message(1, "assistant", "guardian")],
    );
    let head = fixture.write(
        "head",
        &[
            meta(2, Some(prefix(&base, 2, "base"))),
            message(3, "assistant", "current"),
        ],
    );
    fixture.index(&head, 0);
    assert_eq!(texts(), ["inherited", "current"]);
}

#[test]
fn missing_source_and_invalid_boundaries_fail_instead_of_returning_stale_database() {
    let fixture = Fixture::new();
    let missing = json!({"thread_id":"missing","end_ordinal_exclusive":2,"end_byte_offset":100});
    let head = fixture.write(
        "head",
        &[meta(2, Some(missing)), message(3, "user", "current")],
    );
    fixture.index(&head, 79);
    assert!(sessions::codex::read("thread-main")
        .unwrap_err()
        .contains("分页历史不完整"));
    assert!(sessions::export_markdown("codex", "thread-main", "test").is_err());
    let base = fixture.write("base", &[meta(0, None), message(1, "user", "base")]);
    let mut boundary = prefix(&base, 2, "base");
    boundary["end_byte_offset"] = json!(boundary["end_byte_offset"].as_u64().unwrap() - 1);
    fixture.write(
        "head",
        &[meta(2, Some(boundary)), message(3, "user", "current")],
    );
    assert!(sessions::codex::read("thread-main")
        .unwrap_err()
        .contains("记录边界"));
    let mut boundary = prefix(&base, 2, "base");
    boundary["end_ordinal_exclusive"] = json!(100);
    fixture.write(
        "head",
        &[meta(2, Some(boundary)), message(3, "user", "current")],
    );
    assert!(sessions::codex::read("thread-main")
        .unwrap_err()
        .contains("ordinal"));
}

#[test]
fn cyclic_history_is_rejected() {
    let fixture = Fixture::new();
    // Both files refer to each other. Equal serialized boundary lengths keep byte positions valid.
    let a = fixture.write("a", &[meta(0, None)]);
    let b = fixture.write("b", &[meta(0, None)]);
    let mut a_boundary = prefix(&b, 1, "b");
    let mut b_boundary = prefix(&a, 1, "a");
    for _ in 0..5 {
        fixture.write("a", &[meta(0, Some(a_boundary.clone()))]);
        fixture.write("b", &[meta(0, Some(b_boundary.clone()))]);
        a_boundary = prefix(&b, 1, "b");
        b_boundary = prefix(&a, 1, "a");
    }
    fixture.write("a", &[meta(0, Some(a_boundary))]);
    fixture.write("b", &[meta(0, Some(b_boundary))]);
    fixture.index(&a, 79);
    assert!(sessions::codex::read("thread-main")
        .unwrap_err()
        .contains("循环"));
}

#[test]
fn cache_invalidates_on_ancestor_change_and_ignores_appends_past_inherited_boundary() {
    let fixture = Fixture::new();
    let base = fixture.write("base", &[meta(0, None), message(1, "user", "before")]);
    let head = fixture.write(
        "head",
        &[
            meta(2, Some(prefix(&base, 2, "base"))),
            message(3, "assistant", "current"),
        ],
    );
    fixture.index(&head, 79);
    assert_eq!(sessions::codex::list().unwrap()[0].message_count, 2);
    // 同字节长度原地更改祖先，当前 head 的修改时间和长度不变。
    let raw = fs::read_to_string(&base).unwrap();
    fs::write(&base, raw.replace("before", " after")).unwrap();
    assert_eq!(texts(), ["after", "current"]);
    let first_cache = store::read_json_cache("codex-rollout-index.json");
    sessions::codex::list().unwrap();
    assert_ne!(
        first_cache,
        store::read_json_cache("codex-rollout-index.json")
    );
    writeln!(
        fs::OpenOptions::new().append(true).open(&base).unwrap(),
        "{}",
        message(2, "user", "not inherited")
    )
    .unwrap();
    assert_eq!(sessions::codex::list().unwrap()[0].message_count, 2);
    assert_eq!(texts(), ["after", "current"]);
    assert_eq!(fs::read_to_string(head).unwrap().lines().count(), 2);
}

#[test]
fn canonical_response_and_legacy_representations_are_paired_without_dropping_repeats() {
    let fixture = Fixture::new();
    let records = vec![
        meta(0, None),
        json!({"type":"event_msg","ordinal":1,"payload":{"type":"task_started","turn_id":"turn-1"}}),
        message(2, "user", "继续"),
        json!({"type":"event_msg","ordinal":3,"payload":{"type":"user_message","message":"继续"}}),
        json!({"type":"event_msg","ordinal":4,"payload":{"type":"item_completed","item":{"type":"UserMessage","id":"user-1","content":[{"type":"text","text":"继续"}]}}}),
        message(5, "assistant", "answer"),
        json!({"type":"event_msg","ordinal":6,"payload":{"type":"item_completed","item":{"type":"AgentMessage","id":"assistant-1","content":"answer"}}}),
        message(7, "user", "继续"),
    ];
    let head = fixture.write("head", &records);
    fixture.index(&head, 0);
    assert_eq!(texts(), ["继续", "answer", "继续"]);
    assert_eq!(sessions::codex::list().unwrap()[0].message_count, 3);
}

#[test]
fn event_only_ancestor_and_response_only_head_both_survive() {
    let fixture = Fixture::new();
    let base = fixture.write("base", &[meta(0,None),
        json!({"type":"event_msg","ordinal":1,"payload":{"type":"user_message","message":"event-only"}})]);
    let head = fixture.write(
        "head",
        &[
            meta(2, Some(prefix(&base, 2, "base"))),
            message(3, "assistant", "response-only"),
        ],
    );
    fixture.index(&head, 0);
    assert_eq!(texts(), ["event-only", "response-only"]);
}

#[test]
fn incomplete_active_tail_is_ignored_but_frozen_prefix_corruption_is_not() {
    let fixture = Fixture::new();
    let head = fixture.write("head", &[meta(0, None), message(1, "user", "valid")]);
    fs::OpenOptions::new()
        .append(true)
        .open(&head)
        .unwrap()
        .write_all(b"{\"ordinal\":2,\"type\":\"")
        .unwrap();
    fixture.index(&head, 0);
    assert_eq!(texts(), ["valid"]);
}

#[test]
fn legacy_standalone_and_database_only_sessions_remain_supported() {
    let fixture = Fixture::new();
    let mut header = meta(0, None);
    header["payload"]["history_mode"] = json!("legacy");
    let head = fixture.write("head", &[header, message(1, "user", "legacy")]);
    fixture.index(&head, 79);
    assert_eq!(texts(), ["legacy"]);
    fs::remove_file(head).unwrap();
    assert_eq!(sessions::codex::read("thread-main").unwrap().len(), 79);
}

#[test]
fn missing_head_with_multiple_branches_is_not_guessed_from_filename_order() {
    let fixture = Fixture::new();
    fixture.write("a", &[meta(0, None), message(1, "user", "a")]);
    fixture.write("b", &[meta(0, None), message(1, "user", "b")]);
    fixture.index(&fixture.root.join("missing.jsonl"), 79);
    assert!(sessions::codex::read("thread-main")
        .unwrap_err()
        .contains("多个候选"));
}

#[test]
fn empty_paginated_history_does_not_resurrect_database_messages() {
    let fixture = Fixture::new();
    let head = fixture.write("head", &[meta(0, None)]);
    fixture.index(&head, 79);
    assert!(texts().is_empty());
    assert_eq!(sessions::codex::list().unwrap()[0].message_count, 0);
    fixture.write(
        "head",
        &[
            meta(
                0,
                Some(json!({"thread_id":"unused","end_ordinal_exclusive":0,"end_byte_offset":0})),
            ),
            message(1, "user", "new start"),
        ],
    );
    assert_eq!(texts(), ["new start"]);
}

#[test]
fn duplicate_source_copies_are_allowed_only_when_inherited_prefixes_match() {
    let fixture = Fixture::new();
    let base = fixture.write("base", &[meta(0, None), message(1, "user", "base-A")]);
    let head = fixture.write(
        "head",
        &[
            meta(2, Some(prefix(&base, 2, "base"))),
            message(3, "assistant", "current"),
        ],
    );
    fs::create_dir_all(fixture.root.join("archived_sessions")).unwrap();
    let copy = fixture
        .root
        .join("archived_sessions")
        .join(base.file_name().unwrap());
    fs::copy(&base, &copy).unwrap();
    fixture.index(&head, 79);
    assert_eq!(texts(), ["base-A", "current"]);
    let bytes = fs::read_to_string(&copy).unwrap();
    fs::write(copy, bytes.replace("base-A", "base-B")).unwrap();
    assert!(sessions::codex::read("thread-main")
        .unwrap_err()
        .contains("来源不明确"));
}

//! 隔离区闭环回归测试：全部使用临时目录与合成数据，不触碰真实平台数据。
//! 运行：cargo test -- --test-threads=1（环境变量是进程级的，必须串行）

use session_dock_core::sessions::{self, Session};
use session_dock_core::{delete, store};
use std::fs;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct TempEnv {
    root: PathBuf,
    previous: Vec<(&'static str, Option<std::ffi::OsString>)>,
    _guard: MutexGuard<'static, ()>,
}

impl TempEnv {
    fn new(tag: &str) -> Self {
        let guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let root =
            std::env::temp_dir().join(format!("sessiondock-test-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let data = root.join("appdata");
        fs::create_dir_all(&data).unwrap();
        let previous = [
            "SESSIONDOCK_DATA_DIR",
            "CODEX_HOME",
            "CLAUDE_PROJECTS_DIR",
            "HERMES_HOME",
        ]
        .into_iter()
        .map(|key| (key, std::env::var_os(key)))
        .collect();
        std::env::set_var("SESSIONDOCK_DATA_DIR", &data);
        Self {
            root,
            previous,
            _guard: guard,
        }
    }
}

impl Drop for TempEnv {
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

fn session(platform: &str, id: &str, path: &PathBuf) -> Session {
    Session {
        id: id.to_string(),
        platform: platform.to_string(),
        title: "测试会话".to_string(),
        path: path.to_string_lossy().to_string(),
        ..Default::default()
    }
}

#[test]
fn archive_flags_roundtrip() {
    let _env = TempEnv::new("archive");
    assert!(!store::is_archived("claude", "a"));
    store::set_archived("claude", "a", true).unwrap();
    assert!(store::is_archived("claude", "a"));
    store::set_archived_many(
        &[
            ("pi".to_string(), "b".to_string()),
            ("pi".to_string(), "c".to_string()),
        ],
        true,
    )
    .unwrap();
    assert!(store::is_archived("pi", "b") && store::is_archived("pi", "c"));
    store::set_archived("claude", "a", false).unwrap();
    assert!(!store::is_archived("claude", "a"));
    assert!(store::is_archived("pi", "b"));
}

#[test]
fn file_platform_quarantine_roundtrip() {
    let env = TempEnv::new("file");
    let projects = env.root.join("projects");
    fs::create_dir_all(&projects).unwrap();
    let file = projects.join("test-abc.jsonl");
    let body = concat!(
        "{\"type\":\"user\",\"timestamp\":\"2026-01-01T00:00:00Z\",\"message\":{\"content\":\"你好\"}}\n",
        "{\"type\":\"assistant\",\"timestamp\":\"2026-01-01T00:00:01Z\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"回复\"}]}}\n"
    );
    fs::write(&file, body).unwrap();

    let s = session("claude", "test-abc", &file);
    let record = delete::remove("claude", "test-abc", &s).expect("文件型平台删除应成功");
    assert!(!file.exists(), "原文件应被移走");
    assert_eq!(store::list_trash().len(), 1);
    assert!(PathBuf::from(&record.dir).join("test-abc.jsonl").exists());

    delete::restore(&record.trash_id).expect("还原应成功");
    assert!(file.exists(), "还原后原文件应回来");
    assert_eq!(fs::read_to_string(&file).unwrap(), body);
    assert!(store::list_trash().is_empty(), "还原后隔离区应为空");

    // 再删一次，这次彻底删除
    let record2 = delete::remove("claude", "test-abc", &s).unwrap();
    let dir2 = record2.dir.clone();
    delete::purge(&record2.trash_id).unwrap();
    assert!(!PathBuf::from(&dir2).exists(), "彻底删除后备份目录应消失");
    assert!(store::list_trash().is_empty());
}

fn sqlite(path: &PathBuf, sql: &str) {
    let conn = rusqlite::Connection::open(path).unwrap();
    conn.execute_batch(sql).unwrap();
}

#[test]
fn codex_db_quarantine_roundtrip() {
    let env = TempEnv::new("codex");
    let home = env.root.join("codex-home");
    fs::create_dir_all(&home).unwrap();
    std::env::set_var("CODEX_HOME", &home);

    sqlite(
        &home.join("state_1.sqlite"),
        "create table threads (id text primary key, name text, title text, archived integer,
            created_at_ms integer, updated_at_ms integer, cwd text, rollout_path text,
            thread_source text, source text);
         insert into threads values ('t1', '测试标题', '原始标题', 0, 1700000000000, 1700000001000,
            'E:\\\\proj', null, 'cli', null);
         insert into threads values ('g1', 'Guardian review', 'x', 0, 1, 1, null, null,
            'guardian_review', null);
         insert into threads values ('s1', '子代理', 'x', 0, 1, 1, null, null, null,
            '{\"subagent\":\"x\"}');",
    );
    sqlite(
        &home.join("thread_history_1.sqlite"),
        "create table thread_items (thread_id text, item_type text, item_json text, created_at_ms integer);
         insert into thread_items values ('t1', 'userMessage',
            '{\"content\":[{\"type\":\"text\",\"text\":\"问题一\"}]}', 1700000000000);
         insert into thread_items values ('t1', 'agentMessage', '{\"text\":\"回答一\"}', 1700000000500);
         insert into thread_items values ('t1', 'toolCall', '{}', 1700000000600);",
    );

    let list = sessions::codex::list().expect("扫描合成 Codex 库");
    assert_eq!(
        list.len(),
        1,
        "guardian_review 与 subagent 必须被过滤，实际: {list:?}"
    );
    assert_eq!(list[0].id, "t1");
    assert_eq!(list[0].title, "测试标题");
    assert_eq!(list[0].message_count, 2, "只统计 user/agent 消息");
    assert_eq!(list[0].updated_at, Some(1700000001000));
    assert_eq!(list[0].project.as_deref(), Some("proj"));

    let msgs = sessions::codex::read("t1").unwrap();
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[0].role, "user");
    assert_eq!(msgs[0].text, "问题一");
    assert_eq!(msgs[1].text, "回答一");

    let s = session("codex", "t1", &home.join("state_1.sqlite"));
    let record = match delete::remove("codex", "t1", &s) {
        Ok(r) => r,
        Err(e) if e.contains("占用") => {
            eprintln!("跳过：本机 Codex 进程正在运行（{e}），进程占用保护已生效");
            return;
        }
        Err(e) => panic!("删除失败: {e}"),
    };
    assert!(
        sessions::codex::list().unwrap().is_empty(),
        "删除后应扫不到该会话"
    );
    assert!(PathBuf::from(&record.dir).join("rows.json").exists());

    delete::restore(&record.trash_id).expect("数据库还原应成功");
    let after = sessions::codex::list().unwrap();
    assert_eq!(after.len(), 1, "还原后应能重新扫到");
    let msgs_after = sessions::codex::read("t1").unwrap();
    assert_eq!(msgs_after.len(), 2);
    assert_eq!(msgs_after[0].text, "问题一");
    assert_eq!(msgs_after[1].text, "回答一");

    // 清空隔离区应返回体积统计
    let s2 = session("codex", "t1", &home.join("state_1.sqlite"));
    delete::remove("codex", "t1", &s2).unwrap();
    let (count, bytes) = store::clear_trash().unwrap();
    assert_eq!(count, 1);
    assert!(bytes > 0);
    assert!(store::list_trash().is_empty());
}

#[test]
fn export_markdown_format() {
    let env = TempEnv::new("export");
    let projects = env.root.join("projects");
    fs::create_dir_all(&projects).unwrap();
    std::env::set_var("CLAUDE_PROJECTS_DIR", &projects);
    fs::write(
        projects.join("md-test.jsonl"),
        "{\"type\":\"user\",\"message\":{\"content\":\"  你好  \"}}\n{\"type\":\"assistant\",\"message\":{\"content\":\" world \"}}\n",
    )
    .unwrap();
    let md = sessions::export_markdown("claude", "md-test", "标题").unwrap();
    assert!(md.starts_with("# 标题\n\n- 平台: Claude Code\n- 会话 ID: `md-test`\n\n---\n\n"));
    assert!(md.contains("### 👤 用户\n\n你好\n\n"));
    assert!(md.contains("### 🤖 助手\n\nworld\n\n"));
}

#[test]
fn corrupt_metadata_never_overwrites_flags_or_deletes_source() {
    let env = TempEnv::new("corrupt");
    store::set_archived("claude", "a", true).unwrap();
    let path = store::root().join("meta.json");
    fs::write(&path, b"{broken").unwrap();
    assert!(store::set_archived("claude", "b", true).is_err());
    let file = env.root.join("a.jsonl");
    fs::write(&file, "original").unwrap();
    assert!(delete::remove("claude", "a", &session("claude", "a", &file)).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "{broken");
    assert_eq!(fs::read_to_string(&file).unwrap(), "original");
}

#[test]
fn metadata_keeps_previous_valid_backup() {
    let _env = TempEnv::new("meta-backup");
    store::set_archived("claude", "a", true).unwrap();
    let old = fs::read(store::root().join("meta.json")).unwrap();
    store::set_archived("claude", "b", true).unwrap();
    assert_eq!(fs::read(store::root().join("meta.json.bak")).unwrap(), old);
    assert!(store::is_archived("claude", "a") && store::is_archived("claude", "b"));
}

#[test]
fn file_restore_conflict_preserves_both_copies_and_can_retry() {
    let env = TempEnv::new("file-conflict");
    let file = env.root.join("original.jsonl");
    fs::write(&file, "backup").unwrap();
    let record = delete::remove("claude", "a", &session("claude", "a", &file)).unwrap();
    fs::write(&file, "new external content").unwrap();
    assert!(delete::restore(&record.trash_id).is_err());
    assert_eq!(fs::read_to_string(&file).unwrap(), "new external content");
    assert_eq!(store::list_trash().len(), 1);
    assert!(PathBuf::from(&record.dir).join("original.jsonl").exists());
    fs::remove_file(&file).unwrap();
    delete::restore(&record.trash_id).unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), "backup");
}

#[test]
fn new_backups_require_manifest_and_legacy_records_still_restore() {
    let env = TempEnv::new("manifest-compatibility");
    let file = env.root.join("original.jsonl");
    fs::write(&file, "original").unwrap();
    let mut record = delete::remove("claude", "a", &session("claude", "a", &file)).unwrap();
    fs::remove_file(PathBuf::from(&record.dir).join("manifest.json")).unwrap();
    assert!(delete::restore(&record.trash_id).is_err());
    assert!(PathBuf::from(&record.dir).join("original.jsonl").exists());
    // 老格式可仅靠元数据里的 original_path 还原。
    store::drop_trash_record(&record.trash_id).unwrap();
    record.extra.clear();
    store::add_trash(record.clone()).unwrap();
    delete::restore(&record.trash_id).unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), "original");
}

fn hermes_fixture(env: &TempEnv) -> PathBuf {
    let home = env.root.join("hermes");
    fs::create_dir_all(&home).unwrap();
    std::env::set_var("HERMES_HOME", &home);
    let file = home.join("state.db");
    sqlite(
        &file,
        "create table sessions(id text primary key, title text);
        create table messages(id integer primary key, session_id text, body text);
        insert into sessions values('s1', 'original');
        insert into messages values(1, 's1', 'message');",
    );
    file
}

#[test]
fn failed_delete_rolls_back_and_keeps_registered_backup() {
    let env = TempEnv::new("delete-trigger");
    let file = hermes_fixture(&env);
    sqlite(&file, "create trigger refuse before delete on sessions begin select raise(abort, 'blocked'); end;");
    let result = delete::remove("hermes", "s1", &session("hermes", "s1", &file));
    assert!(result.unwrap_err().contains("备份已保留"));
    let db = rusqlite::Connection::open(&file).unwrap();
    assert_eq!(
        db.query_row("select count(*) from messages", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        db.query_row("select count(*) from sessions", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    drop(db);
    let items = store::list_trash();
    assert_eq!(items.len(), 1);
    assert!(PathBuf::from(&items[0].dir).join("rows.json").exists());
    // 回滚后原记录仍在，还原应识别相同内容，不能重复插入。
    delete::restore(&items[0].trash_id).unwrap();
    assert!(store::list_trash().is_empty());
}

#[test]
fn database_restore_is_transactional_and_retryable() {
    let env = TempEnv::new("restore-trigger");
    let file = hermes_fixture(&env);
    let item = delete::remove("hermes", "s1", &session("hermes", "s1", &file)).unwrap();
    sqlite(&file, "create trigger refuse before insert on messages begin select raise(abort, 'blocked'); end;");
    assert!(delete::restore(&item.trash_id).is_err());
    let db = rusqlite::Connection::open(&file).unwrap();
    assert_eq!(
        db.query_row("select count(*) from sessions", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    drop(db);
    assert_eq!(store::list_trash().len(), 1);
    sqlite(&file, "drop trigger refuse;");
    delete::restore(&item.trash_id).unwrap();
    let db = rusqlite::Connection::open(&file).unwrap();
    assert_eq!(
        db.query_row("select body from messages", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "message"
    );
}

#[test]
fn codex_restores_rollout_and_conflict_rolls_back_database() {
    let env = TempEnv::new("rollout-restore");
    let home = env.root.join("codex");
    fs::create_dir_all(&home).unwrap();
    std::env::set_var("CODEX_HOME", &home);
    let db_file = home.join("state_1.sqlite");
    sqlite(
        &db_file,
        "create table threads(id text primary key, rollout_path text);",
    );
    let rollout = home.join("sessions").join("rollout-t1.jsonl");
    let dir = store::new_trash_dir("codex", "t1").unwrap();
    let rows = serde_json::json!({"threads": {"table": "threads", "cols": ["id", "rollout_path"], "rows": [["t1", rollout.to_string_lossy()]]}});
    fs::write(dir.join("rows.json"), serde_json::to_vec(&rows).unwrap()).unwrap();
    fs::write(dir.join("rollout-t1.jsonl"), "original rollout").unwrap();
    fs::write(dir.join("manifest.json"), "{}").unwrap();
    let record = store::TrashItem {
        trash_id: dir.file_name().unwrap().to_string_lossy().to_string(),
        platform: "codex".into(),
        id: "t1".into(),
        title: "test".into(),
        deleted_at: 0,
        dir: dir.to_string_lossy().to_string(),
        kind: "db".into(),
        original_path: None,
        extra: Default::default(),
    };
    store::add_trash(record.clone()).unwrap();
    fs::create_dir_all(rollout.parent().unwrap()).unwrap();
    fs::write(&rollout, "external content").unwrap();
    assert!(delete::restore(&record.trash_id).is_err());
    let db = rusqlite::Connection::open(&db_file).unwrap();
    assert_eq!(
        db.query_row("select count(*) from threads", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    drop(db);
    fs::remove_file(&rollout).unwrap();
    delete::restore(&record.trash_id).unwrap();
    assert_eq!(fs::read_to_string(&rollout).unwrap(), "original rollout");
    assert!(!dir.exists());
}

#[test]
fn claude_cache_reuses_unchanged_files_and_updates_changed_or_removed_files() {
    let env = TempEnv::new("claude-cache");
    let projects = env.root.join("projects");
    fs::create_dir_all(&projects).unwrap();
    std::env::set_var("CLAUDE_PROJECTS_DIR", &projects);
    let file = projects.join("a.jsonl");
    fs::write(
        &file,
        "{\"type\":\"user\",\"message\":{\"content\":\"hello\"}}\n",
    )
    .unwrap();
    assert_eq!(sessions::claude::list().unwrap()[0].message_count, 1);
    let cache_file = store::root().join("claude-index.json");
    let modified = fs::metadata(&cache_file).unwrap().modified().unwrap();
    assert_eq!(sessions::claude::list().unwrap()[0].title, "hello");
    assert_eq!(
        fs::metadata(&cache_file).unwrap().modified().unwrap(),
        modified
    );
    use std::io::Write;
    fs::OpenOptions::new()
        .append(true)
        .open(&file)
        .unwrap()
        .write_all(b"{\"type\":\"assistant\",\"message\":{\"content\":\"reply\"}}\n")
        .unwrap();
    assert_eq!(sessions::claude::list().unwrap()[0].message_count, 2);
    fs::remove_file(&file).unwrap();
    assert!(sessions::claude::list().unwrap().is_empty());
    assert!(store::read_json_cache("claude-index.json")["entries"]
        .as_object()
        .unwrap()
        .is_empty());
}

#[test]
fn purge_refuses_external_paths_and_preserves_record_on_failure() {
    let env = TempEnv::new("purge-path");
    let external = env.root.join("external");
    fs::create_dir_all(&external).unwrap();
    fs::write(external.join("keep.txt"), "keep").unwrap();
    let item = store::TrashItem {
        trash_id: "bad".into(),
        platform: "claude".into(),
        id: "a".into(),
        title: "test".into(),
        deleted_at: 0,
        dir: external.to_string_lossy().to_string(),
        kind: "file".into(),
        original_path: None,
        extra: Default::default(),
    };
    store::add_trash(item).unwrap();
    assert!(delete::purge("bad").is_err());
    assert!(store::clear_trash().is_err());
    assert_eq!(store::list_trash().len(), 1);
    assert!(external.join("keep.txt").exists());
}

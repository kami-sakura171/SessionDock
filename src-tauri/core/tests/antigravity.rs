//! Isolated Antigravity transcripts and summary databases; never read user data.
use rusqlite::Connection;
use serde_json::json;
use session_dock_core::sessions::antigravity;
use std::{fs, path::PathBuf, sync::Mutex};

static ENV: Mutex<()> = Mutex::new(());

struct Fixture {
    home: PathBuf,
    previous: Option<std::ffi::OsString>,
}
impl Fixture {
    fn new() -> Self {
        let home = std::env::temp_dir().join(format!("sessiondock-antigravity-{}-{}",
            std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir_all(home.join(".gemini/antigravity/brain")).unwrap();
        let previous = std::env::var_os("USERPROFILE");
        std::env::set_var("USERPROFILE", &home);
        Self { home, previous }
    }
    fn root(&self) -> PathBuf { self.home.join(".gemini/antigravity") }
    fn transcript(&self, id: &str) {
        let dir = self.root().join("brain").join(id).join("transcript");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("00000000.jsonl"), json!({"type":"USER_INPUT", "content":"Test conversation", "created_at":"2026-12-01T00:00:00Z"}).to_string()).unwrap();
    }
    fn db(&self) -> Connection {
        let db = Connection::open(self.root().join("conversation_summaries.db")).unwrap();
        db.execute_batch("CREATE TABLE conversation_summaries(conversation_id TEXT, workspace_uris TEXT, project_id TEXT)").unwrap();
        db
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        match &self.previous {
            Some(value) => std::env::set_var("USERPROFILE", value),
            None => std::env::remove_var("USERPROFILE"),
        }
        let _ = fs::remove_dir_all(&self.home);
    }
}

#[test]
fn resolves_first_valid_workspace_and_preserves_missing_metadata() {
    let _guard = ENV.lock().unwrap();
    let f = Fixture::new();
    let db = f.db();
    let cases = [
        ("encoded", json!(["file:///d%3A/LLM/my%20paper/moe_full_research"]), Some(r"D:\LLM\my paper\moe_full_research"), Some("moe_full_research")),
        ("unicode", json!(["file:///c:/Users/%E7%94%A8%E6%88%B7/中文%20项目"]), Some(r"C:\Users\用户\中文 项目"), Some("中文 项目")),
        ("multiple", json!(["https://example.com", "file:///D%3A/bad%ZZ", "file:///e:/first%20project", "file:///e:/second"]), Some(r"E:\first project"), Some("first project")),
        ("posix", json!(["file:///home/user/my%20project/"]), Some("/home/user/my project"), Some("my project")),
        ("unc", json!(["file://server/share/my%20project"]), Some(r"\\server\share\my project"), Some("my project")),
        ("drive_root", json!(["file://localhost/d%3A/"]), Some("D:\\"), Some("D:")),
        ("empty", json!([]), None, None),
        ("invalid", json!(["relative/path", "file:///D:/bad%FF", "file:///D:/bad%00"]), None, None),
        ("not_strings", json!([42]), None, None),
    ];
    for (id, uris, _, _) in &cases {
        f.transcript(id);
        db.execute("INSERT INTO conversation_summaries VALUES (?1, ?2, 'project-uuid')", [*id, &uris.to_string()]).unwrap();
    }
    f.transcript("unmatched");
    f.transcript("malformed");
    db.execute("INSERT INTO conversation_summaries VALUES ('malformed', 'not json', 'project-uuid')", []).unwrap();
    drop(db);
    let sessions = antigravity::list().unwrap();
    assert_eq!(sessions.len(), cases.len() + 2);
    for (id, _, cwd, project) in cases {
        let session = sessions.iter().find(|s| s.id == id).unwrap();
        assert_eq!(session.cwd.as_deref(), cwd, "{id}");
        assert_eq!(session.project.as_deref(), project, "{id}");
        assert_eq!(session.message_count, 1);
    }
    for id in ["unmatched", "malformed"] {
        let session = sessions.iter().find(|s| s.id == id).unwrap();
        assert!(session.cwd.is_none() && session.project.is_none());
    }
}

#[test]
fn missing_unreadable_and_missing_schema_databases_do_not_break_scan() {
    let _guard = ENV.lock().unwrap();
    let f = Fixture::new();
    f.transcript("conversation");
    let db_path = f.root().join("conversation_summaries.db");
    for state in ["missing", "corrupt", "schema"] {
        match state {
            "corrupt" => fs::write(&db_path, b"not a database").unwrap(),
            "schema" => {
                fs::remove_file(&db_path).unwrap();
                Connection::open(&db_path).unwrap().execute_batch("CREATE TABLE unrelated(id TEXT)").unwrap();
            }
            _ => {}
        }
        let sessions = antigravity::list().unwrap();
        assert_eq!(sessions.len(), 1, "{state}");
        assert!(sessions[0].cwd.is_none() && sessions[0].project.is_none());
        if state == "missing" { assert!(!db_path.exists(), "read-only lookup must not create DB"); }
    }
}

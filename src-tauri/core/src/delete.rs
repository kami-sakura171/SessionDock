//! 安全删除与隔离区：
//!   - 仅允许删除已归档的会话（上层 commands 强制校验）
//!   - 修改平台数据库前先检测对应进程，运行中直接拒绝
//!   - 删除前把数据库行（BLOB 用 base64）或原始文件完整备份到 trash/<时间戳>_<平台>_<id前缀>/

use crate::sessions::{codex, cursor, hermes, Session};
use crate::store::{self, TrashItem};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use rusqlite::types::Value as SqlValue;
use rusqlite::{params_from_iter, Connection};
use serde_json::{Map, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// 平台进程在跑就不动它的库，避免写入被覆盖或把库写坏
pub fn process_running(image: &str) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let out = Command::new("tasklist.exe")
            .args(["/FI", &format!("IMAGENAME eq {image}"), "/NH"])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
        return match out {
            Ok(o) => String::from_utf8_lossy(&o.stdout)
                .to_lowercase()
                .contains(&image.to_lowercase()),
            Err(_) => false,
        };
    }
    #[cfg(not(windows))]
    {
        let _ = image;
        false
    }
}

fn to_sql(v: &Value) -> SqlValue {
    match v {
        Value::Null => SqlValue::Null,
        Value::Bool(b) => SqlValue::Integer(*b as i64),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                SqlValue::Integer(i)
            } else {
                SqlValue::Real(n.as_f64().unwrap_or(0.0))
            }
        }
        Value::String(s) => SqlValue::Text(s.clone()),
        Value::Object(o) => match o.get("__b64").and_then(Value::as_str) {
            Some(b64) => B64
                .decode(b64)
                .map(SqlValue::Blob)
                .unwrap_or(SqlValue::Null),
            None => SqlValue::Null,
        },
        Value::Array(_) => SqlValue::Null,
    }
}

fn from_sql(v: &rusqlite::types::Value) -> Value {
    match v {
        SqlValue::Null => Value::Null,
        SqlValue::Integer(i) => Value::from(*i),
        SqlValue::Real(f) => Value::from(*f),
        SqlValue::Text(s) => Value::String(s.clone()),
        SqlValue::Blob(b) => {
            let mut o = Map::new();
            o.insert("__b64".to_string(), Value::String(B64.encode(b)));
            Value::Object(o)
        }
    }
}

fn dump_table(
    conn: &Connection,
    table: &str,
    filter: &str,
    params: &[Value],
) -> Result<Value, String> {
    let (schema, name) = table.split_once('.').unwrap_or(("main", table));
    let cols: Vec<String> = {
        let mut stmt = conn
            .prepare(&format!("pragma {schema}.table_info({name})"))
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| row.get::<usize, String>(1))
            .map_err(|e| e.to_string())?;
        rows.flatten().collect()
    };

    let sql = format!("select * from {table} where {filter}");
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let count = cols.len();
    let rows = stmt
        .query_map(params_from_iter(params.iter().map(to_sql)), |row| {
            let mut vals = Vec::with_capacity(count);
            for i in 0..count {
                let v = row.get::<usize, SqlValue>(i)?;
                vals.push(from_sql(&v));
            }
            Ok(vals)
        })
        .map_err(|e| e.to_string())?;
    let mut out_rows = Vec::new();
    for r in rows {
        out_rows.push(Value::Array(r.map_err(|e| e.to_string())?));
    }

    Ok(serde_json::json!({
        "table": name,
        "cols": cols,
        "rows": out_rows,
    }))
}

fn restore_table(conn: &Connection, dump: &Value) -> Result<(), String> {
    restore_table_in(conn, dump, "main")
}

fn restore_table_in(conn: &Connection, dump: &Value, schema: &str) -> Result<(), String> {
    let table = dump.get("table").and_then(Value::as_str).unwrap_or("");
    let cols: Vec<String> = dump
        .get("cols")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|c| c.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    if table.is_empty() || cols.is_empty() {
        return Err("隔离区数据库备份缺少表或列信息".to_string());
    }
    let quote = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));
    let table = format!("{}.{}", quote(schema), quote(table));
    let quoted_cols = cols.iter().map(|c| quote(c)).collect::<Vec<_>>().join(",");
    let placeholders = vec!["?"; cols.len()].join(",");
    let sql = format!("insert into {table} ({quoted_cols}) values ({placeholders})");
    let rows = dump
        .get("rows")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let mut occurrences = std::collections::HashMap::<String, i64>::new();
    for row in rows {
        let occurrence = occurrences.entry(row.to_string()).or_default();
        *occurrence += 1;
        let vals = row.as_array().cloned().unwrap_or_default();
        // 重试还原时允许完全相同的记录；主键冲突但内容不同则报错，绝不覆盖。
        let predicate = cols
            .iter()
            .map(|c| format!("{} is ?", quote(c)))
            .collect::<Vec<_>>()
            .join(" and ");
        let count: i64 = conn
            .query_row(
                &format!("select count(*) from {table} where {predicate}"),
                params_from_iter(vals.iter().map(to_sql)),
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        if count >= *occurrence {
            continue;
        }
        stmt.execute(params_from_iter(vals.iter().map(to_sql)))
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn backup_ready(dir: &Path) -> Result<(), String> {
    store::atomic_write(&dir.join("backup-ready"), b"1")
}

// 允许重试部分还原，但不覆盖外部程序已经写回的不同内容。
fn restore_file(src: &Path, dst: &Path) -> Result<(), String> {
    if src.is_dir() {
        if dst.exists() && !dst.is_dir() {
            return Err(format!("还原目标已存在：{}", dst.display()));
        }
        fs::create_dir_all(dst).map_err(|e| e.to_string())?;
        for entry in fs::read_dir(src).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            restore_file(&entry.path(), &dst.join(entry.file_name()))?;
        }
    } else {
        let body = fs::read(src).map_err(|e| e.to_string())?;
        if dst.exists() {
            if fs::read(dst).map_err(|e| e.to_string())? != body {
                return Err(format!(
                    "还原目标存在不同内容，已保留备份：{}",
                    dst.display()
                ));
            }
        } else {
            if let Some(parent) = dst.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            // create_new 防止检查之后被外部程序创建的文件遭到覆盖。
            use std::io::Write;
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(dst)
                .map_err(|e| e.to_string())?;
            file.write_all(&body)
                .and_then(|_| file.sync_all())
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

fn rollout_path(rows: &Value) -> Option<PathBuf> {
    let threads = rows.get("threads")?;
    let cols = threads.get("cols")?.as_array()?;
    let idx = cols
        .iter()
        .position(|v| v.as_str() == Some("rollout_path"))?;
    let raw = threads
        .get("rows")?
        .as_array()?
        .first()?
        .as_array()?
        .get(idx)?
        .as_str()?;
    if raw.is_empty() {
        return None;
    }
    Some(PathBuf::from(store::strip_verbatim_prefix(raw)))
}

fn open_rw(file: &Path) -> Result<Connection, String> {
    Connection::open_with_flags(file, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
        .map_err(|e| format!("{}: {e}", file.to_string_lossy()))
}

/* ---------- Codex ---------- */

fn codex_remove(id: &str, dir: &Path) -> Result<Value, String> {
    if process_running("ChatGPT.exe") || process_running("codex.exe") {
        return Err(
            "Codex 后台进程仍占用数据库，请完全退出客户端（含托盘与残留 codex.exe）后重试"
                .to_string(),
        );
    }
    codex_remove_from(id, dir, &codex::codex_home())
}

fn codex_remove_from(id: &str, dir: &Path, home: &Path) -> Result<Value, String> {
    let state_file = crate::sessions::latest_db(home, "state_");
    let hist_file = crate::sessions::latest_db(home, "thread_history_");
    let state_file = state_file.ok_or_else(|| "找不到 Codex 状态库".to_string())?;

    let mut dump = Map::new();
    dump.insert("platform".to_string(), Value::String("codex".to_string()));

    let state = open_rw(&state_file)?;
    if let Some(hf) = &hist_file {
        state
            .execute(
                "attach database ?1 as history",
                [hf.to_string_lossy().as_ref()],
            )
            .map_err(|e| e.to_string())?;
    }
    // 同一连接锁住两个库，备份与删除使用同一份快照；错误时 Drop 自动回滚。
    let tx = state.unchecked_transaction().map_err(|e| e.to_string())?;
    let threads = dump_table(
        &state,
        "threads",
        "id = ?",
        &[Value::String(id.to_string())],
    )?;
    let threads_empty = threads
        .get("rows")
        .and_then(Value::as_array)
        .map(|r| r.is_empty())
        .unwrap_or(true);
    dump.insert("threads".to_string(), threads);
    for t in [
        "thread_dynamic_tools",
        "thread_read_receipts",
        "thread_attachments",
    ] {
        if let Ok(d) = dump_table(&state, t, "thread_id = ?", &[Value::String(id.to_string())]) {
            dump.insert(t.to_string(), d);
        }
    }
    if let Ok(d) = dump_table(
        &state,
        "thread_spawn_edges",
        "parent_thread_id = ? or child_thread_id = ?",
        &[Value::String(id.to_string()), Value::String(id.to_string())],
    ) {
        dump.insert("edges".to_string(), d);
    }

    let mut items_empty = true;
    if hist_file.is_some() {
        if state
            .prepare("select 1 from history.thread_items limit 0")
            .is_ok()
        {
            let d = dump_table(
                &state,
                "history.thread_items",
                "thread_id = ?",
                &[Value::String(id.to_string())],
            )?;
            items_empty = d
                .get("rows")
                .and_then(Value::as_array)
                .map(|r| r.is_empty())
                .unwrap_or(true);
            dump.insert("items".to_string(), d);
        }
    }
    if threads_empty && items_empty {
        return Err("会话在数据库中已不存在，可能已被删除".to_string());
    }

    let mut dump_value = Value::Object(dump);
    let rollout = rollout_path(&dump_value).filter(|p| p.exists());
    if let Some(path) = &rollout {
        codex::ensure_rollout_can_be_removed(home, path)?;
    }
    dump_value["rolloutBackedUp"] = Value::Bool(rollout.is_some());
    store::atomic_write(
        &dir.join("rows.json"),
        serde_json::to_string(&dump_value)
            .map_err(|e| e.to_string())?
            .as_bytes(),
    )?;
    if let Some(src) = &rollout {
        store::copy_recursive(src, &dir.join(crate::sessions::file_name_of(src)))
            .map_err(|e| e.to_string())?;
    }
    backup_ready(dir)?;

    // 先备份再删；任何一步失败都回滚
    let result = (|| -> Result<(), String> {
        state
            .execute("delete from threads where id = ?1", [id])
            .map_err(|e| e.to_string())?;
        for t in [
            "thread_dynamic_tools",
            "thread_read_receipts",
            "thread_attachments",
        ] {
            if dump_value.get(t).is_some() {
                state
                    .execute(&format!("delete from {t} where thread_id = ?1"), [id])
                    .map_err(|e| e.to_string())?;
            }
        }
        if dump_value.get("edges").is_some() {
            state.execute(
            "delete from thread_spawn_edges where parent_thread_id = ?1 or child_thread_id = ?1",
            [id],
        ).map_err(|e| e.to_string())?;
        }
        if dump_value.get("items").is_some() {
            state
                .execute(
                    "delete from history.thread_items where thread_id = ?1",
                    [id],
                )
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    })();
    if let Err(e) = result {
        return Err(e);
    }

    tx.commit().map_err(|e| e.to_string())?;

    if let Some(src) = rollout {
        fs::remove_file(&src)
            .map_err(|e| format!("数据库已删除，原始文件移除失败，备份已保留：{e}"))?;
    }
    Ok(dump_value)
}

/* ---------- Cursor ---------- */

fn cursor_remove(id: &str, session: &Session, dir: &Path) -> Result<Value, String> {
    if process_running("Cursor.exe") {
        return Err("Cursor 正在运行并占用数据库，请完全退出 Cursor 后重试".to_string());
    }
    let file = if session.path.is_empty() {
        cursor::db_path()
    } else {
        PathBuf::from(&session.path)
    };
    if !file.exists() {
        return Err("找不到 Cursor 数据库".to_string());
    }

    let db = open_rw(&file)?;
    let like1 = format!("bubbleId:{id}:%");
    let like2 = format!("composerData:{id}");
    let kv = dump_table(
        &db,
        "cursorDiskKV",
        "key like ? or key like ?",
        &[Value::String(like1.clone()), Value::String(like2.clone())],
    )?;
    let headers = dump_table(
        &db,
        "composerHeaders",
        "composerId = ?",
        &[Value::String(id.to_string())],
    )?;
    let kv_empty = kv
        .get("rows")
        .and_then(Value::as_array)
        .map(|r| r.is_empty())
        .unwrap_or(true);
    let headers_empty = headers
        .get("rows")
        .and_then(Value::as_array)
        .map(|r| r.is_empty())
        .unwrap_or(true);
    if kv_empty && headers_empty {
        return Err("会话在数据库中已不存在，可能已被删除".to_string());
    }
    let dump = serde_json::json!({
        "platform": "cursor",
        "kv": kv,
        "headers": headers,
    });
    store::atomic_write(
        &dir.join("rows.json"),
        serde_json::to_string(&dump)
            .map_err(|e| e.to_string())?
            .as_bytes(),
    )?;

    backup_ready(dir)?;
    let result = (|| -> Result<(), String> {
        db.execute_batch("begin").map_err(|e| e.to_string())?;
        db.execute(
            "delete from cursorDiskKV where key like ?1 or key like ?2",
            rusqlite::params![like1, like2],
        )
        .map_err(|e| e.to_string())?;
        db.execute("delete from composerHeaders where composerId = ?1", [id])
            .map_err(|e| e.to_string())?;
        db.execute_batch("commit").map_err(|e| e.to_string())?;
        Ok(())
    })();
    if let Err(e) = result {
        let _ = db.execute_batch("rollback");
        return Err(e);
    }
    Ok(dump)
}

/* ---------- 文件型平台 ---------- */

fn file_remove(session: &Session, dir: &Path) -> Result<(), String> {
    let src = PathBuf::from(&session.path);
    if session.path.is_empty() || !src.exists() {
        return Err("源文件不存在，可能已被外部删除".to_string());
    }
    let target = dir.join(crate::sessions::file_name_of(&src));
    if matches!(
        crate::sessions::file_name_of(&src).as_str(),
        "manifest.json" | "backup-ready" | "rows.json"
    ) {
        return Err("源文件名称与备份清单冲突".to_string());
    }
    store::copy_recursive(&src, &target).map_err(|e| e.to_string())?;
    backup_ready(dir)?;
    if src.is_dir() {
        fs::remove_dir_all(&src).map_err(|e| e.to_string())?;
    } else {
        fs::remove_file(&src).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/* ---------- Hermes ---------- */

fn hermes_remove(id: &str, dir: &Path) -> Result<(), String> {
    let file = hermes::db_path();
    if !file.exists() {
        return Err("找不到 Hermes 数据库".to_string());
    }
    let db = open_rw(&file)?;
    let result = (|| -> Result<(), String> {
        db.execute_batch("begin immediate")
            .map_err(|e| e.to_string())?;
        let sessions = dump_table(&db, "sessions", "id = ?", &[Value::String(id.to_string())])?;
        let messages = dump_table(
            &db,
            "messages",
            "session_id = ?",
            &[Value::String(id.to_string())],
        )?;
        let empty = sessions
            .get("rows")
            .and_then(Value::as_array)
            .map(|r| r.is_empty())
            .unwrap_or(true);
        if empty {
            return Err("会话不存在，可能已被 Hermes 自己删除".to_string());
        }
        let body = serde_json::json!({"sessions": sessions, "messages": messages});
        store::atomic_write(
            &dir.join("rows.json"),
            serde_json::to_string_pretty(&body)
                .map_err(|e| e.to_string())?
                .as_bytes(),
        )?;
        backup_ready(dir)?;
        db.execute("delete from messages where session_id = ?1", [id])
            .map_err(|e| e.to_string())?;
        db.execute("delete from sessions where id = ?1", [id])
            .map_err(|e| e.to_string())?;
        db.execute_batch("commit").map_err(|e| e.to_string())?;
        Ok(())
    })();
    if let Err(e) = result {
        let _ = db.execute_batch("rollback");
        // Hermes 给带网关运行记录的会话加了删除保护触发器，硬删会破坏它的运行账本
        if e.contains("Refused to delete") {
            return Err(
                "Hermes 不允许删除这个会话：它带有网关运行记录，删除会破坏 Hermes 的运行账本。可以改用归档。"
                    .to_string(),
            );
        }
        return Err(e);
    }
    Ok(())
}

/* ---------- 对外接口 ---------- */

fn is_file_platform(platform: &str) -> bool {
    matches!(
        platform,
        "claude" | "antigravity" | "vscode" | "kiro" | "pi" | "deepseek"
    )
}

pub fn supports_deletion(platform: &str) -> bool {
    matches!(platform, "codex" | "cursor" | "hermes") || is_file_platform(platform)
}

pub fn remove(platform: &str, id: &str, session: &Session) -> Result<TrashItem, String> {
    if !supports_deletion(platform) {
        return Err(format!(
            "{} 暂不支持隔离区删除，可使用本地归档",
            crate::sessions::label_of(platform)
        ));
    }
    let _operation = store::TRASH_LOCK.lock().map_err(|e| e.to_string())?;
    let dir = store::new_trash_dir(platform, id)?;

    let original_path = if session.path.is_empty() {
        None
    } else {
        Some(session.path.clone())
    };
    let title = if session.title.is_empty() {
        id.to_string()
    } else {
        session.title.clone()
    };
    let manifest = serde_json::json!({
        "version": 2,
        "platform": platform,
        "id": id,
        "title": title,
        "originalPath": original_path,
        "deletedAt": store::now_ms(),
    });
    store::atomic_write(
        &dir.join("manifest.json"),
        serde_json::to_string_pretty(&manifest)
            .map_err(|e| e.to_string())?
            .as_bytes(),
    )?;

    let kind = if matches!(platform, "codex" | "cursor" | "hermes") {
        "db"
    } else {
        "file"
    };
    let record = TrashItem {
        trash_id: crate::sessions::file_name_of(&dir),
        platform: platform.to_string(),
        id: id.to_string(),
        title,
        deleted_at: store::now_ms(),
        dir: dir.to_string_lossy().to_string(),
        kind: kind.to_string(),
        original_path,
        extra: Map::from_iter([("backupVersion".to_string(), Value::from(2))]),
    };
    // 在触碰源数据前登记操作。中断后仍能在隔离区找到备份。
    if let Err(error) = store::add_trash(record.clone()) {
        let _ = store::remove_trash_dir(&record.dir);
        return Err(error);
    }
    let res = match platform {
        "codex" => codex_remove(id, &dir).map(|_| ()),
        "cursor" => cursor_remove(id, session, &dir).map(|_| ()),
        "hermes" => hermes_remove(id, &dir),
        p if is_file_platform(p) => file_remove(session, &dir),
        _ => Err(format!("平台 {platform} 暂不支持删除")),
    };
    if let Err(e) = res {
        if dir.join("backup-ready").exists() {
            return Err(format!(
                "{e}；备份已保留在隔离区，可还原：{}",
                record.trash_id
            ));
        }
        // 尚未完成备份时，各平台都没有开始修改源数据。
        store::remove_trash_dir(&record.dir)?;
        store::drop_trash_record(&record.trash_id)?;
        return Err(e);
    }
    Ok(record)
}

/// 文件型平台靠路径还原；db 型平台把库路径写在 manifest 里
fn restore_original_path(item: &TrashItem) -> Result<PathBuf, String> {
    let manifest_file = Path::new(&item.dir).join("manifest.json");
    if let Ok(raw) = fs::read_to_string(&manifest_file) {
        if let Ok(m) = serde_json::from_str::<Value>(&raw) {
            if let Some(p) = m.get("originalPath").and_then(Value::as_str) {
                return Ok(PathBuf::from(p));
            }
        }
    }
    if let Some(p) = &item.original_path {
        return Ok(PathBuf::from(p));
    }
    Err("缺少原始路径信息，无法还原".to_string())
}

pub fn restore(trash_id: &str) -> Result<bool, String> {
    let _operation = store::TRASH_LOCK.lock().map_err(|e| e.to_string())?;
    let item = store::list_trash()
        .into_iter()
        .find(|t| t.trash_id == trash_id)
        .ok_or_else(|| "隔离区里没有这一项".to_string())?;
    let dir = PathBuf::from(&item.dir);
    let manifest: Value = match fs::read(dir.join("manifest.json")) {
        Ok(raw) => serde_json::from_slice(&raw).map_err(|e| e.to_string())?,
        Err(error)
            if error.kind() == std::io::ErrorKind::NotFound
                && !item.extra.contains_key("backupVersion") =>
        {
            Value::Null
        }
        Err(error) => return Err(error.to_string()),
    };
    if manifest
        .get("version")
        .and_then(Value::as_u64)
        .or_else(|| item.extra.get("backupVersion").and_then(Value::as_u64))
        .unwrap_or(0)
        >= 2
        && !dir.join("backup-ready").exists()
    {
        return Err("备份尚未完成，源数据未开始修改；可清除此条未完成记录".to_string());
    }

    if item.kind == "file" {
        let entries: Vec<PathBuf> = fs::read_dir(&dir)
            .map_err(|e| e.to_string())?
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                !matches!(
                    crate::sessions::file_name_of(p).as_str(),
                    "manifest.json" | "backup-ready"
                )
            })
            .collect();
        let copy = entries
            .first()
            .ok_or_else(|| "隔离区里没有文件".to_string())?;
        let original = restore_original_path(&item)?;
        if let Some(parent) = original.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        restore_file(copy, &original)?;
    } else {
        let raw = fs::read_to_string(dir.join("rows.json")).map_err(|e| e.to_string())?;
        let rows: Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        if item.platform == "codex" {
            let state_file = crate::sessions::latest_db(&codex::codex_home(), "state_")
                .ok_or_else(|| "找不到 Codex 状态库".to_string())?;
            let db = open_rw(&state_file)?;
            if rows.get("items").is_some() {
                let hf = crate::sessions::latest_db(&codex::codex_home(), "thread_history_")
                    .ok_or("找不到 Codex 历史库，已保留备份")?;
                db.execute(
                    "attach database ?1 as history",
                    [hf.to_string_lossy().as_ref()],
                )
                .map_err(|e| e.to_string())?;
            }
            let tx = db.unchecked_transaction().map_err(|e| e.to_string())?;
            for key in [
                "threads",
                "thread_dynamic_tools",
                "thread_read_receipts",
                "thread_attachments",
                "edges",
            ] {
                if let Some(d) = rows.get(key) {
                    restore_table(&db, d)?;
                }
            }
            if let Some(items) = rows.get("items") {
                restore_table_in(&db, items, "history")?;
            }
            if let Some(original) = rollout_path(&rows) {
                let copy = dir.join(crate::sessions::file_name_of(&original));
                if copy.exists() {
                    restore_file(&copy, &original)?;
                } else if !original.exists()
                    && rows.get("rolloutBackedUp").and_then(Value::as_bool) != Some(false)
                {
                    return Err("缺少 rollout 原始文件，已保留数据库备份".to_string());
                }
            }
            tx.commit().map_err(|e| e.to_string())?;
        } else if item.platform == "hermes" {
            let db = open_rw(&hermes::db_path())?;
            let tx = db.unchecked_transaction().map_err(|e| e.to_string())?;
            if let Some(d) = rows.get("sessions") {
                restore_table(&db, d)?;
            }
            if let Some(d) = rows.get("messages") {
                restore_table(&db, d)?;
            }
            tx.commit().map_err(|e| e.to_string())?;
        } else if item.platform == "cursor" {
            let original = restore_original_path(&item)?;
            let db = open_rw(&original)?;
            let tx = db.unchecked_transaction().map_err(|e| e.to_string())?;
            if let Some(d) = rows.get("kv") {
                restore_table(&db, d)?;
            }
            if let Some(d) = rows.get("headers") {
                restore_table(&db, d)?;
            }
            tx.commit().map_err(|e| e.to_string())?;
        } else {
            return Err(format!("平台 {} 暂不支持还原", item.platform));
        }
    }

    store::remove_trash_dir(&item.dir)?;
    store::drop_trash_record(trash_id)?;
    Ok(true)
}

pub fn purge(trash_id: &str) -> Result<bool, String> {
    let _operation = store::TRASH_LOCK.lock().map_err(|e| e.to_string())?;
    let item = store::list_trash()
        .into_iter()
        .find(|t| t.trash_id == trash_id);
    match item {
        None => Ok(false),
        Some(it) => {
            store::remove_trash_dir(&it.dir)?;
            store::drop_trash_record(trash_id)?;
            Ok(true)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_cross_database_failure_rolls_back_and_rollout_is_backed_up() {
        // 直接测试数据层，不依赖本机是否运行 Codex，也不访问真实平台路径。
        let root = std::env::temp_dir().join(format!(
            "sessiondock-codex-unit-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        let state = Connection::open(root.join("state_1.sqlite")).unwrap();
        state
            .execute_batch("create table threads(id text primary key, rollout_path text);")
            .unwrap();
        let rollout = root.join("rollout-t1.jsonl");
        fs::write(&rollout, "original rollout").unwrap();
        state
            .execute(
                "insert into threads values('t1', ?1)",
                [rollout.to_string_lossy().as_ref()],
            )
            .unwrap();
        let history = Connection::open(root.join("thread_history_1.sqlite")).unwrap();
        history.execute_batch("create table thread_items(thread_id text, body text);
            insert into thread_items values('t1', 'message');
            create trigger refuse before delete on thread_items begin select raise(abort, 'blocked'); end;").unwrap();
        let backup = root.join("backup-failure");
        fs::create_dir(&backup).unwrap();
        assert!(codex_remove_from("t1", &backup, &root).is_err());
        assert_eq!(
            state
                .query_row("select count(*) from threads", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            1
        );
        assert_eq!(
            history
                .query_row("select count(*) from thread_items", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            1
        );
        assert!(backup.join("backup-ready").exists());
        assert_eq!(
            fs::read_to_string(backup.join("rollout-t1.jsonl")).unwrap(),
            "original rollout"
        );
        assert!(rollout.exists());
        history.execute_batch("drop trigger refuse;").unwrap();
        let backup = root.join("backup-success");
        fs::create_dir(&backup).unwrap();
        codex_remove_from("t1", &backup, &root).unwrap();
        assert_eq!(
            state
                .query_row("select count(*) from threads", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            0
        );
        assert_eq!(
            history
                .query_row("select count(*) from thread_items", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            0
        );
        assert!(!rollout.exists());
        assert_eq!(
            fs::read_to_string(backup.join("rollout-t1.jsonl")).unwrap(),
            "original rollout"
        );
    }

    #[test]
    fn restoring_duplicate_rows_preserves_multiplicity_and_is_retryable() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("create table items(body text);").unwrap();
        let dump =
            serde_json::json!({"table": "items", "cols": ["body"], "rows": [["same"], ["same"]]});
        restore_table(&db, &dump).unwrap();
        restore_table(&db, &dump).unwrap();
        assert_eq!(
            db.query_row("select count(*) from items", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            2
        );
    }
}

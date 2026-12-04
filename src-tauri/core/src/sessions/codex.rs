//! Codex：`~/.codex` 下的 state_*.sqlite / thread_history_*.sqlite + rollout-*.jsonl
//! 要点：
//!   - 过滤内部子代理（guardian_review / source 以 {"subagent": 开头）
//!   - 秒 / 毫秒 / ISO 时间戳统一转毫秒
//!   - 沿 history_base 还原分页历史，列表、预览和导出使用相同的消息提取规则
//!   - 只读打开失败时复制 sqlite + wal + shm 到临时目录，Drop 时清理

use super::codex_history::{self, Inventory, Plan};
use super::*;
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub fn codex_home() -> PathBuf {
    std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| store::home_dir().join(".codex"))
}

pub(crate) fn ensure_rollout_can_be_removed(home: &Path, path: &Path) -> Result<(), String> {
    codex_history::ensure_no_known_dependencies(home, path)
}

const ROLLOUT_INDEX: &str = "codex-rollout-index.json";

/** 标题以 name 为准（title 常带附件注入块），兜底清洗 */
fn clean_title(raw: &str) -> String {
    static LINK_RE: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"\[([^\]]+)\]\([^)]*\)").expect("link regex"));
    if raw.is_empty() {
        return String::new();
    }
    let mut t = collapse_ws(raw);
    const MARK: &str = "## My request:";
    if t.contains("# Files mentioned by the user:") {
        if let Some(idx) = t.find(MARK) {
            t = t[idx + MARK.len()..].trim().to_string();
        }
    }
    // 去掉 [文本](链接) 语法，避免标题里出现 plugin:// 之类的地址
    t = LINK_RE.replace_all(&t, "$1").to_string();
    take_chars(&t, 120)
}

pub fn list() -> Result<Vec<Session>, String> {
    let home = codex_home();
    let state_file = latest_db(&home, "state_");
    let hist_file = latest_db(&home, "thread_history_");
    let state_file = match state_file {
        Some(f) => f,
        None => return Ok(Vec::new()),
    };

    let mut counts: HashMap<String, i64> = HashMap::new();
    if let Some(hf) = &hist_file {
        if let Some(hist) = open_read_only(hf, true) {
            if let Ok(mut stmt) = hist.conn.prepare(
                "select thread_id, count(*) as c from thread_items \
                 where item_type in ('userMessage','agentMessage') group by thread_id",
            ) {
                if let Ok(rows) = stmt.query_map([], |row| {
                    Ok((row.get::<usize, String>(0)?, row.get::<usize, i64>(1)?))
                }) {
                    for r in rows.flatten() {
                        counts.insert(r.0, r.1);
                    }
                }
            }
        }
    }

    let state = match open_read_only(&state_file, true) {
        Some(s) => s,
        None => return Ok(Vec::new()),
    };

    let cols = table_columns(&state.conn, "threads").unwrap_or_default();
    let has = |c: &str| cols.contains(c);
    let sel = |col: &str| -> String {
        if has(col) {
            format!("t.{col} as {col}")
        } else {
            format!("null as {col}")
        }
    };
    let order_col = if has("updated_at_ms") {
        "t.updated_at_ms"
    } else if has("updated_at") {
        "t.updated_at"
    } else {
        "t.created_at"
    };
    let has_projects = table_exists(&state.conn, "projects") && has("project_id");
    let join_sql = if has_projects {
        "left join projects p on p.id = t.project_id"
    } else {
        ""
    };
    let proj_col = if has_projects {
        "p.name as project"
    } else {
        "null as project"
    };

    let mut where_parts: Vec<String> = Vec::new();
    if has("thread_source") {
        where_parts.push("coalesce(t.thread_source, '') != 'guardian_review'".to_string());
    }
    if has("source") {
        where_parts.push("coalesce(t.source, '') not like '{\"subagent\":%'".to_string());
    }
    let where_sql = if where_parts.is_empty() {
        String::new()
    } else {
        format!("where {}", where_parts.join(" and "))
    };

    let sql = format!(
        "select t.id, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {} \
           from threads t {} {} order by {} desc",
        sel("name"),
        sel("title"),
        sel("archived"),
        sel("created_at"),
        sel("updated_at"),
        sel("created_at_ms"),
        sel("updated_at_ms"),
        sel("creator_account_id"),
        sel("cwd"),
        sel("rollout_path"),
        proj_col,
        join_sql,
        where_sql,
        order_col
    );

    let mut rows: Vec<Vec<Value>> = Vec::new();
    {
        let mut stmt = state.conn.prepare(&sql).map_err(|e| e.to_string())?;
        let mapped = stmt
            .query_map([], |row| {
                let mut vals = Vec::with_capacity(12);
                for i in 0..12 {
                    let v = row.get::<usize, rusqlite::types::Value>(i)?;
                    vals.push(match &v {
                        rusqlite::types::Value::Text(s) => Value::String(s.clone()),
                        _ => db_value_to_json(ValueRef::from(&v)),
                    });
                }
                Ok(vals)
            })
            .map_err(|e| e.to_string())?;
        for r in mapped {
            rows.push(r.map_err(|e| e.to_string())?);
        }
    }
    drop(state);

    // 按 rollout 文件的 mtime 缓存消息数与最后时间，保证列表与详情页完全同步
    let mut r_index = store::read_json_cache(ROLLOUT_INDEX);
    if !r_index.is_object() {
        r_index = Value::Object(Map::new());
    }
    let mut dirty = false;
    let mut inventory = Inventory::default();
    let mut result = Vec::new();

    for r in rows {
        let id = json_text(r.first());
        let created_at = normalize_ts_json(&r[6]).or_else(|| normalize_ts_json(&r[4]));
        let mut updated_at = normalize_ts_json(&r[7])
            .or_else(|| normalize_ts_json(&r[5]))
            .or(created_at);
        let mut message_count = counts.get(&id).copied().unwrap_or(0);

        // 缓存完整依赖链；旧版单文件缓存没有 version/signature，自动重新计算。
        let resolved = (|| -> Result<Option<Value>, String> {
            let Some(path) =
                codex_history::resolve_head(&home, &id, r[10].as_str(), &mut inventory)?
            else {
                return Ok(None);
            };
            let plan = Plan::build(&home, &path, &mut inventory)?;
            let key = path.to_string_lossy().to_string();
            let cached = r_index.get(&key).filter(|entry| {
                entry.get("version").and_then(Value::as_u64) == Some(2)
                    && entry.get("signature") == Some(&plan.signature)
            });
            let entry = if let Some(cached) = cached {
                cached.clone()
            } else {
                let messages = transcript(&plan)?;
                let entry = serde_json::json!({
                    "version": 2, "signature": plan.signature, "count": messages.len(),
                    "lastTs": messages.iter().filter_map(|m| m.timestamp).max(), "paginated": plan.paginated,
                });
                r_index
                    .as_object_mut()
                    .map(|index| index.insert(key, entry.clone()));
                dirty = true;
                entry
            };
            Ok(Some(entry))
        })();
        match resolved {
            Ok(Some(entry)) => {
                let count = entry.get("count").and_then(Value::as_i64).unwrap_or(0);
                if entry.get("paginated").and_then(Value::as_bool) == Some(true) || count > 0 {
                    message_count = count;
                }
                if let Some(timestamp) = entry.get("lastTs").and_then(Value::as_i64) {
                    updated_at = Some(timestamp);
                }
            }
            Ok(None) => {}
            // 保留可浏览的会话条目；打开/导出时返回明确错误，不伪装成完整历史。
            Err(error) => store::app_log(&format!("codex history {id}: {error}")),
        }

        let cwd = r[9]
            .as_str()
            .map(store::strip_verbatim_prefix)
            .filter(|s| !s.is_empty());
        let project = json_text(r.get(11))
            .into_option()
            .or_else(|| cwd.as_deref().and_then(basename));
        let title = {
            let by_name = clean_title(&json_text(r.get(1)));
            if !by_name.is_empty() {
                by_name
            } else {
                let by_title = clean_title(&json_text(r.get(2)));
                if by_title.is_empty() {
                    "(无标题)".to_string()
                } else {
                    by_title
                }
            }
        };

        result.push(Session {
            id,
            platform: "codex".to_string(),
            title,
            project,
            cwd,
            created_at,
            updated_at,
            message_count,
            archived: r[3]
                .as_bool()
                .unwrap_or_else(|| r[3].as_i64().unwrap_or(0) != 0),
            account: json_text(r.get(8)).into_option(),
            path: state_file.to_string_lossy().to_string(),
        });
    }

    if dirty {
        store::write_json_cache(ROLLOUT_INDEX, &r_index);
    }
    Ok(result)
}

trait IntoOption {
    fn into_option(self) -> Option<String>;
}
impl IntoOption for String {
    fn into_option(self) -> Option<String> {
        if self.is_empty() {
            None
        } else {
            Some(self)
        }
    }
}

fn read_from_history(id: &str) -> Vec<Message> {
    let hist_file = match latest_db(&codex_home(), "thread_history_") {
        Some(f) => f,
        None => return Vec::new(),
    };
    let hist = match open_read_only(&hist_file, true) {
        Some(h) => h,
        None => return Vec::new(),
    };

    let mut rows: Vec<(String, String, Option<i64>)> = Vec::new();
    if let Ok(mut stmt) = hist.conn.prepare(
        "select item_type, item_json, created_at_ms from thread_items \
         where thread_id = ?1 and item_type in ('userMessage','agentMessage') order by created_at_ms",
    ) {
        if let Ok(mapped) = stmt.query_map([id], |row| {
            let ty = row.get::<usize, String>(0)?;
            let body = row.get::<usize, String>(1)?;
            let ts = row.get::<usize, rusqlite::types::Value>(2)?;
            let ts = match &ts {
                rusqlite::types::Value::Text(s) => normalize_ts_str(s),
                rusqlite::types::Value::Integer(i) => normalize_ts_str(&i.to_string()),
                rusqlite::types::Value::Real(f) => normalize_ts_str(&f.to_string()),
                _ => None,
            };
            Ok((ty, body, ts))
        }) {
            for r in mapped.flatten() {
                rows.push(r);
            }
        }
    }

    let mut out = Vec::new();
    for (ty, body, ts) in rows {
        let d: Value = match serde_json::from_str(&body) {
            Ok(v) => v,
            Err(_) => continue,
        };
        let text = if ty == "userMessage" {
            user_text(&d)
        } else {
            json_text(d.get("text"))
        };
        if text.trim().is_empty() {
            continue;
        }
        out.push(Message::new(
            if ty == "userMessage" {
                "user"
            } else {
                "assistant"
            },
            text.trim().to_string(),
            ts,
        ));
    }
    out
}

fn find_rollout_path(id: &str, inventory: &mut Inventory) -> Result<Option<PathBuf>, String> {
    let home = codex_home();
    let database_path = latest_db(&home, "state_").and_then(|file| {
        let state = open_read_only(&file, true)?;
        state
            .conn
            .query_row(
                "select rollout_path from threads where id = ?1",
                [id],
                |row| row.get::<usize, Option<String>>(0),
            )
            .ok()
            .flatten()
    });
    codex_history::resolve_head(&home, id, database_path.as_deref(), inventory)
}

fn clean_rollout_user_text(raw: &str) -> String {
    static RULES: LazyLock<Vec<regex::Regex>> = LazyLock::new(|| {
        [
            r"<environment_context>[\s\S]*?</environment_context>",
            r"<codex_internal_context[\s\S]*?</codex_internal_context>",
            r"<user_instructions>[\s\S]*?</user_instructions>",
            r"<permissions instructions>[\s\S]*?</permissions instructions>",
            r"<collaboration_mode>[\s\S]*?</collaboration_mode>",
        ]
        .iter()
        .map(|p| regex::Regex::new(p).expect("codex clean regex"))
        .collect()
    });
    let mut s = raw.to_string();
    for re in RULES.iter() {
        s = re.replace_all(&s, "").to_string();
    }
    let s = s.trim().to_string();
    if s.is_empty() {
        return String::new();
    }
    format_attached_files(&s)
}

fn text_parts(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .map(text_parts)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Object(part) => part
            .get("text")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| {
                if matches!(
                    part.get("type").and_then(Value::as_str),
                    Some("image" | "input_image" | "localImage")
                ) {
                    "[图片]".to_string()
                } else {
                    String::new()
                }
            }),
        _ => String::new(),
    }
}

struct TranscriptItem {
    message: Message,
    key: (String, String, String),
    representations: u8,
    rank: u8,
}

#[derive(Default)]
struct Transcript {
    items: Vec<TranscriptItem>,
    alternatives: HashMap<(String, String, String), Vec<usize>>,
    ids: HashMap<(u8, String, String), usize>,
    turn: Option<String>,
}

impl Transcript {
    fn push(&mut self, message: Message, rank: u8, id: Option<&str>, segment: usize) {
        let scope = self
            .turn
            .clone()
            .unwrap_or_else(|| format!("segment:{segment}"));
        let key = (scope.clone(), message.role.clone(), message.text.clone());
        let bit = 1 << rank;
        let identity = id.map(|id| (rank, scope, id.to_string()));
        let same_id = identity.as_ref().and_then(|id| self.ids.get(id).copied());
        // 只配对不同表示的一次出现。同一种表示中重复的“继续”等合法消息仍保留。
        let paired = self.alternatives.get(&key).and_then(|indices| {
            indices
                .iter()
                .copied()
                .find(|&i| self.items[i].key == key && self.items[i].representations & bit == 0)
        });
        let index = if let Some(index) = same_id.or(paired) {
            let existing = &mut self.items[index];
            existing.representations |= bit;
            if rank >= existing.rank {
                existing.message = message;
                existing.key = key.clone();
                existing.rank = rank;
            }
            index
        } else {
            let index = self.items.len();
            self.items.push(TranscriptItem {
                message,
                key: key.clone(),
                representations: bit,
                rank,
            });
            index
        };
        let indices = self.alternatives.entry(key).or_default();
        if !indices.contains(&index) {
            indices.push(index);
        }
        if let Some(identity) = identity {
            self.ids.insert(identity, index);
        }
    }

    fn apply(&mut self, record: Value, segment: usize) {
        let payload = &record["payload"];
        let kind = record.get("type").and_then(Value::as_str).unwrap_or("");
        let subtype = payload.get("type").and_then(Value::as_str).unwrap_or("");
        if kind == "event_msg" && matches!(subtype, "task_started" | "turn_started") {
            self.turn = payload
                .get("turn_id")
                .and_then(Value::as_str)
                .map(str::to_string);
        }
        let mut timestamp = normalize_ts_json(record.get("timestamp").unwrap_or(&Value::Null));
        let (role, raw, rank, identity) = if kind == "response_item" && subtype == "message" {
            (
                payload.get("role").and_then(Value::as_str).unwrap_or(""),
                text_parts(&payload["content"]),
                1,
                payload.get("id").and_then(Value::as_str),
            )
        } else if kind == "event_msg" && subtype == "item_completed" {
            let item = &payload["item"];
            let item_type = item.get("type").and_then(Value::as_str).unwrap_or("");
            let role = match item_type {
                "UserMessage" | "userMessage" | "user_message" => "user",
                "AgentMessage" | "agentMessage" | "agent_message" => "assistant",
                _ => return,
            };
            let raw = item
                .get("content")
                .map(text_parts)
                .filter(|text| !text.is_empty())
                .or_else(|| item.get("text").and_then(Value::as_str).map(str::to_string))
                .unwrap_or_default();
            timestamp = payload
                .get("completed_at_ms")
                .and_then(normalize_ts_json)
                .or(timestamp);
            (role, raw, 2, item.get("id").and_then(Value::as_str))
        } else if kind == "event_msg" && matches!(subtype, "user_message" | "agent_message") {
            let role = if subtype == "user_message" {
                "user"
            } else {
                "assistant"
            };
            let raw = payload
                .get("message")
                .or_else(|| payload.get("text"))
                .map(text_parts)
                .unwrap_or_default();
            (role, raw, 0, payload.get("item_id").and_then(Value::as_str))
        } else {
            return;
        };
        if role != "user" && role != "assistant" {
            return;
        }
        let text = if role == "user" {
            clean_rollout_user_text(&raw)
        } else {
            raw.trim().to_string()
        };
        if !text.is_empty() {
            self.push(Message::new(role, text, timestamp), rank, identity, segment);
        }
    }
}

fn transcript(plan: &Plan) -> Result<Vec<Message>, String> {
    let mut transcript = Transcript::default();
    plan.visit(|record, segment| transcript.apply(record, segment))?;
    Ok(transcript
        .items
        .into_iter()
        .map(|item| item.message)
        .collect())
}

pub fn read_from_rollout(path: &Path) -> Result<Vec<Message>, String> {
    let plan = Plan::build(&codex_home(), path, &mut Inventory::default())?;
    transcript(&plan)
}

pub fn read(id: &str) -> Result<Vec<Message>, String> {
    if let Some(path) = find_rollout_path(id, &mut Inventory::default())? {
        let plan = Plan::build(&codex_home(), &path, &mut Inventory::default())?;
        let messages = transcript(&plan)?;
        if plan.paginated || !messages.is_empty() {
            return Ok(messages);
        }
    }
    // 只有没有 rollout、或旧式日志不包含正文时，才使用历史库。
    Ok(read_from_history(id))
}

/** Codex 把附件清单塞进正文，压成「📎 文件名 + 真正请求」 */
fn format_attached_files(raw: &str) -> String {
    const HEAD: &str = "# Files mentioned by the user:";
    const MARK: &str = "## My request:";
    if raw.contains(HEAD) && raw.contains(MARK) {
        let idx = raw.find(MARK).unwrap_or(0);
        let head = &raw[..idx];
        let files: Vec<String> = head
            .split('\n')
            .filter(|l| l.starts_with("## "))
            .map(|l| l[3..].split(':').next().unwrap_or("").trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        let req = raw[idx + MARK.len()..].trim();
        if !files.is_empty() {
            let list = files
                .iter()
                .map(|f| format!("📎 {f}"))
                .collect::<Vec<_>>()
                .join("\n");
            return format!("{list}\n\n{req}");
        }
    }
    raw.to_string()
}

fn user_text(d: &Value) -> String {
    let parts = d
        .get("content")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let raw = parts
        .iter()
        .map(|c| match c.get("type").and_then(Value::as_str) {
            Some("text") => json_text(c.get("text")),
            Some("image") => "[图片]".to_string(),
            _ => String::new(),
        })
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    format_attached_files(&raw)
}

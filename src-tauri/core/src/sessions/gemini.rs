//! Gemini CLI: ~/.gemini/tmp/<project>/chats/session-*.{json,jsonl}.
//! JSONL 是事件日志；按顺序重放补丁、回退与快照后再生成列表和预览。
//! 对齐上游 chatRecordingService.ts / chatRecordingTypes.ts；不修改源文件。

use super::{basename, collapse_ws, parse_date_ms, take_chars, Message, Session};
use crate::store;
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

const CACHE: &str = "gemini-index.json";
const CACHE_VERSION: u64 = 1;

fn gemini_root() -> PathBuf {
    std::env::var_os("GEMINI_CLI_HOME")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(store::home_dir)
        .join(".gemini")
}

#[derive(Default)]
struct Conversation {
    metadata: Map<String, Value>,
    order: Vec<String>,
    messages: HashMap<String, StoredMessage>,
}

struct StoredMessage {
    kind: String,
    text: String,
    display: Option<String>,
    timestamp: Option<i64>,
}

/// 不保留附件本体，也不把工具调用或 thought parts 当作正文。
fn content_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts.iter().map(content_text).collect::<Vec<_>>().concat(),
        Value::Object(part) => {
            if part.get("thought").and_then(Value::as_bool) == Some(true) {
                return String::new();
            }
            if let Some(text) = part.get("text").and_then(Value::as_str) {
                return text.to_string();
            }
            if part.contains_key("inlineData") || part.contains_key("fileData") {
                return "\n[附件]\n".to_string();
            }
            String::new()
        }
        _ => String::new(),
    }
}

fn nonempty(value: Option<&Value>) -> Option<&str> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

impl Conversation {
    fn insert_message(&mut self, record: &Value) {
        let Some(id) = nonempty(record.get("id")) else {
            return;
        };
        if !self.messages.contains_key(id) {
            self.order.push(id.to_string());
        }
        self.messages.insert(
            id.to_string(),
            StoredMessage {
                kind: record
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                text: record.get("content").map(content_text).unwrap_or_default(),
                display: record
                    .get("displayContent")
                    .map(content_text)
                    .filter(|s| !s.trim().is_empty()),
                timestamp: record
                    .get("timestamp")
                    .and_then(Value::as_str)
                    .and_then(parse_date_ms),
            },
        );
    }

    fn patch_message(&mut self, patch: &Value) {
        let Some(id) = patch.get("id").and_then(Value::as_str) else {
            return;
        };
        if let Some(message) = self.messages.get_mut(id) {
            if let Some(content) = patch.get("content") {
                message.text = content_text(content);
            }
        }
        // toolCalls 补丁不影响首版正文，原始记录仍保留在 Gemini 文件中。
    }

    fn metadata(&mut self, record: &Value, replace_messages: bool) {
        if let Some(messages) = record.get("messages").and_then(Value::as_array) {
            if replace_messages {
                self.order.clear();
                self.messages.clear();
            }
            for message in messages {
                self.insert_message(message);
            }
        }
        // 不保留 tool outputs/base64 等未展示字段，降低长会话的内存占用。
        for key in [
            "sessionId",
            "projectHash",
            "startTime",
            "lastUpdated",
            "summary",
            "kind",
        ] {
            if let Some(value) = record.get(key) {
                self.metadata.insert(key.to_string(), value.clone());
            }
        }
    }

    fn apply(&mut self, record: &Value) {
        if let Some(id) = record.get("$rewindTo").and_then(Value::as_str) {
            // 上游语义：回退目标本身及其后面的消息都移除；未知目标清空历史。
            let index = self.order.iter().position(|item| item == id).unwrap_or(0);
            for id in self.order.drain(index..) {
                self.messages.remove(&id);
            }
        } else if let Some(patch) = record.get("$patch").filter(|p| p.is_object()) {
            self.patch_message(patch);
            if let Some(updates) = patch.get("updates").and_then(Value::as_array) {
                for update in updates {
                    self.patch_message(update);
                }
            }
            if let Some(ids) = patch.get("removeIds").and_then(Value::as_array) {
                for id in ids.iter().filter_map(Value::as_str) {
                    self.messages.remove(id);
                }
                self.order.retain(|id| self.messages.contains_key(id));
            }
            if let Some(ids) = patch.get("orderIds").and_then(Value::as_array) {
                let mut seen = HashSet::new();
                let ordered: Vec<String> = ids
                    .iter()
                    .filter_map(Value::as_str)
                    .filter(|id| self.messages.contains_key(*id) && seen.insert((*id).to_string()))
                    .map(str::to_string)
                    .collect();
                self.order.retain(|id| !seen.contains(id));
                self.order.extend(ordered);
            }
        } else if record.get("id").and_then(Value::as_str).is_some() {
            self.insert_message(record);
        } else if let Some(metadata) = record.get("$set").filter(|v| v.is_object()) {
            self.metadata(metadata, true);
        } else if record.get("sessionId").and_then(Value::as_str).is_some() {
            self.metadata(record, false);
        }
    }

    fn visible_messages(&self) -> Vec<Message> {
        self.order
            .iter()
            .filter_map(|id| {
                let message = self.messages.get(id)?;
                let text = message.display.as_deref().unwrap_or(&message.text).trim();
                if text.is_empty() {
                    return None;
                }
                let role = match message.kind.as_str() {
                    "user" => {
                        if text.starts_with('/')
                            || text.starts_with('?')
                            || text.starts_with("<session_context>")
                            || text.starts_with("<hook_context>")
                        {
                            return None;
                        }
                        "user"
                    }
                    "gemini" => "assistant",
                    _ => return None,
                };
                Some(Message::new(role, text.to_string(), message.timestamp))
            })
            .collect()
    }
}

fn load(file: &Path) -> Result<Conversation, String> {
    let mut conversation = Conversation::default();
    let input = fs::File::open(file).map_err(|e| e.to_string())?;
    if file.extension().and_then(|s| s.to_str()) == Some("json") {
        let mut reader = BufReader::new(input);
        if reader
            .fill_buf()
            .map_err(|e| e.to_string())?
            .starts_with(&[0xef, 0xbb, 0xbf])
        {
            reader.consume(3);
        }
        let record: Value = serde_json::from_reader(reader).map_err(|e| e.to_string())?;
        if !record.get("messages").is_some_and(Value::is_array) {
            return Err("Gemini JSON 缺少 messages 数组".to_string());
        }
        conversation.metadata(&record, true);
    } else {
        let mut reader = BufReader::new(input);
        let mut line = Vec::new();
        let mut number = 0;
        loop {
            line.clear();
            if reader
                .read_until(b'\n', &mut line)
                .map_err(|e| e.to_string())?
                == 0
            {
                break;
            }
            number += 1;
            let raw = if number == 1 {
                line.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&line)
            } else {
                &line
            };
            if raw.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            match serde_json::from_slice::<Value>(raw) {
                Ok(record) => conversation.apply(&record),
                // 运行中的 CLI 可能只写完了最后一行的一部分。
                Err(error) if !line.ends_with(b"\n") && error.is_eof() => break,
                Err(error) => return Err(format!("Gemini JSONL 第 {number} 行损坏：{error}")),
            }
        }
    }
    if nonempty(conversation.metadata.get("sessionId")).is_none() {
        return Err("Gemini 会话缺少 sessionId".to_string());
    }
    Ok(conversation)
}

fn stamp(file: &Path, cwd: &Option<String>) -> Option<Value> {
    let metadata = fs::metadata(file).ok()?;
    let modified = metadata
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos()
        .to_string();
    Some(serde_json::json!({"size": metadata.len(), "modified": modified, "cwd": cwd}))
}

fn project_path(dir: &Path, registry: &Value) -> Option<String> {
    let marker = fs::read_to_string(dir.join(".project_root")).ok();
    if let Some(path) = marker
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty() && Path::new(p).is_absolute())
    {
        return Some(path.to_string());
    }
    let identifier = dir.file_name()?.to_str()?;
    registry
        .get("projects")?
        .as_object()?
        .iter()
        .find(|(path, value)| value.as_str() == Some(identifier) && Path::new(path).is_absolute())
        .map(|(path, _)| path.clone())
}

fn summarize(file: &Path, project: &Path, cwd: Option<String>) -> Result<Option<Session>, String> {
    let conversation = load(file)?;
    if conversation.metadata.get("kind").and_then(Value::as_str) == Some("subagent") {
        return Ok(None);
    }
    let messages = conversation.visible_messages();
    if messages.is_empty() {
        return Ok(None);
    }
    let metadata = &conversation.metadata;
    let session_id = nonempty(metadata.get("sessionId")).ok_or("缺少 Gemini sessionId")?;
    let scope = nonempty(metadata.get("projectHash")).unwrap_or_else(|| {
        project
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("unknown")
    });
    // JSON 元组避免分隔符碰撞，并让同一个 UUID 在不同项目下保持独立。
    let id = serde_json::to_string(&[scope, session_id]).map_err(|e| e.to_string())?;
    let title = nonempty(metadata.get("summary"))
        .or_else(|| {
            messages
                .iter()
                .find(|m| m.role == "user")
                .map(|m| m.text.as_str())
        })
        .unwrap_or("(未命名会话)");
    let created_at = metadata
        .get("startTime")
        .and_then(Value::as_str)
        .and_then(parse_date_ms)
        .or_else(|| messages.first().and_then(|m| m.timestamp));
    let updated_at = metadata
        .get("lastUpdated")
        .and_then(Value::as_str)
        .and_then(parse_date_ms)
        .into_iter()
        .chain(messages.iter().filter_map(|m| m.timestamp))
        .max()
        .or_else(|| store::mtime_ms(file).map(|t| t as i64));
    Ok(Some(Session {
        id,
        platform: "gemini".to_string(),
        title: take_chars(&collapse_ws(title), 120),
        project: cwd
            .as_deref()
            .and_then(basename)
            .or_else(|| project.file_name().map(|s| s.to_string_lossy().to_string())),
        cwd,
        created_at,
        updated_at,
        message_count: messages.len() as i64,
        archived: false,
        account: None,
        path: file.to_string_lossy().to_string(),
    }))
}

pub fn list() -> Result<Vec<Session>, String> {
    let root = gemini_root();
    let projects = match fs::read_dir(root.join("tmp")) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("无法读取 Gemini CLI 会话目录：{error}")),
    };
    let registry: Value = fs::read(root.join("projects.json"))
        .ok()
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .unwrap_or(Value::Null);
    let cache = store::read_json_cache(CACHE);
    let old = if cache.get("version").and_then(Value::as_u64) == Some(CACHE_VERSION) {
        cache.get("entries").cloned().unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    let mut next = Map::new();
    let mut sessions: HashMap<String, Session> = HashMap::new();
    for entry in projects.flatten() {
        if !entry
            .file_type()
            .map(|kind| kind.is_dir() && !kind.is_symlink())
            .unwrap_or(false)
        {
            continue;
        }
        let project = entry.path();
        let chats = project.join("chats");
        if fs::symlink_metadata(&chats)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false)
        {
            continue;
        }
        let files = match fs::read_dir(chats) {
            Ok(files) => files,
            Err(_) => continue,
        };
        let cwd = project_path(&project, &registry);
        for entry in files.flatten() {
            if !entry
                .file_type()
                .map(|kind| kind.is_file())
                .unwrap_or(false)
            {
                continue;
            }
            let file = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if !name.starts_with("session-")
                || !matches!(
                    file.extension().and_then(|s| s.to_str()),
                    Some("json" | "jsonl")
                )
            {
                continue;
            }
            let Some(before) = stamp(&file, &cwd) else {
                continue;
            };
            let key = file.to_string_lossy().to_string();
            let cached = old
                .get(&key)
                .filter(|entry| entry.get("stamp") == Some(&before));
            let summary = match cached.and_then(|entry| entry.get("session")) {
                Some(Value::Null) => Ok(None),
                Some(value) => serde_json::from_value::<Session>(value.clone())
                    .map(Some)
                    .or_else(|_| summarize(&file, &project, cwd.clone())),
                None => summarize(&file, &project, cwd.clone()),
            };
            match summary {
                Ok(summary) => {
                    if stamp(&file, &cwd).as_ref() == Some(&before) {
                        next.insert(
                            key,
                            serde_json::json!({"stamp": before, "session": summary}),
                        );
                    }
                    if let Some(session) = summary {
                        // 迁移期间同一会话可能同时有 JSON/JSONL，优先最新内容，再优先 JSONL。
                        let replace = sessions
                            .get(&session.id)
                            .map(|previous| {
                                (
                                    session.updated_at,
                                    store::mtime_ms(&file).map(|t| t as i64),
                                    name.ends_with(".jsonl"),
                                    &session.path,
                                ) > (
                                    previous.updated_at,
                                    store::mtime_ms(Path::new(&previous.path)).map(|t| t as i64),
                                    previous.path.ends_with(".jsonl"),
                                    &previous.path,
                                )
                            })
                            .unwrap_or(true);
                        if replace {
                            sessions.insert(session.id.clone(), session);
                        }
                    }
                }
                Err(error) => store::app_log(&format!("gemini: {}: {error}", file.display())),
            }
        }
    }
    let entries = Value::Object(next);
    if old != entries {
        store::write_json_cache(
            CACHE,
            &serde_json::json!({"version": CACHE_VERSION, "entries": entries}),
        );
    }
    let mut sessions: Vec<Session> = sessions.into_values().collect();
    sessions.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(sessions)
}

pub fn read(id: &str) -> Result<Vec<Message>, String> {
    // ID 只用于匹配扫描结果，绝不拼入文件路径。
    let session = list()?
        .into_iter()
        .find(|s| s.id == id)
        .ok_or("Gemini CLI 会话不存在或暂时无法读取")?;
    Ok(load(Path::new(&session.path))?.visible_messages())
}

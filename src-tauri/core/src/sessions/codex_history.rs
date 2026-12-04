//! Read-only traversal of Codex's reference-backed rollout history.
//! HistoryPosition.thread_id identifies a physical rollout, not necessarily SessionMeta.id.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct Boundary {
    pub thread_id: String,
    pub end_ordinal_exclusive: u64,
    pub end_byte_offset: u64,
}

#[derive(Default)]
pub(super) struct Header {
    pub thread_id: Option<String>,
    pub paginated: bool,
    pub base: Option<Boundary>,
}

pub(super) fn header(path: &Path) -> Result<Header, String> {
    let mut reader =
        BufReader::new(File::open(path).map_err(|e| format!("{}: {e}", path.display()))?);
    let mut line = Vec::new();
    reader
        .read_until(b'\n', &mut line)
        .map_err(|e| e.to_string())?;
    let value: Value = serde_json::from_slice(&line)
        .map_err(|e| format!("会话文件头损坏 {}: {e}", path.display()))?;
    if value.get("type").and_then(Value::as_str) != Some("session_meta") {
        return Ok(Header::default()); // older standalone logs may omit session_meta
    }
    let meta = &value["payload"];
    let base = meta
        .get("history_base")
        .filter(|v| !v.is_null())
        .map(|v| serde_json::from_value::<Boundary>(v.clone()))
        .transpose()
        .map_err(|e| format!("history_base 无效 {}: {e}", path.display()))?;
    Ok(Header {
        thread_id: meta.get("id").and_then(Value::as_str).map(str::to_string),
        paginated: meta.get("history_mode").and_then(Value::as_str) == Some("paginated")
            || base.is_some(),
        base,
    })
}

#[derive(Default)]
pub(super) struct Inventory {
    files: Option<Vec<PathBuf>>,
}

impl Inventory {
    pub fn files(&mut self, home: &Path) -> &[PathBuf] {
        self.files.get_or_insert_with(|| {
            let mut files = Vec::new();
            let mut stack = vec![home.join("sessions"), home.join("archived_sessions")];
            while let Some(dir) = stack.pop() {
                let Ok(entries) = fs::read_dir(dir) else {
                    continue;
                };
                for entry in entries.flatten() {
                    let Ok(kind) = entry.file_type() else {
                        continue;
                    };
                    if kind.is_symlink() {
                        continue;
                    }
                    if kind.is_dir() {
                        stack.push(entry.path());
                    } else if kind.is_file()
                        && entry.path().extension().and_then(|s| s.to_str()) == Some("jsonl")
                    {
                        files.push(entry.path());
                    }
                }
            }
            files.sort();
            files
        })
    }

    fn source(
        &mut self,
        home: &Path,
        base: &Boundary,
        visited: &HashSet<PathBuf>,
    ) -> Result<PathBuf, String> {
        let mut candidates = Vec::new();
        for path in self.files(home) {
            if !physical_id_matches(path, &base.thread_id) {
                continue;
            }
            let canonical = fs::canonicalize(path).map_err(|e| e.to_string())?;
            if visited.contains(&canonical) {
                continue;
            }
            if fs::metadata(path).map_err(|e| e.to_string())?.len() >= base.end_byte_offset {
                candidates.push(path.clone());
            }
        }
        let first = candidates.first().ok_or_else(|| {
            format!(
                "分页历史不完整：找不到可继承的 rollout {}（需要 {} 字节），或存在循环引用",
                base.thread_id, base.end_byte_offset
            )
        })?;
        for other in &candidates[1..] {
            if !same_prefix(first, other, base.end_byte_offset)? {
                return Err(format!(
                    "分页历史来源不明确：rollout {} 存在内容不同的副本",
                    base.thread_id
                ));
            }
        }
        Ok(first.clone())
    }
}

fn physical_id_matches(path: &Path, id: &str) -> bool {
    if id.is_empty() {
        return false;
    }
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    stem.starts_with("rollout-")
        && (stem.ends_with(&format!("-{id}")) || stem.ends_with(&format!("_{id}")))
}

/// The existing quarantine format only owns a single rollout. Do not break reference-backed histories.
pub(super) fn ensure_no_known_dependencies(home: &Path, path: &Path) -> Result<(), String> {
    if header(path).ok().and_then(|info| info.base).is_some() {
        return Err("此 Codex 会话包含分段继承历史，暂不支持移入隔离区，请使用归档".to_string());
    }
    for candidate in Inventory::default().files(home) {
        if candidate == path {
            continue;
        }
        if let Some(base) = header(candidate).ok().and_then(|info| info.base) {
            if base.end_byte_offset > 0 && physical_id_matches(path, &base.thread_id) {
                return Err(
                    "此 Codex 历史文件仍被其他分段引用，暂不支持删除，请使用归档".to_string(),
                );
            }
        }
    }
    Ok(())
}

fn same_prefix(a: &Path, b: &Path, bytes: u64) -> Result<bool, String> {
    let mut a = File::open(a).map_err(|e| e.to_string())?.take(bytes);
    let mut b = File::open(b).map_err(|e| e.to_string())?.take(bytes);
    let mut left = [0; 65536];
    let mut right = [0; 65536];
    let mut remaining = bytes;
    while remaining > 0 {
        let length = remaining.min(left.len() as u64) as usize;
        a.read_exact(&mut left[..length])
            .map_err(|e| e.to_string())?;
        b.read_exact(&mut right[..length])
            .map_err(|e| e.to_string())?;
        if left[..length] != right[..length] {
            return Ok(false);
        }
        remaining -= length as u64;
    }
    Ok(true)
}

/// The database path remains authoritative. Discovery never picks a random matching session_id.
pub(super) fn resolve_head(
    home: &Path,
    id: &str,
    database_path: Option<&str>,
    inventory: &mut Inventory,
) -> Result<Option<PathBuf>, String> {
    if let Some(path) = database_path.filter(|p| !p.is_empty()) {
        let path = PathBuf::from(crate::store::strip_verbatim_prefix(path));
        if path.is_file() {
            let metadata = header(&path)?;
            if metadata
                .thread_id
                .as_deref()
                .is_some_and(|actual| actual != id)
            {
                return Err("Codex 数据库指向了其他线程的会话文件".to_string());
            }
            return Ok(Some(path));
        }
    }
    let mut candidates = Vec::new();
    for path in inventory.files(home) {
        let Ok(metadata) = header(path) else {
            continue;
        };
        if metadata.thread_id.as_deref() == Some(id)
            || (metadata.thread_id.is_none() && physical_id_matches(path, id))
        {
            candidates.push(path.clone());
        }
    }
    match candidates.len() {
        0 => Ok(None),
        1 => Ok(candidates.pop()),
        _ => Err("Codex 当前会话入口缺失，且有多个候选分段；无法安全确定当前分支".to_string()),
    }
}

struct Segment {
    path: PathBuf,
    boundary: Option<Boundary>,
    bytes: u64,
    paginated: bool,
}

pub(super) struct Plan {
    segments: Vec<Segment>,
    pub paginated: bool,
    pub signature: Value,
}

impl Plan {
    pub fn build(home: &Path, head: &Path, inventory: &mut Inventory) -> Result<Self, String> {
        let mut segments = Vec::new();
        let mut stamps = Vec::new();
        let mut visited = HashSet::new();
        let mut path = head.to_path_buf();
        let mut boundary: Option<Boundary> = None;
        let mut paginated = false;
        loop {
            if segments.len() >= 1024 {
                return Err("Codex 分页继承链过深".to_string());
            }
            let canonical = fs::canonicalize(&path)
                .map_err(|e| format!("缺少历史分段 {}: {e}", path.display()))?;
            if !visited.insert(canonical.clone()) {
                return Err("Codex 分页历史存在循环引用".to_string());
            }
            let metadata = fs::metadata(&path).map_err(|e| e.to_string())?;
            let info = header(&path)?;
            paginated |= info.paginated;
            let bytes = boundary
                .as_ref()
                .map(|b| b.end_byte_offset)
                .unwrap_or(metadata.len());
            if bytes > metadata.len() {
                return Err(format!("历史分段短于继承边界：{}", path.display()));
            }
            if boundary.is_some() && bytes > 0 {
                let mut file = File::open(&path).map_err(|e| e.to_string())?;
                file.seek(SeekFrom::Start(bytes - 1))
                    .map_err(|e| e.to_string())?;
                let mut byte = [0];
                file.read_exact(&mut byte).map_err(|e| e.to_string())?;
                if byte[0] != b'\n' {
                    return Err(format!(
                        "继承字节位置不在完整 JSONL 记录边界：{}",
                        path.display()
                    ));
                }
            }
            let modified = metadata
                .modified()
                .map_err(|e| e.to_string())?
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|e| e.to_string())?
                .as_nanos()
                .to_string();
            stamps.push(serde_json::json!({"path": canonical, "size": metadata.len(), "modified": modified, "boundary": boundary, "base": info.base}));
            let base = info.base;
            segments.push(Segment {
                path,
                boundary,
                bytes,
                paginated: info.paginated,
            });
            match base {
                Some(base) if base.end_byte_offset > 0 => {
                    path = inventory.source(home, &base, &visited)?;
                    boundary = Some(base);
                }
                Some(base) if base.end_ordinal_exclusive != 0 => {
                    return Err("空历史前缀的序号边界无效".to_string())
                }
                _ => break,
            }
        }
        segments.reverse();
        Ok(Self {
            segments,
            paginated,
            signature: Value::Array(stamps),
        })
    }

    pub fn visit(&self, mut consume: impl FnMut(Value, usize)) -> Result<(), String> {
        for (segment_index, segment) in self.segments.iter().enumerate() {
            let mut reader = BufReader::new(
                File::open(&segment.path)
                    .map_err(|e| e.to_string())?
                    .take(segment.bytes),
            );
            let mut line = Vec::new();
            let mut offset = 0;
            let mut last_ordinal = None;
            loop {
                line.clear();
                let length = reader
                    .read_until(b'\n', &mut line)
                    .map_err(|e| e.to_string())?;
                if length == 0 {
                    break;
                }
                offset += length as u64;
                if line.iter().all(u8::is_ascii_whitespace) {
                    continue;
                }
                let record: Value = match serde_json::from_slice(&line) {
                    Ok(record) => record,
                    // The active head may end in a partially written record. A frozen prefix may not.
                    Err(error)
                        if segment.boundary.is_none()
                            && !line.ends_with(b"\n")
                            && error.is_eof() =>
                    {
                        break
                    }
                    Err(error) if !segment.paginated && segment.boundary.is_none() => {
                        let _ = error;
                        continue; // retain tolerance for older standalone logs
                    }
                    Err(error) => {
                        return Err(format!(
                            "会话分段记录损坏 {}: {error}",
                            segment.path.display()
                        ))
                    }
                };
                let ordinal = record.get("ordinal").and_then(Value::as_u64);
                if let Some(boundary) = &segment.boundary {
                    let ordinal = ordinal.ok_or("继承分段缺少 ordinal，无法校验历史边界")?;
                    if ordinal >= boundary.end_ordinal_exclusive {
                        return Err(format!(
                            "字节边界与 ordinal 边界不一致：{}",
                            segment.path.display()
                        ));
                    }
                    last_ordinal = Some(ordinal);
                }
                consume(record, segment_index);
            }
            if offset != segment.bytes {
                return Err(format!(
                    "读取过程中历史文件被截断：{}",
                    segment.path.display()
                ));
            }
            if let Some(boundary) = &segment.boundary {
                if last_ordinal.and_then(|n| n.checked_add(1))
                    != Some(boundary.end_ordinal_exclusive)
                {
                    return Err(format!(
                        "继承分段未到达声明的 ordinal 边界：{}",
                        segment.path.display()
                    ));
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quarantine_rejects_both_inherited_heads_and_referenced_sources() {
        let root = std::env::temp_dir().join(format!(
            "sessiondock-dependency-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        fs::create_dir_all(root.join("sessions")).unwrap();
        let _cleanup = Cleanup(root.clone());
        let base = root.join("sessions/rollout-base.jsonl");
        fs::write(&base, "{\"type\":\"session_meta\",\"payload\":{\"id\":\"main\",\"history_mode\":\"paginated\"}}\n").unwrap();
        ensure_no_known_dependencies(&root, &base).unwrap();
        let head = root.join("sessions/rollout-head.jsonl");
        fs::write(&head, serde_json::json!({"type":"session_meta","payload":{"id":"main","history_mode":"paginated",
            "history_base":{"thread_id":"base","end_ordinal_exclusive":1,"end_byte_offset":100}}}).to_string()).unwrap();
        assert!(ensure_no_known_dependencies(&root, &head)
            .unwrap_err()
            .contains("分段继承"));
        assert!(ensure_no_known_dependencies(&root, &base)
            .unwrap_err()
            .contains("其他分段引用"));
        assert!(head.exists() && base.exists());
    }
}

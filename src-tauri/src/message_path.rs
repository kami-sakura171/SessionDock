use std::fs;
use std::path::{Component, Path, PathBuf};

fn validate(path: &Path) -> Result<(), String> {
    let value = path.to_str().ok_or("路径编码无效")?;
    let bytes = value.as_bytes();
    let drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\');
    if value.is_empty()
        || value.chars().any(char::is_control)
        || value.starts_with('\\')
        || value.starts_with("//")
        || value.starts_with("/\\")
        || value[if drive { 2 } else { 0 }..].contains(':')
        || drive && !cfg!(windows)
        || path.has_root() && !path.is_absolute()
    {
        return Err("仅支持本机路径，无法打开网络、设备或其他系统的路径".into());
    }
    Ok(())
}

fn existing(path: &Path) -> Result<PathBuf, String> {
    validate(path)?;
    let canonical = fs::canonicalize(path)
        .map_err(|e| format!("路径不存在或无法访问：{} ({e})", path.display()))?;
    // Windows canonicalize 添加的本机盘符前缀不适用于部分系统文件关联。
    #[cfg(windows)]
    let canonical = {
        let raw = canonical.to_str().ok_or("路径编码无效")?;
        if raw.starts_with(r"\\?\UNC\") || raw.ends_with(['.', ' ']) {
            return Err("不支持此路径".into());
        }
        PathBuf::from(raw.strip_prefix(r"\\?\").unwrap_or(raw))
    };
    validate(&canonical)?;
    if !canonical.is_absolute() {
        return Err("无法解析本机路径".into());
    }
    Ok(canonical)
}

/// 返回规范化路径和是否仅定位文件。相对路径不得通过 .. 或符号链接逃出会话目录。
pub fn resolve(path: &Path, cwd: Option<&Path>) -> Result<(PathBuf, bool), String> {
    validate(path)?;
    let target = if path.is_absolute() {
        existing(path)?
    } else {
        let base = cwd
            .filter(|p| p.is_absolute())
            .ok_or("相对路径需要会话工作目录")?;
        let base = existing(base)?;
        if !base.is_dir() || path.components().any(|c| c == Component::ParentDir) {
            return Err("相对路径必须位于会话工作目录内".into());
        }
        let target = existing(&base.join(path))?;
        if !target.starts_with(&base) {
            return Err("链接指向会话工作目录之外".into());
        }
        target
    };
    let meta = fs::metadata(&target).map_err(|e| format!("无法读取文件信息：{e}"))?;
    if meta.is_dir() {
        return Ok((target, false));
    }
    if !meta.is_file() {
        return Err("不支持特殊文件".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 != 0 {
            return Ok((target, true));
        }
    }
    let ext = target
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let open = matches!(
        ext.as_str(),
        "txt"
            | "md"
            | "log"
            | "json"
            | "toml"
            | "yaml"
            | "yml"
            | "css"
            | "rs"
            | "c"
            | "h"
            | "cpp"
            | "hpp"
            | "go"
            | "java"
            | "tsx"
            | "pdf"
            | "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "webp"
            | "bmp"
    );
    Ok((target, !open))
}

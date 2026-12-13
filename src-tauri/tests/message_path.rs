#[path = "../src/message_path.rs"]
mod message_path;

use message_path::resolve;
use std::path::Path;

#[test]
fn local_documents_and_directories() {
    let cwd = std::env::current_dir().unwrap();
    let (resolved, reveal) = resolve(Path::new("."), Some(&cwd)).unwrap();
    assert!(resolved.is_dir() && !reveal);
    let path = Path::new(file!());
    let (_, reveal) = resolve(path, Some(&cwd)).unwrap();
    assert!(!reveal);
}

#[test]
fn rejects_unsafe_or_missing_paths() {
    let cwd = std::env::current_dir().unwrap();
    for bad in [
        "",
        "../outside",
        "missing-no-such-file.txt",
        "//server/share",
        r"\\server\share",
        r"\\?\C:\x",
        "x.txt:stream",
        "C:relative",
        "https://example.com",
    ] {
        assert!(resolve(Path::new(bad), Some(&cwd)).is_err(), "{bad}");
    }
    assert!(resolve(Path::new("."), None).is_err());
    assert!(resolve(Path::new("."), Some(Path::new("relative"))).is_err());
}

#[test]
fn only_reveal_scripts_shortcuts_and_unknown_files() {
    let base = std::env::temp_dir().join(format!("sessiondock-links-{}", std::process::id()));
    std::fs::create_dir(&base).unwrap();
    for ext in [
        "EXE", "bat", "cmd", "ps1", "js", "py", "lnk", "url", "msi", "html", "unknown", "PNG",
        "txt",
    ] {
        let path = base.join(format!("中文 test.{ext}"));
        std::fs::write(&path, "").unwrap();
        let (_, reveal) = resolve(&path, None).unwrap();
        assert_eq!(reveal, !matches!(ext, "PNG" | "txt"), "{ext}");
        std::fs::remove_file(path).unwrap();
    }
    std::fs::remove_dir(base).unwrap();
}

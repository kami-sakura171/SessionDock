//! 更新网络与下载校验，不依赖窗口、安装器或 Tauri 生命周期。
use sha2::{Digest, Sha256};
use std::io::Read;
use std::time::{Duration, Instant};

const ALLOWED_GITHUB_PREFIXES: &[&str] = &[
    "https://github.com/kami-sakura171/SessionDock/",
    "https://objects.githubusercontent.com/",
    "https://release-assets.githubusercontent.com/",
];

pub fn apply_mirror(raw_url: &str, mirror: Option<&str>) -> String {
    let Some(m) = mirror.map(str::trim).filter(|s| !s.is_empty()) else {
        return raw_url.to_string();
    };
    if m.ends_with('/') || m.ends_with('=') {
        format!("{m}{raw_url}")
    } else {
        format!("{m}/{raw_url}")
    }
}

pub(crate) fn validate_mirror(mirror: Option<&str>) -> Result<(), String> {
    if let Some(prefix) = mirror.map(str::trim).filter(|s| !s.is_empty()) {
        let parsed = reqwest::Url::parse(prefix).map_err(|_| "镜像前缀不是有效的网址")?;
        if !matches!(parsed.scheme(), "http" | "https")
            || parsed.host_str().is_none()
            || !parsed.username().is_empty()
            || parsed.password().is_some()
            || parsed.fragment().is_some()
        {
            return Err("镜像前缀须为 HTTP/HTTPS 网址，且不能包含账号、密码或 # 片段".to_string());
        }
    }
    Ok(())
}

pub(crate) fn resolve_download_url(url: &str, mirror: Option<&str>) -> Result<String, String> {
    validate_mirror(mirror)?;
    let is_official = |raw: &str| {
        ALLOWED_GITHUB_PREFIXES
            .iter()
            .any(|prefix| raw.starts_with(prefix))
    };
    // 新接口始终传官方地址；兼容旧界面已经拼好当前镜像的地址，且不重复加前缀。
    let raw = if is_official(url) {
        url
    } else if let Some(prefix) = mirror.map(str::trim).filter(|s| !s.is_empty()) {
        let normalized = if prefix.ends_with('/') || prefix.ends_with('=') {
            prefix.to_string()
        } else {
            format!("{prefix}/")
        };
        url.strip_prefix(&normalized)
            .filter(|raw| is_official(raw))
            .ok_or("仅允许从 SessionDock 官方 GitHub Releases 下载更新")?
    } else {
        return Err("仅允许从 SessionDock 官方 GitHub Releases 下载更新".to_string());
    };
    reqwest::Url::parse(raw).map_err(|_| "更新下载地址无效")?;
    Ok(apply_mirror(raw, mirror))
}

pub(crate) fn describe_network_error(error: reqwest::Error) -> String {
    use std::error::Error;
    let timed_out = error.is_timeout();
    let connect = error.is_connect();
    let redirect = error.is_redirect();
    // GitHub 重定向带有临时签名参数；不把 URL/代理凭证写入诊断信息。
    let error = error.without_url();
    let mut details = vec![error.to_string()];
    let mut source = error.source();
    while let Some(cause) = source {
        let text = cause.to_string();
        if !details.contains(&text) {
            details.push(text);
        }
        source = cause.source();
        if details.len() >= 8 {
            break;
        }
    }
    let detail = details.join(" → ");
    let lower = detail.to_ascii_lowercase();
    let hint = if timed_out {
        "连接或下载超时，请检查网络、系统代理，或配置镜像后重试"
    } else if ["certificate", "tls", "ssl", "证书"]
        .iter()
        .any(|key| lower.contains(key))
    {
        "安全连接失败，请检查系统时间、证书或网络代理"
    } else if redirect {
        "下载重定向失败，可尝试镜像或通过浏览器下载"
    } else if connect {
        "无法连接下载服务器，请检查网络、系统代理，或配置镜像后重试"
    } else {
        "网络请求失败，可重试、配置镜像或通过浏览器下载"
    };
    format!("{hint}。详情：{detail}")
}

pub(crate) fn build_client(timeout_secs: u64) -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(timeout_secs))
        .connect_timeout(Duration::from_secs(8))
        .user_agent(format!("SessionDock/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| format!("初始化网络客户端失败：{e}"))
}

struct DownloadFailure {
    message: String,
    retryable: bool,
}

const MAX_UPDATE_BYTES: u64 = 256 * 1024 * 1024;

fn download_once(
    client: &reqwest::blocking::Client,
    url: &str,
    progress: &mut impl FnMut(u64, Option<u64>),
) -> Result<Vec<u8>, DownloadFailure> {
    progress(0, None);
    let mut response = client.get(url).send().map_err(|error| {
        let retryable = error.is_connect() || error.is_timeout();
        DownloadFailure {
            message: describe_network_error(error),
            retryable,
        }
    })?;
    let status = response.status();
    if !status.is_success() {
        return Err(DownloadFailure {
            message: format!(
                "下载服务器返回 HTTP {status}{}",
                if status.as_u16() == 404 {
                    "，安装包可能已被移除，请重新检查版本"
                } else {
                    ""
                }
            ),
            retryable: status.is_server_error() || matches!(status.as_u16(), 408 | 429),
        });
    }
    let total = response.content_length();
    if total.is_some_and(|size| size > MAX_UPDATE_BYTES) {
        return Err(DownloadFailure {
            message: "更新包超出允许的大小，请通过官方发布页确认下载文件".to_string(),
            retryable: false,
        });
    }
    let mut output =
        Vec::with_capacity(total.unwrap_or(6 * 1024 * 1024).min(8 * 1024 * 1024) as usize);
    let mut buffer = [0u8; 64 * 1024];
    let mut downloaded = 0u64;
    let mut last_emit = Instant::now();
    progress(0, total);
    loop {
        let length = response
            .read(&mut buffer)
            .map_err(|error| DownloadFailure {
                message: format!("下载连接中断，未应用更新：{error}"),
                retryable: true,
            })?;
        if length == 0 {
            break;
        }
        downloaded += length as u64;
        if downloaded > MAX_UPDATE_BYTES {
            return Err(DownloadFailure {
                message: "更新包超出允许的大小".to_string(),
                retryable: false,
            });
        }
        output.extend_from_slice(&buffer[..length]);
        if last_emit.elapsed() >= Duration::from_millis(80) {
            progress(downloaded, total);
            last_emit = Instant::now();
        }
    }
    if total.is_some_and(|expected| expected != downloaded) {
        return Err(DownloadFailure {
            message: "更新包下载不完整，未应用更新".to_string(),
            retryable: true,
        });
    }
    progress(downloaded, total);
    Ok(output)
}

pub(crate) fn download_bytes(
    client: &reqwest::blocking::Client,
    url: &str,
    retry_delays: &[Duration],
    mut progress: impl FnMut(u64, Option<u64>),
) -> Result<Vec<u8>, String> {
    for attempt in 0..=retry_delays.len() {
        match download_once(client, url, &mut progress) {
            Ok(bytes) => return Ok(bytes),
            Err(failure) => {
                if failure.retryable && attempt < retry_delays.len() {
                    std::thread::sleep(retry_delays[attempt]);
                } else {
                    return Err(format!(
                        "下载更新失败：{}{}",
                        failure.message,
                        if attempt > 0 {
                            format!("（已尝试 {} 次）", attempt + 1)
                        } else {
                            String::new()
                        }
                    ));
                }
            }
        }
    }
    unreachable!()
}

pub(crate) fn verify_download(bytes: &[u8], expected_sha256: Option<&str>) -> Result<(), String> {
    if !bytes.starts_with(b"MZ") {
        return Err(
            "下载内容不是 Windows 安装包，可能是镜像返回的网页；请更换下载线路或通过浏览器下载"
                .to_string(),
        );
    }
    if let Some(expected) = expected_sha256.map(str::trim).filter(|s| !s.is_empty()) {
        if expected.len() != 64 || !expected.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err("版本信息中的 SHA-256 格式无效，请重新检查更新".to_string());
        }
        let actual = format!("{:x}", Sha256::digest(bytes));
        if !actual.eq_ignore_ascii_case(expected) {
            return Err(format!(
                "文件 SHA-256 校验失败，已中止更新（预期 {expected}，实际 {actual}）"
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn production_client_initializes_with_system_proxy_support() {
        build_client(15).unwrap();
    }
    const OFFICIAL_DOWNLOAD: &str = "https://github.com/kami-sakura171/SessionDock/releases/download/v0.2.11/SessionDock-Setup-0.2.11.exe";

    #[test]
    fn download_applies_current_mirror_with_or_without_trailing_separator() {
        assert_eq!(
            resolve_download_url(OFFICIAL_DOWNLOAD, None).unwrap(),
            OFFICIAL_DOWNLOAD
        );
        for mirror in [
            "https://mirror.example",
            "https://mirror.example/",
            "https://mirror.example/?url=",
        ] {
            let wrapped = apply_mirror(OFFICIAL_DOWNLOAD, Some(mirror));
            assert_eq!(
                resolve_download_url(OFFICIAL_DOWNLOAD, Some(mirror)).unwrap(),
                wrapped
            );
            assert_eq!(
                resolve_download_url(&wrapped, Some(mirror)).unwrap(),
                wrapped
            );
        }
    }

    #[test]
    fn download_rejects_unrelated_origins_and_invalid_mirror_settings() {
        for url in [
            "https://example.com/setup.exe",
            "https://github.com.evil.example/setup.exe",
            "http://github.com/kami-sakura171/SessionDock/setup.exe",
        ] {
            assert!(resolve_download_url(url, None).is_err());
        }
        for mirror in [
            "not a url",
            "file:///tmp/",
            "https://user:password@mirror.example/",
            "https://mirror.example/#fragment",
        ] {
            assert!(resolve_download_url(OFFICIAL_DOWNLOAD, Some(mirror)).is_err());
        }
    }

    fn mock_server(responses: Vec<String>) -> (String, std::thread::JoinHandle<usize>) {
        use std::io::Write;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/update.exe", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let worker = std::thread::spawn(move || {
            let mut count = 0;
            for response in responses {
                let deadline = Instant::now() + Duration::from_secs(5);
                let mut connection = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(error)
                            if error.kind() == std::io::ErrorKind::WouldBlock
                                && Instant::now() < deadline =>
                        {
                            std::thread::sleep(Duration::from_millis(2))
                        }
                        other => panic!("mock server did not receive expected request: {other:?}"),
                    }
                };
                connection.set_nonblocking(false).unwrap();
                connection
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    connection.read_exact(&mut byte).unwrap();
                    request.push(byte[0]);
                    assert!(request.len() < 16 * 1024);
                }
                connection.write_all(response.as_bytes()).unwrap();
                count += 1;
            }
            count
        });
        (url, worker)
    }

    fn response(status: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    fn local_client() -> reqwest::blocking::Client {
        reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(2))
            .build()
            .unwrap()
    }

    #[test]
    fn transient_server_errors_retry_and_download_complete_bytes() {
        let (url, worker) = mock_server(vec![
            response("503 Unavailable", ""),
            response("502 Bad Gateway", ""),
            response("200 OK", "MZcomplete"),
        ]);
        let mut resets = 0;
        let bytes = download_bytes(
            &local_client(),
            &url,
            &[Duration::ZERO, Duration::ZERO],
            |downloaded, total| {
                if downloaded == 0 && total.is_none() {
                    resets += 1;
                }
            },
        )
        .unwrap();
        assert_eq!(bytes, b"MZcomplete");
        assert_eq!(worker.join().unwrap(), 3);
        assert_eq!(resets, 3);
    }

    #[test]
    fn retry_exhaustion_reports_attempt_count() {
        let (url, worker) = mock_server(vec![
            response("503 Unavailable", ""),
            response("503 Unavailable", ""),
            response("503 Unavailable", ""),
        ]);
        let message = download_bytes(
            &local_client(),
            &url,
            &[Duration::ZERO, Duration::ZERO],
            |_, _| {},
        )
        .unwrap_err();
        assert!(message.contains("503") && message.contains("已尝试 3 次"));
        assert_eq!(worker.join().unwrap(), 3);
    }

    #[test]
    fn interrupted_body_restarts_without_appending_partial_bytes() {
        let broken = "HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\nMZpartial"
            .to_string();
        let (url, worker) = mock_server(vec![broken, response("200 OK", "MZcomplete")]);
        let bytes = download_bytes(&local_client(), &url, &[Duration::ZERO], |_, _| {}).unwrap();
        assert_eq!(bytes, b"MZcomplete");
        assert_eq!(worker.join().unwrap(), 2);
    }

    #[test]
    fn missing_assets_fail_without_retrying_and_name_the_http_status() {
        let (url, worker) = mock_server(vec![response("404 Not Found", "missing")]);
        let error = download_bytes(
            &local_client(),
            &url,
            &[Duration::ZERO, Duration::ZERO],
            |_, _| {},
        )
        .unwrap_err();
        assert!(error.contains("404") && error.contains("重新检查版本"));
        assert_eq!(worker.join().unwrap(), 1);
    }

    #[test]
    fn excessive_content_length_is_rejected_before_allocation() {
        let (url, worker) = mock_server(vec![format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            MAX_UPDATE_BYTES + 1
        )]);
        assert!(download_bytes(&local_client(), &url, &[], |_, _| {})
            .unwrap_err()
            .contains("超出允许"));
        assert_eq!(worker.join().unwrap(), 1);
    }

    #[test]
    fn connection_errors_include_actionable_diagnostics() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        drop(listener);
        let error = local_client().get(url).send().unwrap_err();
        let message = describe_network_error(error);
        assert!(message.contains("系统代理") && message.contains("详情"));
    }

    #[test]
    fn html_and_checksum_mismatches_are_never_applied() {
        assert!(verify_download(b"<html>proxy error</html>", None)
            .unwrap_err()
            .contains("网页"));
        let bytes = b"MZcomplete";
        let checksum = format!("{:x}", Sha256::digest(bytes));
        verify_download(bytes, Some(&checksum.to_uppercase())).unwrap();
        assert!(verify_download(bytes, Some(&"0".repeat(64)))
            .unwrap_err()
            .contains("SHA-256 校验失败"));
        assert!(verify_download(bytes, Some("invalid"))
            .unwrap_err()
            .contains("格式无效"));
    }
}

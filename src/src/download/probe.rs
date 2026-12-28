//! 下载前探测：用 `Range: bytes=0-0` 的 GET 拿最终 URL、总大小、是否支持 Range、文件名。
//! 失败时给出状态码，供上层判断是否需要刷新直链（403/401/410）或需要登录。

use crate::net::{Http, Request};
use crate::util::{filename_from_disposition, percent_decode, sanitize_filename};

#[derive(Debug, Clone)]
pub struct Probe {
    pub final_url: String,
    pub total: u64,
    pub range: bool,
    pub file_name: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ProbeError {
    pub kind: &'static str,
    pub status: Option<u16>,
    pub message: String,
}

impl ProbeError {
    fn net(kind: &'static str, message: impl Into<String>) -> Self {
        Self { kind, status: None, message: message.into() }
    }
    fn http(status: u16, message: impl Into<String>) -> Self {
        Self { kind: "http", status: Some(status), message: message.into() }
    }
    /// 直链可能已过期，需要重新解析。
    pub fn needs_refresh(&self) -> bool {
        matches!(self.status, Some(401) | Some(403) | Some(404) | Some(410) | Some(451))
            || self.kind == "blocked"
    }
}

impl std::fmt::Display for ProbeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.status {
            Some(s) => write!(f, "{} (HTTP {})", self.message, s),
            None => write!(f, "{}", self.message),
        }
    }
}

pub fn parse_content_range_total(v: &str) -> Option<u64> {
    let total = v.rsplit('/').next()?.trim();
    if total == "*" {
        None
    } else {
        total.parse::<u64>().ok()
    }
}

pub fn parse_content_range_start(v: &str) -> Option<u64> {
    // bytes 100-199/1234
    let rest = v.trim().strip_prefix("bytes")?.trim();
    let a = rest.split('-').next()?.trim();
    a.parse::<u64>().ok()
}

pub fn filename_from_url(url: &str) -> Option<String> {
    let no_scheme = url.split("://").nth(1)?;
    let path = no_scheme.split('/').skip(1).collect::<Vec<_>>().join("/");
    let path = path.split('?').next().unwrap_or(&path);
    let last = path.rsplit('/').next()?;
    if last.is_empty() {
        return None;
    }
    let decoded = percent_decode(last)
        .map(|d| String::from_utf8_lossy(&d).to_string())
        .unwrap_or_else(|| last.to_string());
    let name = sanitize_filename(&decoded);
    if name.is_empty() {
        None
    } else {
        Some(name)
    }
}

/// 探测直链。`timeout_ms` 为读超时（探测只需响应头）。
pub fn probe(http: &Http, url: &str, headers: &[(String, String)], timeout_ms: u64) -> Result<Probe, ProbeError> {
    let mut req = Request::get(url)
        .no_gzip()
        .header("Range", "bytes=0-0")
        .timeout_ms(timeout_ms.max(10_000));
    for (k, v) in headers {
        if k.eq_ignore_ascii_case("range") {
            continue;
        }
        req = req.header(k, v);
    }
    let resp = http.open(req).map_err(|e| {
        ProbeError::net(if e.is_timeout() { "timeout" } else { "network" }, format!("探测直链失败：{}", e))
    })?;
    let status = resp.status;
    let final_url = resp.url.clone();
    let mut file_name = resp.header("content-disposition").and_then(filename_from_disposition);
    let headers_ref = &resp.headers;
    match status {
        206 => {
            let cr = headers_ref.get("content-range").unwrap_or("");
            let total = parse_content_range_total(cr).unwrap_or(0);
            let range = total > 0;
            if file_name.is_none() {
                file_name = filename_from_url(&final_url);
            }
            Ok(Probe { final_url, total, range, file_name })
        }
        200 => {
            let total = headers_ref
                .get("content-length")
                .and_then(|v| v.trim().parse::<u64>().ok())
                .unwrap_or(0);
            // 明确分段传输且无 Content-Length：大小未知
            if file_name.is_none() {
                file_name = filename_from_url(&final_url);
            }
            Ok(Probe { final_url, total, range: false, file_name })
        }
        416 => {
            // 空文件或 Range 不满足：当作大小 0
            Ok(Probe { final_url: final_url.clone(), total: 0, range: true, file_name: file_name.or_else(|| filename_from_url(&final_url)) })
        }
        s if (300..400).contains(&s) => Err(ProbeError::http(s, "直链返回重定向但未跟随")),
        s => {
            let mut stream = resp;
            let preview = stream.text_preview(200).replace(['\n', '\r'], " ");
            let msg = if preview.trim().is_empty() {
                format!("直链返回 HTTP {}", s)
            } else {
                format!("直链返回 HTTP {}：{}", s, preview.chars().take(120).collect::<String>())
            };
            Err(ProbeError::http(s, msg))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cr_parse() {
        assert_eq!(parse_content_range_total("bytes 0-0/392492432"), Some(392492432));
        assert_eq!(parse_content_range_total("bytes 0-0/*"), None);
        assert_eq!(parse_content_range_start("bytes 100-199/1234"), Some(100));
    }

    #[test]
    fn name_from_url() {
        assert_eq!(filename_from_url("https://x.com/a/b/test%20file.zip?x=1").as_deref(), Some("test file.zip"));
        assert_eq!(filename_from_url("https://x.com/"), None);
    }
}

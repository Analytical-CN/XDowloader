//! 网络层：纯 Rust TLS（rustls + ring + webpki-roots）上的 HTTP/1.1 客户端。
//! 不依赖系统 OpenSSL / curl，Android / Linux / Windows 行为一致；支持 gzip/deflate、
//! 重定向、CookieJar、chunked 与 Range 流式读取（下载引擎直接消费 ResponseStream）。

pub mod cookie;
pub mod http;

pub use cookie::{Cookie, CookieJar};
pub use http::{with_query, with_raw_query, Headers, Http, Request, Response, ResponseStream};

use std::fmt;

/// 网络错误：`kind` 为稳定分类码（供上层做重试 / 重新解析判断），`message` 给人看。
#[derive(Debug, Clone)]
pub struct HttpError {
    pub kind: &'static str,
    pub message: String,
    pub status: Option<u16>,
}

impl HttpError {
    pub fn new(kind: &'static str, message: impl Into<String>) -> Self {
        Self { kind, message: message.into(), status: None }
    }
    pub fn status(code: u16, message: impl Into<String>) -> Self {
        Self { kind: "http_status", message: message.into(), status: Some(code) }
    }
    pub fn is_timeout(&self) -> bool {
        self.kind == "timeout"
    }
    /// 是否属于「网络层临时故障」——下载引擎可退避重试的类型。
    pub fn is_transient(&self) -> bool {
        matches!(self.kind, "timeout" | "io" | "connect" | "closed" | "dns")
    }
}

impl fmt::Display for HttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.status {
            Some(s) => write!(f, "{} (http {})", self.message, s),
            None => write!(f, "{}", self.message),
        }
    }
}

impl std::error::Error for HttpError {}

impl From<std::io::Error> for HttpError {
    fn from(e: std::io::Error) -> Self {
        let kind = match e.kind() {
            std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted => "timeout",
            std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::ConnectionReset => "connect",
            std::io::ErrorKind::UnexpectedEof => "closed",
            _ => {
                // 部分平台/路径下 EAGAIN(11)/EWOULDBLOCK(35) 未被归类为 WouldBlock
                if matches!(e.raw_os_error(), Some(11) | Some(35)) { "timeout" } else { "io" }
            }
        };
        HttpError::new(kind, e.to_string())
    }
}

pub type HttpResult<T> = Result<T, HttpError>;

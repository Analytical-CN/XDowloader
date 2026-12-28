//! HTTP/1.1 客户端实现。每次请求一条短连接（`Connection: close`），
//! 下载引擎的每个并发分片各自持有自己的连接，互不阻塞。

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::time::Duration;

use flate2::read::{GzDecoder, ZlibDecoder};
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use url::Url;

use super::{CookieJar, HttpError, HttpResult};
use crate::util::url_encode;

pub const UA_CHROME: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

/* ------------------------------------------------------------------ */
/* Headers                                                             */
/* ------------------------------------------------------------------ */

#[derive(Clone, Debug, Default)]
pub struct Headers {
    items: Vec<(String, String)>,
}

impl Headers {
    pub fn get(&self, name: &str) -> Option<&str> {
        self.items
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn get_all(&self, name: &str) -> Vec<&str> {
        self.items
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
            .collect()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.items.iter().map(|(k, v)| (k.as_str(), v.as_str()))
    }

    fn push(&mut self, k: String, v: String) {
        self.items.push((k, v));
    }

}

/* ------------------------------------------------------------------ */
/* Request / Response                                                  */
/* ------------------------------------------------------------------ */

#[derive(Clone, Debug)]
pub struct Request {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    pub follow: bool,
    pub gzip: bool,
    pub max_redirects: u8,
    pub connect_timeout_ms: u64,
    pub read_timeout_ms: u64,
    /// 不随请求自动附带的 Jar Cookie 名（如百度访客阶段要屏蔽 BDUSS/STOKEN）
    pub skip_jar_names: Vec<String>,
    /// 网络层瞬时错误（超时/连接被重置/对端空闲断开等）的额外重试次数
    pub retries: u8,
}

impl Request {
    pub fn new(method: &str, url: impl Into<String>) -> Self {
        Self {
            method: method.to_string(),
            url: url.into(),
            headers: Vec::new(),
            body: None,
            follow: true,
            gzip: true,
            max_redirects: 8,
            connect_timeout_ms: 15_000,
            read_timeout_ms: 30_000,
            skip_jar_names: Vec::new(),
            retries: 2,
        }
    }
    pub fn get(url: impl Into<String>) -> Self {
        Self::new("GET", url)
    }
    pub fn head(url: impl Into<String>) -> Self {
        Self::new("HEAD", url)
    }
    pub fn post(url: impl Into<String>) -> Self {
        Self::new("POST", url)
    }
    pub fn header(mut self, k: impl Into<String>, v: impl Into<String>) -> Self {
        self.headers.push((k.into(), v.into()));
        self
    }
    pub fn ua(mut self, ua: &str) -> Self {
        self.headers.push(("User-Agent".into(), ua.into()));
        self
    }
    pub fn referer(mut self, r: &str) -> Self {
        self.headers.push(("Referer".into(), r.into()));
        self
    }
    pub fn origin(mut self, o: &str) -> Self {
        self.headers.push(("Origin".into(), o.into()));
        self
    }
    pub fn body(mut self, b: impl Into<Vec<u8>>) -> Self {
        self.body = Some(b.into());
        self
    }
    pub fn json<T: serde::Serialize>(mut self, v: &T) -> Self {
        match serde_json::to_vec(v) {
            Ok(b) => {
                self.headers.push(("Content-Type".into(), "application/json".into()));
                self.body = Some(b);
            }
            Err(_) => self.body = Some(b"{}".to_vec()),
        }
        self
    }
    pub fn form(mut self, pairs: &[(&str, &str)]) -> Self {
        self.headers.push(("Content-Type".into(), "application/x-www-form-urlencoded".into()));
        self.body = Some(crate::util::url_encode_pairs(pairs).into_bytes());
        self
    }
    /// 网络层瞬时错误的额外重试次数（默认 2，即最多尝试 3 次）。
    pub fn retries(mut self, n: u8) -> Self {
        self.retries = n;
        self
    }
    /// 指定本次请求不自动携带这些 Jar Cookie（例如访客态请求屏蔽登录 Cookie）。
    pub fn skip_jar_cookies(mut self, names: &[&str]) -> Self {
        for n in names {
            self.skip_jar_names.push(n.to_string());
        }
        self
    }
    pub fn no_redirect(mut self) -> Self {
        self.follow = false;
        self
    }
    pub fn no_gzip(mut self) -> Self {
        self.gzip = false;
        self
    }
    pub fn timeout_ms(mut self, ms: u64) -> Self {
        self.read_timeout_ms = ms;
        self
    }
    pub fn connect_timeout_ms(mut self, ms: u64) -> Self {
        self.connect_timeout_ms = ms;
        self
    }
    fn has_header(&self, name: &str) -> bool {
        self.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case(name))
    }
}

#[derive(Clone, Debug)]
pub struct Response {
    pub status: u16,
    pub url: String,
    pub headers: Headers,
    pub body: Vec<u8>,
}

impl Response {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }
    pub fn json(&self) -> HttpResult<serde_json::Value> {
        serde_json::from_slice(&self.body)
            .map_err(|e| HttpError::new("bad_json", format!("响应不是合法 JSON: {} ({})", e, self.text().chars().take(160).collect::<String>())))
    }
    pub fn is_ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name)
    }
}

/// 流式响应：头已解析完，body 按需读取（下载引擎分片读，不整包进内存）。
pub struct ResponseStream {
    pub status: u16,
    pub url: String,
    pub headers: Headers,
    reader: Box<dyn Read + Send>,
}

impl ResponseStream {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name)
    }
    pub fn content_length(&self) -> Option<u64> {
        self.headers.get("content-length").and_then(|v| v.trim().parse::<u64>().ok())
    }
    /// 读一小段（用于错误页诊断），最多 n 字节。
    pub fn read_up_to(&mut self, n: usize) -> Vec<u8> {
        let mut buf = vec![0u8; n];
        let mut got = 0;
        while got < n {
            match self.reader.read(&mut buf[got..]) {
                Ok(0) => break,
                Ok(k) => got += k,
                Err(_) => break,
            }
        }
        buf.truncate(got);
        buf
    }
    pub fn text_preview(&mut self, n: usize) -> String {
        String::from_utf8_lossy(&self.read_up_to(n)).to_string()
    }
}

impl Read for ResponseStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.reader.read(buf)
    }
}

/* ------------------------------------------------------------------ */
/* Connection                                                          */
/* ------------------------------------------------------------------ */

enum Conn {
    Plain(TcpStream),
    Tls(Box<StreamOwned<ClientConnection, TcpStream>>),
}

impl Read for Conn {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Conn::Plain(s) => s.read(buf),
            Conn::Tls(s) => s.read(buf),
        }
    }
}

impl Write for Conn {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            Conn::Plain(s) => s.write(buf),
            Conn::Tls(s) => s.write(buf),
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Conn::Plain(s) => s.flush(),
            Conn::Tls(s) => s.flush(),
        }
    }
}

fn tls_config() -> Arc<ClientConfig> {
    use std::sync::OnceLock;
    static CFG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    CFG.get_or_init(|| {
        let roots = RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let cfg = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("rustls 默认协议版本")
            .with_root_certificates(roots)
            .with_no_client_auth();
        Arc::new(cfg)
    })
    .clone()
}

fn connect_tcp(host: &str, port: u16, connect_timeout: Duration, read_timeout: Duration) -> HttpResult<TcpStream> {
    let addrs: Vec<SocketAddr> = (host, port)
        .to_socket_addrs()
        .map_err(|e| HttpError::new("dns", format!("域名解析失败 {}: {}", host, e)))?
        .collect();
    if addrs.is_empty() {
        return Err(HttpError::new("dns", format!("域名无可用地址: {}", host)));
    }
    let mut last: Option<std::io::Error> = None;
    for a in addrs {
        match TcpStream::connect_timeout(&a, connect_timeout) {
            Ok(s) => {
                let _ = s.set_nodelay(true);
                let _ = s.set_read_timeout(Some(read_timeout));
                let _ = s.set_write_timeout(Some(connect_timeout.max(Duration::from_secs(10))));
                return Ok(s);
            }
            Err(e) => last = Some(e),
        }
    }
    let e = last.unwrap_or_else(|| std::io::Error::new(std::io::ErrorKind::Other, "connect failed"));
    let kind = if e.kind() == std::io::ErrorKind::TimedOut { "timeout" } else { "connect" };
    Err(HttpError::new(kind, format!("连接 {}:{} 失败: {}", host, port, e)))
}

fn open_conn(host: &str, port: u16, https: bool, connect_timeout: Duration, read_timeout: Duration) -> HttpResult<Conn> {
    let tcp = connect_tcp(host, port, connect_timeout, read_timeout)?;
    if !https {
        return Ok(Conn::Plain(tcp));
    }
    let name = ServerName::try_from(host.to_string())
        .map_err(|_| HttpError::new("tls", format!("非法 TLS 主机名: {}", host)))?;
    let conn = ClientConnection::new(tls_config(), name)
        .map_err(|e| HttpError::new("tls", format!("TLS 初始化失败: {}", e)))?;
    Ok(Conn::Tls(Box::new(StreamOwned::new(conn, tcp))))
}

/* ------------------------------------------------------------------ */
/* Body readers                                                        */
/* ------------------------------------------------------------------ */

enum BodyKind {
    Empty,
    Length(u64),
    Chunked { remaining: u64, done: bool, need_crlf: bool },
    Eof,
}

struct BodyReader {
    src: BufReader<Conn>,
    kind: BodyKind,
}

impl Read for BodyReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        match &mut self.kind {
            BodyKind::Empty => Ok(0),
            BodyKind::Eof => self.src.read(buf),
            BodyKind::Length(rem) => {
                if *rem == 0 {
                    return Ok(0);
                }
                let want = (*rem).min(buf.len() as u64) as usize;
                let n = self.src.read(&mut buf[..want])?;
                if n == 0 {
                    return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "响应体提前结束"));
                }
                *rem -= n as u64;
                Ok(n)
            }
            BodyKind::Chunked { remaining, done, need_crlf } => {
                loop {
                    if *done {
                        return Ok(0);
                    }
                    if *remaining == 0 {
                        if *need_crlf {
                            let line = read_line_bytes(&mut self.src)?;
                            if !line.is_empty() && !(line == b"\r" || line == b"\n") {
                                // 某些服务器省略 CRLF：把读到的内容当作下一行处理
                                if let Some(sz) = parse_chunk_size(&line) {
                                    if sz == 0 {
                                        *done = true;
                                        return Ok(0);
                                    }
                                    *remaining = sz;
                                    *need_crlf = false;
                                    continue;
                                }
                            }
                            *need_crlf = false;
                        }
                        let line = read_line_bytes(&mut self.src)?;
                        if line.is_empty() {
                            return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "chunked 响应提前结束"));
                        }
                        match parse_chunk_size(&line) {
                            Some(0) => {
                                *done = true;
                                // 尾部 header 不解析，连接随后关闭
                                return Ok(0);
                            }
                            Some(sz) => {
                                *remaining = sz;
                            }
                            None => {
                                return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "chunk 长度行非法"));
                            }
                        }
                    }
                    let want = (*remaining).min(buf.len() as u64) as usize;
                    let n = self.src.read(&mut buf[..want])?;
                    if n == 0 {
                        return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "chunk 数据提前结束"));
                    }
                    *remaining -= n as u64;
                    if *remaining == 0 {
                        *need_crlf = true;
                    }
                    return Ok(n);
                }
            }
        }
    }
}

fn read_line_bytes<R: BufRead>(r: &mut R) -> std::io::Result<Vec<u8>> {
    let mut line = Vec::new();
    let n = r.read_until(b'\n', &mut line)?;
    if n == 0 {
        return Ok(Vec::new());
    }
    while line.last() == Some(&b'\n') || line.last() == Some(&b'\r') {
        line.pop();
    }
    Ok(line)
}

fn parse_chunk_size(line: &[u8]) -> Option<u64> {
    let s = std::str::from_utf8(line).ok()?;
    let head = s.split(';').next()?.trim();
    u64::from_str_radix(head, 16).ok()
}

fn wrap_body_reader(base: BodyReader, headers: &Headers, decode_gzip: bool) -> Box<dyn Read + Send> {
    if !decode_gzip {
        return Box::new(base);
    }
    let enc = headers.get("content-encoding").unwrap_or("").to_ascii_lowercase();
    if enc.contains("gzip") {
        Box::new(GzDecoder::new(base))
    } else if enc.contains("deflate") {
        Box::new(ZlibDecoder::new(base))
    } else {
        Box::new(base)
    }
}

/* ------------------------------------------------------------------ */
/* Http client                                                         */
/* ------------------------------------------------------------------ */

#[derive(Clone)]
pub struct Http {
    pub jar: Arc<CookieJar>,
    ua: Arc<String>,
}

impl Http {
    pub fn new(jar: Arc<CookieJar>) -> Self {
        Self {
            jar,
            ua: Arc::new(UA_CHROME.to_string()),
        }
    }

    pub fn with_ua(mut self, ua: &str) -> Self {
        self.ua = Arc::new(ua.to_string());
        self
    }

    /// 判断是否值得换一条新连接重试的网络层瞬时错误
    /// （Android/Linux 上 socket 读写超时表现为 EAGAIN "Try again (os error 11)"，极易在移动网络偶发）。
    fn transient(e: &HttpError) -> bool {
        e.status.is_none() && matches!(e.kind, "timeout" | "io" | "connect" | "closed")
    }

    fn backoff_ms(attempt: u8, e: &HttpError) -> u64 {
        let base = 250u64 << (attempt.saturating_sub(1).min(3));
        if e.kind == "timeout" { base.max(600) } else { base }.min(2000)
    }

    /// 发送请求并读完响应体（用于 API / 网页）。
    /// 对网络层瞬时错误自动换连接重试（次数见 `Request::retries`，默认重试 2 次）。
    pub fn send(&self, req: Request) -> HttpResult<Response> {
        let mut attempt = 0u8;
        loop {
            match self.send_once(req.clone()) {
                Ok(r) => return Ok(r),
                Err(e) => {
                    if attempt < req.retries && Self::transient(&e) {
                        attempt += 1;
                        std::thread::sleep(Duration::from_millis(Self::backoff_ms(attempt, &e)));
                        continue;
                    }
                    return Err(e);
                }
            }
        }
    }

    fn send_once(&self, req: Request) -> HttpResult<Response> {
        let mut rs = self.open_once(req)?;
        let mut body = Vec::new();
        rs.read_to_end(&mut body)
            .map_err(|e| HttpError::from(io_or_net(e)))?;
        Ok(Response { status: rs.status, url: rs.url, headers: rs.headers, body })
    }

    /// 发送请求，读完响应头即返回流（用于下载 / 大响应）。
    /// 自动处理重定向；重定向期间每跳都会更新 CookieJar。网络层瞬时错误自动重试。
    pub fn open(&self, req: Request) -> HttpResult<ResponseStream> {
        let mut attempt = 0u8;
        loop {
            match self.open_once(req.clone()) {
                Ok(r) => return Ok(r),
                Err(e) => {
                    if attempt < req.retries && Self::transient(&e) {
                        attempt += 1;
                        std::thread::sleep(Duration::from_millis(Self::backoff_ms(attempt, &e)));
                        continue;
                    }
                    return Err(e);
                }
            }
        }
    }

    fn open_once(&self, req: Request) -> HttpResult<ResponseStream> {
        let mut req = req;
        let mut redirects: u8 = 0;
        loop {
            let url = Url::parse(&req.url)
                .map_err(|e| HttpError::new("bad_url", format!("URL 非法: {} ({})", req.url, e)))?;
            let https = match url.scheme() {
                "https" => true,
                "http" => false,
                s => return Err(HttpError::new("bad_url", format!("不支持的协议: {}", s))),
            };
            let host = url
                .host_str()
                .ok_or_else(|| HttpError::new("bad_url", "URL 缺少主机名"))?
                .to_string();
            let port = url.port().unwrap_or(if https { 443 } else { 80 });
            let mut path = url[url::Position::BeforePath..].to_string();
            if path.is_empty() {
                path.push('/');
            }

            let connect_timeout = Duration::from_millis(req.connect_timeout_ms);
            let read_timeout = Duration::from_millis(req.read_timeout_ms);
            let conn = open_conn(&host, port, https, connect_timeout, read_timeout)?;
            let mut br = BufReader::with_capacity(64 * 1024, conn);

            // 组装请求头
            let mut lines: Vec<String> = Vec::new();
            let host_hdr = if (https && port == 443) || (!https && port == 80) {
                host.clone()
            } else {
                format!("{}:{}", host, port)
            };
            lines.push(format!("{} {} HTTP/1.1", req.method, path));
            if !req.has_header("host") {
                lines.push(format!("Host: {}", host_hdr));
            }
            if !req.has_header("user-agent") {
                lines.push(format!("User-Agent: {}", self.ua));
            }
            if !req.has_header("accept") {
                lines.push("Accept: */*".into());
            }
            if !req.has_header("accept-language") {
                lines.push("Accept-Language: zh-CN,zh;q=0.9".into());
            }
            if req.gzip && !req.has_header("accept-encoding") {
                lines.push("Accept-Encoding: gzip, deflate".into());
            }
            let jar_cookie = self.jar.header_for_filtered(&url, &req.skip_jar_names);
            let explicit_cookie = req
                .headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("cookie"))
                .map(|(_, v)| v.clone());
            let cookie = match (explicit_cookie, jar_cookie) {
                (Some(a), Some(b)) => Some(format!("{}; {}", a, b)),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            };
            if let Some(c) = cookie {
                if !c.is_empty() {
                    lines.push(format!("Cookie: {}", c));
                }
            }
            for (k, v) in &req.headers {
                if k.eq_ignore_ascii_case("cookie") || k.eq_ignore_ascii_case("host") || k.eq_ignore_ascii_case("content-length") {
                    continue;
                }
                lines.push(format!("{}: {}", k, v));
            }
            if let Some(b) = &req.body {
                lines.push(format!("Content-Length: {}", b.len()));
            } else if req.method == "POST" || req.method == "PUT" {
                lines.push("Content-Length: 0".into());
            }
            lines.push("Connection: close".into());
            let mut head = lines.join("\r\n").into_bytes();
            head.extend_from_slice(b"\r\n\r\n");
            if let Err(e) = br.get_mut().write_all(&head).and_then(|_| br.get_mut().flush()) {
                return Err(HttpError::from(e));
            }
            if let Some(b) = &req.body {
                if !b.is_empty() {
                    if let Err(e) = br.get_mut().write_all(b).and_then(|_| br.get_mut().flush()) {
                        return Err(HttpError::from(e));
                    }
                }
            }

            // 读状态行 + 响应头（跳过 100 Continue）
            let (status, headers) = loop {
                let sline = read_line_bytes(&mut br).map_err(HttpError::from)?;
                if sline.is_empty() {
                    return Err(HttpError::new("closed", "服务端未返回响应即关闭连接"));
                }
                let s = String::from_utf8_lossy(&sline).to_string();
                let mut it = s.split_whitespace();
                let _ver = it.next().unwrap_or("");
                let status: u16 = it
                    .next()
                    .and_then(|c| c.parse().ok())
                    .ok_or_else(|| HttpError::new("protocol", format!("非法状态行: {}", s)))?;
                let mut headers = Headers::default();
                loop {
                    let l = read_line_bytes(&mut br).map_err(HttpError::from)?;
                    if l.is_empty() {
                        break;
                    }
                    let l = String::from_utf8_lossy(&l).to_string();
                    if let Some((k, v)) = l.split_once(':') {
                        headers.push(k.trim().to_string(), v.trim().to_string());
                    }
                }
                if status == 100 {
                    continue;
                }
                break (status, headers);
            };

            // 吸收 Set-Cookie
            for sc in headers.get_all("set-cookie") {
                self.jar.set_from_header(&host, sc);
            }

            let is_redirect = matches!(status, 301 | 302 | 303 | 307 | 308);
            if req.follow && is_redirect && redirects < req.max_redirects {
                if let Some(loc) = headers.get("location") {
                    let next = url
                        .join(loc.trim())
                        .map_err(|e| HttpError::new("bad_url", format!("重定向 Location 非法: {} ({})", loc, e)))?;
                    redirects += 1;
                    if matches!(status, 301 | 302 | 303) && req.method != "GET" && req.method != "HEAD" {
                        req.method = "GET".into();
                        req.body = None;
                        req.headers.retain(|(k, _)| {
                            !k.eq_ignore_ascii_case("content-type") && !k.eq_ignore_ascii_case("content-length")
                        });
                    }
                    req.url = next.to_string();
                    continue;
                }
            }

            // 决定 body 读取方式
            let kind = if req.method == "HEAD" || status == 204 || status == 304 || (100..200).contains(&status) {
                BodyKind::Empty
            } else if headers
                .get("transfer-encoding")
                .map(|v| v.to_ascii_lowercase().contains("chunked"))
                .unwrap_or(false)
            {
                BodyKind::Chunked { remaining: 0, done: false, need_crlf: false }
            } else if let Some(cl) = headers.get("content-length").and_then(|v| v.trim().parse::<u64>().ok()) {
                BodyKind::Length(cl)
            } else {
                BodyKind::Eof
            };

            let base = BodyReader { src: br, kind };
            let reader = wrap_body_reader(base, &headers, req.gzip);
            return Ok(ResponseStream { status, url: url.to_string(), headers, reader });
        }
    }
}

fn io_or_net(e: std::io::Error) -> std::io::Error {
    e
}

/// 供测试/解析器使用：拼查询串（值自动编码）。
pub fn with_query(base: &str, pairs: &[(&str, &str)]) -> String {
    let q = crate::util::url_encode_pairs(pairs);
    if q.is_empty() {
        base.to_string()
    } else if base.contains('?') {
        format!("{}&{}", base, q)
    } else {
        format!("{}?{}", base, q)
    }
}

/// 供少数需要「原样逗号 / 冒号」的接口（如百度 tplconfig 的 fields=sign,timestamp）追加裸查询串。
pub fn with_raw_query(base: &str, raw: &str) -> String {
    if raw.is_empty() {
        base.to_string()
    } else if base.contains('?') {
        format!("{}&{}", base, raw)
    } else {
        format!("{}?{}", base, raw)
    }
}

#[allow(dead_code)]
pub fn encode_component(s: &str) -> String {
    url_encode(s)
}

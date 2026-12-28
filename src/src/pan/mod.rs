//! 网盘解析模块。
//!
//! 统一模型：[`ShareSession`]（一次分享解析结果 + 后续翻目录 / 取直链所需的私有状态），
//! [`Entry`]（文件 / 目录条目），[`DirectLink`]（最终可下载直链 + 必要请求头）。
//!
//! 每个网盘一个文件、实现 [`Pan`] trait，并在 [`parsers`] 注册。新增网盘只需要：
//! 1) 新建 `xxx.rs` 实现 `Pan`；2) 在 `PanKind` 加枚举；3) 加入 `parsers()`。
//! 其余（下载引擎、任务、WebUI、Android 外壳）都不需要改。

pub mod baidu;
pub mod ilanzou;
pub mod lanzou;
pub mod pan123;
pub mod quark;
pub mod uc;
pub mod xunlei;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::net::{Http, HttpError};

/* ------------------------------------------------------------------ */
/* 错误                                                                */
/* ------------------------------------------------------------------ */

/// 统一解析错误。`code` 是稳定分类码，WebUI 据此决定提示（例如弹出登录入口 / 输入提取码）。
#[derive(Debug, Clone, Serialize)]
pub struct PanError {
    pub code: &'static str,
    pub message: String,
}

impl PanError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self { code, message: message.into() }
    }
}

impl std::fmt::Display for PanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "[{}] {}", self.code, self.message)
    }
}

impl std::error::Error for PanError {}

impl From<HttpError> for PanError {
    fn from(e: HttpError) -> Self {
        let code = if e.kind == "timeout" { "timeout" } else { "network" };
        PanError::new(code, e.to_string())
    }
}

pub type PanResult<T> = Result<T, PanError>;

/* ------------------------------------------------------------------ */
/* 模型                                                                */
/* ------------------------------------------------------------------ */

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PanKind {
    Quark,
    Uc,
    Baidu,
    #[serde(rename = "123")]
    Pan123,
    Xunlei,
    Lanzou,
    Ilanzou,
}

impl PanKind {
    pub fn id(&self) -> &'static str {
        match self {
            PanKind::Quark => "quark",
            PanKind::Uc => "uc",
            PanKind::Baidu => "baidu",
            PanKind::Pan123 => "123",
            PanKind::Xunlei => "xunlei",
            PanKind::Lanzou => "lanzou",
            PanKind::Ilanzou => "ilanzou",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            PanKind::Quark => "夸克网盘",
            PanKind::Uc => "UC 网盘",
            PanKind::Baidu => "百度网盘",
            PanKind::Pan123 => "123 云盘",
            PanKind::Xunlei => "迅雷云盘",
            PanKind::Lanzou => "蓝奏云",
            PanKind::Ilanzou => "蓝奏优享",
        }
    }

    /// 网页登录入口（WebView 打开后由用户完成登录，Cookie 自动回传核心）。
    pub fn login_url(&self) -> &'static str {
        match self {
            PanKind::Quark => "https://pan.quark.cn/",
            PanKind::Uc => "https://drive.uc.cn/",
            PanKind::Baidu => "https://pan.baidu.com/",
            PanKind::Pan123 => "https://www.123pan.com/",
            PanKind::Xunlei => "https://pan.xunlei.com/",
            PanKind::Lanzou | PanKind::Ilanzou => "https://www.ilanzou.com/",
        }
    }

    pub fn from_id(s: &str) -> Option<PanKind> {
        match s {
            "quark" => Some(PanKind::Quark),
            "uc" => Some(PanKind::Uc),
            "baidu" => Some(PanKind::Baidu),
            "123" | "pan123" => Some(PanKind::Pan123),
            "xunlei" => Some(PanKind::Xunlei),
            "lanzou" => Some(PanKind::Lanzou),
            "ilanzou" => Some(PanKind::Ilanzou),
            _ => None,
        }
    }
}

/// 文件 / 目录条目。`extra` 保存解析器后续取直链需要的私有字段（token / fs_id / S3 信息等）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub is_dir: bool,
    #[serde(default)]
    pub extra: Value,
}

/// 一次分享会话（可序列化，供 UI 持久化后继续翻目录 / 解析）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ShareSession {
    pub kind: PanKind,
    pub share_id: String,
    #[serde(default)]
    pub passcode: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub token: Value,
    #[serde(default)]
    pub entries: Vec<Entry>,
    #[serde(default)]
    pub extra: Value,
}

/// 直链解析结果。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DirectLink {
    pub url: String,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    #[serde(default)]
    pub file_name: Option<String>,
    #[serde(default)]
    pub size: Option<u64>,
    /// `direct` = 可直接 Range 下载；`redirect` = 需再跟随一次 302 才到最终文件。
    #[serde(default)]
    pub mode: String,
}

impl DirectLink {
    pub fn new(url: impl Into<String>) -> Self {
        Self { url: url.into(), headers: Vec::new(), file_name: None, size: None, mode: "direct".into() }
    }
    pub fn header(mut self, k: &str, v: &str) -> Self {
        self.headers.push((k.to_string(), v.to_string()));
        self
    }
    pub fn file_name(mut self, n: impl Into<String>) -> Self {
        self.file_name = Some(n.into());
        self
    }
    pub fn size(mut self, s: u64) -> Self {
        self.size = Some(s);
        self
    }
}

/// 从分享链接识别出的引用。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PanLink {
    pub kind: PanKind,
    pub url: String,
    pub share_id: String,
    #[serde(default)]
    pub passcode: Option<String>,
}

/// 解析器运行环境：HTTP 客户端 + 登录凭据查询（由 `Core` 实现）。
pub trait Env {
    fn http(&self) -> &Http;
    /// 取某网盘已保存的登录凭据（`auth` 表里的对象），没有返回 None。
    fn auth(&self, pan: &str) -> Option<Value>;
    /// 取全局设置项（如迅雷转存目录），没有返回 None。
    fn setting(&self, key: &str) -> Option<Value>;
}

/* ------------------------------------------------------------------ */
/* Pan trait                                                           */
/* ------------------------------------------------------------------ */

pub trait Pan: Send + Sync {
    fn kind(&self) -> PanKind;
    /// 识别链接（host + 路径模式）；不是本网盘返回 None。
    fn detect(&self, url: &str) -> Option<PanLink>;
    /// 解析分享：提取码校验 + 根目录列表。
    fn open(&self, env: &dyn Env, link: &PanLink, passcode: &str) -> PanResult<ShareSession>;
    /// 列出子目录（`dir` 为父目录条目，其 `extra` 携带解析器需要的目录 token）。
    fn list_dir(&self, env: &dyn Env, sess: &ShareSession, dir: &Entry) -> PanResult<Vec<Entry>>;
    /// 解析单个文件的直链。
    fn resolve(&self, env: &dyn Env, sess: &ShareSession, entry: &Entry) -> PanResult<DirectLink>;
}

/// 全部已注册解析器（顺序即识别优先级）。
pub fn parsers() -> &'static [&'static dyn Pan] {
    static LIST: [&dyn Pan; 7] = [
        &quark::Quark,
        &uc::Uc,
        &baidu::Baidu,
        &pan123::Pan123,
        &xunlei::Xunlei,
        &ilanzou::ILanzou,
        &lanzou::Lanzou,
    ];
    &LIST
}

pub fn parser_for(kind: PanKind) -> &'static dyn Pan {
    for p in parsers() {
        if p.kind() == kind {
            return *p;
        }
    }
    unreachable!("未注册的网盘类型: {:?}", kind)
}

/// 按任务保存的来源（网盘会话 + 条目）重新解析直链，供下载引擎在 403 等失效场景自愈。
pub fn resolve_from_source(env: &dyn Env, src: &crate::task::SourceRef) -> PanResult<DirectLink> {
    parser_for(src.kind).resolve(env, &src.session, &src.entry)
}

pub fn detect(url: &str) -> Option<PanLink> {
    let u = url.trim();
    for p in parsers() {
        if let Some(link) = p.detect(u) {
            return Some(link);
        }
    }
    None
}

/* ------------------------------------------------------------------ */
/* 解析器共用小工具                                                     */
/* ------------------------------------------------------------------ */

/// 取 `?a=1&b=2` 或 `#` 后面的参数值（不做百分号解码，除非调用方需要）。
pub(crate) fn query_param(url: &str, names: &[&str]) -> Option<String> {
    let q = url.split_once('?').map(|(_, r)| r).unwrap_or("");
    let q = q.split('#').next().unwrap_or(q);
    for pair in q.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if names.iter().any(|n| n.eq_ignore_ascii_case(k.trim())) {
                let v = v.split('#').next().unwrap_or(v);
                return Some(v.trim().to_string());
            }
        }
    }
    None
}

/// 从 HTML 中截取 `start ... end` 之间的文本。
pub(crate) fn between<'a>(hay: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let i = hay.find(start)? + start.len();
    let rest = &hay[i..];
    let j = rest.find(end)?;
    Some(&rest[..j])
}

/// 从 `code:123` 或 `"code":123` 之类文本里提取错误码（蓝奏页面无 JSON 时用）。
pub(crate) fn find_number_after(hay: &str, key: &str) -> Option<i64> {
    let i = hay.find(key)? + key.len();
    let rest = hay[i..].trim_start_matches(|c: char| c == '"' || c == ':' || c == '\'' || c.is_whitespace());
    let num: String = rest.chars().take_while(|c| c.is_ascii_digit() || *c == '-').collect();
    num.parse().ok()
}

/// 归一化 Authorization 值：支持纯 token、`Bearer xxx`、`Authorization: Bearer xxx`、
/// 带引号的字符串，以及迅雷网页常见的 JSON（`{"token_type":"Bearer","access_token":"..."}`）。
/// 返回形如 `Bearer <token>` 的标准头值；无法识别时返回 None。
pub(crate) fn normalize_bearer_token(raw: &str) -> Option<String> {
    let mut t = raw.trim().to_string();
    // 去掉外层重复引号（localStorage 里可能是 "{\"...\"}" 这种二次编码）
    for _ in 0..2 {
        if t.len() >= 2 && t.starts_with('"') && t.ends_with('"') {
            if let Ok(decoded) = serde_json::from_str::<String>(&t) {
                t = decoded.trim().to_string();
            } else {
                t = t[1..t.len() - 1].trim().to_string();
            }
        } else {
            break;
        }
    }
    if let Some((k, v)) = t.split_once(':') {
        if k.trim().eq_ignore_ascii_case("authorization") {
            t = v.trim().to_string();
        }
    }
    if t.starts_with('{') {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&t) {
            let tok = v
                .get("access_token")
                .and_then(|x| x.as_str())
                .or_else(|| v.get("token").and_then(|x| x.as_str()))
                .or_else(|| v.get("accessToken").and_then(|x| x.as_str()))
                .unwrap_or("")
                .trim()
                .to_string();
            if tok.is_empty() {
                return None;
            }
            let tt = v.get("token_type").and_then(|x| x.as_str()).unwrap_or("Bearer").trim();
            let tt = if tt.is_empty() { "Bearer" } else { tt };
            return Some(format!("{} {}", tt, tok));
        }
        return None;
    }
    if t.is_empty() || t.starts_with('{') || t.starts_with('[') {
        return None;
    }
    if t.len() >= 7 && t[..7].eq_ignore_ascii_case("bearer ") {
        let rest = t[7..].trim();
        if rest.is_empty() {
            None
        } else {
            Some(format!("Bearer {}", rest))
        }
    } else {
        Some(format!("Bearer {}", t))
    }
}

/// 需要登录时的统一错误。
pub(crate) fn need_login(kind: PanKind, detail: impl AsRef<str>) -> PanError {
    PanError::new(
        "login_required",
        format!("{}：{}。请先在「登录」页通过网页登录该网盘后重试。", kind.label(), detail.as_ref()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_param_works() {
        assert_eq!(query_param("https://x/s/abc?pwd=1234&x=1", &["pwd"]), Some("1234".into()));
        assert_eq!(query_param("https://x/s/abc#pwd=ab", &["pwd"]), None);
        assert_eq!(query_param("https://x/s/abc?PWD=ab", &["pwd"]), Some("ab".into()));
    }

    #[test]
    fn bearer_normalize() {
        assert_eq!(super::normalize_bearer_token("abc123"), Some("Bearer abc123".into()));
        assert_eq!(super::normalize_bearer_token("Bearer abc123"), Some("Bearer abc123".into()));
        assert_eq!(super::normalize_bearer_token("authorization: bearer xyz"), Some("Bearer xyz".into()));
        assert_eq!(
            super::normalize_bearer_token(r#"{"token_type":"Bearer","access_token":"eyJabc"}"#).as_deref(),
            Some("Bearer eyJabc")
        );
        // 用户之前误存的 user_security_token JSON 不应被当作 token
        assert_eq!(super::normalize_bearer_token(r#""{\"expired_at\":1798,\"uid\":\"1\"}""#), None);
        assert_eq!(super::normalize_bearer_token(""), None);
    }

    #[test]
    fn number_after() {
        assert_eq!(find_number_after("{\"code\":-1,\"msg\":\"x\"}", "code"), Some(-1));
        assert_eq!(find_number_after("zt:1", "zt"), Some(1));
    }
}

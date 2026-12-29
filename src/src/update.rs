//! 更新检查：内置 GitHub 索引 + 经镜像源下载器获取发布索引并比较版本。
//!
//! 数据源（按优先级）：
//! 1. 发布索引 `update.json`（随每次 GitHub Release 上传，`releases/latest/download/update.json`），
//!    经设置里的 GitHub 镜像模板并发抓取（镜像源下载器），不依赖 GitHub API 限额；
//! 2. GitHub API / Releases 页面解析（`github::release_entries`）作为回退。
//!
//! 内置索引来自 `src/assets/update-index.json`（同时打进 APK `assets/update-index.json`）：
//! 仓库 owner/repo、最新发布接口、索引与 APK 资源命名规则、镜像模板回退清单。
//! 发现新版本后，用 `github::pick` 对 APK 直链的镜像候选并发测速，选最快可用镜像供下载。

use std::cmp::Ordering;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::github::{Candidate, ProbeRow};
use crate::net::Request;
use crate::pan::Env;

/// 编译进核心的内置 GitHub 索引（与 APK `assets/update-index.json` 同源）。
const BUILTIN_INDEX_JSON: &str = include_str!("../assets/update-index.json");

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UpdateIndex {
    #[serde(default = "default_schema")]
    pub schema: u32,
    pub app: String,
    pub owner: String,
    pub repo: String,
    #[serde(default)]
    pub branch: String,
    pub api_latest: String,
    pub releases_latest: String,
    #[serde(default = "default_index_asset")]
    pub index_asset: String,
    pub index_url: String,
    pub apk_prefix: String,
    pub apk_suffix: String,
    #[serde(default = "default_tag_prefix")]
    pub tag_prefix: String,
    #[serde(default)]
    pub mirrors: Vec<String>,
}

fn default_schema() -> u32 {
    1
}
fn default_index_asset() -> String {
    "update.json".into()
}
fn default_tag_prefix() -> String {
    "v".into()
}

/// 发布索引 `update.json`（发版链上传到 GitHub Release 的机器可读清单）。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ReleaseIndex {
    pub schema: Option<u32>,
    pub app: Option<String>,
    pub version: Option<String>,
    pub version_code: Option<u64>,
    pub tag: Option<String>,
    pub apk: Option<String>,
    pub size: Option<u64>,
    pub sha256: Option<String>,
    pub released_at: Option<String>,
    pub notes: Option<String>,
    #[serde(default)]
    pub mirrors: Vec<String>,
}

impl ReleaseIndex {
    /// 校验字段完整性：版本可解析、APK 名以 .apk 结尾、sha256 若给出必须为 64 位十六进制。
    pub fn validate(&self) -> Result<(), String> {
        let v = self.version.as_deref().unwrap_or("").trim();
        if parse_version(v).is_none() {
            return Err(format!("update.json 版本号非法: {:?}", v));
        }
        let apk = self.apk.as_deref().unwrap_or("").trim();
        if apk.is_empty() || !apk.to_ascii_lowercase().ends_with(".apk") {
            return Err(format!("update.json apk 字段非法: {:?}", apk));
        }
        if let Some(sha) = self.sha256.as_deref() {
            let sha = sha.trim();
            if !sha.is_empty() && (sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit())) {
                return Err("update.json sha256 字段不是 64 位十六进制".into());
            }
        }
        Ok(())
    }
}

static BUILTIN_INDEX: std::sync::OnceLock<UpdateIndex> = std::sync::OnceLock::new();

pub fn builtin_index() -> &'static UpdateIndex {
    BUILTIN_INDEX.get_or_init(|| {
        serde_json::from_str(BUILTIN_INDEX_JSON)
            .expect("内置 update-index.json 必须为合法 JSON（见 src/assets/update-index.json）")
    })
}

/* ------------------------------------------------------------------ */
/* 版本解析与比较                                                      */
/* ------------------------------------------------------------------ */

/// 版本号（支持 `v` 前缀、`-devN` / `-dev.N` 预发布后缀）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    /// 预发布序号：Some(n) 表示 dev 版本（同基线下小于正式版）
    pub dev: Option<u64>,
}

/// 解析版本：`0.1.11`、`v0.1.11`、`0.1.10-dev2`、`v0.1.9-dev.1`。
pub fn parse_version(s: &str) -> Option<Version> {
    let t = s.trim();
    let t = t.strip_prefix(['v', 'V']).unwrap_or(t);
    if t.is_empty() {
        return None;
    }
    let (base, dev) = match t.split_once('-') {
        Some((b, rest)) => {
            let rest = rest.trim();
            let rest = rest.strip_prefix("dev").unwrap_or(rest);
            let rest = rest.strip_prefix('.').unwrap_or(rest);
            if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            (b, Some(rest.parse::<u64>().ok()?))
        }
        None => (t, None),
    };
    let mut parts = base.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(Version { major, minor, patch, dev })
}

/// 版本全序：先比数值三元组，同基线下 dev < 正式版，同为 dev 再比序号。
pub fn cmp_version(a: &Version, b: &Version) -> Ordering {
    (a.major, a.minor, a.patch)
        .cmp(&(b.major, b.minor, b.patch))
        .then_with(|| match (a.dev, b.dev) {
            (None, None) => Ordering::Equal,
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (Some(x), Some(y)) => x.cmp(&y),
        })
}

/// 文本版本比较：解析失败时退化为不等即「有更新」（只用于 current 异常兜底）。
pub fn is_newer(latest: &str, current: &str) -> bool {
    match (parse_version(latest), parse_version(current)) {
        (Some(l), Some(c)) => {
            // 同一基线的正式版不视为 dev 构建的更新：dev 的 versionCode 高于同基线正式版，
            // 系统安装会因降级失败（等下一个基线正式版发布后再提示）。
            if c.dev.is_some()
                && l.dev.is_none()
                && (l.major, l.minor, l.patch) == (c.major, c.minor, c.patch)
            {
                return false;
            }
            cmp_version(&l, &c) == Ordering::Greater
        }
        _ => latest.trim() != current.trim(),
    }
}

/* ------------------------------------------------------------------ */
/* 镜像候选                                                            */
/* ------------------------------------------------------------------ */

fn template_label(tpl: &str) -> String {
    if tpl.trim() == "{url}" {
        return "直连".into();
    }
    tpl.split("://")
        .nth(1)
        .unwrap_or(tpl)
        .split('/')
        .next()
        .unwrap_or("mirror")
        .to_string()
}

fn expand_template(tpl: &str, original: &str) -> String {
    if tpl.contains("{url}") {
        tpl.replace("{url}", original)
    } else {
        format!("{}{}", tpl.trim_end_matches('/'), original)
    }
}

/// 构造候选地址：设置里的 `github_mirrors` 优先，其次内置索引的 `mirrors` 回退，最后补直连。
pub fn build_candidates(index: &UpdateIndex, env: &dyn Env, original: &str) -> Vec<Candidate> {
    let mut templates: Vec<String> = env
        .setting("github_mirrors")
        .and_then(|v| v.as_array().cloned())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect::<Vec<_>>())
        .unwrap_or_default();
    for m in &index.mirrors {
        if !templates.contains(m) {
            templates.push(m.clone());
        }
    }
    let mut out: Vec<Candidate> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for tpl in templates {
        if tpl.trim().is_empty() {
            continue;
        }
        let url = expand_template(&tpl, original);
        if seen.insert(url.clone()) {
            out.push(Candidate { label: template_label(&tpl), url });
        }
    }
    if seen.insert(original.to_string()) {
        out.push(Candidate { label: "直连".into(), url: original.to_string() });
    }
    out
}

/* ------------------------------------------------------------------ */
/* 检查结果                                                            */
/* ------------------------------------------------------------------ */

#[derive(Clone, Debug, Serialize)]
pub struct DownloadPick {
    /// 选中镜像（最快可用）的下载地址
    pub url: String,
    /// 镜像标签（如 gh-proxy.org / 直连）
    pub label: String,
    /// GitHub 原始资产直链
    pub direct_url: String,
    /// 镜像候选探测结果（可用与失败）
    pub probes: Vec<ProbeRow>,
}

#[derive(Clone, Debug, Serialize)]
pub struct UpdateCheck {
    pub current: String,
    pub latest: String,
    pub has_update: bool,
    pub tag: String,
    pub version_code: Option<u64>,
    pub release_url: String,
    pub apk: String,
    pub size: u64,
    pub sha256: String,
    pub notes: String,
    pub released_at: String,
    pub repo: String,
    /// 索引来源：镜像标签（如 gh-proxy.org）/ github-api / github-html
    pub index_source: String,
    pub index_url: String,
    /// 已选好的镜像下载地址（has_update 时尽量给出；所有镜像不可用时为 null）
    pub download: Option<DownloadPick>,
    pub download_error: Option<String>,
    pub checked_in_ms: u64,
}

/// 镜像候选探测：GET Range 0-3，必须返回 200/206、内容以 ZIP 魔数 `PK` 开头、总大小与索引一致。
/// 这样可过滤返回 HTML 错误页的失效镜像（它们会 200 且响应很快，仅按延迟测速会误选）。
fn probe_apk_candidate(http: &crate::net::Http, url: &str, expect_size: u64, timeout_ms: u64) -> Result<u64, String> {
    let resp = http
        .send(
            Request::get(url)
                .header("Range", "bytes=0-3")
                .ua("XDowloader")
                .retries(0)
                .timeout_ms(timeout_ms),
        )
        .map_err(|e| e.to_string())?;
    if resp.status != 200 && resp.status != 206 {
        return Err(format!("HTTP {}", resp.status));
    }
    if resp.body.len() < 4 || &resp.body[..2] != b"PK" {
        return Err(format!("返回内容不是 APK（{} 字节，可能是镜像错误页）", resp.body.len()));
    }
    let mut total = 0u64;
    if let Some(cr) = resp.header("content-range") {
        if let Some((_, tot)) = cr.rsplit_once('/') {
            total = tot.trim().parse::<u64>().unwrap_or(0);
        }
    }
    if total == 0 {
        if let Some(cl) = resp.header("content-length") {
            total = cl.trim().parse::<u64>().unwrap_or(0);
        }
        if total == 0 && resp.status == 200 {
            total = resp.body.len() as u64;
        }
    }
    if expect_size > 0 && total > 0 && total != expect_size {
        return Err(format!("大小不符（{} != {}）", total, expect_size));
    }
    Ok(if total > 0 { total } else { expect_size })
}

/// 镜像源下载器：并发探测 APK 镜像候选（校验内容与大小），取最快可用者。
fn pick_download(env: &dyn Env, index: &UpdateIndex, direct_url: &str, _apk: &str, size: u64) -> Result<DownloadPick, String> {
    let cands = build_candidates(index, env, direct_url);
    if cands.is_empty() {
        return Err("没有可用的镜像候选".into());
    }
    let timeout = env
        .setting("github_probe_timeout_ms")
        .and_then(|v| v.as_u64())
        .unwrap_or(6000)
        .clamp(1500, 30000);
    let (tx, rx) = mpsc::channel::<(String, String, Result<u64, String>, u64)>();
    for c in &cands {
        let tx = tx.clone();
        let http = env.http().clone();
        let url = c.url.clone();
        let label = c.label.clone();
        let _ = thread::Builder::new().name(format!("xd-upd-{}", label)).spawn(move || {
            let t0 = Instant::now();
            let r = probe_apk_candidate(&http, &url, size, timeout);
            let _ = tx.send((label, url, r, t0.elapsed().as_millis() as u64));
        });
    }
    drop(tx);
    let hard_deadline = Instant::now() + Duration::from_millis(timeout + 800);
    let total = cands.len();
    let mut got = 0usize;
    let mut rows: Vec<ProbeRow> = Vec::new();
    let mut first_ok: Option<Instant> = None;
    while got < total {
        let now = Instant::now();
        if now >= hard_deadline {
            break;
        }
        let mut deadline = hard_deadline;
        if let Some(t) = first_ok {
            let grace = t + Duration::from_millis(250);
            if grace < deadline {
                deadline = grace;
            }
        }
        if now >= deadline {
            break;
        }
        match rx.recv_timeout(deadline - now) {
            Ok((label, url, r, ms)) => {
                got += 1;
                match r {
                    Ok(sz) => {
                        rows.push(ProbeRow { label, url, ok: true, latency_ms: ms, size: sz, message: "可用".into() });
                        if first_ok.is_none() {
                            first_ok = Some(Instant::now());
                        }
                    }
                    Err(e) => rows.push(ProbeRow { label, url, ok: false, latency_ms: ms, size: 0, message: e }),
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => break,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    let best = rows.iter().filter(|r| r.ok).min_by_key(|r| r.latency_ms).cloned();
    let best = match best {
        Some(b) => b,
        None => {
            let detail = rows
                .iter()
                .filter(|r| !r.ok)
                .take(4)
                .map(|r| format!("{}：{}", r.label, r.message))
                .collect::<Vec<_>>()
                .join("；");
            return Err(format!("所有镜像均不可用（{}）", if detail.is_empty() { "探测超时".into() } else { detail }));
        }
    };
    Ok(DownloadPick {
        url: best.url.clone(),
        label: best.label.clone(),
        direct_url: direct_url.to_string(),
        probes: rows,
    })
}

/// 计算文件 SHA-256（十六进制小写）；用于更新包下载完成后的完整性校验。
pub fn sha256_file(path: &std::path::Path) -> Result<String, String> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).map_err(|e| format!("无法读取文件 {}: {}", path.display(), e))?;
    let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buf = [0u8; 65536];
    loop {
        let n = f.read(&mut buf).map_err(|e| format!("读取文件失败: {}", e))?;
        if n == 0 {
            break;
        }
        ctx.update(&buf[..n]);
    }
    let d = ctx.finish();
    Ok(d.as_ref().iter().map(|b| format!("{:02x}", b)).collect())
}

fn direct_asset_url(index: &UpdateIndex, tag: &str, apk: &str) -> String {
    format!(
        "https://github.com/{}/{}/releases/download/{}/{}",
        index.owner,
        index.repo,
        crate::util::url_encode(tag),
        crate::util::url_encode(apk)
    )
}

fn release_page_url(index: &UpdateIndex, tag: &str) -> String {
    format!("https://github.com/{}/{}/releases/tag/{}", index.owner, index.repo, crate::util::url_encode(tag))
}

/// 经镜像候选并发抓取 `update.json`：第一个通过校验的响应即胜出。
fn fetch_index_via_mirrors(env: &dyn Env, index: &UpdateIndex) -> Result<(ReleaseIndex, String, String), String> {
    // 追加时间戳参数绕开镜像缓存：发版后镜像可能缓存旧 update.json 数分钟，导致刚发布的新版本检测不到
    let busted = format!(
        "{}{}t={}",
        index.index_url,
        if index.index_url.contains('?') { '&' } else { '?' },
        crate::util::now_secs()
    );
    let cands = build_candidates(index, env, &busted);
    if cands.is_empty() {
        return Err("没有可用的索引地址".into());
    }
    let (tx, rx) = mpsc::channel::<(String, String, Result<ReleaseIndex, String>, u64)>();
    for c in &cands {
        let tx = tx.clone();
        let http = env.http().clone();
        let url = c.url.clone();
        let label = c.label.clone();
        let _ = thread::Builder::new().name(format!("xd-update-{}", label)).spawn(move || {
            let t0 = Instant::now();
            let res = http
                .send(
                    Request::get(&url)
                        .header("Accept", "application/json")
                        .ua("XDowloader")
                        .retries(0)
                        .timeout_ms(8000),
                )
                .map_err(|e| e.to_string())
                .and_then(|resp| {
                    if resp.is_ok() {
                        Ok(resp)
                    } else {
                        Err(format!("HTTP {}", resp.status))
                    }
                })
                .and_then(|resp| {
                    serde_json::from_str::<ReleaseIndex>(&resp.text()).map_err(|e| format!("索引 JSON 非法: {}", e))
                })
                .and_then(|ri| {
                    ri.validate()?;
                    Ok(ri)
                });
            let _ = tx.send((label, url, res, t0.elapsed().as_millis() as u64));
        });
    }
    drop(tx);
    let total = cands.len();
    let hard_deadline = Instant::now() + Duration::from_millis(9000);
    let mut got = 0usize;
    let mut failures: Vec<String> = Vec::new();
    while got < total {
        let now = Instant::now();
        if now >= hard_deadline {
            break;
        }
        match rx.recv_timeout(hard_deadline - now) {
            Ok((label, url, res, _ms)) => {
                got += 1;
                match res {
                    Ok(ri) => return Ok((ri, label, url)),
                    Err(e) => failures.push(format!("{}：{}", label, e)),
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => break,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    let detail = failures.into_iter().take(4).collect::<Vec<_>>().join("；");
    Err(format!("所有镜像均未取到发布索引（{}）", if detail.is_empty() { "超时".into() } else { detail }))
}

fn build_check(
    env: &dyn Env,
    index: &UpdateIndex,
    ri: ReleaseIndex,
    source: &str,
    source_url: &str,
    t0: Instant,
) -> UpdateCheck {
    let current = crate::version().to_string();
    let latest = ri.version.as_deref().unwrap_or("").trim().to_string();
    let tag = ri
        .tag
        .as_deref()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("{}{}", index.tag_prefix, latest));
    let apk = ri.apk.as_deref().unwrap_or("").trim().to_string();
    let size = ri.size.unwrap_or(0);
    let sha256 = ri.sha256.as_deref().unwrap_or("").trim().to_string();
    let direct_url = direct_asset_url(index, &tag, &apk);
    let has_update = is_newer(&latest, &current);
    let (download, download_error) = if has_update {
        match pick_download(env, index, &direct_url, &apk, size) {
            Ok(p) => (Some(p), None),
            Err(e) => (None, Some(e)),
        }
    } else {
        (None, None)
    };
    UpdateCheck {
        current,
        latest,
        has_update,
        release_url: release_page_url(index, &tag),
        tag,
        version_code: ri.version_code,
        apk,
        size,
        sha256,
        notes: ri.notes.unwrap_or_default(),
        released_at: ri.released_at.unwrap_or_default(),
        repo: format!("{}/{}", index.owner, index.repo),
        index_source: source.to_string(),
        index_url: source_url.to_string(),
        download,
        download_error,
        checked_in_ms: t0.elapsed().as_millis() as u64,
    }
}

/* ------------------------------------------------------------------ */
/* 入口                                                                */
/* ------------------------------------------------------------------ */

/// 内置索引信息（WebUI 设置页展示 / 调试）。
pub fn info() -> Value {
    let idx = builtin_index();
    json!({
        "current": crate::version(),
        "repo": format!("{}/{}", idx.owner, idx.repo),
        "branch": idx.branch,
        "api_latest": idx.api_latest,
        "releases_latest": idx.releases_latest,
        "index_asset": idx.index_asset,
        "index_url": idx.index_url,
        "mirrors": idx.mirrors,
        "schema": idx.schema,
        "app": idx.app,
    })
}

/// 检查更新（不修改任何状态）。
pub fn check(env: &dyn Env) -> Result<UpdateCheck, String> {
    let t0 = Instant::now();
    let index = builtin_index();
    // 1) 发布索引经镜像抓取
    match fetch_index_via_mirrors(env, index) {
        Ok((ri, label, url)) => Ok(build_check(env, index, ri, &label, &url, t0)),
        Err(mirror_err) => {
            // 2) 回退：GitHub API / Releases 页面
            let r = crate::github::release_entries(env, &index.owner, &index.repo, None).map_err(|api_err| {
                format!("镜像索引失败（{}）；GitHub 回退失败（{}）", mirror_err, api_err)
            })?;
            let tag = r.tag.clone();
            let latest = tag.strip_prefix(&index.tag_prefix).unwrap_or(&tag).to_string();
            let apk_entry = r
                .entries
                .iter()
                .find(|e| e.name.starts_with(&index.apk_prefix) && e.name.to_ascii_lowercase().ends_with(&index.apk_suffix))
                .or_else(|| r.entries.iter().find(|e| e.name.to_ascii_lowercase().ends_with(".apk")))
                .cloned()
                .ok_or_else(|| format!("Release {} 下没有 APK 资产", tag))?;
            let ri = ReleaseIndex {
                schema: Some(1),
                app: Some(index.app.clone()),
                version: Some(latest),
                version_code: None,
                tag: Some(tag.clone()),
                apk: Some(apk_entry.name.clone()),
                size: Some(apk_entry.size),
                sha256: Some(String::new()),
                released_at: Some(String::new()),
                notes: Some(String::new()),
                mirrors: vec![],
            };
            let source = format!("github-{}", r.source);
            let src_url = format!("{}/releases/tag/{}", index.releases_latest.trim_end_matches("/latest"), tag);
            Ok(build_check(env, index, ri, &source, &src_url, t0))
        }
    }
}

/* ------------------------------------------------------------------ */
/* 单元测试                                                            */
/* ------------------------------------------------------------------ */

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    struct DummyEnv {
        http: crate::net::Http,
    }
    impl DummyEnv {
        fn new() -> Self {
            Self { http: crate::net::Http::new(Arc::new(crate::net::CookieJar::new())) }
        }
    }
    impl Env for DummyEnv {
        fn http(&self) -> &crate::net::Http {
            &self.http
        }
        fn auth(&self, _pan: &str) -> Option<Value> {
            None
        }
        fn setting(&self, _key: &str) -> Option<Value> {
            None
        }
    }

    #[test]
    fn parse_and_compare_versions() {
        let v = parse_version("v0.1.11").unwrap();
        assert_eq!((v.major, v.minor, v.patch, v.dev), (0, 1, 11, None));
        assert!(parse_version("0.1.10-dev2").unwrap().dev == Some(2));
        assert!(parse_version("0.1.9-dev.1").unwrap().dev == Some(1));
        assert!(parse_version("bad").is_none());
        assert!(parse_version("1.2").is_none());
        assert!(parse_version("1.2.3.4").is_none());

        // dev < 正式版（同基线）；dev 序号递增
        assert!(is_newer("0.1.11", "0.1.10"));
        assert!(is_newer("0.1.11", "0.1.10-dev9"));
        assert!(!is_newer("0.1.11", "0.1.11-dev1")); // 同基线正式版不提示 dev 构建升级（versionCode 更低）
        assert!(is_newer("0.1.12", "0.1.11-dev1"));
        assert!(is_newer("0.1.11-dev2", "0.1.11-dev1"));
        assert!(!is_newer("0.1.11", "0.1.11"));
        assert!(!is_newer("0.1.10", "0.1.11"));
        assert!(!is_newer("0.1.11-dev1", "0.1.11-dev2"));
        assert!(is_newer("0.2.0", "0.1.99"));
    }

    #[test]
    fn builtin_index_is_valid() {
        let idx = builtin_index();
        assert_eq!(idx.owner, "Analytical-CN");
        assert_eq!(idx.repo, "XDowloader");
        assert!(idx.index_url.ends_with("/releases/latest/download/update.json"));
        assert!(idx.mirrors.iter().any(|m| m.contains("{url}")));
        assert!(idx.mirrors.iter().any(|m| m == "{url}"));
        assert_eq!(idx.tag_prefix, "v");
    }

    #[test]
    fn release_index_validation() {
        let good = ReleaseIndex {
            version: Some("0.1.11".into()),
            apk: Some("XDowloader-0.1.11.apk".into()),
            sha256: Some("a".repeat(64)),
            ..Default::default()
        };
        assert!(good.validate().is_ok());
        let bad_ver = ReleaseIndex { version: Some("x".into()), ..good.clone() };
        assert!(bad_ver.validate().is_err());
        let bad_apk = ReleaseIndex { apk: Some("update.json".into()), ..good.clone() };
        assert!(bad_apk.validate().is_err());
        let bad_sha = ReleaseIndex { sha256: Some("1234".into()), ..good.clone() };
        assert!(bad_sha.validate().is_err());
    }

    #[test]
    fn candidates_expand_mirror_templates() {
        let env = DummyEnv::new();
        let idx = builtin_index();
        let orig = "https://github.com/Analytical-CN/XDowloader/releases/latest/download/update.json";
        let cands = build_candidates(idx, &env, orig);
        assert!(cands.len() >= 2);
        assert!(cands.iter().any(|c| c.label == "gh-proxy.com" && c.url == format!("https://gh-proxy.com/{}", orig)));
        assert!(cands.iter().any(|c| c.label == "直连" && c.url == orig));
        // 去重：同一 URL 不重复
        let mut urls: Vec<&str> = cands.iter().map(|c| c.url.as_str()).collect();
        let before = urls.len();
        urls.sort();
        urls.dedup();
        assert_eq!(before, urls.len());
    }
}

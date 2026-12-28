//! GitHub 资源解析 + 镜像加速。
//!
//! 支持链接：
//! - Release 资源直链 `github.com/{owner}/{repo}/releases/download/{tag}/{asset}`
//! - Release 页面 `github.com/{owner}/{repo}/releases/tag/{tag}`、`/releases/latest`、`/releases`
//! - 仓库首页 `github.com/{owner}/{repo}`（按最新 Release 处理）
//! - Raw 文件 `raw.githubusercontent.com/{owner}/{repo}/{ref}/{path}`、`github.com/{owner}/{repo}/raw/{ref}/{path}`、
//!   `github.com/{owner}/{repo}/blob/{ref}/{path}`
//! - 归档包 `github.com/{owner}/{repo}/archive/refs/heads/{branch}.zip` 等
//!
//! 镜像表来自设置 `github_mirrors`（`{url}` 占位模板）；Raw 额外加入 jsDelivr / fastly jsDelivr。
//! 下载前对候选项并发探测（Range 0-0），取最快可用镜像。

use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::download::probe::probe;
use crate::net::Request;
use crate::pan::Env;
use crate::util::{percent_decode, sanitize_filename};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Candidate {
    pub label: String,
    pub url: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GhEntry {
    pub name: String,
    pub size: u64,
    /// 原始 GitHub 地址（未加速）
    pub url: String,
    pub candidates: Vec<Candidate>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GhResolved {
    pub owner: String,
    pub repo: String,
    pub tag: String,
    pub title: String,
    pub entries: Vec<GhEntry>,
    /// 数据来源说明（api / html / direct）
    pub source: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct ProbeRow {
    pub label: String,
    pub url: String,
    pub ok: bool,
    pub latency_ms: u64,
    pub size: u64,
    pub message: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct PickResult {
    pub url: String,
    pub label: String,
    pub size: u64,
    pub file_name: Option<String>,
    pub probes: Vec<ProbeRow>,
}

/* ------------------------------------------------------------------ */
/* URL 识别                                                            */
/* ------------------------------------------------------------------ */

#[derive(Debug, Clone)]
pub enum Target {
    Asset { owner: String, repo: String, tag: String, file: String },
    Release { owner: String, repo: String, tag: Option<String> },
    Repo { owner: String, repo: String },
    Raw { owner: String, repo: String, git_ref: String, path: String },
}

fn split_owner_repo(rest: &str) -> Option<(String, String, String)> {
    let mut it = rest.splitn(3, '/');
    let owner = it.next()?.trim();
    let repo = it.next()?.trim().trim_end_matches(".git");
    if owner.is_empty() || repo.is_empty() {
        return None;
    }
    let tail = it.next().unwrap_or("").to_string();
    Some((owner.to_string(), repo.to_string(), tail))
}

pub fn parse_target(url: &str) -> Result<Target, String> {
    let u = url.trim();
    let (host, rest) = u
        .split_once("://")
        .map(|(_, r)| r)
        .unwrap_or(u)
        .split_once('/')
        .ok_or_else(|| "不是有效的 GitHub 链接".to_string())?;
    let host = host.to_ascii_lowercase();
    let rest = rest.split(['?', '#']).next().unwrap_or(rest);
    if host == "raw.githubusercontent.com" {
        let (owner, repo, tail) = split_owner_repo(rest).ok_or_else(|| "无法识别 raw.githubusercontent.com 链接".to_string())?;
        let (git_ref, path) = tail.split_once('/').ok_or_else(|| "raw 链接缺少 ref 或文件路径".to_string())?;
        return Ok(Target::Raw { owner, repo, git_ref: git_ref.to_string(), path: path.to_string() });
    }
    if host != "github.com" && host != "www.github.com" {
        return Err("不是 GitHub 域名".into());
    }
    let (owner, repo, tail) = split_owner_repo(rest).ok_or_else(|| "无法识别 GitHub 仓库".to_string())?;
    let segs: Vec<&str> = tail.split('/').filter(|s| !s.is_empty()).collect();
    if segs.is_empty() {
        return Ok(Target::Repo { owner, repo });
    }
    match segs[0] {
        "releases" => {
            if segs.len() >= 4 && segs[1] == "download" {
                let tag = segs[2].to_string();
                let file = percent_decode(&segs[3..].join("/"))
                    .map(|d| String::from_utf8_lossy(&d).to_string())
                    .unwrap_or_else(|| segs[3..].join("/"));
                return Ok(Target::Asset { owner, repo, tag, file });
            }
            if segs.len() >= 3 && segs[1] == "tag" {
                return Ok(Target::Release { owner, repo, tag: Some(segs[2].to_string()) });
            }
            // /releases/latest、/releases
            return Ok(Target::Release { owner, repo, tag: None });
        }
        "archive" => {
            // /archive/refs/heads/main.zip 或 /archive/main.zip
            let mut joined = segs.join("/");
            if let Some(s) = joined.strip_prefix("archive/refs/heads/") {
                joined = s.to_string();
            } else if let Some(s) = joined.strip_prefix("archive/refs/tags/") {
                joined = s.to_string();
            } else if let Some(s) = joined.strip_prefix("archive/") {
                joined = s.to_string();
            }
            let (git_ref, _ext) = match joined.rfind('.') {
                Some(i) if i > 0 => (&joined[..i], &joined[i..]),
                _ => (joined.as_str(), ""),
            };
            return Ok(Target::Raw {
                owner,
                repo,
                git_ref: git_ref.to_string(),
                path: String::new(),
            });
        }
        "raw" | "blob" => {
            if segs.len() >= 3 {
                let git_ref = segs[1].to_string();
                let path = segs[2..].join("/");
                return Ok(Target::Raw { owner, repo, git_ref, path });
            }
        }
        _ => {}
    }
    Ok(Target::Repo { owner, repo })
}

/* ------------------------------------------------------------------ */
/* 候选地址                                                            */
/* ------------------------------------------------------------------ */

fn mirror_candidates(env: &dyn Env, original: &str) -> Vec<Candidate> {
    let mirrors = env
        .setting("github_mirrors")
        .and_then(|v| v.as_array().cloned())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect::<Vec<_>>())
        .unwrap_or_default();
    let mut out: Vec<Candidate> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for tpl in mirrors {
        let url = if tpl.contains("{url}") {
            tpl.replace("{url}", original)
        } else {
            format!("{}{}", tpl.trim_end_matches('/'), original)
        };
        if seen.insert(url.clone()) {
            let label = tpl
                .split("://")
                .nth(1)
                .unwrap_or(&tpl)
                .split('/')
                .next()
                .unwrap_or("mirror")
                .to_string();
            let label = if tpl == "{url}" { "直连".to_string() } else { label };
            out.push(Candidate { label, url });
        }
    }
    if !seen.contains(original) {
        out.push(Candidate { label: "直连".into(), url: original.to_string() });
    }
    out
}

fn candidates_for(target: &Target, owner: &str, repo: &str, original: &str, env: &dyn Env) -> Vec<Candidate> {
    let mut cands: Vec<Candidate> = Vec::new();
    match target {
        Target::Raw { git_ref, path, .. } if !path.is_empty() => {
            // jsDelivr 对 Raw 文件最稳定，放最前
            let p = path.trim_start_matches('/');
            if git_ref.starts_with("refs/") || git_ref.contains('/') {
                cands.push(Candidate { label: "jsDelivr".into(), url: format!("https://cdn.jsdelivr.net/gh/{}/{}@{}/{}", owner, repo, git_ref, p) });
            } else {
                cands.push(Candidate { label: "jsDelivr".into(), url: format!("https://cdn.jsdelivr.net/gh/{}/{}@{}/{}", owner, repo, git_ref, p) });
                cands.push(Candidate { label: "fastly.jsDelivr".into(), url: format!("https://fastly.jsdelivr.net/gh/{}/{}@{}/{}", owner, repo, git_ref, p) });
            }
        }
        _ => {}
    }
    for c in mirror_candidates(env, original) {
        if !cands.iter().any(|x| x.url == c.url) {
            cands.push(c);
        }
    }
    cands
}

fn raw_url(owner: &str, repo: &str, git_ref: &str, path: &str) -> String {
    format!("https://raw.githubusercontent.com/{}/{}/{}/{}", owner, repo, git_ref, path.trim_start_matches('/'))
}

/* ------------------------------------------------------------------ */
/* 解析 Release                                                        */
/* ------------------------------------------------------------------ */

fn http_json(env: &dyn Env, url: &str) -> Result<Value, String> {
    let req = Request::get(url)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .ua("XDowloader")
        .timeout_ms(15_000);
    let resp = env.http().send(req).map_err(|e| e.to_string())?;
    if !resp.is_ok() {
        return Err(format!("GitHub API HTTP {}", resp.status));
    }
    resp.json().map_err(|e| e.to_string())
}

fn api_release(env: &dyn Env, owner: &str, repo: &str, tag: Option<&str>) -> Result<GhResolved, String> {
    let url = match tag {
        Some(t) => format!("https://api.github.com/repos/{}/{}/releases/tags/{}", owner, repo, crate::util::url_encode(t)),
        None => format!("https://api.github.com/repos/{}/{}/releases/latest", owner, repo),
    };
    let v = http_json(env, &url)?;
    let tag_name = v.get("tag_name").and_then(|x| x.as_str()).unwrap_or("").to_string();
    let title = v
        .get("name")
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("{} {}", owner, repo));
    let mut entries = Vec::new();
    if let Some(arr) = v.get("assets").and_then(|a| a.as_array()) {
        for a in arr {
            let name = a.get("name").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let size = a.get("size").and_then(|x| x.as_u64()).unwrap_or(0);
            let url = a
                .get("browser_download_url")
                .and_then(|x| x.as_str())
                .map(|s| s.to_string())
                .unwrap_or_else(|| format!("https://github.com/{}/{}/releases/download/{}/{}", owner, repo, tag_name, name));
            if name.is_empty() || url.is_empty() {
                continue;
            }
            let tgt = Target::Asset { owner: owner.to_string(), repo: repo.to_string(), tag: tag_name.clone(), file: name.clone() };
            let candidates = candidates_for(&tgt, owner, repo, &url, env);
            entries.push(GhEntry { name, size, url, candidates });
        }
    }
    Ok(GhResolved {
        owner: owner.to_string(),
        repo: repo.to_string(),
        tag: tag_name,
        title,
        entries,
        source: "api".into(),
    })
}

/// 从 `expanded_assets` HTML 片段解析资源链接（API 限流时的回退）。
fn parse_expanded_assets(html: &str, owner: &str, repo: &str, tag: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let marker = "/releases/download/";
    let mut idx = 0;
    while let Some(pos) = html[idx..].find(marker) {
        let abs = idx + pos;
        // 向前找到 href=" 的位置，取路径起点
        let start = match html[..abs].rfind("href=\"") {
            Some(h) => h + 6,
            None => abs,
        };
        let rest_start = html[start..].find('/').map(|p| start + p).unwrap_or(abs);
        let end = html[start..].find('"').map(|p| start + p).unwrap_or(html.len());
        let href = &html[rest_start..end];
        idx = end;
        if !href.contains(marker) {
            continue;
        }
        let after = href.splitn(2, marker).nth(1).unwrap_or("");
        let file_enc = after.splitn(2, '/').nth(1).unwrap_or("");
        if file_enc.is_empty() {
            continue;
        }
        let name = percent_decode(&file_enc)
            .map(|d| String::from_utf8_lossy(&d).to_string())
            .unwrap_or_else(|| file_enc.to_string());
        let full = if href.starts_with("http") {
            href.to_string()
        } else {
            format!("https://github.com{}", href)
        };
        if seen.insert(full.clone()) {
            out.push((sanitize_filename(&name), full));
        }
    }
    let _ = (owner, repo, tag);
    out
}

fn html_release(env: &dyn Env, owner: &str, repo: &str, tag: Option<&str>) -> Result<GhResolved, String> {
    // 找 tag：/releases/latest 会 302 到 /releases/tag/{tag}
    let tag = match tag {
        Some(t) => t.to_string(),
        None => {
            let latest = format!("https://github.com/{}/{}/releases/latest", owner, repo);
            let resp = env.http().send(Request::get(&latest).timeout_ms(15_000)).map_err(|e| e.to_string())?;
            if !resp.is_ok() {
                return Err(format!("获取最新 Release 失败（HTTP {}）", resp.status));
            }
            resp.url
                .split("/releases/tag/")
                .nth(1)
                .map(|s| s.split(['?', '#']).next().unwrap_or(s).to_string())
                .ok_or_else(|| "未找到最新 Release 标签".to_string())?
        }
    };
    let url = format!("https://github.com/{}/{}/releases/expanded_assets/{}", owner, repo, tag);
    let resp = env.http().send(Request::get(&url).timeout_ms(15_000)).map_err(|e| e.to_string())?;
    if !resp.is_ok() {
        return Err(format!("获取 Release 资源列表失败（HTTP {}）", resp.status));
    }
    let html = resp.text();
    let files = parse_expanded_assets(&html, owner, repo, &tag);
    if files.is_empty() {
        return Err(format!("Release {} 下没有找到可下载资源", tag));
    }
    let entries = files
        .into_iter()
        .map(|(name, url)| {
            let tgt = Target::Asset { owner: owner.to_string(), repo: repo.to_string(), tag: tag.clone(), file: name.clone() };
            let candidates = candidates_for(&tgt, owner, repo, &url, env);
            GhEntry { name, size: 0, url, candidates }
        })
        .collect();
    Ok(GhResolved {
        owner: owner.to_string(),
        repo: repo.to_string(),
        tag: tag.clone(),
        title: format!("{} {} {}", owner, repo, tag),
        entries,
        source: "html".into(),
    })
}

pub fn release_entries(env: &dyn Env, owner: &str, repo: &str, tag: Option<&str>) -> Result<GhResolved, String> {
    match api_release(env, owner, repo, tag) {
        Ok(r) if !r.entries.is_empty() => Ok(r),
        Ok(r) => {
            // API 可用但无资源（例如只发源码包）：回退 HTML 页通常也为空，此时给出归档提示
            let _ = html_release(env, owner, repo, tag);
            Ok(r)
        }
        Err(api_err) => match html_release(env, owner, repo, tag) {
            Ok(r) => Ok(r),
            Err(html_err) => Err(format!("解析 Release 失败：API {}；页面 {}", api_err, html_err)),
        },
    }
}

/* ------------------------------------------------------------------ */
/* 入口                                                                */
/* ------------------------------------------------------------------ */

pub fn resolve(env: &dyn Env, url: &str) -> Result<GhResolved, String> {
    match parse_target(url)? {
        Target::Release { owner, repo, tag } => release_entries(env, &owner, &repo, tag.as_deref()),
        Target::Repo { owner, repo } => release_entries(env, &owner, &repo, None),
        Target::Asset { owner, repo, tag, file } => {
            let original = format!("https://github.com/{}/{}/releases/download/{}/{}", owner, repo, tag, crate::util::url_encode(&file));
            let candidates = candidates_for(&Target::Asset { owner: owner.clone(), repo: repo.clone(), tag: tag.clone(), file: file.clone() }, &owner, &repo, &original, env);
            Ok(GhResolved {
                title: file.clone(),
                owner,
                repo,
                tag,
                entries: vec![GhEntry { name: sanitize_filename(&file), size: 0, url: original, candidates }],
                source: "direct".into(),
            })
        }
        Target::Raw { owner, repo, git_ref, path } => {
            let original = if path.is_empty() {
                // archive 链接
                format!("https://github.com/{}/{}/archive/{}.zip", owner, repo, git_ref)
            } else {
                raw_url(&owner, &repo, &git_ref, &path)
            };
            let name = if path.is_empty() {
                format!("{}-{}.zip", repo, git_ref.replace('/', "-"))
            } else {
                path.rsplit('/').next().unwrap_or("file").to_string()
            };
            let tgt = Target::Raw { owner: owner.clone(), repo: repo.clone(), git_ref: git_ref.clone(), path: path.clone() };
            let candidates = candidates_for(&tgt, &owner, &repo, &original, env);
            Ok(GhResolved {
                title: name.clone(),
                owner,
                repo,
                tag: git_ref,
                entries: vec![GhEntry { name: sanitize_filename(&name), size: 0, url: original, candidates }],
                source: "direct".into(),
            })
        }
    }
}

/// 并发探测全部候选地址，取最快可用者（首个成功后再等 200ms 收尾）。
pub fn pick(env: &dyn Env, entry: &GhEntry, timeout_ms: u64) -> Result<PickResult, String> {
    if entry.candidates.is_empty() {
        return Err("没有可用的镜像候选".into());
    }
    let (tx, rx) = mpsc::channel::<(String, String, Result<(u64, Option<String>, String), String>, u64)>();
    for cand in &entry.candidates {
        let tx = tx.clone();
        let url = cand.url.clone();
        let label = cand.label.clone();
        let http = env.http().clone();
        let _ = thread::Builder::new().name(format!("xd-gh-{}", label)).spawn(move || {
            let t0 = Instant::now();
            let r = probe(&http, &url, &[], timeout_ms).map(|p| (p.total, p.file_name, p.final_url)).map_err(|e| e.message);
            let _ = tx.send((label, url, r, t0.elapsed().as_millis() as u64));
        });
    }
    drop(tx);
    let hard_deadline = Instant::now() + Duration::from_millis(timeout_ms + 800);
    let mut rows: Vec<ProbeRow> = Vec::new();
    let mut first_ok: Option<Instant> = None;
    let mut got = 0usize;
    let total = entry.candidates.len();
    while got < total {
        let now = Instant::now();
        if now >= hard_deadline {
            break;
        }
        let mut deadline = hard_deadline;
        if let Some(t) = first_ok {
            let grace = t + Duration::from_millis(200);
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
                    Ok((size, name, _final_url)) => {
                        let _ = name;
                        rows.push(ProbeRow { label, url: url.clone(), ok: true, latency_ms: ms, size, message: "可用".into() });
                        if first_ok.is_none() {
                            first_ok = Some(Instant::now());
                        }
                    }
                    Err(e) => {
                        rows.push(ProbeRow { label, url, ok: false, latency_ms: ms, size: 0, message: e });
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => break,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    let best = rows
        .iter()
        .filter(|r| r.ok)
        .min_by_key(|r| r.latency_ms)
        .cloned();
    // 用原始候选构造最终 url 顺序：优先选最快可用候选的 url
    let best_row = match best {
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
    let size = if best_row.size > 0 { best_row.size } else { entry.size };
    Ok(PickResult {
        url: best_row.url,
        label: best_row.label,
        size,
        file_name: Some(entry.name.clone()),
        probes: rows,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_variants() {
        assert!(matches!(parse_target("https://github.com/a/b/releases/tag/v1.0").unwrap(), Target::Release { tag: Some(_), .. }));
        assert!(matches!(parse_target("https://github.com/a/b/releases/latest").unwrap(), Target::Release { tag: None, .. }));
        assert!(matches!(parse_target("https://github.com/a/b/releases/download/v1.0/x.zip").unwrap(), Target::Asset { .. }));
        assert!(matches!(parse_target("https://raw.githubusercontent.com/a/b/main/README.md").unwrap(), Target::Raw { .. }));
        assert!(matches!(parse_target("https://github.com/a/b/blob/main/src/x.rs").unwrap(), Target::Raw { .. }));
        assert!(matches!(parse_target("https://github.com/a/b/archive/refs/heads/main.zip").unwrap(), Target::Raw { .. }));
        assert!(matches!(parse_target("https://github.com/a/b").unwrap(), Target::Repo { .. }));
        assert!(parse_target("https://example.com/a/b").is_err());
    }

    #[test]
    fn expanded_assets_parse() {
        let html = r#"<a href="/o/r/releases/download/v1.2/%E6%B5%8B%E8%AF%95.zip" rel="nofollow"><span>测试.zip</span></a>
        <a href="/o/r/releases/download/v1.2/app.apk">app.apk</a>"#;
        let v = parse_expanded_assets(html, "o", "r", "v1.2");
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].0, "测试.zip");
        assert!(v[0].1.ends_with("/o/r/releases/download/v1.2/%E6%B5%8B%E8%AF%95.zip"));
    }
}

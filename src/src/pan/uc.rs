//! UC 网盘（drive.uc.cn）。
//!
//! 与夸克同源但接口域名/参数不同（2026-12 实测）：
//! - API 基址 `https://pc-api.uc.cn`，固定参数 `pr=UCBrowser&fr=pc`，Origin/Referer `https://drive.uc.cn`
//! - token：`POST /1/clouddrive/share/sharepage/token` body `{pwd_id, passcode}`
//! - 列表：`GET /1/clouddrive/share/sharepage/detail`
//! - 直链：`POST /1/clouddrive/file/download` body `{fids, pwd_id, stoken, fids_token}`
//!   游客返回 `code 31001 / HTTP 401`（仅允许单图）；登录 Cookie（WebView 网页登录或手动填写）
//!   统一同步进 CookieJar，由 HTTP 客户端按域（uc.cn）自动附带，解析器不再手工拼 Cookie 头。

use serde_json::{json, Value};

use super::{query_param, DirectLink, Entry, Env, Pan, PanError, PanKind, PanLink, PanResult, ShareSession};
use crate::net::{with_query, Request};
use crate::util::json::{arr, code_of, opt_str, str_or, u64_or};

pub struct Uc;

const API: &str = "https://pc-api.uc.cn";
const ORIGIN: &str = "https://drive.uc.cn";

impl Uc {
    fn api_get(env: &dyn Env, path: &str, params: &[(&str, &str)]) -> PanResult<Value> {
        let mut url = with_query(&format!("{}{}?pr=UCBrowser&fr=pc", API, path), params);
        // with_query 已带 ?，补一个无害占位避免空串
        if url.is_empty() {
            url = format!("{}{}?pr=UCBrowser&fr=pc", API, path);
        }
        let req = Request::get(url)
            .referer(&format!("{}/", ORIGIN))
            .origin(ORIGIN)
            .header("Accept", "application/json, text/plain, */*");
        let resp = env.http().send(req)?;
        if !resp.is_ok() {
            // UC 错误有时用 HTTP 401 + JSON body 表达
            if let Ok(v) = resp.json() {
                if code_of(&v) != i64::MIN {
                    return Ok(v);
                }
            }
            return Err(PanError::new("api", format!("UC 接口 HTTP {}", resp.status)));
        }
        Ok(resp.json()?)
    }

    /// 是否已具备 UC 登录态（手动 Cookie 或 CookieJar 里有 uc.cn 域 Cookie）。
    fn has_login(env: &dyn Env) -> bool {
        let manual = env
            .auth("uc")
            .and_then(|a| opt_str(&a, "cookie"))
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false);
        manual
            || env.http().jar.domain_names().iter().any(|d| {
                let d = d.trim_start_matches('.');
                d == "uc.cn" || d.ends_with(".uc.cn")
            })
    }

    fn map_err(v: &Value, passcode: &str, logged_in: bool) -> PanError {
        let code = code_of(v);
        let msg = opt_str(v, "message").unwrap_or_else(|| "UC 接口返回错误".into());
        let (k, text) = match code {
            41006 => ("not_found", "分享不存在或已失效".to_string()),
            41007 => ("passcode_wrong", "提取码错误".to_string()),
            41008 => ("passcode_required", "该分享需要提取码".to_string()),
            31001 | 401 => (
                "login_required",
                if logged_in {
                    "UC 登录态无效或已过期（31001），请重新在「账号」页网页登录 UC 网盘后再试".to_string()
                } else {
                    "该文件的直链需要登录 UC 账号（游客仅支持单图）。请在「账号」页网页登录 UC 网盘后重试".to_string()
                },
            ),
            _ => {
                if msg.contains("提取码") || msg.contains("密码") {
                    if passcode.is_empty() {
                        ("passcode_required", "该分享需要提取码".to_string())
                    } else {
                        ("passcode_wrong", "提取码错误".to_string())
                    }
                } else if msg.contains("不存在") || msg.contains("失效") || msg.contains("删除") {
                    ("not_found", format!("分享不存在或已失效（{}）", msg))
                } else if msg.contains("登录") {
                    ("login_required", format!("需要登录 UC 账号（{}）", msg))
                } else if msg.contains("违规") || msg.contains("屏蔽") {
                    ("blocked", format!("分享内容已被屏蔽（{}）", msg))
                } else {
                    ("api", format!("UC 接口错误({}): {}", code, msg))
                }
            }
        };
        PanError::new(k, text)
    }

    fn parse_entries(v: &Value) -> Vec<Entry> {
        arr(v, "data.list")
            .iter()
            .map(|it| Entry {
                id: str_or(it, "fid", ""),
                name: str_or(it, "file_name", "未命名"),
                size: u64_or(it, "size", 0),
                is_dir: it.get("dir").and_then(|d| d.as_bool()).unwrap_or(false),
                extra: json!({"fid_token": opt_str(it, "share_fid_token").unwrap_or_default()}),
            })
            .collect()
    }

    fn detail(env: &dyn Env, share_id: &str, stoken: &str, pdir_fid: &str, fid_token: &str) -> PanResult<Value> {
        let v = Self::api_get(
            env,
            "/1/clouddrive/share/sharepage/detail",
            &[
                ("pwd_id", share_id),
                ("stoken", stoken),
                ("pdir_fid", pdir_fid),
                ("force", "0"),
                ("_page", "1"),
                ("_size", "100"),
                ("_fetch_banner", "1"),
                ("_fetch_share", "1"),
                ("_fetch_total", "1"),
                ("share_fid_token", fid_token),
            ],
        )?;
        let code = code_of(&v);
        if code != 0 && code != i64::MIN {
            return Err(Self::map_err(&v, "", Self::has_login(env)));
        }
        Ok(v)
    }
}

impl Pan for Uc {
    fn kind(&self) -> PanKind {
        PanKind::Uc
    }

    fn detect(&self, url: &str) -> Option<PanLink> {
        let u = url.trim();
        let host = u.split("://").nth(1)?.split('/').next()?;
        if host != "drive.uc.cn" && host != "fast.uc.cn" && !host.ends_with(".drive.uc.cn") {
            return None;
        }
        let rest = u.split("/s/").nth(1)?;
        let id: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
        if id.is_empty() {
            return None;
        }
        Some(PanLink {
            kind: PanKind::Uc,
            url: u.to_string(),
            share_id: id,
            passcode: query_param(u, &["pwd", "passcode", "code"]),
        })
    }

    fn open(&self, env: &dyn Env, link: &PanLink, passcode: &str) -> PanResult<ShareSession> {
        let url = format!("{}/1/clouddrive/share/sharepage/token?pr=UCBrowser&fr=pc", API);
        let req = Request::post(url)
            .referer(&format!("{}/", ORIGIN))
            .origin(ORIGIN)
            .header("Accept", "application/json, text/plain, */*")
            .json(&json!({"pwd_id": link.share_id, "passcode": passcode}));
        let resp = env.http().send(req)?;
        let tv: Value = if resp.is_ok() {
            resp.json()?
        } else if let Ok(v) = resp.json() {
            v
        } else {
            return Err(PanError::new("api", format!("UC token HTTP {}", resp.status)));
        };
        let code = code_of(&tv);
        if code != 0 && code != i64::MIN {
            return Err(Self::map_err(&tv, passcode, Self::has_login(env)));
        }
        let stoken = opt_str(&tv, "data.stoken").ok_or_else(|| Self::map_err(&tv, passcode, Self::has_login(env)))?;

        let dv = Self::detail(env, &link.share_id, &stoken, "0", "")?;
        let entries = Self::parse_entries(&dv);
        let title = opt_str(&dv, "data.share.title")
            .or_else(|| opt_str(&dv, "data.share.share_name"))
            .or_else(|| entries.first().map(|e| e.name.clone()))
            .unwrap_or_else(|| format!("UC 分享 {}", link.share_id));

        Ok(ShareSession {
            kind: PanKind::Uc,
            share_id: link.share_id.clone(),
            passcode: passcode.to_string(),
            title,
            token: json!({"stoken": stoken}),
            entries,
            extra: json!({"origin": ORIGIN}),
        })
    }

    fn list_dir(&self, env: &dyn Env, sess: &ShareSession, dir: &Entry) -> PanResult<Vec<Entry>> {
        let stoken = opt_str(&sess.token, "stoken").unwrap_or_default();
        let fid_token = opt_str(&dir.extra, "fid_token").unwrap_or_default();
        let dv = Self::detail(env, &sess.share_id, &stoken, &dir.id, &fid_token)?;
        Ok(Self::parse_entries(&dv))
    }

    fn resolve(&self, env: &dyn Env, sess: &ShareSession, entry: &Entry) -> PanResult<DirectLink> {
        let stoken = opt_str(&sess.token, "stoken")
            .ok_or_else(|| PanError::new("api", "UC 会话缺少 stoken，请重新解析"))?;
        let fid_token = opt_str(&entry.extra, "fid_token").unwrap_or_default();
        // 注入到 CookieJar 的登录 Cookie 会由 HTTP 客户端按域自动附带；
        // 手动粘贴的 Cookie 由 Core::auth_set 同步进 Jar，这里无需再拼一次。

        let url = format!("{}/1/clouddrive/file/download?pr=UCBrowser&fr=pc", API);
        let body = json!({
            "fids": [entry.id],
            "pwd_id": sess.share_id,
            "stoken": stoken,
            "fids_token": [fid_token],
        });
        let req = Request::post(url)
            .referer(&format!("{}/", ORIGIN))
            .origin(ORIGIN)
            .header("Accept", "application/json, text/plain, */*")
            .json(&body);
        let resp = env.http().send(req)?;
        let v: Value = match resp.json() {
            Ok(v) => v,
            Err(_) => {
                return Err(PanError::new("api", format!("UC 下载接口返回非 JSON（HTTP {}）", resp.status)));
            }
        };
        let code = code_of(&v);
        if code == 31001 || code == 401 {
            return Err(Self::map_err(&v, &sess.passcode, Self::has_login(env)));
        }
        if code != 0 && code != i64::MIN {
            return Err(Self::map_err(&v, &sess.passcode, Self::has_login(env)));
        }
        // data 可能是数组或单个对象
        let items: Vec<&Value> = match v.get("data") {
            Some(Value::Array(a)) => a.iter().collect(),
            Some(o @ Value::Object(_)) => vec![o],
            _ => Vec::new(),
        };
        let first = items.first().copied();
        let dl = first
            .and_then(|f| opt_str(f, "download_url"))
            .filter(|s| !s.is_empty());
        let dl = match dl {
            Some(u) => u,
            None => {
                let msg = opt_str(&v, "message").unwrap_or_default();
                return Err(PanError::new(
                    "api",
                    format!("UC 未返回下载直链（{}）", if msg.is_empty() { "文件可能正在处理或受限" } else { &msg }),
                ));
            }
        };
        let name = first
            .and_then(|f| opt_str(f, "file_name"))
            .unwrap_or_else(|| entry.name.clone());
        let size = first.and_then(|f| u64_or(f, "size", 0).into()).filter(|s| *s > 0).unwrap_or(entry.size);
        Ok(DirectLink::new(dl)
            .header("Referer", &format!("{}/", ORIGIN))
            .file_name(name)
            .size(size))
    }
}

//! 夸克网盘（pan.quark.cn）。
//!
//! 协议（2026-12 实测）：
//! - token：`POST drive-pc.quark.cn/1/clouddrive/share/sharepage/token?pr=ucpro&fr=pc`
//!   body `{"pwd_id":<id>,"passcode":<pwd>}` → `data.stoken`
//! - 列表：`GET .../share/sharepage/detail`（`pwd_id, stoken, pdir_fid, share_fid_token, ...`）→ `data.list[]`
//! - 直链：`GET drive.quark.cn/1/clouddrive/share/sharepage/rich_text/preview`
//!   （`fid, fid_token, fr=h5, pr=ucpro, pwd_id, stoken`，Referer/Origin = `https://vt.quark.cn`）
//!   → `data.download_url`（`dl-c-*.drive.quark.cn`，含 `auth_key`，约 6 小时有效，游客可用）

use serde_json::{json, Value};

use super::{
    between, need_login, query_param, DirectLink, Entry, Env, Pan, PanError, PanKind, PanLink, PanResult,
    ShareSession,
};
use crate::net::{with_query, Request};
use crate::util::json::{arr, code_of, opt_str, str_or, u64_or};

pub struct Quark;

const ORIGIN: &str = "https://pan.quark.cn";
const API: &str = "https://drive-pc.quark.cn";
const PREVIEW_API: &str = "https://drive.quark.cn";

impl Quark {
    fn map_err(v: &Value, passcode: &str) -> PanError {
        let code = code_of(v);
        let msg = opt_str(v, "message").unwrap_or_else(|| "夸克接口返回错误".into());
        let kind = match code {
            41006 => "not_found",
            41007 => "passcode_wrong",
            41008 => "passcode_required",
            41010 => "blocked",
            _ => classify(&msg, passcode),
        };
        let text = match kind {
            "not_found" => format!("分享不存在或已失效（{}）", msg),
            "passcode_wrong" => format!("提取码错误（{}）", msg),
            "passcode_required" => "该分享需要提取码".to_string(),
            "blocked" => format!("分享内容已被屏蔽（{}）", msg),
            "login_required" => format!("需要登录夸克账号（{}）", msg),
            _ => format!("夸克接口错误({}): {}", code, msg),
        };
        PanError::new(kind, text)
    }

    fn detail(&self, env: &dyn Env, share_id: &str, stoken: &str, pdir_fid: &str, fid_token: &str) -> PanResult<Value> {
        let url = with_query(
            &format!("{}/1/clouddrive/share/sharepage/detail", API),
            &[
                ("pr", "ucpro"),
                ("fr", "pc"),
                ("pwd_id", share_id),
                ("stoken", stoken),
                ("pdir_fid", pdir_fid),
                ("force", "0"),
                ("_page", "1"),
                ("_size", "100"),
                ("_fetch_banner", "0"),
                ("_fetch_share", "1"),
                ("_fetch_total", "1"),
                ("_sort", "file_type:asc,file_name:asc"),
                ("share_fid_token", fid_token),
            ],
        );
        let req = Request::get(url)
            .referer(&format!("{}/", ORIGIN))
            .origin(ORIGIN)
            .header("Accept", "application/json, text/plain, */*");
        let resp = env.http().send(req)?;
        if !resp.is_ok() {
            return Err(PanError::new("api", format!("夸克 detail HTTP {}", resp.status)));
        }
        let v = resp.json()?;
        let code = code_of(&v);
        if code != 0 && code != i64::MIN {
            return Err(Self::map_err(&v, ""));
        }
        Ok(v)
    }

    fn parse_entries(v: &Value) -> Vec<Entry> {
        arr(v, "data.list")
            .iter()
            .map(|it| Entry {
                id: str_or(it, "fid", ""),
                name: str_or(it, "file_name", "未命名"),
                size: u64_or(it, "size", 0),
                is_dir: it.get("dir").map(|d| d.as_bool().unwrap_or(false)).unwrap_or(false),
                extra: json!({
                    "fid_token": opt_str(it, "share_fid_token").unwrap_or_default(),
                }),
            })
            .collect()
    }
}

fn classify(msg: &str, passcode: &str) -> &'static str {
    if msg.contains("提取码") || msg.contains("密码") {
        if passcode.is_empty() {
            "passcode_required"
        } else {
            "passcode_wrong"
        }
    } else if msg.contains("不存在") || msg.contains("已失效") || msg.contains("删除") {
        "not_found"
    } else if msg.contains("过期") || msg.contains("失效") {
        "expired"
    } else if msg.contains("违规") || msg.contains("屏蔽") || msg.contains("封禁") || msg.contains("安全") {
        "blocked"
    } else if msg.contains("登录") {
        "login_required"
    } else {
        "api"
    }
}

impl Pan for Quark {
    fn kind(&self) -> PanKind {
        PanKind::Quark
    }

    fn detect(&self, url: &str) -> Option<PanLink> {
        let u = url.trim();
        let host_ok = u.contains("://pan.quark.cn") || u.contains("://drive.quark.cn") || u.contains("://drive-pc.quark.cn");
        if !host_ok {
            return None;
        }
        let rest = u.split("/s/").nth(1)?;
        let id: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
        if id.is_empty() {
            return None;
        }
        Some(PanLink {
            kind: PanKind::Quark,
            url: u.to_string(),
            share_id: id,
            passcode: query_param(u, &["pwd", "passcode", "code"]),
        })
    }

    fn open(&self, env: &dyn Env, link: &PanLink, passcode: &str) -> PanResult<ShareSession> {
        let http = env.http();
        let token_url = format!("{}/1/clouddrive/share/sharepage/token?pr=ucpro&fr=pc", API);
        let req = Request::post(token_url)
            .referer(&format!("{}/", ORIGIN))
            .origin(ORIGIN)
            .header("Accept", "application/json, text/plain, */*")
            .json(&json!({"pwd_id": link.share_id, "passcode": passcode}));
        let resp = http.send(req)?;
        if !resp.is_ok() {
            return Err(PanError::new("api", format!("夸克 token HTTP {}", resp.status)));
        }
        let tv = resp.json()?;
        let code = code_of(&tv);
        if code != 0 && code != i64::MIN {
            return Err(Self::map_err(&tv, passcode));
        }
        let stoken = opt_str(&tv, "data.stoken").ok_or_else(|| Self::map_err(&tv, passcode))?;

        let dv = self.detail(env, &link.share_id, &stoken, "0", "")?;
        let entries = Self::parse_entries(&dv);
        // 标题：优先 share.title / share.share_name
        let title = opt_str(&dv, "data.share.title")
            .or_else(|| opt_str(&dv, "data.share.share_name"))
            .or_else(|| opt_str(&dv, "data.title"))
            .or_else(|| entries.first().map(|e| e.name.clone()))
            .unwrap_or_else(|| format!("夸克分享 {}", link.share_id));

        Ok(ShareSession {
            kind: PanKind::Quark,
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
        let dv = self.detail(env, &sess.share_id, &stoken, &dir.id, &fid_token)?;
        Ok(Self::parse_entries(&dv))
    }

    fn resolve(&self, env: &dyn Env, sess: &ShareSession, entry: &Entry) -> PanResult<DirectLink> {
        let stoken = opt_str(&sess.token, "stoken").ok_or_else(|| need_login(PanKind::Quark, "分享会话缺少 stoken，请重新解析"))?;
        let fid_token = opt_str(&entry.extra, "fid_token").unwrap_or_default();
        let url = with_query(
            &format!("{}/1/clouddrive/share/sharepage/rich_text/preview", PREVIEW_API),
            &[
                ("fid", &entry.id),
                ("fid_token", &fid_token),
                ("fr", "h5"),
                ("pr", "ucpro"),
                ("pwd_id", &sess.share_id),
                ("stoken", &stoken),
            ],
        );
        let req = Request::get(url)
            .referer("https://vt.quark.cn/")
            .origin("https://vt.quark.cn")
            .header("Accept", "application/json, text/plain, */*")
            .header("x-clouddrive-st", "null");
        let resp = env.http().send(req)?;
        let v = resp.json().map_err(|_| {
            PanError::new("api", format!("夸克预览接口返回非 JSON（HTTP {}）", resp.status))
        })?;
        let code = code_of(&v);
        if code == 0 || code == i64::MIN {
            if let Some(u) = opt_str(&v, "data.download_url").filter(|s| !s.is_empty()) {
                return Ok(DirectLink::new(u)
                    .header("Referer", "https://pan.quark.cn/")
                    .file_name(entry.name.clone())
                    .size(entry.size));
            }
        }
        let msg = opt_str(&v, "message").unwrap_or_default();
        // 回退：视频预览接口（部分文件 rich_text 不给链接但 video/preview 给）
        if let Some(dl) = self.try_video_preview(env, sess, entry, &stoken, &fid_token) {
            return Ok(dl);
        }
        if msg.contains("登录") || code == 31001 || code == 401 {
            return Err(need_login(PanKind::Quark, "该文件直链需要登录夸克账号"));
        }
        Err(PanError::new(
            "api",
            format!("夸克未返回下载直链（code {}，{}）", code, if msg.is_empty() { "文件可能为文件夹或受限" } else { &msg }),
        ))
    }
}

impl Quark {
    fn try_video_preview(&self, env: &dyn Env, sess: &ShareSession, entry: &Entry, stoken: &str, fid_token: &str) -> Option<DirectLink> {
        let url = with_query(
            &format!("{}/1/clouddrive/share/sharepage/video/preview", PREVIEW_API),
            &[
                ("fid", &entry.id),
                ("fid_token", fid_token),
                ("fr", "h5"),
                ("pr", "ucpro"),
                ("pwd_id", &sess.share_id),
                ("stoken", stoken),
            ],
        );
        let req = Request::get(url)
            .referer("https://vt.quark.cn/")
            .origin("https://vt.quark.cn")
            .header("Accept", "application/json, text/plain, */*");
        let resp = env.http().send(req).ok()?;
        let v = resp.json().ok()?;
        let u = opt_str(&v, "data.download_url")
            .or_else(|| opt_str(&v, "data.video_info.download_url"))
            .or_else(|| opt_str(&v, "data.play_url"))?;
        if u.is_empty() {
            return None;
        }
        Some(
            DirectLink::new(u)
                .header("Referer", "https://pan.quark.cn/")
                .file_name(entry.name.clone())
                .size(entry.size),
        )
    }
}

#[allow(dead_code)]
fn _unused(hay: &str) -> Option<&str> {
    between(hay, "<title>", "</title>")
}

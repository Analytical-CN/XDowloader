//! 百度网盘（pan.baidu.com）。
//!
//! 协议（2026-12 实测）：
//! - 列表：先 `GET https://pan.baidu.com/` → `POST /share/verify?surl=…`（form `pwd=`，拿 `randsk`/`BDCLND`）
//!   → `GET /s/1{surl}?pwd=` → `POST /share/wxlist?channel=weixin&version=2.2.2&clienttype=25&web=1`
//!   （UA `netdisk`，form `shorturl=1{surl}&dir=&root=1&pwd=&page=1&num=100&order=time`）
//!   返回 `data.list[]`（`fs_id, server_filename, size, isdir, path`）以及 `shareid / uk / seckey / title`
//! - 直链：`GET /share/tplconfig?surl=1{surl}&fields=sign,timestamp&…`（UA `netdisk;pan.baidu.com`，逗号不编码）
//!   → `POST /api/sharedownload?…&sign=&timestamp=&web=1`（form：`encrypt=0, extra={"sekey":urldecode(seckey)},
//!   fid_list=[fs_id], primaryid=shareid, uk=uk, product=share, type=nolimit`）
//!   匿名会返回 `errno 9019 need verify`；必须带登录 Cookie（BDUSS/STOKEN）+ bdstoken。
//!   登录 Cookie 通过 WebView 网页登录获取（`auth.baidu.cookie`），核心启动时也导入 CookieJar。

use serde_json::{json, Value};

use super::{need_login, query_param, DirectLink, Entry, Env, Pan, PanError, PanKind, PanLink, PanResult, ShareSession};
use crate::net::{with_raw_query, Request};
use crate::util::json::{arr, opt_i64, opt_str, str_or, u64_or};
use crate::util::{now_ms, url_encode};

pub struct Baidu;

const HOME: &str = "https://pan.baidu.com";
/// 登录态 Cookie 名。百度对「带登录 Cookie 访问分享页」有风控（errno 9019/-6 等），
/// 因此分享访客流程（首页/verify/分享页/wxlist/tplconfig）一律不带它们，
/// 只在取直链（loginStatus / sharedownload）时携带。
const LOGIN_COOKIE_NAMES: &[&str] = &["BDUSS", "STOKEN", "PTOKEN", "PANPSC", "BDUSS_BFESS", "STOKEN_BFESS", "PANWEB"];
const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/131.0.0.0 Safari/537.36";
const UA_NETDISK: &str = "netdisk";

impl Baidu {
    fn map_errno(v: &Value, passcode: &str, stage: &str) -> PanError {
        let errno = opt_i64(v, "errno").unwrap_or(i64::MIN);
        let msg = opt_str(v, "err_msg").or_else(|| opt_str(v, "show_msg")).or_else(|| opt_str(v, "msg")).unwrap_or_default();
        let (code, text) = match errno {
            0 => ("ok", String::new()),
            -9 | -12 => {
                if passcode.is_empty() {
                    ("passcode_required", "该分享需要提取码".into())
                } else {
                    ("passcode_wrong", "提取码错误".into())
                }
            }
            -7 => ("not_found", "分享文件不存在或已删除".into()),
            -8 => ("expired", "分享已过期".into()),
            105 => ("not_found", "分享地址无效".into()),
            9019 | 9013 | 31066 => (
                "risk_control",
                format!("百度网盘触发安全验证（errno {}），请登录百度账号后重试，或稍后再试", errno),
            ),
            2 => ("api", format!("{}失败：参数错误（errno 2）", stage)),
            _ => {
                let m = if msg.is_empty() { format!("errno {}", errno) } else { format!("errno {} {}", errno, msg) };
                if msg.contains("登录") {
                    ("login_required", format!("百度网盘需要登录（{}）", m))
                } else {
                    ("api", format!("{}失败：{}", stage, m))
                }
            }
        };
        PanError::new(code, if text.is_empty() { format!("{}失败（errno {}）", stage, errno) } else { text })
    }

    fn surl_of(share_id: &str) -> &str {
        share_id.trim_start_matches('1')
    }

    fn wxlist(env: &dyn Env, surl: &str, pwd: &str, dir: &str) -> PanResult<Value> {
        let url = format!("{}/share/wxlist?channel=weixin&version=2.2.2&clienttype=25&web=1", HOME);
        let req = Request::post(url)
            .ua(UA_NETDISK)
            .skip_jar_cookies(LOGIN_COOKIE_NAMES)
            .referer(&format!("{}/s/1{}", HOME, surl))
            .header("Accept", "application/json, text/plain, */*")
            .form(&[
                ("shorturl", &format!("1{}", surl)),
                ("dir", dir),
                ("root", "1"),
                ("pwd", pwd),
                ("page", "1"),
                ("num", "100"),
                ("order", "time"),
            ]);
        let resp = env.http().send(req)?;
        if !resp.is_ok() {
            return Err(PanError::new("api", format!("百度 wxlist HTTP {}", resp.status)));
        }
        let v = resp.json().map_err(|_| PanError::new("api", "百度 wxlist 返回非 JSON（可能触发了验证页）"))?;
        let errno = opt_i64(&v, "errno").unwrap_or(0);
        if errno != 0 {
            return Err(Self::map_errno(&v, pwd, "读取分享列表"));
        }
        Ok(v)
    }

    fn parse_entries(v: &Value) -> Vec<Entry> {
        arr(v, "data.list")
            .iter()
            .map(|it| {
                let is_dir = crate::util::json::is_true(it, "isdir");
                Entry {
                    id: str_or(it, "fs_id", ""),
                    name: str_or(it, "server_filename", "未命名"),
                    size: u64_or(it, "size", 0),
                    is_dir,
                    extra: json!({
                        "path": opt_str(it, "path").unwrap_or_default(),
                        "md5": opt_str(it, "md5").unwrap_or_default(),
                    }),
                }
            })
            .collect()
    }

    fn base_cookie(env: &dyn Env) -> Option<String> {
        env.auth("baidu").and_then(|a| opt_str(&a, "cookie")).filter(|s| !s.trim().is_empty())
    }

    /// 完整的百度 Cookie 头：登录 Cookie（auth）+ 核心 CookieJar 中 baidu 域 Cookie。
    fn cookie_header(env: &dyn Env) -> Option<String> {
        let mut parts: Vec<String> = Vec::new();
        if let Some(c) = Self::base_cookie(env) {
            parts.push(c);
        }
        for name in ["BDUSS", "STOKEN", "BDCLND", "PANPSC"] {
            if let Some(v) = env.http().jar.get("baidu.com", name) {
                let already = parts.iter().any(|p| p.contains(&format!("{}=", name)));
                if !already {
                    parts.push(format!("{}={}", name, v));
                }
            }
        }
        if parts.is_empty() {
            None
        } else {
            Some(parts.join("; "))
        }
    }
}

impl Pan for Baidu {
    fn kind(&self) -> PanKind {
        PanKind::Baidu
    }

    fn detect(&self, url: &str) -> Option<PanLink> {
        let u = url.trim();
        let host = u.split("://").nth(1)?.split('/').next()?.to_ascii_lowercase();
        if host != "pan.baidu.com" && host != "yun.baidu.com" {
            return None;
        }
        let rest = u.split("/s/").nth(1)?;
        let seg = rest.split(|c| c == '?' || c == '#' || c == '/').next().unwrap_or(rest);
        let surl = seg.trim_start_matches('1').to_string();
        if surl.is_empty() {
            return None;
        }
        Some(PanLink {
            kind: PanKind::Baidu,
            url: u.to_string(),
            share_id: surl,
            passcode: query_param(u, &["pwd", "passcode", "code"]),
        })
    }

    fn open(&self, env: &dyn Env, link: &PanLink, passcode: &str) -> PanResult<ShareSession> {
        let surl = Self::surl_of(&link.share_id).to_string();
        // 进入首页，拿 BAIDUID 等基础 Cookie
        let _ = env
            .http()
            .send(Request::get(format!("{}/", HOME)).skip_jar_cookies(LOGIN_COOKIE_NAMES).timeout_ms(15_000));
        // 校验提取码
        let t = now_ms();
        let verify_url = format!(
            "{}/share/verify?surl={}&t={}&channel=chunlei&web=1&app_id=250528&clienttype=0",
            HOME, surl, t
        );
        let vreq = Request::post(verify_url)
            .skip_jar_cookies(LOGIN_COOKIE_NAMES)
            .referer(&format!("{}/", HOME))
            .header("Accept", "application/json, text/plain, */*")
            .form(&[("pwd", passcode), ("vcode", ""), ("vcode_str", "")]);
        let vresp = env.http().send(vreq)?;
        if !vresp.is_ok() {
            return Err(PanError::new("api", format!("百度 verify HTTP {}", vresp.status)));
        }
        let vv: Value = vresp.json().map_err(|_| PanError::new("api", "百度 verify 返回非 JSON"))?;
        let errno = opt_i64(&vv, "errno").unwrap_or(0);
        if errno != 0 {
            return Err(Self::map_errno(&vv, passcode, "校验提取码"));
        }
        // 打开分享页（写入 BDCLND）
        let _ = env.http().send(
            Request::get(format!("{}/s/1{}?pwd={}", HOME, surl, url_encode(passcode)))
                .skip_jar_cookies(LOGIN_COOKIE_NAMES)
                .referer(&format!("{}/", HOME)),
        );
        // 分享页里的 yunData 有时带 bdstoken（登录态）
        let wv = Self::wxlist(env, &surl, passcode, "")?;
        let data = wv.get("data").cloned().unwrap_or(Value::Null);
        let entries = Self::parse_entries(&wv);
        let title = opt_str(&data, "title")
            .filter(|s| !s.is_empty())
            .or_else(|| entries.first().map(|e| e.name.clone()))
            .unwrap_or_else(|| format!("百度分享 {}", surl));
        let shareid = opt_str(&data, "shareid").unwrap_or_default();
        let uk = opt_str(&data, "uk").unwrap_or_default();
        let seckey = opt_str(&data, "seckey").unwrap_or_default();
        Ok(ShareSession {
            kind: PanKind::Baidu,
            share_id: surl.clone(),
            passcode: passcode.to_string(),
            title,
            token: json!({
                "surl": surl,
                "shareid": shareid,
                "uk": uk,
                "seckey": seckey,
            }),
            entries,
            extra: json!({}),
        })
    }

    fn list_dir(&self, env: &dyn Env, sess: &ShareSession, dir: &Entry) -> PanResult<Vec<Entry>> {
        let surl = opt_str(&sess.token, "surl").unwrap_or_else(|| Self::surl_of(&sess.share_id).to_string());
        let path = opt_str(&dir.extra, "path").unwrap_or_default();
        let wv = Self::wxlist(env, &surl, &sess.passcode, &path)?;
        Ok(Self::parse_entries(&wv))
    }

    fn resolve(&self, env: &dyn Env, sess: &ShareSession, entry: &Entry) -> PanResult<DirectLink> {
        if entry.is_dir {
            return Err(PanError::new("unsupported", "百度目录请展开后选择具体文件"));
        }
        let surl = opt_str(&sess.token, "surl").unwrap_or_else(|| Self::surl_of(&sess.share_id).to_string());
        let shareid = opt_str(&sess.token, "shareid").unwrap_or_default();
        let uk = opt_str(&sess.token, "uk").unwrap_or_default();
        let seckey = opt_str(&sess.token, "seckey").unwrap_or_default();

        // 登录检查
        let cookie = Self::cookie_header(env);
        let has_bduss = cookie.as_ref().map(|c| c.contains("BDUSS=")).unwrap_or(false)
            || env.http().jar.get("baidu.com", "BDUSS").is_some();
        if !has_bduss {
            return Err(need_login(PanKind::Baidu, "百度网盘直链必须携带登录 Cookie（BDUSS/STOKEN）"));
        }

        // 取 bdstoken，并顺便校验登录是否真的有效：
        // 百度会给游客也发 BDUSS（匿名 Cookie），仅凭“有 BDUSS”不能判断已登录；
        // 未登录时 loginStatus 的 data.login_status 为空对象，且 sharedownload 必返回 9019 风控。
        let mut bdstoken = String::new();
        let mut login_status_known = false;
        let mut logged_in = false;
        match env.http().send(
            Request::get(format!("{}/api/loginStatus?clienttype=0&app_id=250528&web=1", HOME))
                .referer(&format!("{}/", HOME))
                .timeout_ms(15_000),
        ) {
            Ok(r) => {
                if let Ok(j) = r.json() {
                    login_status_known = true;
                    let ls = j.get("data").and_then(|d| d.get("login_status"));
                    logged_in = ls
                        .and_then(|v| v.as_object())
                        .map(|o| !o.is_empty())
                        .unwrap_or(false);
                    bdstoken = opt_str(&j, "data.login_status.bdstoken")
                        .or_else(|| opt_str(&j, "data.bdstoken"))
                        .or_else(|| opt_str(&j, "bdstoken"))
                        .unwrap_or_default();
                    if !bdstoken.is_empty() {
                        logged_in = true;
                    }
                }
            }
            Err(_) => {}
        }
        if login_status_known && !logged_in {
            return Err(need_login(
                PanKind::Baidu,
                "百度登录已失效：loginStatus 显示未登录（BDUSS 可能只是游客 Cookie 或网页会话已过期）。请在「账号」页重新网页登录百度网盘（登录成功后再点完成登录）",
            ));
        }

        // sign / timestamp（逗号不能编码，surl 必须带 1 前缀）
        let raw_q = format!(
            "surl=1{}&fields=sign,timestamp&channel=chunlei&web=1&app_id=250528&clienttype=0",
            surl
        );
        let tpl_url = with_raw_query(&format!("{}/share/tplconfig", HOME), &raw_q);
        let tpl = env
            .http()
            .send(
                Request::get(tpl_url)
                    .ua("netdisk;pan.baidu.com")
                    .skip_jar_cookies(LOGIN_COOKIE_NAMES)
                    .referer(&format!("{}/s/1{}", HOME, surl))
                    .header("Accept", "application/json, text/plain, */*"),
            )?
            .json()
            .map_err(|_| PanError::new("api", "百度 tplconfig 返回非 JSON"))?;
        let terrno = opt_i64(&tpl, "errno").unwrap_or(0);
        if terrno != 0 {
            return Err(Self::map_errno(&tpl, &sess.passcode, "获取签名"));
        }
        let sign = opt_str(&tpl, "data.sign").unwrap_or_default();
        let timestamp = opt_str(&tpl, "data.timestamp").unwrap_or_default();

        // sharedownload
        let sekey = crate::util::percent_decode(&seckey)
            .map(|d| String::from_utf8_lossy(&d).to_string())
            .unwrap_or_else(|| seckey.clone());
        let extra = serde_json::to_string(&json!({"sekey": sekey})).unwrap_or_else(|_| "{}".into());
        let fid_list = serde_json::to_string(&vec![entry.id.parse::<i64>().unwrap_or(0)]).unwrap_or_else(|_| "[]".into());
        let mut dl_url = format!(
            "{}/api/sharedownload?app_id=250528&channel=chunlei&clienttype=12&sign={}&timestamp={}&web=1",
            HOME, url_encode(&sign), url_encode(&timestamp)
        );
        if !bdstoken.is_empty() {
            dl_url.push_str(&format!("&bdstoken={}", url_encode(&bdstoken)));
        }
        let mut req = Request::post(dl_url)
            .ua(UA)
            .skip_jar_cookies(LOGIN_COOKIE_NAMES)
            .referer(&format!("{}/s/1{}", HOME, surl))
            .header("Accept", "application/json, text/plain, */*")
            .form(&[
                ("encrypt", "0"),
                ("extra", &extra),
                ("fid_list", &fid_list),
                ("primaryid", &shareid),
                ("uk", &uk),
                ("product", "share"),
                ("type", "nolimit"),
            ]);
        if let Some(c) = &cookie {
            req = req.header("Cookie", c);
        }
        let resp = env.http().send(req)?;
        let dv: Value = match resp.json() {
            Ok(v) => v,
            Err(_) => {
                let preview: String = resp.text().chars().take(160).collect();
                return Err(PanError::new("api", format!("百度 sharedownload 返回非 JSON（HTTP {}）：{}", resp.status, preview)));
            }
        };
        let errno = opt_i64(&dv, "errno").unwrap_or(0);
        if errno != 0 {
            let e = Self::map_errno(&dv, &sess.passcode, "获取下载直链");
            if e.code == "risk_control" {
                return Err(PanError::new(
                    "risk_control",
                    "百度网盘风控拦截了直链请求（errno 9019）。请确认已通过网页登录百度账号；若仍失败请稍后再试或更换网络。",
                ));
            }
            return Err(e);
        }
        let dlink = opt_str(&dv, "data.list.0.dlink")
            .or_else(|| opt_str(&dv, "list.0.dlink"))
            .or_else(|| opt_str(&dv, "dlink"))
            .filter(|s| !s.is_empty());
        let dlink = match dlink {
            Some(d) => d,
            None => {
                // errno 0 但无 dlink：可能文件过大 / 需要客户端
                return Err(PanError::new("api", "百度未返回下载直链（可能需要客户端或账号受限）"));
            }
        };
        let mut dl = DirectLink::new(dlink).file_name(entry.name.clone()).size(entry.size);
        dl = dl.header("User-Agent", "netdisk");
        if let Some(c) = &cookie {
            dl = dl.header("Cookie", c);
        }
        dl = dl.header("Referer", &format!("{}/", HOME));
        Ok(dl)
    }
}

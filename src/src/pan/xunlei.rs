//! 迅雷云盘（pan.xunlei.com）。
//!
//! 游客链路（2026-12 实测可用）：
//! - `GET https://api-pan.xunlei.com/drive/v1/share?share_id=&pass_code=&…`（需 `x-captcha-token`）
//! - `GET /drive/v1/share/detail?share_id=&parent_id=&pass_code_token=…` 翻目录
//! - captcha_token：`POST https://xluser-ssl.xunlei.com/v1/shield/captcha/init`，
//!   `captcha_sign = "1." + md5 链(client_id+client_version+package_name+device_id+ts, 逐盐)`，
//!   TTL 300s，绑定 device_id 与 action。
//!
//! 直链：分享态 `web_content_link` 通常为空（压缩包等）。
//! 登录态（`auth.xunlei.authorization`，网页登录获得 Bearer）：
//! - 同号：`GET /drive/v1/files/{id}?space=&usage=CONSUME` 直接取链（压缩类需先 rename 一次）
//! - 非同号：`POST /drive/v1/settings {restore_path}` → 1s → `POST /drive/v1/share/restore`
//!   → `params.trace_file_ids` 映射我盘 id → GET `/files/{id}`。

use std::thread::sleep;
use std::time::Duration;

use serde_json::{json, Value};

use super::{need_login, normalize_bearer_token, query_param, DirectLink, Entry, Env, Pan, PanError, PanKind, PanLink, PanResult, ShareSession};
use crate::net::{with_query, Request};
use crate::util::json::{arr, opt_bool, opt_i64, opt_str, str_or, u64_or};
use crate::util::{md5_hex, now_ms, rand_hex};

pub struct Xunlei;

const CID: &str = "Xp6vsxz_7IYVw2BB";
/// 迅雷网页端 client_id：带网页登录态（Authorization）调用 API 时必须使用它，
/// 否则返回 `captcha_invalid: client_id not match`。captcha_token 仍可用 alist 身份申请（实测通用）。
const WEB_CID: &str = "Xqp0kJBXWhwaTpB6";
const CVER: &str = "8.31.0.9726";
const PKG: &str = "com.xunlei.downloadprovider";
const UA: &str = "ANDROID-com.xunlei.downloadprovider/8.31.0.9726 netWorkType/5G appid/40 deviceName/Xiaomi_M2004j7ac deviceModel/M2004J7AC OSVersion/12 protocolVersion/301 platformVersion/10 sdkVersion/512000 Oauth2Client/0.9 (Linux 4_14_186-perf-gddfs8vbb238b) (JAVA 0)";
const API: &str = "https://api-pan.xunlei.com";
const CAPTCHA_URL: &str = "https://xluser-ssl.xunlei.com/v1/shield/captcha/init";
const SALTS: [&str; 10] = [
    "9uJNVj/wLmdwKrJaVj/omlQ",
    "Oz64Lp0GigmChHMf/6TNfxx7O9PyopcczMsnf",
    "Eb+L7Ce+Ej48u",
    "jKY0",
    "ASr0zCl6v8W4aidjPK5KHd1Lq3t+vBFf41dqv5+fnOd",
    "wQlozdg6r1qxh0eRmt3QgNXOvSZO6q/GXK",
    "gmirk+ciAvIgA/cxUUCema47jr/YToixTT+Q6O",
    "5IiCoM9B1/788ntB",
    "P07JH0h6qoM6TSUAK2aL9T5s2QBVeY9JWvalf",
    "+oK0AN",
];

fn captcha_sign(device_id: &str, ts_ms: u64) -> String {
    let mut h = format!("{}{}{}{}{}", CID, CVER, PKG, device_id, ts_ms);
    for salt in SALTS {
        h = md5_hex(format!("{}{}", h, salt).as_bytes());
    }
    format!("1.{}", h)
}

/// 取某 action 的 captcha_token（每次现取；调用频率低，不缓存也足够）。
fn captcha_token(env: &dyn Env, device_id: &str, action: &str) -> PanResult<String> {
    let ts = now_ms();
    let body = json!({
        "client_id": CID,
        "action": action,
        "device_id": device_id,
        "meta": {
            "username": "",
            "phone_number": "",
            "email": "",
            "package_name": PKG,
            "client_version": CVER,
            "captcha_sign": captcha_sign(device_id, ts),
            "timestamp": ts.to_string(),
            "user_id": "0"
        },
        "redirect_uri": "xlaccsdk01://xunlei.com/callback?state=harbor"
    });
    let req = Request::post(CAPTCHA_URL)
        .ua(UA)
        .header("content-type", "text/plain;charset=UTF-8")
        .header("accept", "*/*")
        .header("x-client-id", CID)
        .header("x-device-id", device_id)
        .body(serde_json::to_vec(&body).unwrap_or_default());
    let resp = env.http().send(req)?;
    let v: Value = resp.json().map_err(|_| {
        PanError::new("api", format!("迅雷 captcha 接口返回非 JSON（HTTP {}）", resp.status))
    })?;
    opt_str(&v, "captcha_token")
        .filter(|s| !s.is_empty())
        .ok_or_else(|| PanError::new("api", format!("迅雷 captcha 获取失败：{}", opt_str(&v, "error_description").or_else(|| opt_str(&v, "error")).unwrap_or_default())))
}

/// 校验网页身份（由登录页钩子捕获的 captcha/init 请求体）是否完整。
fn web_sign_valid(w: &Value) -> bool {
    let cid = opt_str(w, "client_id").unwrap_or_default();
    let dev = opt_str(w, "device_id").unwrap_or_default();
    let sign = opt_str(w, "meta.captcha_sign").unwrap_or_default();
    !cid.is_empty() && !dev.is_empty() && !sign.is_empty()
}

/// 用网页端捕获的身份（client_id/device_id/meta.captcha_sign…）申请 captcha_token。
/// 登录态（web access_token）请求严格校验三者 client_id 一致，必须走这条路径。
fn captcha_token_web(env: &dyn Env, ws: &Value, action: &str) -> PanResult<String> {
    let cid = opt_str(ws, "client_id").unwrap_or_else(|| WEB_CID.to_string());
    let dev = opt_str(ws, "device_id").unwrap_or_default();
    let meta = ws.get("meta").cloned().unwrap_or_else(|| json!({}));
    let redirect = opt_str(ws, "redirect_uri")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "xlaccsdk01://xunlei.com/callback?state=harbor".to_string());
    let body = json!({
        "client_id": cid,
        "action": action,
        "device_id": dev,
        "meta": meta,
        "redirect_uri": redirect
    });
    let req = Request::post(CAPTCHA_URL)
        .ua(UA)
        .header("content-type", "text/plain;charset=UTF-8")
        .header("accept", "*/*")
        .header("x-client-id", &cid)
        .header("x-device-id", &dev)
        .body(serde_json::to_vec(&body).unwrap_or_default());
    let resp = env.http().send(req)?;
    let v: Value = resp.json().map_err(|_| {
        PanError::new("api", format!("迅雷 captcha(网页身份) 接口返回非 JSON（HTTP {}）", resp.status))
    })?;
    opt_str(&v, "captcha_token")
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            PanError::new(
                "api",
                format!(
                    "迅雷 captcha(网页身份) 获取失败：{}",
                    opt_str(&v, "error_description").or_else(|| opt_str(&v, "error")).unwrap_or_default()
                ),
            )
        })
}

fn device_id(sess: &ShareSession) -> String {
    opt_str(&sess.token, "device_id")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| rand_hex(16))
}

/// 登录态 Authorization 头值（支持纯 token / Bearer / 完整头 / JSON / 带引号内容）。
fn auth_header(env: &dyn Env) -> Option<String> {
    let a = env.auth("xunlei")?;
    let raw = opt_str(&a, "authorization").or_else(|| opt_str(&a, "token"))?;
    normalize_bearer_token(&raw)
}

struct ApiCtx<'a> {
    env: &'a dyn Env,
    device_id: String,
    auth: Option<String>,
    /// 登录页捕获的网页端 captcha 身份（client_id/device_id/meta.captcha_sign…）
    web_sign: Option<Value>,
}

impl<'a> ApiCtx<'a> {
    /// 游客上下文：列表/目录接口一律不带 Authorization（分享接口对登录态 client_id 校验更严）
    fn guest(env: &'a dyn Env, sess: &ShareSession) -> Self {
        Self { env, device_id: device_id(sess), auth: None, web_sign: None }
    }

    /// 登录态上下文：Authorization + 网页端身份（缺失网页身份时退回 alist 身份）
    fn login(env: &'a dyn Env, sess: &ShareSession) -> Self {
        let auth = auth_header(env);
        let web_sign = env
            .auth("xunlei")
            .and_then(|a| a.get("web_sign").cloned())
            .filter(web_sign_valid);
        Self { env, device_id: device_id(sess), auth, web_sign }
    }

    fn call(&self, method: &str, path: &str, params: &[(&str, &str)], action: &str, body: Option<&Value>) -> PanResult<Value> {
        // 身份选择：
        // - 游客：alist 身份（自造 captcha_sign）+ 无 Authorization
        // - 登录 + 捕获到网页身份：网页 client_id + 网页 captcha 身份 + Authorization（严格校验才能过）
        // - 登录但缺网页身份：退回 alist 身份 + Authorization（仅部分接口可用，严格接口会提示 captcha_invalid）
        let mut device_id = self.device_id.clone();
        let (token, cid): (String, String) = if self.auth.is_some() {
            if let Some(ws) = &self.web_sign {
                // 网页身份请求：x-device-id 必须与 captcha 身份里的 device_id 一致
                if let Some(d) = opt_str(ws, "device_id").filter(|d| !d.is_empty()) {
                    device_id = d;
                }
                (
                    captcha_token_web(self.env, ws, action)?,
                    opt_str(ws, "client_id").unwrap_or_else(|| WEB_CID.to_string()),
                )
            } else {
                (captcha_token(self.env, &self.device_id, action)?, CID.to_string())
            }
        } else {
            (captcha_token(self.env, &self.device_id, action)?, CID.to_string())
        };
        let url = with_query(&format!("{}{}", API, path), params);
        let mut req = Request::new(method, url)
            .ua(UA)
            .header("accept", "application/json")
            .header("content-type", "application/json")
            .header("x-client-id", cid)
            .header("x-device-id", &device_id)
            .header("x-captcha-token", &token)
            .origin("https://pan.xunlei.com")
            .referer("https://pan.xunlei.com/")
            .timeout_ms(25_000);
        if let Some(a) = &self.auth {
            req = req.header("Authorization", a);
        }
        if let Some(b) = body {
            req = req.body(serde_json::to_vec(b).unwrap_or_default());
        }
        let resp = self.env.http().send(req)?;
        let status = resp.status;
        if std::env::var("XD_DEBUG").is_ok() {
            eprintln!("[xunlei] {} {} -> HTTP {} {}", method, path, status, String::from_utf8_lossy(&resp.body[..resp.body.len().min(300)]));
        }
        let v: Value = match resp.json() {
            Ok(v) => v,
            Err(_) => {
                if status == 401 {
                    return Err(need_login(PanKind::Xunlei, "登录态已失效或未提供 Authorization"));
                }
                return Err(PanError::new("api", format!("迅雷接口 {} 返回非 JSON（HTTP {}）", path, status)));
            }
        };
        if status == 401 {
            return Err(need_login(PanKind::Xunlei, "登录态已失效或未授权"));
        }
        // 错误对象：{"error":"...","error_code":..} / {"code":..,"message":..}
        // 注意：restore 失败时仍会带 restore_status 字段，故还要看 error 是否非空且非 OK。
        if let Some(err) = opt_str(&v, "error") {
            if !err.is_empty() && err != "OK" {
                let code = opt_i64(&v, "error_code").filter(|c| *c != 0);
                return Err(map_api_error(&err, opt_str(&v, "error_description").as_deref(), code));
            }
        }
        Ok(v)
    }
}

fn map_api_error(err: &str, desc: Option<&str>, code: Option<i64>) -> PanError {
    let full = match desc {
        Some(d) if !d.is_empty() => format!("{} ({})", err, d),
        _ => err.to_string(),
    };
    let lower = full.to_ascii_lowercase();
    let c = code.unwrap_or(0);
    // 迅雷业务错误码（见 /tmp 参考 & 开源项目实录）：
    //   11 = task_daily_create_limit「您今日的免费使用次数已达上限」——转存/云添加类每日限额，与登录态无关
    //   9  = 验证码过期；10/16/4121/4122 = 登录令牌过期；5 = 文件不存在
    if c == 11 || lower.contains("task_daily_create_limit") || full.contains("免费使用次数") {
        return PanError::new(
            "quota",
            "迅雷今日免费次数已达上限（error 11：task_daily_create_limit）。转存/取链的每日免费额度用完，请明天再试或开通迅雷会员",
        );
    }
    if c == 9 || lower.contains("captcha_expired") {
        return PanError::new("api", "迅雷验证码已过期（error 9），请重试");
    }
    if matches!(c, 10 | 16 | 4121 | 4122) {
        return need_login(PanKind::Xunlei, &format!("登录令牌已过期（error {}），请重新网页登录迅雷云盘", c));
    }
    if lower.contains("unauthenticated") || lower.contains("unauthorized") || lower.contains("token") && lower.contains("expire") {
        need_login(PanKind::Xunlei, "登录态无效或已过期")
    } else if lower.contains("captcha_invalid") || lower.contains("invalid captcha_sign") {
        PanError::new(
            "api",
            format!("迅雷验证码身份校验失败（{}）。请重新网页登录迅雷云盘（账号页 → 网页登录 → 完成登录）以刷新网页身份", full),
        )
    } else if lower.contains("pass_code") || full.contains("提取码") {
        PanError::new("passcode_wrong", format!("迅雷分享提取码错误（{}）", full))
    } else if lower.contains("not_found") || lower.contains("not found") || full.contains("不存在") {
        PanError::new("not_found", format!("迅雷分享不存在或已失效（{}）", full))
    } else if lower.contains("sensitive") || full.contains("违规") {
        PanError::new("blocked", "迅雷分享内容已被屏蔽".to_string())
    } else {
        PanError::new("api", format!("迅雷接口错误：{}", full))
    }
}

fn parse_entries(v: &Value) -> Vec<Entry> {
    arr(v, "files")
        .iter()
        .map(|f| {
            let kind = opt_str(f, "kind").unwrap_or_default();
            Entry {
                id: str_or(f, "id", ""),
                name: str_or(f, "name", "未命名"),
                size: u64_or(f, "size", 0),
                is_dir: kind == "drive#folder",
                extra: json!({
                    "kind": kind,
                    "mime_type": opt_str(f, "mime_type").unwrap_or_default(),
                    "web_content_link": opt_str(f, "web_content_link").unwrap_or_default(),
                    "links": f.get("links").cloned().unwrap_or(Value::Null),
                    "medias": f.get("medias").cloned().unwrap_or(Value::Null),
                }),
            }
        })
        .collect()
}

/// 从文件对象里按优先级取直链：links[*].url → web_content_link → medias[].link.url。
fn extract_link(v: &Value) -> Option<String> {
    let obj = match v.get("file") {
        Some(f) => f,
        None => v,
    };
    if let Some(Value::Object(m)) = obj.get("links") {
        for (_k, l) in m {
            if let Some(u) = l.get("url").and_then(|x| x.as_str()) {
                if !u.is_empty() {
                    return Some(u.to_string());
                }
            }
        }
    }
    if let Some(u) = obj.get("web_content_link").and_then(|x| x.as_str()) {
        if !u.is_empty() {
            return Some(u.to_string());
        }
    }
    if let Some(Value::Array(ms)) = obj.get("medias") {
        for m in ms {
            if let Some(u) = m.get("link").and_then(|l| l.get("url")).and_then(|x| x.as_str()) {
                if !u.is_empty() {
                    return Some(u.to_string());
                }
            }
        }
    }
    None
}

fn is_archive(mime: &str) -> bool {
    matches!(mime, "application/zip" | "application/x-7z-compressed" | "application/x-rar-compressed")
}

fn status_of(v: &Value) -> String {
    opt_str(v, "share_status")
        .or_else(|| opt_str(v, "data.share_status"))
        .unwrap_or_default()
        .to_ascii_uppercase()
}

impl Pan for Xunlei {
    fn kind(&self) -> PanKind {
        PanKind::Xunlei
    }

    fn detect(&self, url: &str) -> Option<PanLink> {
        let u = url.trim();
        let host = u.split("://").nth(1)?.split('/').next()?.to_ascii_lowercase();
        if host != "pan.xunlei.com" && host != "www.pan.xunlei.com" {
            return None;
        }
        let rest = u.split("/s/").nth(1)?;
        let id: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect();
        if id.is_empty() {
            return None;
        }
        Some(PanLink {
            kind: PanKind::Xunlei,
            url: u.to_string(),
            share_id: id,
            passcode: query_param(u, &["pwd", "passcode", "code"]),
        })
    }

    fn open(&self, env: &dyn Env, link: &PanLink, passcode: &str) -> PanResult<ShareSession> {
        let dev = rand_hex(16);
        let ctx = ApiCtx { env, device_id: dev.clone(), auth: None, web_sign: None };
        let v = ctx.call(
            "GET",
            "/drive/v1/share",
            &[
                ("share_id", &link.share_id),
                ("pass_code", passcode),
                ("limit", "50"),
                ("pass_code_token", ""),
                ("page_token", ""),
                ("scene", "NORMAL"),
                ("order", "DEFAULT_ORDER"),
                ("thumbnail_size", "SIZE_MEDIUM"),
            ],
            "get:/drive/v1/share",
            None,
        )?;
        let st = status_of(&v);
        match st.as_str() {
            "OK" | "" => {}
            "PASS_CODE_EMPTY" => return Err(PanError::new("passcode_required", "该迅雷分享需要提取码")),
            "PASS_CODE_ERROR" | "PASS_CODE_WRONG" => return Err(PanError::new("passcode_wrong", "迅雷分享提取码错误")),
            "SENSITIVE_RESOURCE" | "BLOCKED" => {
                return Err(PanError::new("blocked", "迅雷分享涉及敏感资源，已被限制访问"))
            }
            "SHARE_NOT_FOUND" | "NOT_FOUND" => return Err(PanError::new("not_found", "迅雷分享不存在或已失效")),
            "EXPIRED" => return Err(PanError::new("expired", "迅雷分享已过期")),
            other => {
                let msg = opt_str(&v, "error_description")
                    .or_else(|| opt_str(&v, "error"))
                    .unwrap_or_default();
                if other.contains("CAPTCHA") || msg.to_ascii_lowercase().contains("captcha") {
                    return Err(PanError::new("api", format!("迅雷验证码校验失败（{}）", msg)));
                }
                if other.contains("PASS") {
                    return Err(PanError::new("passcode_wrong", "迅雷分享提取码错误"));
                }
                return Err(PanError::new("api", format!("迅雷分享状态异常：{} {}", other, msg)));
            }
        }
        let entries = parse_entries(&v);
        let pass_code_token = opt_str(&v, "pass_code_token").unwrap_or_default();
        let title = opt_str(&v, "share_name")
            .filter(|s| !s.is_empty())
            .or_else(|| entries.first().map(|e| e.name.clone()))
            .unwrap_or_else(|| format!("迅雷分享 {}", link.share_id));
        Ok(ShareSession {
            kind: PanKind::Xunlei,
            share_id: link.share_id.clone(),
            passcode: passcode.to_string(),
            title,
            token: json!({
                "device_id": dev,
                "pass_code_token": pass_code_token,
                "user_id": opt_str(&v, "user_info.user_id").unwrap_or_default(),
            }),
            entries,
            extra: json!({}),
        })
    }

    fn list_dir(&self, env: &dyn Env, sess: &ShareSession, dir: &Entry) -> PanResult<Vec<Entry>> {
        let ctx = ApiCtx::guest(env, sess);
        let pct = opt_str(&sess.token, "pass_code_token").unwrap_or_default();
        let v = ctx.call(
            "GET",
            "/drive/v1/share/detail",
            &[
                ("share_id", &sess.share_id),
                ("parent_id", &dir.id),
                ("pass_code_token", &pct),
                ("limit", "50"),
                ("keyword", ""),
                ("page_token", ""),
                ("scene", "NORMAL"),
                ("order", "MODIFY_TIME_DESC_V2"),
                ("thumbnail_size", "SIZE_MEDIUM"),
            ],
            "get:/drive/v1/share/detail",
            None,
        )?;
        Ok(parse_entries(&v))
    }

    fn resolve(&self, env: &dyn Env, sess: &ShareSession, entry: &Entry) -> PanResult<DirectLink> {
        if entry.is_dir {
            return Err(PanError::new("unsupported", "迅雷目录请展开后选择具体文件"));
        }
        // 分享态若直接给了直链（非压缩类常见），无需登录
        let guest = opt_str(&entry.extra, "web_content_link").unwrap_or_default();
        if !guest.is_empty() {
            return Ok(DirectLink::new(guest).file_name(entry.name.clone()).size(entry.size));
        }
        let ctx = ApiCtx::login(env, sess);
        if ctx.auth.is_none() {
            if env.auth("xunlei").is_some() {
                return Err(PanError::new(
                    "login_required",
                    "迅雷 Authorization 格式无法识别（需要网页登录后获取的 access_token）。请重新网页登录，或在账号页粘贴 Bearer 令牌 / access_token JSON。",
                ));
            }
            return Err(need_login(
                PanKind::Xunlei,
                "迅雷分享未直接提供直链（压缩包等需转存），必须先在「登录」页网页登录迅雷云盘",
            ));
        }
        let mime = opt_str(&entry.extra, "mime_type").unwrap_or_default();

        // ① 同号探测：直接取我盘文件详情
        let direct = ctx.call("GET", &format!("/drive/v1/files/{}", entry.id), &[("space", ""), ("usage", "CONSUME")], "get:/drive/v1/files", None);
        if let Ok(fv) = &direct {
            if let Some(u) = extract_link(fv) {
                return Ok(DirectLink::new(u).file_name(entry.name.clone()).size(entry.size));
            }
            // 文件已在盘里但没有直链：压缩类先 rename 一次再取
            if is_archive(&mime) || opt_bool(fv, "is_archive").unwrap_or(false) {
                if let Some(u) = self.rename_and_get(&ctx, &entry.id, &entry.name)? {
                    return Ok(DirectLink::new(u).file_name(entry.name.clone()).size(entry.size));
                }
            }
        }

        // ② 非同号：转存 → 映射 id → 取详情
        let parent_id = env
            .setting("xunlei_restore_dir")
            .and_then(|v| v.as_str().map(|s| s.to_string()))
            .unwrap_or_default();
        ctx.call(
            "POST",
            "/drive/v1/settings",
            &[],
            "post:/drive/v1/settings",
            Some(&json!({"item": "restore_path", "value": parent_id})),
        )?;
        sleep(Duration::from_millis(1000));
        let pct = opt_str(&sess.token, "pass_code_token").unwrap_or_default();
        let rv = ctx.call(
            "POST",
            "/drive/v1/share/restore",
            &[],
            "post:/drive/v1/share/restore",
            Some(&json!({
                "parent_id": parent_id,
                "share_id": sess.share_id,
                "pass_code_token": pct,
                "ancestor_ids": [],
                "file_ids": [entry.id],
                "specify_parent_id": true,
            })),
        )?;
        let mapped = mapped_file_id(&rv, &entry.id).ok_or_else(|| {
            PanError::new("api", "迅雷转存未返回目标文件 ID（可能转存目录未配置或账号为分享者本人）")
        })?;
        sleep(Duration::from_millis(1000));
        let fv = ctx.call("GET", &format!("/drive/v1/files/{}", mapped), &[("space", ""), ("usage", "CONSUME")], "get:/drive/v1/files", None)?;
        let mut link = extract_link(&fv);
        if link.is_none() && is_archive(&mime) {
            link = self.rename_and_get(&ctx, &mapped, &entry.name)?;
        }
        // 直链已拿到：删掉本次转存产生的副本（CDN 链接删后仍有效），不在用户网盘留垃圾。
        // 仅清理「本次转存出来」的那个文件；同号分支里用户自己的原文件不动。
        if link.is_some() {
            let _ = ctx.call(
                "DELETE",
                &format!("/drive/v1/files/{}", mapped),
                &[("space", ""), ("with_folder", "false")],
                "delete:/drive/v1/files",
                None,
            );
        }
        if let Some(u) = link {
            return Ok(DirectLink::new(u).file_name(entry.name.clone()).size(entry.size));
        }
        Err(PanError::new("api", "迅雷转存后仍未取得下载直链（文件可能受限或正在处理）"))
    }
}

impl Xunlei {
    /// 压缩类文件在详情里没有直链：改名为 `<原名>.<随机三位>` 伪装分卷后再取。
    fn rename_and_get(&self, ctx: &ApiCtx, file_id: &str, name: &str) -> PanResult<Option<String>> {
        let b = crate::util::rand_bytes(2);
        let n = ((b[0] as u32) << 8 | b[1] as u32) % 1000;
        let new_name = format!("{}.{:03}", name, n);
        let r = ctx.call(
            "PATCH",
            &format!("/drive/v1/files/{}", file_id),
            &[],
            "patch:/drive/v1/files",
            Some(&json!({"name": new_name, "space": ""})),
        );
        if r.is_err() {
            return Ok(None);
        }
        sleep(Duration::from_millis(1000));
        let fv = ctx.call("GET", &format!("/drive/v1/files/{}", file_id), &[("space", ""), ("usage", "CONSUME")], "get:/drive/v1/files", None)?;
        Ok(extract_link(&fv))
    }
}

/// 解析 restore 响应里的 `params.trace_file_ids`（可能是 JSON 字符串或对象）。
fn mapped_file_id(rv: &Value, share_file_id: &str) -> Option<String> {
    let node = rv.get("params").and_then(|p| p.get("trace_file_ids"))?;
    match node {
        Value::String(s) => {
            let v: Value = serde_json::from_str(s).ok()?;
            v.get(share_file_id).and_then(|x| x.as_str()).map(|s| s.to_string())
        }
        Value::Object(m) => m.get(share_file_id).and_then(|x| x.as_str()).map(|s| s.to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_code_11_is_daily_quota() {
        let e = map_api_error("task_daily_create_limit", Some("您今日的免费使用次数已达上限"), Some(11));
        assert_eq!(e.code, "quota");
        assert!(e.message.contains("error 11"), "{}", e.message);
    }

    #[test]
    fn error_code_login_expired() {
        for c in [10i64, 16, 4121, 4122] {
            let e = map_api_error("some_error", None, Some(c));
            assert_eq!(e.code, "login_required", "code {}", c);
        }
    }

    #[test]
    fn error_code_9_captcha_expired() {
        let e = map_api_error("some_error", None, Some(9));
        assert!(e.message.contains("error 9"), "{}", e.message);
    }

    #[test]
    fn captcha_invalid_is_actionable() {
        let e = map_api_error("captcha_invalid", Some("client_id not match"), None);
        assert!(e.message.contains("重新网页登录"), "{}", e.message);
    }
}

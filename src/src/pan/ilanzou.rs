//! 蓝奏优享（ilanzou.com）。
//!
//! 匿名接口 `https://api.ilanzou.com/unproved/`（2026-12 实测）：
//! - 时间戳参数为 `AES/ECB/PKCS5Padding` 加密后的 hex，密钥 `lanZouY-disk-app`（16 字节），
//!   加密对象是毫秒时间戳字符串；服务器时间偏差会返回 `{"code":-1,"msg":"系统时间不正确"}`，
//!   因此用响应 `Date` 头做时间偏移校准。
//! - 列表：`POST recommend/list?devType=6&devModel=Chrome&uuid=&extra=2&timestamp=…&shareId=…&type=0&offset=1&limit=60[&code=]`
//!   → `list[0].fileList[]`；子目录 `POST share/list?…&folderId=…&offset=&limit=` → `list[]`
//! - 直链：`GET file/redirect?downloadId=enc(fileId|userId)&enable=1&devType=6&uuid=&timestamp=…&auth=enc(fileId|ms)&shareId=…`
//!   → 302 Location 即 CDN 文件地址（不跟随重定向，直接读取 Location）。

use aes::cipher::{generic_array::GenericArray, BlockEncrypt, KeyInit};
use aes::Aes128;
use serde_json::{json, Value};

use super::{query_param, DirectLink, Entry, Env, Pan, PanError, PanKind, PanLink, PanResult, ShareSession};
use crate::net::{Request, Response};
use crate::util::json::{arr, code_of, opt_bool, opt_i64, opt_str, str_or, u64_or};
use crate::util::{hex_encode, now_ms, parse_http_date, url_encode, uuid_v4};

pub struct ILanzou;

const API: &str = "https://api.ilanzou.com/unproved";
const REF: &str = "https://www.ilanzou.com/";
const KEY: &[u8; 16] = b"lanZouY-disk-app";

/// AES-128-ECB + PKCS5/PKCS7 填充，输出 hex（与 Java `AESUtils.encrypt2HexIz` 一致）。
pub fn encrypt_hex(plain: &str) -> String {
    let mut data = plain.as_bytes().to_vec();
    let pad = 16 - (data.len() % 16);
    data.resize(data.len() + pad, pad as u8);
    let cipher = Aes128::new(GenericArray::from_slice(KEY));
    let mut out = Vec::with_capacity(data.len());
    for chunk in data.chunks(16) {
        let mut block = GenericArray::clone_from_slice(chunk);
        cipher.encrypt_block(&mut block);
        out.extend_from_slice(&block);
    }
    hex_encode(&out)
}

fn ts_enc(ms: u64) -> String {
    encrypt_hex(&ms.to_string())
}


struct TimeSync {
    offset_ms: i64,
}

impl TimeSync {
    fn new(offset_ms: i64) -> Self {
        Self { offset_ms }
    }
    fn now(&self) -> u64 {
        let v = now_ms() as i64 + self.offset_ms;
        if v < 0 {
            0
        } else {
            v as u64
        }
    }
    /// 根据响应 Date 头更新偏移（Date 只精确到秒，取整秒中点附近即可）。
    fn update_from(&mut self, resp: &Response) {
        if let Some(d) = resp.header("date").and_then(parse_http_date) {
            let local = (now_ms() / 1000) as i64;
            self.offset_ms = (d as i64 - local) * 1000;
        }
    }
}

impl ILanzou {
    fn post(env: &dyn Env, url: &str) -> Result<Response, PanError> {
        let mut req = Request::post(url)
            .referer(REF)
            .origin(REF.trim_end_matches('/'))
            .header("Accept", "application/json, text/plain, */*")
            .header("Accept-Language", "zh-CN,zh;q=0.9")
            .header("Content-Type", "application/json")
            .body(Vec::new());
        req.read_timeout_ms = 25_000;
        env.http().send(req).map_err(PanError::from)
    }

    fn map_code(v: &Value, passcode: &str, stage: &str) -> PanError {
        let code = code_of(v);
        let msg = opt_str(v, "msg").or_else(|| opt_str(v, "message")).unwrap_or_default();
        let text = if code == -1 || msg.contains("时间") {
            ("api", format!("{}失败：{}（设备时间与服务器不同步）", stage, msg))
        } else if msg.contains("密码") || msg.contains("提取码") {
            if passcode.is_empty() {
                ("passcode_required", "该蓝奏优享分享需要提取码".into())
            } else {
                ("passcode_wrong", format!("蓝奏优享提取码错误（{}）", msg))
            }
        } else if msg.contains("不存在") || msg.contains("失效") || msg.contains("删除") {
            ("not_found", format!("蓝奏优享分享不存在或已失效（{}）", msg))
        } else if msg.contains("登录") {
            ("login_required", format!("蓝奏优享需要登录（{}）", msg))
        } else {
            ("api", format!("{}失败（code {}）：{}", stage, code, msg))
        };
        PanError::new(text.0, text.1)
    }

    fn parse_share_list(v: &Value, default_uid: &str) -> Vec<Entry> {
        let mut out = Vec::new();
        for it in arr(v, "list") {
            let ft = opt_i64(it, "fileType").unwrap_or(1);
            let is_dir = ft == 2;
            let uid = opt_str(it, "userId").unwrap_or_else(|| default_uid.to_string());
            let name = opt_str(it, "fileName")
                .filter(|s| !s.is_empty())
                .or_else(|| opt_str(it, "folderName"))
                .or_else(|| opt_str(it, "name"))
                .unwrap_or_else(|| "未命名".into());
            let id = if is_dir {
                opt_str(it, "folderId").unwrap_or_default()
            } else {
                opt_str(it, "fileIds")
                    .filter(|s| !s.is_empty() && s != "null")
                    .or_else(|| opt_str(it, "fileId"))
                    .unwrap_or_default()
            };
            let size_kb = u64_or(it, "fileSize", 0);
            out.push(Entry {
                id: id.clone(),
                name,
                size: size_kb.saturating_mul(1024),
                is_dir,
                extra: json!({
                    "user_id": uid,
                    "file_id": id,
                    "raw_type": ft,
                }),
            });
        }
        out
    }

    fn fetch_list(env: &dyn Env, ts: &TimeSync, uuid: &str, sid: &str, pwd: &str, folder_id: Option<&str>, offset: u32, limit: u32) -> PanResult<Response> {
        let mut url = if let Some(fid) = folder_id {
            format!(
                "{}/share/list?devType=6&devModel=Chrome&uuid={}&extra=2&timestamp={}&shareId={}&folderId={}&offset={}&limit={}",
                API, uuid, ts_enc(ts.now()), sid, fid, offset, limit
            )
        } else {
            format!(
                "{}/recommend/list?devType=6&devModel=Chrome&uuid={}&extra=2&timestamp={}&shareId={}&type=0&offset={}&limit={}",
                API, uuid, ts_enc(ts.now()), sid, offset, limit
            )
        };
        if !pwd.is_empty() {
            url.push_str(&format!("&code={}", url_encode(pwd)));
        }
        Self::post(env, &url)
    }

    /// 拉取列表并处理时间不同步（code -1 时校时重试一次）。
    fn list_with_sync(env: &dyn Env, ts: &mut TimeSync, uuid: &str, sid: &str, pwd: &str, folder_id: Option<&str>, offset: u32, limit: u32) -> PanResult<Value> {
        let mut resp = Self::fetch_list(env, ts, uuid, sid, pwd, folder_id, offset, limit)?;
        let before = ts.offset_ms;
        ts.update_from(&resp);
        let mut v: Value = resp
            .json()
            .map_err(|_| PanError::new("api", format!("蓝奏优享接口返回非 JSON（HTTP {}）", resp.status)))?;
        if code_of(&v) == -1 && ts.offset_ms != before {
            resp = Self::fetch_list(env, ts, uuid, sid, pwd, folder_id, offset, limit)?;
            ts.update_from(&resp);
            v = resp.json().map_err(|_| PanError::new("api", "蓝奏优享接口返回非 JSON"))?;
        }
        Ok(v)
    }
}

impl Pan for ILanzou {
    fn kind(&self) -> PanKind {
        PanKind::Ilanzou
    }

    fn detect(&self, url: &str) -> Option<PanLink> {
        let u = url.trim();
        let host = u.split("://").nth(1)?.split('/').next()?.to_ascii_lowercase();
        if !host.ends_with("ilanzou.com") && !host.ends_with("ilanzou.cn") {
            return None;
        }
        let rest = u.split("/s/").nth(1)?;
        let sid: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
        if sid.is_empty() {
            return None;
        }
        Some(PanLink {
            kind: PanKind::Ilanzou,
            url: u.to_string(),
            share_id: sid,
            passcode: query_param(u, &["pwd", "passcode", "code"]),
        })
    }

    fn open(&self, env: &dyn Env, link: &PanLink, passcode: &str) -> PanResult<ShareSession> {
        let uuid = uuid_v4();
        let mut ts = TimeSync::new(0);
        let v = Self::list_with_sync(env, &mut ts, &uuid, &link.share_id, passcode, None, 1, 60)?;
        let code = code_of(&v);
        if code != 200 && code != i64::MIN {
            return Err(Self::map_code(&v, passcode, "读取蓝奏优享分享"));
        }
        let first = v.get("list").and_then(|l| l.get(0));
        let file_list = first.map(|f| arr(f, "fileList")).unwrap_or(&[]);
        let default_uid = first.and_then(|f| opt_str(f, "userId")).unwrap_or_default();
        let entries: Vec<Entry> = file_list
            .iter()
            .map(|it| {
                let ft = opt_i64(it, "fileType").unwrap_or(1);
                let is_dir = ft == 2;
                let uid = opt_str(it, "userId").unwrap_or_else(|| default_uid.clone());
                let name = opt_str(it, "fileName")
                    .filter(|s| !s.is_empty())
                    .or_else(|| opt_str(it, "folderName"))
                    .or_else(|| opt_str(it, "name"))
                    .unwrap_or_else(|| "未命名".into());
                let id = if is_dir {
                    opt_str(it, "folderId").unwrap_or_default()
                } else {
                    opt_str(it, "fileIds")
                        .filter(|s| !s.is_empty() && s != "null")
                        .or_else(|| opt_str(it, "fileId"))
                        .unwrap_or_default()
                };
                let size_kb = u64_or(it, "fileSize", 0);
                Entry {
                    id: id.clone(),
                    name,
                    size: size_kb.saturating_mul(1024),
                    is_dir,
                    extra: json!({"user_id": uid, "file_id": id, "raw_type": ft}),
                }
            })
            .collect();
        let title = entries.first().map(|e| e.name.clone())
            .unwrap_or_else(|| format!("蓝奏优享分享 {}", link.share_id));
        Ok(ShareSession {
            kind: PanKind::Ilanzou,
            share_id: link.share_id.clone(),
            passcode: passcode.to_string(),
            title,
            token: json!({"uuid": uuid, "offset_ms": ts.offset_ms}),
            entries,
            extra: json!({}),
        })
    }

    fn list_dir(&self, env: &dyn Env, sess: &ShareSession, dir: &Entry) -> PanResult<Vec<Entry>> {
        let uuid = opt_str(&sess.token, "uuid").unwrap_or_else(uuid_v4);
        let mut ts = TimeSync::new(opt_i64(&sess.token, "offset_ms").unwrap_or(0));
        let mut all: Vec<Entry> = Vec::new();
        let mut offset = 1u32;
        let limit = 100u32;
        for _page in 0..10 {
            let v = Self::list_with_sync(env, &mut ts, &uuid, &sess.share_id, &sess.passcode, Some(&dir.id), offset, limit)?;
            let code = code_of(&v);
            if code != 200 && code != i64::MIN {
                return Err(Self::map_code(&v, &sess.passcode, "读取蓝奏优享子目录"));
            }
            let items = Self::parse_share_list(&v, "");
            let n = items.len();
            all.extend(items);
            if n < limit as usize {
                break;
            }
            offset += limit;
        }
        Ok(all)
    }

    fn resolve(&self, env: &dyn Env, sess: &ShareSession, entry: &Entry) -> PanResult<DirectLink> {
        if entry.is_dir {
            return Err(PanError::new("unsupported", "请展开目录后选择具体文件"));
        }
        let uuid = opt_str(&sess.token, "uuid").unwrap_or_else(uuid_v4);
        let ts = TimeSync::new(opt_i64(&sess.token, "offset_ms").unwrap_or(0));
        let uid = opt_str(&entry.extra, "user_id").unwrap_or_default();
        let file_id = opt_str(&entry.extra, "file_id").filter(|s| !s.is_empty()).unwrap_or_else(|| entry.id.clone());
        if file_id.is_empty() {
            return Err(PanError::new("api", "蓝奏优享文件缺少 fileId"));
        }
        let now = ts.now();
        let download_id = encrypt_hex(&format!("{}|{}", file_id, uid));
        let auth = encrypt_hex(&format!("{}|{}", file_id, now));
        let mut url = format!(
            "{}/file/redirect?downloadId={}&enable=1&devType=6&uuid={}&timestamp={}&auth={}&shareId={}",
            API,
            download_id,
            uuid,
            ts_enc(now),
            auth,
            sess.share_id
        );
        if !sess.passcode.is_empty() {
            url.push_str(&format!("&code={}", url_encode(&sess.passcode)));
        }
        let req = Request::get(&url)
            .no_redirect()
            .referer(REF)
            .origin(REF.trim_end_matches('/'))
            .header("Accept", "application/json, text/plain, */*")
            .header("Accept-Language", "zh-CN,zh;q=0.9")
            .timeout_ms(25_000);
        let resp = env.http().send(req)?;
        if resp.status == 301 || resp.status == 302 || resp.status == 303 || resp.status == 307 || resp.status == 308 {
            if let Some(loc) = resp.header("location").filter(|s| !s.is_empty()) {
                let loc = if loc.starts_with("http") {
                    loc.to_string()
                } else if loc.starts_with('/') {
                    format!("https://www.ilanzou.com{}", loc)
                } else {
                    format!("https://www.ilanzou.com/{}", loc)
                };
                return Ok(DirectLink::new(loc).file_name(entry.name.clone()).size(entry.size));
            }
        }
        // 非 302：可能是 JSON 错误（也把原始响应片段带出来便于排查改版）
        let preview: String = resp.text().chars().take(160).collect();
        if let Ok(v) = serde_json::from_str::<Value>(&preview) {
            let msg = opt_str(&v, "msg").or_else(|| opt_str(&v, "message")).unwrap_or_default();
            if !msg.is_empty() && code_of(&v) != 200 {
                return Err(Self::map_code(&v, &sess.passcode, "获取蓝奏优享直链"));
            }
        }
        Err(PanError::new("api", format!("蓝奏优享未返回下载跳转（HTTP {}）：{}", resp.status, preview.replace(['\r', '\n'], " "))))
    }
}

#[allow(dead_code)]
fn _keep_unused(v: &Value) -> String {
    let _ = (opt_bool(v, "x"), str_or(v, "a", ""), opt_i64(v, "b").unwrap_or(0));
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aes_vector() {
        assert_eq!(encrypt_hex("1234567890"), "34ac5a001247886cdc0708c3d6c9fd2e");
    }
}

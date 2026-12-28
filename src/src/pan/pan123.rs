//! 123 云盘（123pan.com / 123865.com / *.share.123pan.cn …）。
//!
//! 关键点（2026-12 实测 + 参考 qaiu/netdisk-fast-download 的 Ye2Tool）：
//! - 分享 API 走「分享源站」：由 shareKey 的 `-` 前部分做 base62 小端解码得到数字 uid →
//!   `https://{uid}.share.123pan.cn`（www.123pan.com 对无登录请求会返回 SPA 壳）
//! - 列表 `GET /api/share/get?…&shareKey=&SharePwd=&ParentFileId=&Page=1&event=homeListFile&operateType=1`
//!   返回 `data.InfoList[]`：`FileId, FileName, Type(0 文件 / 1 目录), Size, S3KeyFlag, Etag`
//! - 直链两步：`POST /api/share/download/traffic/check` → `POST /api/v2/share/download/info`
//!   均带查询签名 `?{y}={t}-{rand}-{crc}`（见 [`sign_query`]）
//! - 大文件 / 受限分享会返回 5112「需要注册登录或付费后下载」，需要用户自己的 Authorization（网页登录或手动配置）

use serde_json::{json, Value};

use super::{normalize_bearer_token, query_param, DirectLink, Entry, Env, Pan, PanError, PanKind, PanLink, PanResult, ShareSession};
use crate::net::{with_raw_query, Request};
use crate::util::{now_ms, rand_bytes, yyyymmddhhmm_cst};
use crate::util::json::{arr, code_of, opt_bool, opt_i64, opt_str, str_or, u64_or};

pub struct Pan123;

const APP_VERSION: &str = "149";
const UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/149.0.0.0 Safari/537.36";
const CODE62: &str = "Tvd3hHA9QEkom14xpfaBJIMwgFYGPXn2sWCNORDr80KuUSl7bZcetizL5q6yVj";
const CHAR_MAP: &[u8] = b"adefghlmyijnopkqrstubcvwsz";

/// 归一化 shareKey：去 `#`、`?` 及之后，取最后一个 `/` 后，去 `.html`。
pub fn normalize_share_key(raw: &str) -> String {
    let mut k = raw.trim();
    if let Some(i) = k.find('#') {
        k = &k[..i];
    }
    if let Some(i) = k.find('?') {
        k = &k[..i];
    }
    if let Some(i) = k.rfind('/') {
        if i + 1 < k.len() {
            k = &k[i + 1..];
        }
    }
    if let Some(s) = k.strip_suffix(".html") {
        k = s;
    }
    k.to_string()
}

/// base62 小端解码 shareKey 的 `-` 前部分 → 数字 uid（字符串）。
pub fn decode_uid(key: &str) -> Option<String> {
    let enc = key.split('-').next()?;
    if enc.is_empty() || enc.len() == key.len() {
        return None;
    }
    let mut result: u128 = 0;
    let mut pow: u128 = 1;
    for ch in enc.chars() {
        let d = CODE62.find(ch)? as u128;
        result = result.checked_add(d.checked_mul(pow)?)?;
        pow = pow.checked_mul(62)?;
        if result > 9_007_199_254_740_991 {
            return None;
        }
    }
    if result == 0 {
        None
    } else {
        Some(result.to_string())
    }
}

fn crc_decimal(s: &str) -> u32 {
    let mut h = crc32fast::Hasher::new();
    h.update(s.as_bytes());
    h.finalize()
}

/// 123 网页端查询签名：`?{y}={t}-{rand}-{final_crc}`。
pub fn sign_query(path: &str, ts_ms: u64, rand: u64) -> String {
    let t = ts_ms / 1000;
    let dt = yyyymmddhhmm_cst(t);
    let mut g = String::with_capacity(12);
    for c in dt.chars() {
        let d = c.to_digit(10).unwrap_or(0) as usize;
        if d == 0 {
            g.push(CHAR_MAP[0] as char);
        } else if d <= CHAR_MAP.len() {
            g.push(CHAR_MAP[d - 1] as char);
        } else {
            g.push(CHAR_MAP[0] as char);
        }
    }
    let y = crc_decimal(&g);
    let material = format!("{}|{}|{}|web|{}|{}", t, rand, path, APP_VERSION, y);
    let final_crc = crc_decimal(&material);
    format!("?{}={}-{}-{}", y, t, rand, final_crc)
}

fn next_rand() -> u64 {
    let b = rand_bytes(8);
    let mut v = 0u64;
    for (i, x) in b.iter().enumerate() {
        v |= (*x as u64) << (i * 8);
    }
    (v % 10_000_000 + 1) * 1000
}

fn is_123_host(host: &str) -> bool {
    let h0 = host.to_ascii_lowercase();
    let h = h0.strip_prefix("www.").unwrap_or(&h0).to_string();
    if h == "123pan.com" || h.ends_with(".123pan.com") || h.ends_with(".123pan.cn") {
        return true;
    }
    // 数字系列镜像域：123865.com / 123684.com / 123912.com / 123592.com …
    if h.starts_with("123") && (h.ends_with(".com") || h.ends_with(".cn")) && h.len() <= 16 {
        return true;
    }
    false
}

/// 分享源站：链接本身是数字 share 域名则直接用；否则由 key 解码 uid 构造；再退回 www.123pan.com。
fn share_origin(url: &str, key: &str) -> String {
    if let Some(host) = url.split("://").nth(1).and_then(|r| r.split('/').next()) {
        let h = host.to_ascii_lowercase();
        let numeric = h.ends_with(".share.123pan.cn") || h.ends_with(".mshare.123pan.cn");
        if numeric && h.split('.').next().map(|p| p.chars().all(|c| c.is_ascii_digit())).unwrap_or(false) {
            return format!("https://{}", host);
        }
    }
    if let Some(uid) = decode_uid(key) {
        return format!("https://{}.share.123pan.cn", uid);
    }
    "https://www.123pan.com".to_string()
}

impl Pan123 {
    fn auth_header(env: &dyn Env) -> Option<String> {
        let a = env.auth("123")?;
        let raw = opt_str(&a, "authorization").or_else(|| opt_str(&a, "token"))?;
        normalize_bearer_token(&raw)
    }

    fn origin(sess: &ShareSession) -> String {
        opt_str(&sess.token, "origin").unwrap_or_else(|| "https://www.123pan.com".into())
    }

    fn referer(sess: &ShareSession) -> String {
        let origin = Self::origin(sess);
        let key = opt_str(&sess.token, "key").unwrap_or_else(|| sess.share_id.clone());
        let mut r = format!("{}/123pan/{}", origin, key);
        if !sess.passcode.is_empty() {
            r.push_str("?pwd=");
            r.push_str(&sess.passcode);
        }
        r
    }


    fn map_code(v: &Value, passcode: &str, ds: &str) -> PanError {
        let code = code_of(v);
        let msg = opt_str(v, "message").unwrap_or_default();
        let text = if msg.contains("提取码") || code == 5103 || code == 5104 {
            if passcode.is_empty() {
                "该分享需要提取码".into()
            } else {
                format!("提取码错误（{}）", msg)
            }
        } else if code == 5103 || msg.contains("不存在") || msg.contains("已取消") || msg.contains("失效") {
            "分享不存在或已失效".into()
        } else if code == 5112 || code == 401 || msg.contains("登录") || msg.contains("注册") || msg.contains("付费") {
            let base = format!("123 云盘要求登录或付费后才能下载（{}）", if msg.is_empty() { "5112" } else { &msg });
            return PanError::new(
                "login_required",
                format!(
                    "{}：{}。请先在「登录」页网页登录 123 云盘（或配置 Authorization）后重试。",
                    ds, base
                ),
            );
        } else {
            format!("{}失败（{}）：{}", ds, code, msg)
        };
        let kind = if text.contains("提取码") {
            if passcode.is_empty() {
                "passcode_required"
            } else {
                "passcode_wrong"
            }
        } else {
            "not_found"
        };
        PanError::new(kind, text)
    }

    fn list_raw(
        &self,
        env: &dyn Env,
        key: &str,
        origin: &str,
        pwd: &str,
        parent_id: &str,
    ) -> PanResult<Value> {
        let mut url = format!("{}/api/share/get", origin);
        let raw = format!(
            "limit=100&next=0&orderBy=share_id&orderDirection=desc&shareKey={}&SharePwd={}&ParentFileId={}&Page=1&event=homeListFile&operateType=1",
            crate::util::url_encode(key),
            crate::util::url_encode(pwd),
            parent_id
        );
        url = with_raw_query(&url, &raw);
        let mut req = Request::get(url)
            .ua(UA)
            .header("Accept", "*/*")
            .header("App-Version", APP_VERSION)
            .header("platform", "web")
            .origin(origin)
            .referer(&format!("{}/123pan/{}", origin, key));
        if let Some(a) = Self::auth_header(env) {
            req = req.header("Authorization", a);
        }
        let resp = env.http().send(req)?;
        if !resp.is_ok() {
            return Err(PanError::new("api", format!("123 列表 HTTP {}", resp.status)));
        }
        let v: Value = resp.json().map_err(|_| PanError::new("api", "123 列表接口返回非 JSON（分享可能已失效或域名被重置）"))?;
        Ok(v)
    }

    fn parse_entries(v: &Value) -> Vec<Entry> {
        arr(v, "data.InfoList")
            .iter()
            .map(|it| {
                let typ = opt_i64(it, "Type").unwrap_or(0);
                Entry {
                    id: str_or(it, "FileId", ""),
                    name: str_or(it, "FileName", "未命名"),
                    size: u64_or(it, "Size", 0),
                    is_dir: typ == 1,
                    extra: json!({
                        "s3key_flag": opt_str(it, "S3KeyFlag").unwrap_or_default(),
                        "etag": opt_str(it, "Etag").unwrap_or_default(),
                        "storage_node": opt_str(it, "StorageNode").unwrap_or_default(),
                        "type": typ,
                    }),
                }
            })
            .collect()
    }

    fn post_signed(&self, env: &dyn Env, sess: &ShareSession, path: &str, body: &Value) -> PanResult<Value> {
        let origin = Self::origin(sess);
        let ts = now_ms();
        let rand = next_rand();
        let url = format!("{}{}{}", origin, path, sign_query(path, ts, rand));
        let mut req = Request::post(url)
            .ua(UA)
            .header("Accept", "*/*")
            .header("App-Version", APP_VERSION)
            .header("platform", "web")
            .origin(&origin)
            .referer(&Self::referer(sess))
            .header("Content-Type", "application/json;charset=UTF-8")
            .body(serde_json::to_vec(body).unwrap_or_default());
        let _ = now_ms; // 时间戳由 sign_query 使用
        if let Some(a) = Self::auth_header(env) {
            req = req.header("Authorization", a);
        }
        let resp = env.http().send(req)?;
        if !resp.is_ok() {
            return Err(PanError::new("api", format!("123 接口 HTTP {}", resp.status)));
        }
        Ok(resp.json()?)
    }
}

impl Pan for Pan123 {
    fn kind(&self) -> PanKind {
        PanKind::Pan123
    }

    fn detect(&self, url: &str) -> Option<PanLink> {
        let u = url.trim();
        let host = u.split("://").nth(1)?.split('/').next()?;
        if !is_123_host(host) {
            return None;
        }
        let rest = u.split("/s/").nth(1)?;
        let seg = rest.split(|c| c == '?' || c == '#' || c == '/').next().unwrap_or(rest);
        let key = normalize_share_key(seg);
        if key.is_empty() {
            return None;
        }
        Some(PanLink {
            kind: PanKind::Pan123,
            url: u.to_string(),
            share_id: key,
            passcode: query_param(u, &["pwd", "passcode", "code"]),
        })
    }

    fn open(&self, env: &dyn Env, link: &PanLink, passcode: &str) -> PanResult<ShareSession> {
        let key = normalize_share_key(&link.share_id);
        let origin = share_origin(&link.url, &key);
        let v = self.list_raw(env, &key, &origin, passcode, "0")?;
        let code = code_of(&v);
        if code != 0 && code != i64::MIN {
            return Err(Self::map_code(&v, passcode, "读取 123 分享列表"));
        }
        let entries = Self::parse_entries(&v);
        let expired = opt_bool(&v, "data.Expired").unwrap_or(false);
        if expired && entries.is_empty() {
            return Err(PanError::new("expired", "123 分享已过期"));
        }
        let title = entries
            .first()
            .map(|e| e.name.clone())
            .unwrap_or_else(|| format!("123 分享 {}", key));
        Ok(ShareSession {
            kind: PanKind::Pan123,
            share_id: key.clone(),
            passcode: passcode.to_string(),
            title,
            token: json!({"origin": origin, "key": key}),
            entries,
            extra: json!({}),
        })
    }

    fn list_dir(&self, env: &dyn Env, sess: &ShareSession, dir: &Entry) -> PanResult<Vec<Entry>> {
        let origin = Self::origin(sess);
        let key = opt_str(&sess.token, "key").unwrap_or_else(|| sess.share_id.clone());
        let v = self.list_raw(env, &key, &origin, &sess.passcode, &dir.id)?;
        let code = code_of(&v);
        if code != 0 && code != i64::MIN {
            return Err(Self::map_code(&v, &sess.passcode, "读取 123 子目录"));
        }
        Ok(Self::parse_entries(&v))
    }

    fn resolve(&self, env: &dyn Env, sess: &ShareSession, entry: &Entry) -> PanResult<DirectLink> {
        if entry.is_dir {
            return Err(PanError::new("unsupported", "123 目录请逐文件下载（暂不支持目录打包直链）"));
        }
        let key = opt_str(&sess.token, "key").unwrap_or_else(|| sess.share_id.clone());
        let file_id = entry.id.parse::<i64>().unwrap_or(0);
        if file_id == 0 {
            return Err(PanError::new("api", "123 文件 ID 非法"));
        }
        // ① 流量检查
        let tr = self.post_signed(env, sess, "/api/share/download/traffic/check", &json!({"shareKey": key, "fileIds": [file_id]}))?;
        let c = code_of(&tr);
        if c != 0 && c != i64::MIN {
            return Err(Self::map_code(&tr, &sess.passcode, "123 下载流量检查"));
        }
        if let Some(d) = tr.get("data") {
            if opt_bool(d, "isBlocked").unwrap_or(false) {
                return Err(PanError::new("blocked", "123 云盘限制了这个分享的下载（文件被屏蔽）"));
            }
            if opt_bool(d, "isPay").unwrap_or(false) {
                return Err(PanError::new("vip_required", "123 云盘该文件需要付费后才能下载"));
            }
            if opt_bool(d, "isTrafficExceeded").unwrap_or(false) {
                return Err(PanError::new("blocked", "123 云盘分享提取流量不足"));
            }
        }
        // ② 取下载信息
        let s3 = opt_str(&entry.extra, "s3key_flag").unwrap_or_default();
        let etag = opt_str(&entry.extra, "etag").unwrap_or_default();
        let info = self.post_signed(
            env,
            sess,
            "/api/v2/share/download/info",
            &json!({"ShareKey": key, "FileID": file_id, "S3keyFlag": s3, "Size": entry.size, "Etag": etag}),
        )?;
        let c = code_of(&info);
        if c != 0 && c != i64::MIN {
            return Err(Self::map_code(&info, &sess.passcode, "123 获取下载直链"));
        }
        let data = info.get("data").cloned().unwrap_or(Value::Null);
        let path = opt_str(&data, "downloadPath").unwrap_or_default();
        if path.is_empty() || path.starts_with("//") {
            return Err(PanError::new("api", "123 下载接口未返回 downloadPath"));
        }
        let prefix = opt_str(&data, "dispatchList.0.prefix").unwrap_or_default();
        let url = if path.starts_with("http://") || path.starts_with("https://") {
            path
        } else if prefix.starts_with("http://") || prefix.starts_with("https://") {
            let p = prefix.trim_end_matches('/');
            format!("{}/{}", p, path.trim_start_matches('/'))
        } else {
            return Err(PanError::new("api", "123 下载接口返回的地址无法拼接"));
        };
        Ok(DirectLink::new(url).file_name(entry.name.clone()).size(entry.size))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_normalize() {
        assert_eq!(normalize_share_key("qEyA-dFi3H?pwd=L2AX"), "qEyA-dFi3H");
        assert_eq!(normalize_share_key("https://x/s/abc.html#foo"), "abc");
    }

    #[test]
    fn uid_decode() {
        assert_eq!(decode_uid("qEyA-dFi3H").as_deref(), Some("1657379"));
        assert_eq!(decode_uid("AKYRVv-lZuov").as_deref(), Some("1811633682"));
    }
}

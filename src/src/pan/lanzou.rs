//! 蓝奏云（lanzou* / lanzn.com 等）。
//!
//! 全流程匿名可用（2026-12 实测）：
//! 1. `GET https://{host}/{fid}`：首次常被反爬 `arg1='…'` 挑战页拦截，
//!    需按 [`acw_sc_v2`] 计算 `acw_sc__v2` Cookie 后重放；
//! 2. 分享页含 `<iframe src="/fn?…">`、`fid = 334060287;`；
//! 3. iframe 页含 `wp_sign` / `ajaxdata` / `kdns` 与 `$.ajax({url:'/ajaxfiles.php?file={fid}', data:{action:'downprocess', …}})`；
//! 4. POST `/ajaxfiles.php?file={fid}`（form）→ `{zt:1, dom, url}`；
//! 5. `GET {dom}/file/{url}`（可能再遇 acw 挑战）→ 302 到 CDN 直链。

use serde_json::Value;

use super::{between, find_number_after, query_param, DirectLink, Entry, Env, Pan, PanError, PanKind, PanLink, PanResult, ShareSession};
use crate::net::{Http, Request, Response};
use crate::util::json::opt_str;

pub struct Lanzou;

const POS: [usize; 40] = [
    15, 35, 29, 24, 33, 16, 1, 38, 10, 9, 19, 31, 40, 27, 22, 23, 25, 13, 6, 11, 39, 18, 20, 8, 14, 21, 32, 26, 2, 30,
    7, 4, 17, 5, 3, 28, 34, 37, 12, 36,
];
const MASK: &str = "3000176000856006061501533003690027800375";

/// 蓝奏云反爬 `acw_sc__v2` 算法：arg1 按位置表重排成 40 字符 hex，逐字节与固定 mask 异或。
pub fn acw_sc_v2(arg1: &str) -> String {
    let chars: Vec<char> = arg1.chars().collect();
    let mut out = vec!['\0'; 40];
    for (i, ch) in chars.iter().enumerate() {
        let pos = i + 1;
        if let Some(idx) = POS.iter().position(|&p| p == pos) {
            out[idx] = *ch;
        }
    }
    let s: String = out.into_iter().collect();
    let mut hex = String::with_capacity(40);
    for i in (0..40).step_by(2) {
        let a = u8::from_str_radix(&s[i..i + 2], 16).unwrap_or(0);
        let b = u8::from_str_radix(&MASK[i..i + 2], 16).unwrap_or(0);
        hex.push_str(&format!("{:02x}", a ^ b));
    }
    hex
}

/// 从页面脚本里取 `var xxx='...'` / `xxx = '...'` 形式的值。
fn js_string(html: &str, name: &str) -> Option<String> {
    for pat in [format!("{}=", name), format!("{} =", name)] {
        let mut start = 0;
        while let Some(i) = html[start..].find(&pat) {
            let after = start + i + pat.len();
            let rest = html[after..].trim_start();
            let rest = rest.strip_prefix("'").or_else(|| rest.strip_prefix('"'));
            if let Some(r) = rest {
                let quote = if html[after..].trim_start().starts_with('\'') { '\'' } else { '"' };
                if let Some(end) = r.find(quote) {
                    let val = &r[..end];
                    if !val.is_empty() && val.len() < 2000 {
                        return Some(val.to_string());
                    }
                }
            }
            start = after;
        }
    }
    None
}

fn js_number(html: &str, name: &str) -> Option<String> {
    let pat = format!("{}=", name);
    let pos = html.find(&pat).or_else(|| html.find(&format!("{} =", name)))?;
    let rest = html[pos + pat.len()..].trim_start();
    let num: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if num.is_empty() {
        None
    } else {
        Some(num)
    }
}

fn has_password_form(html: &str) -> bool {
    html.contains("name=\"pwd\"") || html.contains("id=\"pwd\"") || html.contains("name='pwd'") || html.contains("id='pwd'")
}

fn is_challenge(body: &str) -> bool {
    body.len() < 12000 && body.contains("arg1='") && body.contains("acw_sc__v2")
}

/// 带 acw 挑战处理的请求；返回最终响应（默认跟随重定向）。
fn request_acw(http: &Http, req: Request) -> Result<Response, crate::net::HttpError> {
    let req = req;
    for _ in 0..3 {
        let url = req.url.clone();
        let resp = http.send(req.clone())?;
        let text = String::from_utf8_lossy(&resp.body);
        if is_challenge(&text) {
            if let Some(arg1) = between(&text, "arg1='", "'") {
                let val = acw_sc_v2(arg1);
                if let Some(host) = url.split("://").nth(1).and_then(|r| r.split('/').next()) {
                    http.jar.set_raw(host, "acw_sc__v2", &val);
                }
                continue;
            }
        }
        return Ok(resp);
    }
    http.send(req)
}

/// 不跟随重定向的版本（用于最后一步拿 302 Location）。
fn request_acw_noredirect(http: &Http, req: Request) -> Result<Response, crate::net::HttpError> {
    let req = req;
    for _ in 0..3 {
        let url = req.url.clone();
        // 手动实现不跟随：用 no_redirect 但 Http::send 会返回 3xx 响应
        let r2 = req.clone().no_redirect();
        let resp = http.send(r2)?;
        if (300..400).contains(&resp.status) {
            return Ok(resp);
        }
        let text = String::from_utf8_lossy(&resp.body);
        if is_challenge(&text) {
            if let Some(arg1) = between(&text, "arg1='", "'") {
                let val = acw_sc_v2(arg1);
                if let Some(host) = url.split("://").nth(1).and_then(|r| r.split('/').next()) {
                    http.jar.set_raw(host, "acw_sc__v2", &val);
                }
                continue;
            }
        }
        return Ok(resp);
    }
    http.send(req.no_redirect())
}

fn host_of(url: &str) -> String {
    url.split("://").nth(1).and_then(|r| r.split('/').next()).unwrap_or("").to_string()
}

fn is_lanzou_host(host: &str) -> bool {
    let h = host.to_ascii_lowercase();
    h.contains("lanzou") || h.ends_with(".lanzn.com") || h == "lanzn.com" || h.ends_with(".lanzn.cn") || h.contains("lanzv")
}

impl Lanzou {
    fn page_text(resp: &Response) -> String {
        String::from_utf8_lossy(&resp.body).to_string()
    }

    fn page_url(host: &str, fid: &str, pwd: &str) -> String {
        if pwd.is_empty() {
            format!("https://{}/{}", host, fid)
        } else {
            format!("https://{}/{}?pwd={}", host, fid, crate::util::url_encode(pwd))
        }
    }

    /// 从分享页/iframe 解析直链步骤，返回 (iframe_url, fid, wp_sign, ajaxdata, kdns, ajax_path)。
    fn parse_page(env: &dyn Env, host: &str, fid: &str, pwd: &str) -> PanResult<(String, String, String, String, String, String)> {
        let http = env.http();
        let mut url = Self::page_url(host, fid, pwd);
        let mut resp = request_acw(http, Request::get(&url).referer(&format!("https://{}/", host)).header("Accept", "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"))?;
        let mut html = Self::page_text(&resp);
        // 密码表单：POST 一次
        if has_password_form(&html) && !pwd.is_empty() {
            let req = Request::post(&url)
                .referer(&format!("https://{}/", host))
                .origin(&format!("https://{}", host))
                .header("Accept", "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8")
                .form(&[("pwd", pwd)]);
            resp = request_acw(http, req)?;
            html = Self::page_text(&resp);
            let final_url = resp.url.clone();
            if !final_url.is_empty() {
                url = final_url;
            }
        }
        if has_password_form(&html) && pwd.is_empty() {
            return Err(PanError::new("passcode_required", "该蓝奏云分享需要提取码"));
        }
        if has_password_form(&html) {
            // 提交后仍是密码表单 → 提取码错误
            if html.contains("密码错误") || html.contains("提取码错误") || html.contains("密码不正确") {
                return Err(PanError::new("passcode_wrong", "蓝奏云提取码错误"));
            }
            return Err(PanError::new("passcode_wrong", "蓝奏云提取码错误或需要验证"));
        }
        // fid 兜底
        let fid = if html.contains("fid =") || html.contains("fid=") {
            find_number_after(&html, "fid").map(|n| n.to_string()).unwrap_or_else(|| fid.to_string())
        } else {
            fid.to_string()
        };
        // iframe
        let iframe_src = between(&html, "<iframe", ">")
            .and_then(|tag| between(tag, "src=\"", "\"").or_else(|| between(tag, "src='", "'")))
            .map(|s| s.to_string());
        let iframe_path = match iframe_src {
            Some(s) if !s.is_empty() => s,
            _ => {
                // 少数页面没有 iframe，脚本直接内联
                return Err(PanError::new("api", "蓝奏云页面结构异常（未找到下载入口 iframe）"));
            }
        };
        let iframe_url = if iframe_path.starts_with("http") {
            iframe_path.clone()
        } else if iframe_path.starts_with('/') {
            format!("https://{}{}", host, iframe_path)
        } else {
            format!("https://{}/{}", host, iframe_path)
        };
        let ir = request_acw(
            http,
            Request::get(&iframe_url)
                .referer(&url)
                .header("Accept", "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"),
        )?;
        let ih = Self::page_text(&ir);
        let wp_sign = js_string(&ih, "wp_sign").unwrap_or_default();
        let ajaxdata = js_string(&ih, "ajaxdata").unwrap_or_default();
        let kdns = js_number(&ih, "kdns").unwrap_or_else(|| "1".into());
        if wp_sign.is_empty() || ajaxdata.is_empty() {
            return Err(PanError::new("api", "蓝奏云 iframe 页缺少签名参数（可能页面已改版）"));
        }
        // ajax 地址：url : '/ajaxfiles.php?file=334060287'
        let ajax_path = {
            let start = ih.find("ajaxfiles.php?file=").or_else(|| ih.find("ajaxm.php?file="));
            match start {
                Some(i) => {
                    let lead = if ih[..i].ends_with('/') {
                        let before = &ih[..i];
                        if before.ends_with("'/") || before.ends_with("\"/") {
                            i - 1
                        } else {
                            i
                        }
                    } else {
                        i
                    };
                    let rest = &ih[lead..];
                    let end = rest.find('\'').or_else(|| rest.find('"')).unwrap_or(rest.len());
                    rest[..end].to_string()
                }
                None => format!("/ajaxfiles.php?file={}", fid),
            }
        };
        Ok((iframe_url, fid, wp_sign, ajaxdata, kdns, ajax_path))
    }
}

impl Pan for Lanzou {
    fn kind(&self) -> PanKind {
        PanKind::Lanzou
    }

    fn detect(&self, url: &str) -> Option<PanLink> {
        let u = url.trim();
        let host = host_of(u);
        if !is_lanzou_host(&host) {
            return None;
        }
        let path = u.split("://").nth(1)?.split('/').nth(1)?;
        let fid: String = path.chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
        if fid.is_empty() || fid.starts_with('b') || fid.starts_with("tp") {
            // b* 为文件夹分享，当前仅支持单文件
            return None;
        }
        Some(PanLink {
            kind: PanKind::Lanzou,
            url: u.to_string(),
            share_id: fid,
            passcode: query_param(u, &["pwd", "passcode", "code"]),
        })
    }

    fn open(&self, env: &dyn Env, link: &PanLink, passcode: &str) -> PanResult<ShareSession> {
        let host = host_of(&link.url);
        let fid = link.share_id.clone();
        let http = env.http();
        // 先取页面拿标题（缓存 iframe 参数放 token，resolve 时可能因过期重取）
        let (iframe_url, fid2, wp_sign, ajaxdata, kdns, ajax_path) = Self::parse_page(env, &host, &fid, passcode)?;
        let page_url = Self::page_url(&host, &fid, passcode);
        let page = request_acw(
            http,
            Request::get(&page_url).referer(&format!("https://{}/", host)).header("Accept", "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"),
        )?;
        let html = Self::page_text(&page);
        let title = between(&html, "<title>", "</title>")
            .map(|s| s.trim().trim_end_matches(" - 蓝奏云").trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("蓝奏云 {}", fid));
        let size = find_size_hint(&html);
        let entry = Entry {
            id: fid2.clone(),
            name: title.clone(),
            size,
            is_dir: false,
            extra: serde_json::json!({
                "fid": fid2,
                "host": host,
                "wp_sign": wp_sign,
                "ajaxdata": ajaxdata,
                "kdns": kdns,
                "ajax_path": ajax_path,
                "iframe_url": iframe_url,
                "page_url": page_url,
            }),
        };
        Ok(ShareSession {
            kind: PanKind::Lanzou,
            share_id: fid,
            passcode: passcode.to_string(),
            title,
            token: serde_json::json!({"host": host}),
            entries: vec![entry],
            extra: serde_json::json!({}),
        })
    }

    fn list_dir(&self, _env: &dyn Env, _sess: &ShareSession, _dir: &Entry) -> PanResult<Vec<Entry>> {
        Err(PanError::new("unsupported", "蓝奏云单文件分享没有子目录"))
    }

    fn resolve(&self, env: &dyn Env, sess: &ShareSession, entry: &Entry) -> PanResult<DirectLink> {
        let http = env.http();
        let host = opt_str(&entry.extra, "host").unwrap_or_else(|| host_of(&sess.token.get("host").and_then(|v| v.as_str()).unwrap_or("")));
        let host = if host.is_empty() { opt_str(&sess.token, "host").unwrap_or_default() } else { host };
        let fid = opt_str(&entry.extra, "fid").unwrap_or_else(|| entry.id.clone());
        let mut wp_sign = opt_str(&entry.extra, "wp_sign").unwrap_or_default();
        let mut ajaxdata = opt_str(&entry.extra, "ajaxdata").unwrap_or_default();
        let mut kdns = opt_str(&entry.extra, "kdns").unwrap_or_else(|| "1".into());
        let mut ajax_path = opt_str(&entry.extra, "ajax_path").unwrap_or_else(|| format!("/ajaxfiles.php?file={}", fid));
        let mut iframe_url = opt_str(&entry.extra, "iframe_url").unwrap_or_default();
        let mut file_name = entry.name.clone();

        // 会话里的签名可能已过期：失败时重新走一遍页面
        let mut last_err: Option<PanError> = None;
        for attempt in 0..2 {
            if attempt == 1 || wp_sign.is_empty() || ajaxdata.is_empty() {
                match Self::parse_page(env, &host, &fid, &sess.passcode) {
                    Ok((iu, _f, ws, ad, kd, ap)) => {
                        iframe_url = iu;
                        wp_sign = ws;
                        ajaxdata = ad;
                        kdns = kd;
                        ajax_path = ap;
                    }
                    Err(e) => {
                        return Err(e);
                    }
                }
            }
            let ajax_url = format!("https://{}{}", host, ajax_path);
            let form: Vec<(&str, &str)> = vec![
                ("action", "downprocess"),
                ("websignkey", &ajaxdata),
                ("signs", &ajaxdata),
                ("sign", &wp_sign),
                ("websign", ""),
                ("kd", &kdns),
                ("ves", "1"),
            ];
            let req = Request::post(&ajax_url)
                .referer(&iframe_url)
                .origin(&format!("https://{}", host))
                .header("Accept", "application/json, text/javascript, */*; q=0.01")
                .header("X-Requested-With", "XMLHttpRequest")
                .form(&form);
            let resp = match http.send(req) {
                Ok(r) => r,
                Err(e) => {
                    last_err = Some(PanError::new("network", format!("蓝奏 ajaxfiles 请求失败：{}", e)));
                    continue;
                }
            };
            let j: Value = match resp.json() {
                Ok(v) => v,
                Err(_) => {
                    last_err = Some(PanError::new("api", format!("蓝奏 ajaxfiles 返回非 JSON（HTTP {}）", resp.status)));
                    continue;
                }
            };
            let zt = j.get("zt").map(|v| v.as_i64().unwrap_or_else(|| v.as_str().and_then(|s| s.parse().ok()).unwrap_or(0))).unwrap_or(0);
            if zt != 1 {
                let msg = opt_str(&j, "inf").or_else(|| opt_str(&j, "msg")).unwrap_or_default();
                last_err = Some(PanError::new(
                    if msg.contains("密码") { "passcode_wrong" } else { "api" },
                    format!("蓝奏云下载接口返回失败（zt={} {}）", zt, msg),
                ));
                continue;
            }
            let dom = opt_str(&j, "dom").unwrap_or_default();
            let rel = opt_str(&j, "url").unwrap_or_default();
            if dom.is_empty() || rel.is_empty() {
                last_err = Some(PanError::new("api", "蓝奏云下载接口未返回 dom/url"));
                continue;
            }
            let dom_trim = dom.trim_end_matches('/').to_string();
            let final_url = if rel.starts_with("http") {
                rel
            } else if rel.starts_with('/') {
                format!("{}{}", dom_trim, rel)
            } else {
                format!("{}/file/{}", dom_trim, rel)
            };
            // 解析跳转：先拿 302 Location（目标 host 可能再次触发 acw）
            let referer = if iframe_url.is_empty() { format!("https://{}/", host) } else { iframe_url.clone() };
            let fr = request_acw_noredirect(
                http,
                Request::get(&final_url)
                    .referer(&referer)
                    .header("Accept", "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"),
            )?;
            if (300..400).contains(&fr.status) {
                if let Some(loc) = fr.header("location") {
                    let abs = if loc.starts_with("http") {
                        loc.to_string()
                    } else if loc.starts_with('/') {
                        format!("{}{}", dom_trim, loc)
                    } else {
                        format!("{}/{}", dom_trim, loc)
                    };
                    if let Some(name) = fr.header("content-disposition").and_then(crate::util::filename_from_disposition) {
                        file_name = name;
                    }
                    return Ok(DirectLink::new(abs).file_name(file_name).size(entry.size));
                }
            }
            // 没跳转：可能直接 200 文件，也可能是错误页
            if fr.status == 200 {
                let ct = fr.header("content-type").unwrap_or("").to_ascii_lowercase();
                if !ct.contains("text/html") {
                    if let Some(name) = fr.header("content-disposition").and_then(crate::util::filename_from_disposition) {
                        file_name = name;
                    }
                    return Ok(DirectLink::new(final_url.clone()).header("Referer", &referer).file_name(file_name).size(entry.size));
                }
                let preview: String = Self::page_text(&fr).chars().take(120).collect();
                last_err = Some(PanError::new("blocked", format!("蓝奏云下载页返回了 HTML（被风控或链接失效）：{}", preview.replace('\n', " "))));
            } else {
                last_err = Some(PanError::new("api", format!("蓝奏云下载页 HTTP {}", fr.status)));
            }
        }
        Err(last_err.unwrap_or_else(|| PanError::new("api", "蓝奏云直链解析失败")))
    }
}

fn find_size_hint(html: &str) -> u64 {
    // 页面里常见 "文件大小： 2.6 M" / `2.6 MB`
    if let Some(seg) = between(html, "文件大小", "</div>") {
        let lower = seg.to_ascii_lowercase();
        let bytes: Vec<char> = lower.chars().collect();
        for i in 0..bytes.len() {
            if bytes[i].is_ascii_digit() || bytes[i] == '.' {
                let num: String = bytes[i..].iter().take_while(|c| c.is_ascii_digit() || **c == '.').collect();
                if let Ok(v) = num.parse::<f64>() {
                    let rest: String = bytes[i + num.len()..].iter().take(6).collect();
                    let mult = if rest.contains("gb") || rest.contains('g') {
                        1024.0 * 1024.0 * 1024.0
                    } else if rest.contains("mb") || rest.contains('m') {
                        1024.0 * 1024.0
                    } else if rest.contains("kb") || rest.contains('k') {
                        1024.0
                    } else {
                        1.0
                    };
                    return (v * mult) as u64;
                }
            }
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acw_algorithm_shape() {
        let v = acw_sc_v2("0123456789abcdef0123456789abcdef01234567");
        assert_eq!(v.len(), 40);
        assert!(v.chars().all(|c| c.is_ascii_hexdigit()));
    }
}

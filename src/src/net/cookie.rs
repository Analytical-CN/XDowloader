//! 简易 CookieJar：按域名后缀匹配，随请求自动携带、自动从 Set-Cookie 吸收。
//! 网盘登录（WebView）拿到的 Cookie 也通过 `import` 注入到这里，解析器无需关心来源。

use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use url::Url;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Cookie {
    /// 规范化域名：小写、不带前导点
    pub domain: String,
    pub name: String,
    pub value: String,
    #[serde(default = "default_path")]
    pub path: String,
    #[serde(default)]
    pub secure: bool,
    #[serde(default)]
    pub host_only: bool,
}

fn default_path() -> String {
    "/".into()
}

#[derive(Default)]
pub struct CookieJar {
    inner: Mutex<Vec<Cookie>>,
}

fn norm_domain(d: &str) -> String {
    d.trim().trim_start_matches('.').to_ascii_lowercase()
}

impl CookieJar {
    pub fn new() -> Self {
        Self::default()
    }

    /// 吸收一条 `Set-Cookie` 响应头。`host` 为请求主机名。
    pub fn set_from_header(&self, host: &str, set_cookie: &str) {
        let mut parts = set_cookie.split(';');
        let pair = match parts.next() {
            Some(p) => p.trim(),
            None => return,
        };
        let (name, value) = match pair.split_once('=') {
            Some((n, v)) => (n.trim().to_string(), v.trim().to_string()),
            None => return,
        };
        if name.is_empty() {
            return;
        }
        let mut domain = norm_domain(host);
        let mut host_only = true;
        let mut path = String::from("/");
        let mut secure = false;
        let mut max_age_zero = false;
        for attr in parts {
            let attr = attr.trim();
            let (k, v) = match attr.split_once('=') {
                Some((k, v)) => (k.trim().to_ascii_lowercase(), v.trim()),
                None => (attr.to_ascii_lowercase(), ""),
            };
            match k.as_str() {
                "domain" if !v.is_empty() => {
                    let d = norm_domain(v);
                    // 只接受与请求主机同域或父域的 Domain
                    let h = norm_domain(host);
                    if h == d || h.ends_with(&format!(".{}", d)) {
                        domain = d;
                        host_only = false;
                    }
                }
                "path" if v.starts_with('/') => path = v.to_string(),
                "secure" => secure = true,
                "max-age" => {
                    if v.trim().parse::<i64>().map(|n| n <= 0).unwrap_or(false) {
                        max_age_zero = true;
                    }
                }
                _ => {}
            }
        }
        let mut jar = self.inner.lock().unwrap();
        jar.retain(|c| !(c.domain == domain && c.name == name && c.path == path));
        if max_age_zero || value.is_empty() {
            return;
        }
        jar.push(Cookie { domain, name, value, path, secure, host_only });
    }

    /// 直接注入一条 Cookie（登录回调 / 配置里的手动 Cookie）。
    pub fn set_raw(&self, domain: &str, name: &str, value: &str) {
        let domain = norm_domain(domain);
        let name = name.trim();
        if domain.is_empty() || name.is_empty() {
            return;
        }
        let mut jar = self.inner.lock().unwrap();
        jar.retain(|c| !(c.domain == domain && c.name == name && c.path == "/"));
        jar.push(Cookie {
            domain: domain.clone(),
            name: name.to_string(),
            value: value.trim().to_string(),
            path: "/".into(),
            secure: false,
            host_only: true,
        });
    }

    /// 导入形如 `a=1; b=2` 的 Cookie 串到指定域名（如 `.uc.cn`）。
    pub fn import(&self, domain: &str, cookie_str: &str) {
        for part in cookie_str.split(';') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            if let Some((n, v)) = part.split_once('=') {
                self.set_raw(domain, n, v);
            }
        }
    }

    /// 当前请求应携带的 `Cookie` 头值（无 Cookie 时返回 None）。
    pub fn header_for(&self, url: &Url) -> Option<String> {
        self.header_for_filtered(url, &[])
    }

    /// 同 `header_for`，但跳过 `skip` 里列出的 Cookie 名（大小写不敏感）。
    /// 用于百度等「访客阶段不能带登录 Cookie、取直链时才带」的站点。
    pub fn header_for_filtered(&self, url: &Url, skip: &[String]) -> Option<String> {
        let host = url.host_str()?.to_ascii_lowercase();
        let is_https = url.scheme() == "https";
        let req_path = url.path();
        let jar = self.inner.lock().unwrap();
        let mut list: Vec<&Cookie> = jar
            .iter()
            .filter(|c| {
                (host == c.domain || host.ends_with(&format!(".{}", c.domain)))
                    && (!c.secure || is_https)
                    && req_path.starts_with(&c.path)
                    && !skip.iter().any(|s| s.eq_ignore_ascii_case(&c.name))
            })
            .collect();
        // 路径更长的优先
        list.sort_by(|a, b| b.path.len().cmp(&a.path.len()));
        if list.is_empty() {
            return None;
        }
        Some(list.iter().map(|c| format!("{}={}", c.name, c.value)).collect::<Vec<_>>().join("; "))
    }

    /// 取某域名（含子域）下指定名字的 Cookie 值。
    pub fn get(&self, domain: &str, name: &str) -> Option<String> {
        let d = norm_domain(domain);
        let jar = self.inner.lock().unwrap();
        jar.iter()
            .find(|c| c.name == name && (c.domain == d || c.domain.ends_with(&format!(".{}", d)) || d.ends_with(&format!(".{}", c.domain))))
            .map(|c| c.value.clone())
    }

    pub fn domain_names(&self) -> Vec<String> {
        let mut v: Vec<String> = self.inner.lock().unwrap().iter().map(|c| c.domain.clone()).collect();
        v.sort();
        v.dedup();
        v
    }

    pub fn remove_domain(&self, domain: &str) {
        let d = norm_domain(domain);
        let mut jar = self.inner.lock().unwrap();
        jar.retain(|c| c.domain != d && !c.domain.ends_with(&format!(".{}", d)));
    }

    pub fn snapshot(&self) -> Vec<Cookie> {
        self.inner.lock().unwrap().clone()
    }

    pub fn load(&self, cookies: Vec<Cookie>) {
        let mut jar = self.inner.lock().unwrap();
        *jar = cookies;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filtered_header_skips_login_cookies() {
        let jar = CookieJar::new();
        jar.import("baidu.com", "BDUSS=abc; STOKEN=def; BDCLND=xyz");
        let u = Url::parse("https://pan.baidu.com/s/1abc").unwrap();
        let all = jar.header_for(&u).unwrap();
        assert!(all.contains("BDUSS=abc") && all.contains("BDCLND=xyz"));
        let skip: Vec<String> = vec!["BDUSS".into(), "STOKEN".into()];
        let guest = jar.header_for_filtered(&u, &skip).unwrap();
        assert!(!guest.contains("BDUSS="));
        assert!(!guest.contains("STOKEN="));
        assert!(guest.contains("BDCLND=xyz"));
        // 只带登录 Cookie 时，屏蔽后应没有 Cookie 可发
        let jar2 = CookieJar::new();
        jar2.import("baidu.com", "BDUSS=abc");
        assert!(jar2.header_for_filtered(&u, &skip).is_none());
        // 其它域不受影响
        let u2 = Url::parse("https://pan.quark.cn/").unwrap();
        assert!(jar2.header_for(&u2).is_none());
    }
}

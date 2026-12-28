//! 通用小工具：hex / 编码 / 时间 / 随机数 / 文件名清洗 / Content-Disposition 解析。
//! 不依赖任何平台 API，桌面与 Android 共用。

pub mod json;

use std::time::{SystemTime, UNIX_EPOCH};

/* ---------------- 时间 ---------------- */

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

pub fn now_secs() -> u64 {
    now_ms() / 1000
}

/// 解析 HTTP Date 头（IMF-fixdate，如 `Mon, 28 Dec 2026 16:23:44 GMT`）为 Unix 秒。
/// 只用于蓝奏优享的时间戳对齐，解析失败返回 None 由调用方回退本机时间。
pub fn parse_http_date(s: &str) -> Option<u64> {
    let s = s.trim();
    let rest = s.split_once(',')?.1.trim();
    let mut it = rest.split_whitespace();
    let day: i64 = it.next()?.parse().ok()?;
    let mon = match it.next()? {
        "Jan" => 1, "Feb" => 2, "Mar" => 3, "Apr" => 4, "May" => 5, "Jun" => 6,
        "Jul" => 7, "Aug" => 8, "Sep" => 9, "Oct" => 10, "Nov" => 11, "Dec" => 12,
        _ => return None,
    };
    let year: i64 = it.next()?.parse().ok()?;
    let mut hms = it.next()?.split(':');
    let hh: i64 = hms.next()?.parse().ok()?;
    let mm: i64 = hms.next()?.parse().ok()?;
    let ss: i64 = hms.next()?.parse().ok()?;
    let secs = days_from_civil(year, mon, day) * 86400 + hh * 3600 + mm * 60 + ss;
    if secs < 0 {
        None
    } else {
        Some(secs as u64)
    }
}

/// Howard Hinnant 的 civil-from-days 逆算法。
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// 按 UTC+8 生成本地时间 `YYYYMMDDHHMM`（123 云盘签名用，不依赖系统时区库）。
pub fn yyyymmddhhmm_cst(secs: u64) -> String {
    let t = secs as i64 + 8 * 3600;
    let days = t.div_euclid(86400);
    let rem = t.rem_euclid(86400);
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    let hh = rem / 3600;
    let mm = (rem % 3600) / 60;
    format!("{:04}{:02}{:02}{:02}{:02}", y, m, d, hh, mm)
}

/* ---------------- hex / 摘要 ---------------- */

pub fn hex_encode(b: &[u8]) -> String {
    const T: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(b.len() * 2);
    for &x in b {
        s.push(T[(x >> 4) as usize] as char);
        s.push(T[(x & 15) as usize] as char);
    }
    s
}

pub fn md5_hex(data: &[u8]) -> String {
    use md5::{Digest, Md5};
    let mut h = Md5::new();
    h.update(data);
    hex_encode(&h.finalize())
}

/* ---------------- 随机数 ---------------- */

/// 尽量取系统随机源；不可用时退回时间 + 地址扰动（仅用于设备号 / uuid / nonce，不是密码学用途也可接受）。
pub fn rand_bytes(n: usize) -> Vec<u8> {
    use std::io::Read;
    let mut buf = vec![0u8; n];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        if f.read_exact(&mut buf).is_ok() {
            return buf;
        }
    }
    let mut st = now_ms() ^ (std::process::id() as u64).wrapping_mul(0x9E3779B97F4A7C15) ^ (buf.as_ptr() as u64);
    for b in buf.iter_mut() {
        st ^= st << 13;
        st ^= st >> 7;
        st ^= st << 17;
        *b = (st & 0xff) as u8;
    }
    buf
}

pub fn rand_hex(n: usize) -> String {
    hex_encode(&rand_bytes(n))
}

pub fn uuid_v4() -> String {
    let mut b = rand_bytes(16);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h = hex_encode(&b);
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

/* ---------------- URL 编码 ---------------- */

/// 百分号编码（保留 `-_.~` 与非保留字母数字），空格编码为 `%20`。
pub fn url_encode(s: &str) -> String {
    const T: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(s.len() * 3);
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(T[(b >> 4) as usize] as char);
            out.push(T[(b & 15) as usize] as char);
        }
    }
    out
}

/// 把 `[(k, v)]` 编码成 `a=1&b=2`（值按 url_encode 编码）。
pub fn url_encode_pairs(pairs: &[(&str, &str)]) -> String {
    let mut out = String::new();
    for (i, (k, v)) in pairs.iter().enumerate() {
        if i > 0 {
            out.push('&');
        }
        out.push_str(k);
        out.push('=');
        out.push_str(&url_encode(v));
    }
    out
}

/* ---------------- 文件名 ---------------- */

/// 清理文件名：去掉路径分隔符与控制字符，折叠空白，限制长度（按字节），避免 `.` / `..`。
pub fn sanitize_filename(name: &str) -> String {
    let mut s = String::with_capacity(name.len());
    for ch in name.chars() {
        if ch.is_control() {
            continue;
        }
        match ch {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => s.push('_'),
            _ => s.push(ch),
        }
    }
    let s: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut s = s.trim_matches(|c: char| c == '.' || c == ' ').to_string();
    if s.is_empty() {
        s = "download.bin".into();
    }
    // 保留扩展名，截断主名
    let (stem, ext) = match s.rfind('.') {
        Some(i) if i > 0 && s.len() - i <= 16 => (&s[..i], &s[i..]),
        _ => (s.as_str(), ""),
    };
    let max_stem = 150usize.saturating_sub(ext.len());
    if stem.len() > max_stem {
        let mut cut = max_stem;
        while cut > 0 && !stem.is_char_boundary(cut) {
            cut -= 1;
        }
        s = format!("{}{}", &stem[..cut], ext);
    }
    s
}

/// 从 Content-Disposition 中提取文件名：优先 `filename*=UTF-8''...`，其次 `filename="..."` / 裸值。
pub fn filename_from_disposition(v: &str) -> Option<String> {
    let lower = v.to_ascii_lowercase();
    // filename*=UTF-8''%E4%B8%AD...
    if let Some(pos) = lower.find("filename*=") {
        let rest = &v[pos + 10..];
        let val = rest.split(';').next().unwrap_or("").trim();
        let val = val.trim_matches('"');
        let encoded = match val.find("''") {
            Some(i) => &val[i + 2..],
            None => val,
        };
        if let Some(d) = percent_decode(encoded) {
            let name = String::from_utf8_lossy(&d).to_string();
            let name = sanitize_filename(&name);
            if !name.is_empty() {
                return Some(name);
            }
        }
    }
    if let Some(pos) = lower.find("filename=") {
        let rest = &v[pos + 9..];
        let mut val = rest.split(';').next().unwrap_or("").trim().to_string();
        if val.starts_with('"') {
            val = val.trim_matches('"').to_string();
        }
        // 有些服务器把 filename 也做了 URL 编码
        let name = if val.contains('%') {
            percent_decode(&val).map(|d| String::from_utf8_lossy(&d).to_string()).unwrap_or(val)
        } else {
            val
        };
        let name = sanitize_filename(&name);
        if !name.is_empty() {
            return Some(name);
        }
    }
    None
}

pub fn percent_decode(s: &str) -> Option<Vec<u8>> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hi = (b[i + 1] as char).to_digit(16);
            let lo = (b[i + 2] as char).to_digit(16);
            match (hi, lo) {
                (Some(h), Some(l)) => {
                    out.push((h * 16 + l) as u8);
                    i += 3;
                    continue;
                }
                _ => {}
            }
        }
        out.push(b[i]);
        i += 1;
    }
    Some(out)
}

/// 人类可读大小（日志 / CLI 用；WebUI 侧也有自己的格式化）。
pub fn fmt_size(n: u64) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{} {}", n, U[0])
    } else {
        format!("{:.2} {}", v, U[i])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn md5_vec() {
        assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
    }

    #[test]
    fn cst_time() {
        // 2026-12-28 16:22:42 UTC = 2026-12-29 00:22 CST
        assert_eq!(yyyymmddhhmm_cst(1798474962), "202612290022");
    }

    #[test]
    fn http_date() {
        assert_eq!(parse_http_date("Mon, 28 Dec 2026 16:23:44 GMT"), Some(1798475024));
    }

    #[test]
    fn filename_clean() {
        assert_eq!(sanitize_filename("a/b:c?.txt"), "a_b_c_.txt");
        assert_eq!(filename_from_disposition("attachment; filename*=UTF-8''%E6%B5%8B%E8%AF%95.pdf"), Some("测试.pdf".into()));
        assert_eq!(filename_from_disposition("attachment; filename=\"a b.zip\""), Some("a b.zip".into()));
    }

    #[test]
    fn uuid_shape() {
        let u = uuid_v4();
        assert_eq!(u.len(), 36);
        assert_eq!(&u[14..15], "4");
    }
}

//! serde_json::Value 的读取小工具：网盘接口字段类型混乱（数字常以字符串出现），
//! 统一在这里做宽松解析，解析失败返回 None / 默认值，不 panic。

use serde_json::Value;

/// 沿路径取子节点，路径段可以是对象键或数组下标（`"data.list.0.fid"`）。
pub fn at<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    let mut cur = v;
    for seg in path.split('.') {
        if seg.is_empty() {
            continue;
        }
        cur = match cur {
            Value::Object(m) => m.get(seg)?,
            Value::Array(a) => a.get(seg.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(cur)
}

pub fn opt_str(v: &Value, path: &str) -> Option<String> {
    let n = at(v, path)?;
    match n {
        Value::String(s) => Some(s.clone()),
        Value::Number(x) => Some(x.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

pub fn str_or(v: &Value, path: &str, default: &str) -> String {
    opt_str(v, path).unwrap_or_else(|| default.to_string())
}

pub fn opt_u64(v: &Value, path: &str) -> Option<u64> {
    match at(v, path)? {
        Value::Number(n) => n.as_u64().or_else(|| n.as_f64().map(|f| f.max(0.0) as u64)),
        Value::String(s) => s.trim().parse::<u64>().ok().or_else(|| s.trim().parse::<f64>().ok().map(|f| f.max(0.0) as u64)),
        _ => None,
    }
}

pub fn u64_or(v: &Value, path: &str, default: u64) -> u64 {
    opt_u64(v, path).unwrap_or(default)
}

pub fn opt_i64(v: &Value, path: &str) -> Option<i64> {
    match at(v, path)? {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => s.trim().parse::<i64>().ok(),
        _ => None,
    }
}

pub fn i64_or(v: &Value, path: &str, default: i64) -> i64 {
    opt_i64(v, path).unwrap_or(default)
}

pub fn opt_bool(v: &Value, path: &str) -> Option<bool> {
    match at(v, path)? {
        Value::Bool(b) => Some(*b),
        Value::Number(n) => Some(n.as_i64().unwrap_or(0) != 0),
        Value::String(s) => Some(s == "true" || s == "1"),
        _ => None,
    }
}

pub fn is_true(v: &Value, path: &str) -> bool {
    opt_bool(v, path).unwrap_or(false)
}

/// `code` 字段转 i64（不同网盘 code 有的是数字、有的是字符串）。
pub fn code_of(v: &Value) -> i64 {
    i64_or(v, "code", i64::MIN)
}

/// 取数组引用；路径指向的不是数组时返回空切片。
pub fn arr<'a>(v: &'a Value, path: &str) -> &'a [Value] {
    match at(v, path) {
        Some(Value::Array(a)) => a.as_slice(),
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn lenient_numbers() {
        let v = json!({"data": {"list": [{"size": "123", "fid": 9}], "ok": true}});
        assert_eq!(u64_or(&v, "data.list.0.size", 0), 123);
        assert_eq!(str_or(&v, "data.list.0.fid", ""), "9");
        assert!(is_true(&v, "data.ok"));
        assert_eq!(opt_str(&v, "data.list.0.missing"), None);
        assert!(arr(&v, "data.list").len() == 1);
        assert!(arr(&v, "data.none").is_empty());
    }
}

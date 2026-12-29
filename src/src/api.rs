//! JSON 命令协议：WebUI（经 Android JS 桥 → 核心进程 stdin/stdout JSONL）与 CLI 共用同一套方法。
//!
//! 请求：`{"id": "...", "method": "pan.parse", "params": {...}}`
//! 应答：`{"id": "...", "ok": true, "result": {...}}` / `{"id": "...", "ok": false, "error": {"code": "...", "message": "..."}}`
//! 事件：`{"event": "task.update", "data": {...}}`（由核心进程主动推送）

use std::sync::Arc;

use serde_json::{json, Value};

use crate::core::{pan_meta, Core};
use crate::pan::{self, Entry, PanError, ShareSession};
use crate::task::AddTaskInput;
use crate::util::now_ms;

#[derive(Debug, Clone)]
pub struct ApiError {
    pub code: String,
    pub message: String,
}

impl ApiError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self { code: code.to_string(), message: message.into() }
    }
    pub fn bad_params(msg: impl Into<String>) -> Self {
        Self::new("bad_params", msg)
    }
}

impl From<PanError> for ApiError {
    fn from(e: PanError) -> Self {
        ApiError::new(e.code, e.message)
    }
}

impl From<crate::net::HttpError> for ApiError {
    fn from(e: crate::net::HttpError) -> Self {
        ApiError::new(if e.kind == "timeout" { "timeout" } else { "network" }, e.to_string())
    }
}

fn need_str(params: &Value, key: &str) -> Result<String, ApiError> {
    params
        .get(key)
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .ok_or_else(|| ApiError::bad_params(format!("缺少参数 {}", key)))
}

pub fn dispatch(core: &Arc<Core>, method: &str, params: &Value) -> Result<Value, ApiError> {
    let p = if params.is_null() { &Value::Null } else { params };
    match method {
        "sys.ping" => Ok(json!({"pong": now_ms()})),
        "sys.info" => Ok(json!({
            "app": crate::APP_NAME,
            "author": crate::APP_AUTHOR,
            "version": crate::version(),
            "home": core.home.to_string_lossy(),
            "dl_dir": core.dl_dir,
            "platform": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "pans": pan_meta(),
            "settings": core.settings_value(),
        })),
        "settings.get" => Ok(core.settings_value()),
        "settings.set" => {
            let patch = p.get("patch").cloned().unwrap_or_else(|| p.clone());
            if !patch.is_object() {
                return Err(ApiError::bad_params("patch 必须是对象"));
            }
            let v = core.update_settings(&patch);
            core.emit("settings.changed", &v);
            Ok(v)
        }

        /* ---------------- 网盘 ---------------- */
        "pan.parse" => {
            let url = need_str(p, "url")?;
            let pwd = p.get("pwd").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
            let link = pan::detect(&url).ok_or_else(|| {
                ApiError::new(
                    "unsupported",
                    "暂不支持该链接：目前支持夸克 / UC / 百度 / 123 云盘 / 迅雷 / 蓝奏云 / 蓝奏优享，以及 GitHub 与直链下载",
                )
            })?;
            let passcode = if pwd.is_empty() {
                link.passcode.clone().unwrap_or_default()
            } else {
                pwd
            };
            let parser = pan::parser_for(link.kind);
            let session = parser.open(&**core, &link, &passcode).map_err(|e| {
                core.diag("pan.parse", &format!("kind={} url={} code={} msg={}", link.kind.id(), url, e.code, e.message));
                e
            })?;
            Ok(json!({
                "kind": link.kind.id(),
                "label": link.kind.label(),
                "share_id": link.share_id,
                "passcode_required": passcode.is_empty(),
                "session": session,
            }))
        }
        "pan.list" => {
            let session: ShareSession = serde_json::from_value(
                p.get("session").cloned().ok_or_else(|| ApiError::bad_params("缺少参数 session"))?,
            )
            .map_err(|e| ApiError::bad_params(format!("session 非法: {}", e)))?;
            let dir: Entry = serde_json::from_value(
                p.get("dir").cloned().ok_or_else(|| ApiError::bad_params("缺少参数 dir"))?,
            )
            .map_err(|e| ApiError::bad_params(format!("dir 非法: {}", e)))?;
            let parser = pan::parser_for(session.kind);
            let entries = parser.list_dir(&**core, &session, &dir).map_err(|e| {
                core.diag("pan.list", &format!("kind={} share={} dir={} code={} msg={}", serde_json::to_string(&session.kind).unwrap_or_default(), session.share_id, dir.name, e.code, e.message));
                e
            })?;
            Ok(json!({"entries": entries}))
        }
        "pan.resolve" => {
            let session: ShareSession = serde_json::from_value(
                p.get("session").cloned().ok_or_else(|| ApiError::bad_params("缺少参数 session"))?,
            )
            .map_err(|e| ApiError::bad_params(format!("session 非法: {}", e)))?;
            let entry: Entry = serde_json::from_value(
                p.get("entry").cloned().ok_or_else(|| ApiError::bad_params("缺少参数 entry"))?,
            )
            .map_err(|e| ApiError::bad_params(format!("entry 非法: {}", e)))?;
            let parser = pan::parser_for(session.kind);
            let link = parser.resolve(&**core, &session, &entry).map_err(|e| {
                core.diag("pan.resolve", &format!("kind={} share={} file={} code={} msg={}", serde_json::to_string(&session.kind).unwrap_or_default(), session.share_id, entry.name, e.code, e.message));
                e
            })?;
            Ok(json!({"link": link}))
        }
        "pan.download" => {
            let session: ShareSession = serde_json::from_value(
                p.get("session").cloned().ok_or_else(|| ApiError::bad_params("缺少参数 session"))?,
            )
            .map_err(|e| ApiError::bad_params(format!("session 非法: {}", e)))?;
            let entry: Entry = serde_json::from_value(
                p.get("entry").cloned().ok_or_else(|| ApiError::bad_params("缺少参数 entry"))?,
            )
            .map_err(|e| ApiError::bad_params(format!("entry 非法: {}", e)))?;
            let parser = pan::parser_for(session.kind);
            let link = parser.resolve(&**core, &session, &entry).map_err(|e| {
                core.diag("pan.download", &format!("kind={} share={} file={} code={} msg={}", serde_json::to_string(&session.kind).unwrap_or_default(), session.share_id, entry.name, e.code, e.message));
                e
            })?;
            // 刷新直链只需会话 token + 条目本身；清空根目录列表，避免 tasks.json 被大目录撑爆
            let mut slim = session.clone();
            slim.entries = Vec::new();
            let input = AddTaskInput {
                url: link.url.clone(),
                headers: Some(json!(link.headers)),
                file_name: Some(link.file_name.clone().unwrap_or_else(|| entry.name.clone())),
                size: Some(link.size.unwrap_or(entry.size)).filter(|s| *s > 0),
                dir: p.get("dir").and_then(|v| v.as_str()).map(|s| s.to_string()),
                connections: p.get("connections").and_then(|v| v.as_u64()).map(|n| n as u32),
                source: Some(crate::task::SourceRef { kind: session.kind, session: slim, entry }),
                speed_limit_kb: None,
            };
            let view = core.add_task(input).map_err(|e| ApiError::new("task", e))?;
            Ok(json!({"task": view}))
        }

        /* ---------------- GitHub ---------------- */
        "github.resolve" => {
            let url = need_str(p, "url")?;
            let r = crate::github::resolve(&**core, &url).map_err(|e| ApiError::new("github", e))?;
            Ok(serde_json::to_value(r).unwrap_or(Value::Null))
        }
        "github.pick" => {
            let entry: crate::github::GhEntry = serde_json::from_value(
                p.get("entry").cloned().ok_or_else(|| ApiError::bad_params("缺少参数 entry"))?,
            )
            .map_err(|e| ApiError::bad_params(format!("entry 非法: {}", e)))?;
            let timeout = core.settings.lock().unwrap().github_probe_timeout_ms;
            let r = crate::github::pick(&**core, &entry, timeout).map_err(|e| ApiError::new("github", e))?;
            Ok(serde_json::to_value(r).unwrap_or(Value::Null))
        }
        "github.download" => {
            let url = need_str(p, "url")?;
            let resolved = crate::github::resolve(&**core, &url).map_err(|e| ApiError::new("github", e))?;
            if resolved.entries.is_empty() {
                return Err(ApiError::new("github", "该 GitHub 链接没有可下载的资源"));
            }
            let want = p.get("entry_name").and_then(|v| v.as_str()).unwrap_or("");
            let entry = if want.is_empty() {
                resolved.entries[0].clone()
            } else {
                resolved
                    .entries
                    .iter()
                    .find(|e| e.name == want)
                    .cloned()
                    .ok_or_else(|| ApiError::new("github", format!("未找到资源：{}", want)))?
            };
            let timeout = core.settings.lock().unwrap().github_probe_timeout_ms;
            let pick = crate::github::pick(&**core, &entry, timeout).map_err(|e| ApiError::new("github", e))?;
            let input = AddTaskInput {
                url: pick.url.clone(),
                headers: None,
                file_name: Some(entry.name.clone()),
                size: Some(pick.size).filter(|s| *s > 0),
                dir: p.get("dir").and_then(|v| v.as_str()).map(|s| s.to_string()),
                connections: p.get("connections").and_then(|v| v.as_u64()).map(|n| n as u32),
                source: None,
                speed_limit_kb: None,
            };
            let view = core.add_task(input).map_err(|e| ApiError::new("task", e))?;
            Ok(json!({
                "task": view,
                "entry": entry,
                "pick": pick,
                "title": resolved.title,
                "source": resolved.source,
            }))
        }

        /* ---------------- 应用更新（内置 GitHub 索引 + 镜像源下载器） ---------------- */
        "update.info" => Ok(crate::update::info()),
        "update.check" => {
            let r = crate::update::check(&**core).map_err(|e| ApiError::new("update", e))?;
            core.diag(
                "update.check",
                &format!(
                    "current={} latest={} has_update={} source={} mirror={}",
                    r.current,
                    r.latest,
                    r.has_update,
                    r.index_source,
                    r.download.as_ref().map(|d| d.label.as_str()).unwrap_or("-")
                ),
            );
            Ok(serde_json::to_value(r).unwrap_or(Value::Null))
        }
        "update.verify" => {
            let path = need_str(p, "path")?;
            let expect = p.get("sha256").and_then(|v| v.as_str()).unwrap_or("").trim().to_ascii_lowercase();
            let actual = crate::update::sha256_file(std::path::Path::new(&path)).map_err(|e| ApiError::new("io", e))?;
            let ok = expect.is_empty() || actual == expect;
            Ok(json!({"ok": ok, "actual": actual, "expected": expect, "verified": !expect.is_empty()}))
        }
        "update.download" => {
            let r = crate::update::check(&**core).map_err(|e| ApiError::new("update", e))?;
            if !r.has_update {
                return Err(ApiError::new("no_update", format!("当前已是最新版本 v{}", r.current)));
            }
            let pick = r.download.clone().ok_or_else(|| {
                ApiError::new("update", r.download_error.clone().unwrap_or_else(|| "所有镜像均不可用".into()))
            })?;
            let input = AddTaskInput {
                url: pick.url.clone(),
                headers: None,
                file_name: Some(r.apk.clone()),
                size: Some(r.size).filter(|s| *s > 0),
                dir: p.get("dir").and_then(|v| v.as_str()).map(|s| s.to_string()),
                connections: p.get("connections").and_then(|v| v.as_u64()).map(|n| n as u32),
                source: None,
                speed_limit_kb: None,
            };
            let view = core.add_task(input).map_err(|e| ApiError::new("task", e))?;
            core.diag("update.download", &format!("version={} mirror={} url={}", r.latest, pick.label, pick.url));
            Ok(json!({
                "task": view,
                "current": r.current,
                "latest": r.latest,
                "tag": r.tag,
                "apk": r.apk,
                "size": r.size,
                "sha256": r.sha256,
                "mirror": {"label": pick.label, "url": pick.url, "direct_url": pick.direct_url},
                "release_url": r.release_url,
            }))
        }

        /* ---------------- 下载任务 ---------------- */
        "download.add" => {
            let input: AddTaskInput = serde_json::from_value(p.clone())
                .map_err(|e| ApiError::bad_params(format!("参数非法: {}", e)))?;
            let view = core.add_task(input).map_err(|e| ApiError::new("task", e))?;
            Ok(json!({"task": view}))
        }
        "download.list" => Ok(json!({"tasks": core.list_tasks()})),
        "download.get" => {
            let id = need_str(p, "id")?;
            let t = core.get_task(&id).ok_or_else(|| ApiError::new("not_found", "任务不存在"))?;
            Ok(json!({"task": t}))
        }
        "download.pause" => {
            let id = need_str(p, "id")?;
            Ok(json!({"ok": core.pause_task(&id)}))
        }
        "download.resume" => {
            let id = need_str(p, "id")?;
            Ok(json!({"ok": core.resume_task(&id)}))
        }
        "download.cancel" => {
            let id = need_str(p, "id")?;
            Ok(json!({"ok": core.cancel_task(&id)}))
        }
        "download.remove" => {
            // delete_file=true：同时删除已下载的成品文件（完成态在列表里点「删除」走这里）
            let id = need_str(p, "id")?;
            let del = p.get("delete_file").and_then(|v| v.as_bool()).unwrap_or(false);
            let ok = core.remove_task(&id, del).map_err(|e| ApiError::new("io", e))?;
            Ok(json!({"ok": ok, "deleted_file": del}))
        }
        "download.pause_all" => {
            let ids: Vec<String> = core.list_tasks().into_iter().filter(|t| t.state == "running" || t.state == "queued").map(|t| t.id).collect();
            let n = ids.iter().filter(|id| core.pause_task(id)).count();
            Ok(json!({"ok": true, "count": n}))
        }
        "download.resume_all" => {
            let ids: Vec<String> = core.list_tasks().into_iter().filter(|t| t.state == "paused" || t.state == "error").map(|t| t.id).collect();
            let n = ids.iter().filter(|id| core.resume_task(id)).count();
            Ok(json!({"ok": true, "count": n}))
        }
        "download.clear_done" => {
            let ids: Vec<String> = core.list_tasks().into_iter().filter(|t| t.state == "done").map(|t| t.id).collect();
            for id in &ids {
                let _ = core.remove_task(id, false);
            }
            Ok(json!({"ok": true, "count": ids.len()}))
        }

        /* ---------------- 登录凭据 ---------------- */
        "auth.list" => Ok(json!({"auth": core.auth_list()})),
        "auth.set" => {
            let pan = need_str(p, "pan")?;
            let value = if let Some(v) = p.get("value") {
                v.clone()
            } else {
                let mut m = serde_json::Map::new();
                if let Some(o) = p.as_object() {
                    for (k, v) in o {
                        if k != "pan" {
                            m.insert(k.clone(), v.clone());
                        }
                    }
                }
                Value::Object(m)
            };
            if !value.is_object() {
                return Err(ApiError::bad_params("凭据必须是对象，如 {\"cookie\": \"...\"}"));
            }
            let list = core.auth_set(&pan, value);
            Ok(json!({"auth": list}))
        }
        "auth.clear" => {
            let pan = need_str(p, "pan")?;
            let list = core.auth_clear(&pan);
            Ok(json!({"auth": list}))
        }
        "cookies.import" => {
            // 形式 1：{domain, cookies: "a=1; b=2"}
            // 形式 2：{cookies: [{domain, name, value}, ...]}（WebView 登录逐条回传）
            if let Some(arr) = p.get("cookies").and_then(|v| v.as_array()) {
                for it in arr {
                    let domain = it.get("domain").and_then(|v| v.as_str()).unwrap_or("");
                    let name = it.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    let value = it.get("value").and_then(|v| v.as_str()).unwrap_or("");
                    if !domain.is_empty() && !name.is_empty() {
                        core.jar.set_raw(domain, name, value);
                    }
                }
                core.save_cookies();
                core.emit("auth.changed", &json!({"pan": ""}));
                return Ok(json!({"ok": true, "domains": core.jar.domain_names()}));
            }
            let domain = need_str(p, "domain")?;
            let cookies = need_str(p, "cookies")?;
            core.jar.import(&domain, &cookies);
            core.save_cookies();
            core.emit("auth.changed", &json!({"pan": ""}));
            Ok(json!({"ok": true, "domains": core.jar.domain_names()}))
        }
        "cookies.domains" => Ok(json!({"domains": core.jar.domain_names()})),
        "cookies.names" => {
            // 域 → Cookie 名列表（不含值），供前端判断是否已有登录字段（如 BDUSS / __puus）
            let mut map = serde_json::Map::new();
            for c in core.jar.snapshot() {
                let e = map.entry(c.domain.clone()).or_insert_with(|| json!([]));
                if let Some(arr) = e.as_array_mut() {
                    if !arr.iter().any(|x| x.as_str() == Some(c.name.as_str())) {
                        arr.push(json!(c.name));
                    }
                }
            }
            Ok(json!({"names": map}))
        }

        other => Err(ApiError::new("unknown_method", format!("未知方法: {}", other))),
    }
}

/// 处理一行 JSONL 请求，返回一行 JSONL 应答（不写 stdout）。
pub fn handle_line(core: &Arc<Core>, line: &str) -> String {
    let v: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(e) => {
            return serde_json::to_string(&json!({
                "id": Value::Null,
                "ok": false,
                "error": {"code": "bad_json", "message": format!("请求不是合法 JSON: {}", e)}
            }))
            .unwrap_or_default();
        }
    };
    let id = v.get("id").cloned().unwrap_or(Value::Null);
    let method = v.get("method").and_then(|m| m.as_str()).unwrap_or("");
    let params = v.get("params").cloned().unwrap_or(json!({}));
    let out = match dispatch(core, method, &params) {
        Ok(result) => json!({"id": id, "ok": true, "result": result}),
        Err(e) => json!({"id": id, "ok": false, "error": {"code": e.code, "message": e.message}}),
    };
    serde_json::to_string(&out).unwrap_or_else(|_| "{\"ok\":false,\"error\":{\"code\":\"encode\",\"message\":\"响应序列化失败\"}}".into())
}

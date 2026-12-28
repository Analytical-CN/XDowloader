//! 核心对象 `Core`：持有 HTTP 客户端、CookieJar、设置、登录凭据、任务管理器与事件出口。
//! 所有上层入口（CLI / JSONL 服务 / Android 桥）都围绕同一个 `Arc<Core>` 工作。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::net::{CookieJar, Http};
use crate::pan::{Env, PanKind};
use crate::task::TaskManager;
use crate::util::now_ms;

/* ------------------------------------------------------------------ */
/* 设置                                                                */
/* ------------------------------------------------------------------ */

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// 下载保存目录（空 = 使用启动参数给的默认目录）
    pub download_dir: String,
    /// 每个任务的默认并发连接数
    pub connections: u32,
    /// 同时进行的任务数上限
    pub max_concurrent_tasks: u32,
    /// 全局下载限速（KB/s，0 = 不限）
    pub speed_limit_kb: u32,
    /// GitHub 镜像模板列表，`{url}` 会被替换为原始 GitHub 地址；直连用 `{url}` 表示
    pub github_mirrors: Vec<String>,
    /// 是否自动对镜像测速并按耗时排序
    pub github_mirror_auto: bool,
    /// GitHub 镜像测速/请求超时（毫秒）
    pub github_probe_timeout_ms: u64,
    /// 迅雷转存目录 file_id（空 = 根目录）
    pub xunlei_restore_dir: String,
    /// 每个下载分片目标大小下限/上限（KB），0 = 自动
    pub chunk_size_kb: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            download_dir: String::new(),
            connections: 8,
            max_concurrent_tasks: 3,
            speed_limit_kb: 0,
            github_mirrors: default_mirrors(),
            github_mirror_auto: true,
            github_probe_timeout_ms: 6000,
            xunlei_restore_dir: String::new(),
            chunk_size_kb: 0,
        }
    }
}

pub fn default_mirrors() -> Vec<String> {
    vec![
        "https://gh-proxy.com/{url}".into(),
        "https://gh-proxy.org/{url}".into(),
        "https://ghfast.top/{url}".into(),
        "https://ghproxy.net/{url}".into(),
        "https://gh-proxy.gdpicp.top/{url}".into(),
        "https://ghproxy.stevenzxs.cn/{url}".into(),
        "https://gh.sixyin.com/{url}".into(),
        "https://gh.dpik.top/{url}".into(),
        "https://gh.blfrp.cn/{url}".into(),
        "https://mirror.houlang.cloud/{url}".into(),
        "https://cors.isteed.cc/{url}".into(),
        "{url}".into(),
    ]
}

/* ------------------------------------------------------------------ */
/* 限速器（全局令牌时间轴）                                             */
/* ------------------------------------------------------------------ */

pub struct SpeedLimiter {
    rate_bps: AtomicU64,
    next: Mutex<Option<Instant>>,
}

impl SpeedLimiter {
    pub fn new(rate_kb: u64) -> Self {
        Self { rate_bps: AtomicU64::new(rate_kb.saturating_mul(1024)), next: Mutex::new(None) }
    }
    pub fn set_rate_kb(&self, kb: u64) {
        self.rate_bps.store(kb.saturating_mul(1024), Ordering::Relaxed);
        *self.next.lock().unwrap() = None;
    }
    pub fn rate_kb(&self) -> u64 {
        self.rate_bps.load(Ordering::Relaxed) / 1024
    }
    /// 消耗 n 字节额度；超出速率时阻塞到下一个时间槽。
    pub fn consume(&self, n: usize) {
        let rate = self.rate_bps.load(Ordering::Relaxed);
        if rate == 0 || n == 0 {
            return;
        }
        let wait = {
            let mut g = self.next.lock().unwrap();
            let now = Instant::now();
            let base = match *g {
                Some(t) if t > now => t,
                _ => now,
            };
            let add = Duration::from_secs_f64(n as f64 / rate as f64);
            *g = Some(base + add);
            (base + add).saturating_duration_since(now)
        };
        if wait > Duration::from_millis(2) && wait < Duration::from_secs(30) {
            std::thread::sleep(wait);
        }
    }
}

/* ------------------------------------------------------------------ */
/* 事件                                                                */
/* ------------------------------------------------------------------ */

pub type EventSink = Arc<dyn Fn(&str, &Value) + Send + Sync>;

pub fn stdout_lock() -> std::sync::MutexGuard<'static, ()> {
    static L: std::sync::OnceLock<Mutex<()>> = std::sync::OnceLock::new();
    L.get_or_init(|| Mutex::new(())).lock().unwrap()
}

/* ------------------------------------------------------------------ */
/* Core                                                                */
/* ------------------------------------------------------------------ */

pub struct Core {
    pub home: PathBuf,
    pub http: Http,
    pub jar: Arc<CookieJar>,
    pub dl_dir: String,
    pub settings: Mutex<Settings>,
    pub auth: Mutex<HashMap<String, Value>>,
    pub tasks: Mutex<TaskManager>,
    pub limiter: Arc<SpeedLimiter>,
    sink: Mutex<Option<EventSink>>,
    pub serve: bool,
}

pub struct CoreOptions {
    /// 平台提供的默认下载目录（Android 为 /sdcard/Download/XDowloader，桌面为空则用 ~/Downloads/XDowloader）
    pub download_dir: String,
    pub serve: bool,
}

impl Core {
    pub fn new(home: &Path, opts: CoreOptions) -> Result<Arc<Core>, String> {
        std::fs::create_dir_all(home).map_err(|e| format!("无法创建数据目录 {}: {}", home.display(), e))?;
        let jar = Arc::new(CookieJar::new());
        // 读取 Cookie
        if let Some(v) = read_json(&home.join("cookies.json")) {
            if let Ok(list) = serde_json::from_value::<Vec<crate::net::Cookie>>(v) {
                jar.load(list);
            }
        }
        // 读取设置（与默认值合并）
        let mut settings: Settings = read_json(&home.join("settings.json"))
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        if settings.connections == 0 || settings.connections > 64 {
            settings.connections = 8;
        }
        if settings.max_concurrent_tasks == 0 {
            settings.max_concurrent_tasks = 1;
        }
        // 读取凭据
        let mut auth: HashMap<String, Value> = read_json(&home.join("auth.json"))
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        for (pan, v) in auth.iter_mut() {
            if let Some(cookie) = v.get("cookie").and_then(|c| c.as_str()) {
                let domain = auth_domain(pan);
                if !domain.is_empty() {
                    jar.import(domain, cookie);
                }
            }
        }

        let default_dir = if !opts.download_dir.trim().is_empty() {
            opts.download_dir.trim().to_string()
        } else {
            default_desktop_download_dir()
        };
        let dl_dir = if settings.download_dir.trim().is_empty() {
            default_dir
        } else {
            settings.download_dir.trim().to_string()
        };
        let limiter = Arc::new(SpeedLimiter::new(settings.speed_limit_kb as u64));

        let core = Arc::new(Core {
            home: home.to_path_buf(),
            http: Http::new(jar.clone()),
            jar,
            dl_dir,
            settings: Mutex::new(settings),
            auth: Mutex::new(auth),
            tasks: Mutex::new(TaskManager::default()),
            limiter,
            sink: Mutex::new(None),
            serve: opts.serve,
        });
        core.load_tasks();
        Ok(core)
    }

    pub fn set_sink(&self, sink: EventSink) {
        *self.sink.lock().unwrap() = Some(sink);
    }

    /// 发事件：JSONL 模式下写一行到 stdout；CLI 模式下无 sink 则忽略。
    pub fn emit(&self, event: &str, data: &Value) {
        let s = self.sink.lock().unwrap().clone();
        if let Some(f) = s {
            f(event, data);
        }
    }

    /* ---------------- 设置 ---------------- */

    pub fn settings_value(&self) -> Value {
        let s = self.settings.lock().unwrap().clone();
        json!({
            "download_dir": s.download_dir,
            "effective_download_dir": self.dl_dir,
            "connections": s.connections,
            "max_concurrent_tasks": s.max_concurrent_tasks,
            "speed_limit_kb": s.speed_limit_kb,
            "github_mirrors": s.github_mirrors,
            "github_mirror_auto": s.github_mirror_auto,
            "github_probe_timeout_ms": s.github_probe_timeout_ms,
            "xunlei_restore_dir": s.xunlei_restore_dir,
            "chunk_size_kb": s.chunk_size_kb,
        })
    }

    pub fn update_settings(&self, patch: &Value) -> Value {
        {
            let mut s = self.settings.lock().unwrap();
            if let Some(v) = patch.get("download_dir").and_then(|v| v.as_str()) {
                s.download_dir = v.trim().to_string();
            }
            if let Some(v) = patch.get("connections").and_then(|v| v.as_u64()) {
                s.connections = v.clamp(1, 32) as u32;
            }
            if let Some(v) = patch.get("max_concurrent_tasks").and_then(|v| v.as_u64()) {
                s.max_concurrent_tasks = v.clamp(1, 16) as u32;
            }
            if let Some(v) = patch.get("speed_limit_kb").and_then(|v| v.as_u64()) {
                s.speed_limit_kb = v.min(10_000_000) as u32;
            }
            if let Some(arr) = patch.get("github_mirrors").and_then(|v| v.as_array()) {
                let list: Vec<String> = arr
                    .iter()
                    .filter_map(|x| x.as_str().map(|s| s.trim().to_string()))
                    .filter(|s| !s.is_empty())
                    .collect();
                if !list.is_empty() {
                    s.github_mirrors = list;
                }
            }
            if let Some(v) = patch.get("github_mirror_auto").and_then(|v| v.as_bool()) {
                s.github_mirror_auto = v;
            }
            if let Some(v) = patch.get("github_probe_timeout_ms").and_then(|v| v.as_u64()) {
                s.github_probe_timeout_ms = v.clamp(1500, 30_000);
            }
            if let Some(v) = patch.get("xunlei_restore_dir").and_then(|v| v.as_str()) {
                s.xunlei_restore_dir = v.trim().to_string();
            }
            if let Some(v) = patch.get("chunk_size_kb").and_then(|v| v.as_u64()) {
                s.chunk_size_kb = v.min(1024 * 1024) as u32;
            }
        }
        let (speed, _) = {
            let s = self.settings.lock().unwrap();
            (s.speed_limit_kb, s.download_dir.clone())
        };
        self.limiter.set_rate_kb(speed as u64);
        self.save_settings();
        self.settings_value()
    }

    pub fn save_settings(&self) {
        let s = self.settings.lock().unwrap().clone();
        if let Ok(v) = serde_json::to_value(&s) {
            let _ = write_json(&self.home.join("settings.json"), &v);
        }
    }

    /* ---------------- 登录凭据 ---------------- */

    /// 保存 / 合并某网盘凭据。`value` 支持 `cookie` / `token` / `authorization` 等键。
    pub fn auth_set(&self, pan: &str, value: Value) -> Value {
        let pan = normalize_pan_id(pan);
        {
            let mut auth = self.auth.lock().unwrap();
            let entry = auth.entry(pan.clone()).or_insert_with(|| json!({}));
            if let (Some(obj), Some(patch)) = (entry.as_object_mut(), value.as_object()) {
                for (k, v) in patch {
                    if v.as_str().map(|s| s.trim().is_empty()).unwrap_or(false) {
                        obj.remove(k);
                    } else {
                        obj.insert(k.clone(), v.clone());
                    }
                }
            } else {
                *entry = value.clone();
            }
            // Cookie 类凭据同步进 CookieJar，后续请求自动携带
            if let Some(cookie) = auth.get(&pan).and_then(|e| e.get("cookie")).and_then(|c| c.as_str()) {
                let domain = auth_domain(&pan);
                if !domain.is_empty() {
                    self.jar.import(domain, cookie);
                }
            }
        }
        self.save_auth();
        self.save_cookies();
        self.emit("auth.changed", &json!({"pan": pan}));
        self.auth_list()
    }

    pub fn auth_clear(&self, pan: &str) -> Value {
        let pan = normalize_pan_id(pan);
        {
            let mut auth = self.auth.lock().unwrap();
            auth.remove(&pan);
            let domain = auth_domain(&pan);
            if !domain.is_empty() {
                self.jar.remove_domain(domain);
            }
        }
        self.save_auth();
        self.save_cookies();
        self.emit("auth.changed", &json!({"pan": pan}));
        self.auth_list()
    }

    pub fn auth_list(&self) -> Value {
        let auth = self.auth.lock().unwrap().clone();
        let mut out = serde_json::Map::new();
        for (k, v) in auth {
            out.insert(k, v);
        }
        Value::Object(out)
    }

    pub fn save_auth(&self) {
        let auth = self.auth.lock().unwrap().clone();
        if let Ok(v) = serde_json::to_value(&auth) {
            let _ = write_json(&self.home.join("auth.json"), &v);
        }
    }

    /// 追加一行诊断日志到 `<home>/diag.log`（超过 ~256KB 时清空重写），
    /// 记录解析/取直链失败等「不会生成任务、否则无迹可查」的错误。
    pub fn diag(&self, tag: &str, msg: &str) {
        use std::io::Write;
        let path = self.home.join("diag.log");
        if let Ok(meta) = std::fs::metadata(&path) {
            if meta.len() > 256 * 1024 {
                let _ = std::fs::remove_file(&path);
            }
        }
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            let _ = writeln!(f, "{} [{}] {}", crate::util::now_secs(), tag, msg);
        }
    }

    pub fn save_cookies(&self) {
        let list = self.jar.snapshot();
        if let Ok(v) = serde_json::to_value(&list) {
            let _ = write_json(&self.home.join("cookies.json"), &v);
        }
    }
}

impl Env for Core {
    fn http(&self) -> &Http {
        &self.http
    }
    fn auth(&self, pan: &str) -> Option<Value> {
        let pan = normalize_pan_id(pan);
        self.auth.lock().unwrap().get(&pan).cloned()
    }
    fn setting(&self, key: &str) -> Option<Value> {
        let s = self.settings.lock().unwrap();
        serde_json::to_value(&*s).ok().and_then(|v| v.get(key).cloned())
    }
}

pub fn normalize_pan_id(pan: &str) -> String {
    let p = pan.trim().to_ascii_lowercase();
    match p.as_str() {
        "pan123" | "123pan" | "123" => "123".into(),
        "ilanzou" | "lanzouy" => "ilanzou".into(),
        other => other.to_string(),
    }
}

/// 各网盘网页登录 Cookie 所属的注册域。
pub fn auth_domain(pan: &str) -> &'static str {
    match normalize_pan_id(pan).as_str() {
        "uc" => "uc.cn",
        "baidu" => "baidu.com",
        "123" => "123pan.com",
        "xunlei" => "xunlei.com",
        "quark" => "quark.cn",
        "ilanzou" => "ilanzou.com",
        "lanzou" => "lanzou.com",
        _ => "",
    }
}

/// 与前端共享的网盘元信息（登录地址、是否支持匿名等）。
pub fn pan_meta() -> Value {
    let mut arr = Vec::new();
    for k in [
        PanKind::Quark,
        PanKind::Uc,
        PanKind::Baidu,
        PanKind::Pan123,
        PanKind::Xunlei,
        PanKind::Lanzou,
        PanKind::Ilanzou,
    ] {
        arr.push(json!({
            "id": k.id(),
            "label": k.label(),
            "login_url": k.login_url(),
        }));
    }
    Value::Array(arr)
}

/* ------------------------------------------------------------------ */
/* 文件工具                                                            */
/* ------------------------------------------------------------------ */

fn default_desktop_download_dir() -> String {
    if let Ok(home) = std::env::var("HOME") {
        if !home.is_empty() {
            return format!("{}/Downloads/XDowloader", home.trim_end_matches('/'));
        }
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        if !profile.is_empty() {
            return format!("{}\\Downloads\\XDowloader", profile.trim_end_matches('\\'));
        }
    }
    "downloads".to_string()
}

pub fn read_json(path: &Path) -> Option<Value> {
    let data = std::fs::read(path).ok()?;
    serde_json::from_slice(&data).ok()
}

/// 先写临时文件再 rename，避免掉电/崩溃留下半截 JSON。
pub fn write_json(path: &Path, v: &Value) -> std::io::Result<()> {
    let data = serde_json::to_vec(v).map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e.to_string()))?;
    write_bytes_atomic(path, &data)
}

pub fn write_bytes_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = path.with_extension(format!("tmp{}", now_ms()));
    std::fs::write(&tmp, data)?;
    match std::fs::rename(&tmp, path) {
        Ok(_) => Ok(()),
        Err(_) => {
            // Windows 上 rename 不能覆盖已存在文件：先删再试
            let _ = std::fs::remove_file(path);
            let r = std::fs::rename(&tmp, path);
            if r.is_err() {
                let _ = std::fs::remove_file(&tmp);
            }
            r
        }
    }
}

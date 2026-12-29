//! 任务模型与任务管理器：记录（可持久化）、运行句柄（原子停止标志）、
//! 以及围绕 `Core` 的任务增删改查 / 队列调度 / 事件推送。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::core::{read_json, write_json, Core};
use crate::pan::{Entry, PanKind, ShareSession};
use crate::util::{now_ms, rand_hex, sanitize_filename};

/// 网盘来源（用于直链过期时自动重新解析）；体积较大，仅存 tasks.json 与内部使用，不下发 UI。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SourceRef {
    pub kind: PanKind,
    pub session: ShareSession,
    pub entry: Entry,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SegState {
    pub start: u64,
    pub end: u64,
    pub pos: u64,
}

/// 持久化任务记录。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TaskRecord {
    pub id: String,
    pub name: String,
    pub url: String,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    pub dir: String,
    pub part_path: String,
    #[serde(default)]
    pub total: u64,
    #[serde(default)]
    pub downloaded: u64,
    pub connections: u32,
    /// queued / running / paused / done / error
    pub state: String,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub created_at: u64,
    #[serde(default)]
    pub finished_at: u64,
    #[serde(default)]
    pub source: Option<SourceRef>,
    #[serde(default)]
    pub segments: Vec<SegState>,
    #[serde(default)]
    pub range_supported: bool,
    #[serde(default)]
    pub probed: bool,
    #[serde(default)]
    pub speed_limit_kb: u32,
    #[serde(default)]
    pub file_path: Option<String>,
    #[serde(default)]
    pub file_name_final: Option<String>,
    /// true = 任务名是自动猜测的（允许被探测到的 Content-Disposition / URL 文件名覆盖）
    #[serde(default)]
    pub name_auto: bool,
}

/// 下发给 WebUI 的轻量视图（隐藏体积大的 source / segments / 直链）。
#[derive(Clone, Debug, Serialize)]
pub struct TaskView {
    pub id: String,
    pub name: String,
    pub state: String,
    pub total: u64,
    pub downloaded: u64,
    pub speed: u64,
    pub eta: u64,
    pub connections: u32,
    pub dir: String,
    pub file_path: Option<String>,
    pub error: Option<String>,
    pub message: Option<String>,
    pub created_at: u64,
    pub finished_at: u64,
    pub range_supported: bool,
    pub source_kind: Option<String>,
    pub speed_limit_kb: u32,
}

impl TaskView {
    pub fn from_rec(rec: &TaskRecord, speed: u64) -> Self {
        let eta = if rec.state == "running" && speed > 0 && rec.total > rec.downloaded {
            (rec.total - rec.downloaded) / speed
        } else {
            0
        };
        Self {
            id: rec.id.clone(),
            name: rec.name.clone(),
            state: rec.state.clone(),
            total: rec.total,
            downloaded: rec.downloaded,
            speed,
            eta,
            connections: rec.connections,
            dir: rec.dir.clone(),
            file_path: rec.file_path.clone(),
            error: rec.error.clone(),
            message: rec.message.clone(),
            created_at: rec.created_at,
            finished_at: rec.finished_at,
            range_supported: rec.range_supported,
            source_kind: rec.source.as_ref().map(|s| s.kind.id().to_string()),
            speed_limit_kb: rec.speed_limit_kb,
        }
    }
}

/// 运行句柄：一份记录 + 原子控制标志 + 运行时状态。
pub struct TaskHandle {
    pub rec: Mutex<TaskRecord>,
    pub stop: AtomicBool,
    pub pause: AtomicBool,
    pub cancel: AtomicBool,
    pub active: AtomicBool,
    pub speed: AtomicU64,
    /// 协调线程周期性写入当前分片进度（供暂停时立刻落盘）
    pub runtime_segs: Mutex<Vec<SegState>>,
}

impl TaskHandle {
    pub fn new(rec: TaskRecord) -> Self {
        Self {
            rec: Mutex::new(rec),
            stop: AtomicBool::new(false),
            pause: AtomicBool::new(false),
            cancel: AtomicBool::new(false),
            active: AtomicBool::new(false),
            speed: AtomicU64::new(0),
            runtime_segs: Mutex::new(Vec::new()),
        }
    }
    pub fn view(&self) -> TaskView {
        let rec = self.rec.lock().unwrap();
        TaskView::from_rec(&rec, self.speed.load(Ordering::Relaxed))
    }
    pub fn reset_flags(&self) {
        self.stop.store(false, Ordering::SeqCst);
        self.pause.store(false, Ordering::SeqCst);
        self.cancel.store(false, Ordering::SeqCst);
        self.speed.store(0, Ordering::Relaxed);
    }
}

#[derive(Default)]
pub struct TaskManager {
    pub order: Vec<String>,
    pub handles: HashMap<String, Arc<TaskHandle>>,
}

/// `download.add` 参数。
#[derive(Debug, Deserialize)]
pub struct AddTaskInput {
    pub url: String,
    #[serde(default)]
    pub headers: Option<Value>,
    #[serde(default)]
    pub file_name: Option<String>,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default)]
    pub dir: Option<String>,
    #[serde(default)]
    pub connections: Option<u32>,
    #[serde(default)]
    pub source: Option<SourceRef>,
    #[serde(default)]
    pub speed_limit_kb: Option<u32>,
}

pub fn parse_headers(v: &Value) -> Vec<(String, String)> {
    let mut out = Vec::new();
    match v {
        Value::Array(arr) => {
            for it in arr {
                if let Some(p) = it.as_array() {
                    if p.len() == 2 {
                        if let (Some(k), Some(val)) = (p[0].as_str(), p[1].as_str()) {
                            out.push((k.to_string(), val.to_string()));
                        }
                    }
                } else if let Some(o) = it.as_object() {
                    for (k, val) in o {
                        if let Some(s) = val.as_str() {
                            out.push((k.clone(), s.to_string()));
                        }
                    }
                }
            }
        }
        Value::Object(map) => {
            for (k, val) in map {
                if let Some(s) = val.as_str() {
                    out.push((k.clone(), s.to_string()));
                }
            }
        }
        _ => {}
    }
    out
}

fn guess_name(url: &str) -> String {
    crate::download::probe::filename_from_url(url).unwrap_or_else(|| "download.bin".into())
}

fn split_ext(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) if i > 0 && name.len() - i <= 16 => (&name[..i], &name[i..]),
        _ => (name, ""),
    }
}

/// 目标路径去重：`a.zip` 已存在则 `a (1).zip`…
pub fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join(name);
    if !p.exists() {
        return p;
    }
    let (stem, ext) = split_ext(name);
    for i in 1..10000 {
        let cand = dir.join(format!("{} ({}){}", stem, i, ext));
        if !cand.exists() {
            return cand;
        }
    }
    dir.join(format!("{}-{}{}", stem, now_ms(), ext))
}

impl Core {
    pub fn emit_task(&self, rec: &TaskRecord, speed: u64) {
        let view = TaskView::from_rec(rec, speed);
        self.emit("task.update", &json!({ "task": view }));
    }

    pub fn emit_handle(&self, h: &TaskHandle) {
        let rec = h.rec.lock().unwrap().clone();
        let speed = h.speed.load(Ordering::Relaxed);
        self.emit("task.update", &json!({ "task": TaskView::from_rec(&rec, speed) }));
    }

    pub fn list_tasks(&self) -> Vec<TaskView> {
        let m = self.tasks.lock().unwrap();
        m.order
            .iter()
            .filter_map(|id| m.handles.get(id))
            .map(|h| h.view())
            .collect()
    }

    pub fn get_task(&self, id: &str) -> Option<TaskView> {
        let m = self.tasks.lock().unwrap();
        m.handles.get(id).map(|h| h.view())
    }

    pub fn add_task(self: &Arc<Self>, input: AddTaskInput) -> Result<TaskView, String> {
        let url = input.url.trim().to_string();
        if url.is_empty() {
            return Err("缺少下载地址".into());
        }
        let settings = self.settings.lock().unwrap().clone();
        let dir = input
            .dir
            .map(|d| d.trim().to_string())
            .filter(|d| !d.is_empty())
            .unwrap_or_else(|| self.dl_dir.clone());
        std::fs::create_dir_all(&dir).map_err(|e| format!("无法创建下载目录 {}: {}", dir, e))?;
        let explicit_name = input.file_name.clone().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        let name_auto = explicit_name.is_none();
        let name = sanitize_filename(&explicit_name.unwrap_or_else(|| guess_name(&url)));
        let id = format!("t{}{}", now_ms(), rand_hex(2));
        let part_path = Path::new(&dir).join(format!(".xd-{}.part", id));
        let connections = input.connections.unwrap_or(settings.connections).clamp(1, 32);
        let speed_limit_kb = input.speed_limit_kb.unwrap_or(0);
        let headers = input.headers.as_ref().map(parse_headers).unwrap_or_default();
        let created_at = now_ms();
        let rec = TaskRecord {
            id: id.clone(),
            name,
            url,
            headers,
            dir: dir.clone(),
            part_path: part_path.to_string_lossy().to_string(),
            total: input.size.unwrap_or(0),
            downloaded: 0,
            connections,
            state: "queued".into(),
            error: None,
            message: None,
            created_at,
            finished_at: 0,
            source: input.source,
            segments: Vec::new(),
            range_supported: false,
            probed: false,
            speed_limit_kb,
            file_path: None,
            file_name_final: None,
            name_auto,
        };
        let handle = Arc::new(TaskHandle::new(rec));
        {
            let mut m = self.tasks.lock().unwrap();
            m.order.push(id.clone());
            m.handles.insert(id.clone(), handle.clone());
        }
        self.save_tasks();
        self.emit_handle(&handle);
        self.pump_tasks();
        self.get_task(&id).ok_or_else(|| "任务创建后丢失".into())
    }

    /// 按并发上限把 queued 任务逐个启动（每个任务一条协调线程）。
    pub fn pump_tasks(self: &Arc<Self>) {
        let max = self.settings.lock().unwrap().max_concurrent_tasks.max(1) as usize;
        let mut to_start: Vec<Arc<TaskHandle>> = Vec::new();
        {
            let m = self.tasks.lock().unwrap();
            let mut running = m.handles.values().filter(|h| h.active.load(Ordering::SeqCst)).count();
            for id in m.order.clone() {
                if running >= max {
                    break;
                }
                if let Some(h) = m.handles.get(&id) {
                    if h.active.load(Ordering::SeqCst) {
                        continue;
                    }
                    let mut rec = h.rec.lock().unwrap();
                    if rec.state == "queued" {
                        rec.state = "running".into();
                        rec.error = None;
                        rec.message = None;
                        h.reset_flags();
                        h.active.store(true, Ordering::SeqCst);
                        running += 1;
                        to_start.push(h.clone());
                    }
                }
            }
        }
        if to_start.is_empty() {
            return;
        }
        for h in to_start {
            let id = h.rec.lock().unwrap().id.clone();
            self.emit_handle(&h);
            let core = self.clone();
            let hh = h.clone();
            let spawned = std::thread::Builder::new()
                .name(format!("xd-dl-{}", id))
                .spawn(move || {
                    crate::download::engine::run_download(core.clone(), hh.clone());
                });
            if spawned.is_err() {
                let mut rec = h.rec.lock().unwrap();
                rec.state = "error".into();
                rec.error = Some("无法创建下载线程".into());
                h.active.store(false, Ordering::SeqCst);
                let rec2 = rec.clone();
                drop(rec);
                self.emit_task(&rec2, 0);
                self.save_tasks();
            }
        }
    }

    pub fn pause_task(self: &Arc<Self>, id: &str) -> bool {
        let h = { self.tasks.lock().unwrap().handles.get(id).cloned() };
        let h = match h {
            Some(h) => h,
            None => return false,
        };
        if h.active.load(Ordering::SeqCst) {
            h.pause.store(true, Ordering::SeqCst);
            h.stop.store(true, Ordering::SeqCst);
            // 协调线程收尾后会把状态改为 paused 并落盘
            true
        } else {
            let mut rec = h.rec.lock().unwrap();
            if rec.state == "queued" || rec.state == "error" || rec.state == "running" {
                rec.state = "paused".into();
                rec.message = None;
                let rec2 = rec.clone();
                drop(rec);
                self.emit_task(&rec2, 0);
                self.save_tasks();
                true
            } else {
                false
            }
        }
    }

    pub fn resume_task(self: &Arc<Self>, id: &str) -> bool {
        let h = { self.tasks.lock().unwrap().handles.get(id).cloned() };
        let h = match h {
            Some(h) => h,
            None => return false,
        };
        if h.active.load(Ordering::SeqCst) {
            return false;
        }
        {
            let mut rec = h.rec.lock().unwrap();
            if rec.state == "done" {
                return false;
            }
            rec.state = "queued".into();
            rec.error = None;
            rec.message = None;
        }
        h.reset_flags();
        self.save_tasks();
        self.emit_handle(&h);
        self.pump_tasks();
        true
    }

    /// 取消任务：运行中的由协调线程清理并移除；非运行中的立即移除。
    pub fn cancel_task(self: &Arc<Self>, id: &str) -> bool {
        let h = { self.tasks.lock().unwrap().handles.get(id).cloned() };
        let h = match h {
            Some(h) => h,
            None => return false,
        };
        if h.active.load(Ordering::SeqCst) {
            h.cancel.store(true, Ordering::SeqCst);
            h.stop.store(true, Ordering::SeqCst);
            return true;
        }
        let part = h.rec.lock().unwrap().part_path.clone();
        let _ = std::fs::remove_file(&part);
        self.remove_task_internal(id);
        true
    }

    /// 从管理器移除（不删已完成的成品文件）。`delete_file` 同时删除成品。
    /// 删除成品失败（如被其它应用占用/无权限）时返回 Err，且保留任务记录以便重试。
    pub fn remove_task(self: &Arc<Self>, id: &str, delete_file: bool) -> Result<bool, String> {
        let h = { self.tasks.lock().unwrap().handles.get(id).cloned() };
        let h = match h {
            Some(h) => h,
            None => return Ok(false),
        };
        if h.active.load(Ordering::SeqCst) {
            // 运行中不允许直接移除，走取消
            return Ok(self.cancel_task(id));
        }
        let (file_path, part_path) = {
            let rec = h.rec.lock().unwrap();
            (rec.file_path.clone(), rec.part_path.clone())
        };
        if delete_file {
            if let Some(fp) = &file_path {
                match std::fs::remove_file(fp) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(format!("删除文件失败（{}）：{}", fp, e)),
                }
            }
        }
        let _ = std::fs::remove_file(&part_path);
        self.remove_task_internal(id);
        Ok(true)
    }

    pub fn remove_task_internal(self: &Arc<Self>, id: &str) -> bool {
        let removed = {
            let mut m = self.tasks.lock().unwrap();
            let had = m.handles.remove(id).is_some();
            m.order.retain(|x| x != id);
            had
        };
        if removed {
            self.save_tasks();
            self.emit("task.removed", &json!({ "id": id }));
        }
        removed
    }

    /// 协调线程结束时回调：释放槽位、落盘、启动下一个排队任务。
    pub fn on_task_finished(self: &Arc<Self>, id: &str) {
        {
            let m = self.tasks.lock().unwrap();
            if let Some(h) = m.handles.get(id) {
                h.active.store(false, Ordering::SeqCst);
                h.speed.store(0, Ordering::Relaxed);
            }
        }
        self.save_tasks();
        self.pump_tasks();
    }

    /* ---------------- 持久化 ---------------- */

    pub fn tasks_path(&self) -> PathBuf {
        self.home.join("tasks.json")
    }

    pub fn save_tasks(&self) {
        let items: Vec<TaskRecord> = {
            let m = self.tasks.lock().unwrap();
            m.order
                .iter()
                .filter_map(|id| m.handles.get(id))
                .map(|h| {
                    let mut rec = h.rec.lock().unwrap().clone();
                    // 运行中的任务用协调线程写入的实时分片进度覆盖
                    if rec.state == "running" {
                        let segs = h.runtime_segs.lock().unwrap();
                        if !segs.is_empty() {
                            rec.segments = segs.clone();
                        }
                    }
                    rec
                })
                .collect()
        };
        let _ = write_json(&self.tasks_path(), &json!({ "tasks": items }));
    }

    pub fn load_tasks(self: &Arc<Self>) {
        let Some(v) = read_json(&self.tasks_path()) else {
            return;
        };
        let Some(arr) = v.get("tasks").and_then(|t| t.as_array()) else {
            return;
        };
        let mut m = self.tasks.lock().unwrap();
        for item in arr {
            if let Ok(mut rec) = serde_json::from_value::<TaskRecord>(item.clone()) {
                // 上次退出时未完成的任务一律转为暂停，等待用户继续
                if rec.state == "running" || rec.state == "queued" {
                    rec.state = "paused".into();
                    rec.message = Some("上次退出时任务被中断，可点击继续".into());
                }
                if rec.id.is_empty() {
                    continue;
                }
                let id = rec.id.clone();
                if !m.handles.contains_key(&id) {
                    m.order.push(id.clone());
                    m.handles.insert(id, Arc::new(TaskHandle::new(rec)));
                }
            }
        }
    }
}

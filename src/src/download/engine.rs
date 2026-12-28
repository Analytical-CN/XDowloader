//! 高性能下载引擎（每任务一条协调线程 + N 条工作线程）：
//! - 分片：按大小自动分块；块内 `Range: bytes=pos-end` 续传，连接断了从 pos 续拉
//! - 动态负载均衡：块粒度任务队列；空闲连接可「窃取」慢连接分片的尾部（steal tail）
//! - 断点续传：`.xd-<id>.part` 预分配 + 分片 pos 快照写入 tasks.json，重启后继续
//! - 过期直链自愈：403/401/404/410 等触发网盘重新解析（SourceRef），其他连接共享新地址
//! - 重试退避、未知大小/不支持 Range 的单流回退、全局限速（SpeedLimiter）

use std::fs::{File, OpenOptions};
use std::io::Read;
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};

use serde_json::json;

use crate::core::Core;
use crate::download::probe::{probe, Probe};
use crate::net::Request;
use crate::task::{unique_path, SegState, SourceRef, TaskHandle};
use crate::util::now_ms;

const READ_CHUNK: usize = 128 * 1024;
const STEAL_MIN: u64 = 1024 * 1024;
const ALIGN: u64 = 256 * 1024;
const MAX_ATTEMPTS: u32 = 10;

/* ---------------- 平台写入 ---------------- */

#[cfg(unix)]
fn write_at(f: &File, buf: &[u8], off: u64) -> std::io::Result<()> {
    use std::os::unix::fs::FileExt;
    f.write_all_at(buf, off)
}

#[cfg(windows)]
fn write_at(f: &File, buf: &[u8], off: u64) -> std::io::Result<()> {
    use std::os::windows::fs::FileExt;
    let mut b = buf;
    let mut o = off;
    while !b.is_empty() {
        let n = f.seek_write(b, o)?;
        if n == 0 {
            return Err(std::io::Error::new(std::io::ErrorKind::WriteZero, "写入 0 字节"));
        }
        o += n as u64;
        b = &b[n..];
    }
    Ok(())
}

/* ---------------- 分片 ---------------- */

struct Seg {
    start: u64,
    end: AtomicU64,
    pos: AtomicU64,
    claimed: AtomicBool,
    done: AtomicBool,
}

impl Seg {
    fn new(start: u64, end: u64, pos: u64) -> Self {
        let pos = pos.clamp(start, end);
        Self {
            start,
            end: AtomicU64::new(end),
            pos: AtomicU64::new(pos),
            claimed: AtomicBool::new(false),
            done: AtomicBool::new(pos >= end),
        }
    }
}

fn snapshot(segs: &[Arc<Seg>]) -> Vec<SegState> {
    segs.iter()
        .map(|s| SegState {
            start: s.start,
            end: s.end.load(Ordering::Relaxed),
            pos: s.pos.load(Ordering::Relaxed),
        })
        .collect()
}

fn build_segs(total: u64, range: bool, connections: u32, chunk_kb: u32) -> Vec<Arc<Seg>> {
    if total == 0 || !range {
        return vec![Arc::new(Seg::new(0, if total > 0 { total } else { u64::MAX }, 0))];
    }
    let conns = connections.max(1) as u64;
    let mut chunk = if chunk_kb > 0 {
        (chunk_kb as u64 * 1024).max(64 * 1024)
    } else {
        (total / (conns * 4)).clamp(512 * 1024, 16 * 1024 * 1024)
    };
    chunk = (chunk / 4096).max(1) * 4096;
    if total <= chunk {
        return vec![Arc::new(Seg::new(0, total, 0))];
    }
    let mut v = Vec::new();
    let mut start = 0u64;
    while start < total {
        let end = (start + chunk).min(total);
        v.push(Arc::new(Seg::new(start, end, start)));
        start = end;
    }
    v
}

/* ---------------- 共享运行态 ---------------- */

struct DlState {
    core: Arc<Core>,
    handle: Arc<TaskHandle>,
    file: File,
    total: u64,
    range: bool,
    segs: Mutex<Vec<Arc<Seg>>>,
    url: Mutex<(String, Vec<(String, String)>)>,
    orig_headers: Vec<(String, String)>,
    source: Option<SourceRef>,
    relink: Mutex<u64>,
    err: Mutex<Option<String>>,
    downloaded: AtomicU64,
}

impl DlState {
    fn stopped(&self) -> bool {
        self.handle.stop.load(Ordering::Relaxed)
    }
    fn current_url(&self) -> (String, Vec<(String, String)>) {
        let g = self.url.lock().unwrap();
        (g.0.clone(), g.1.clone())
    }
    /// 记录一次连接异常/重试到 core.diag（供事后区分上游断连、超时、403 等）
    fn diag_retry(&self, stage: &str, seg: &Seg, extra: &str) {
        let name = self.handle.rec.lock().map(|r| r.name.clone()).unwrap_or_default();
        self.core.diag(
            "dl.retry",
            &format!(
                "task={} stage={} seg={}-{} pos={} {}",
                name,
                stage,
                seg.start,
                seg.end.load(Ordering::Relaxed),
                seg.pos.load(Ordering::Relaxed),
                extra
            ),
        );
    }
    fn set_error(&self, msg: impl Into<String>) {
        let mut e = self.err.lock().unwrap();
        if e.is_none() {
            *e = Some(msg.into());
        }
        self.handle.stop.store(true, Ordering::SeqCst);
        self.handle.pause.store(false, Ordering::SeqCst);
    }

    /// 直链过期时重新解析（同一时刻只允许一个线程刷新，其余线程复用结果）。
    fn refresh(&self) -> Result<(), String> {
        let src = self.source.as_ref().ok_or_else(|| "该任务没有网盘来源，无法自动刷新直链".to_string())?;
        let mut last = self.relink.lock().unwrap();
        let now = now_ms();
        if *last != 0 && now.saturating_sub(*last) < 2500 {
            return Ok(());
        }
        match crate::pan::resolve_from_source(&*self.core, src) {
            Ok(link) => {
                let mut hdrs = self.orig_headers.clone();
                for (k, v) in &link.headers {
                    hdrs.retain(|(hk, _)| !hk.eq_ignore_ascii_case(k));
                    hdrs.push((k.clone(), v.clone()));
                }
                *self.url.lock().unwrap() = (link.url, hdrs);
                *last = now;
                Ok(())
            }
            Err(e) => Err(format!("{}", e)),
        }
    }
}

/* ---------------- 工作线程 ---------------- */

fn claim_work(dl: &Arc<DlState>) -> Option<Arc<Seg>> {
    loop {
        if dl.stopped() {
            return None;
        }
        let segs: Vec<Arc<Seg>> = dl.segs.lock().unwrap().clone();
        // ① 未领取的分片
        for s in &segs {
            if s.claimed.load(Ordering::Relaxed) || s.done.load(Ordering::Relaxed) {
                continue;
            }
            let pos = s.pos.load(Ordering::Relaxed);
            let end = s.end.load(Ordering::Relaxed);
            if pos >= end {
                s.done.store(true, Ordering::Relaxed);
                continue;
            }
            if s.claimed.compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed).is_ok() {
                return Some(s.clone());
            }
        }
        // ② 窃取进行中分片的尾部（Range 模式且知道总大小）
        if dl.range && dl.total > 0 {
            let mut best: Option<(Arc<Seg>, u64, u64)> = None;
            for s in &segs {
                if !s.claimed.load(Ordering::Relaxed) || s.done.load(Ordering::Relaxed) {
                    continue;
                }
                let pos = s.pos.load(Ordering::Relaxed);
                let end = s.end.load(Ordering::Relaxed);
                if end.saturating_sub(pos) >= STEAL_MIN * 2 {
                    let better = best.as_ref().map(|(_, bp, be)| end - pos > be - bp).unwrap_or(true);
                    if better {
                        best = Some((s.clone(), pos, end));
                    }
                }
            }
            if let Some((s, pos, end)) = best {
                let rem = end - pos;
                let split = ((pos + rem / 2 + ALIGN - 1) / ALIGN) * ALIGN;
                if split > pos && split < end && end - split >= STEAL_MIN {
                    if s.end.compare_exchange(end, split, Ordering::AcqRel, Ordering::Relaxed).is_ok() {
                        let ns = Arc::new(Seg {
                            start: split,
                            end: AtomicU64::new(end),
                            pos: AtomicU64::new(split),
                            claimed: AtomicBool::new(true),
                            done: AtomicBool::new(false),
                        });
                        dl.segs.lock().unwrap().push(ns.clone());
                        return Some(ns);
                    }
                }
            }
        }
        // ③ 没有可领取的工作：退出（仍有其他连接在工作时由它们收尾）
        return None;
    }
}

fn backoff_sleep(dl: &Arc<DlState>, attempt: u32) {
    let exp = attempt.saturating_sub(1).min(5);
    let ms = (300u64 << exp).min(8000);
    let mut slept = 0u64;
    while slept < ms {
        if dl.stopped() {
            return;
        }
        let step = 100.min(ms - slept);
        sleep(Duration::from_millis(step));
        slept += step;
    }
}

fn download_seg(dl: Arc<DlState>, seg: Arc<Seg>) {
    let mut attempt: u32 = 0;
    loop {
        if dl.stopped() {
            seg.claimed.store(false, Ordering::Relaxed);
            return;
        }
        let pos = seg.pos.load(Ordering::Relaxed);
        let end = seg.end.load(Ordering::Relaxed);
        if pos >= end {
            seg.done.store(true, Ordering::Relaxed);
            seg.claimed.store(false, Ordering::Relaxed);
            return;
        }
        let (url, headers) = dl.current_url();
        let mut req = Request::get(&url)
            .no_gzip()
            .connect_timeout_ms(15_000)
            .timeout_ms(30_000);
        for (k, v) in &headers {
            if k.eq_ignore_ascii_case("range") {
                continue;
            }
            req = req.header(k, v);
        }
        let ranged = dl.range && dl.total > 0;
        if ranged {
            req = req.header("Range", format!("bytes={}-{}", pos, end.saturating_sub(1)));
        }
        let opened = dl.core.http.open(req);
        let mut resp = match opened {
            Ok(r) => r,
            Err(e) => {
                if dl.stopped() {
                    seg.claimed.store(false, Ordering::Relaxed);
                    return;
                }
                attempt += 1;
                dl.diag_retry("open", &seg, &format!("attempt={} err={}", attempt, e));
                if attempt > MAX_ATTEMPTS {
                    dl.set_error(format!("下载连接失败：{}", e));
                    seg.claimed.store(false, Ordering::Relaxed);
                    return;
                }
                backoff_sleep(&dl, attempt);
                continue;
            }
        };
        let st = resp.status;
        if st == 206 {
            // 正常：分片响应
        } else if st == 200 {
            // 服务端忽略了 Range（或本来就不支持）：从 0 开始的流，跳过 pos 字节
        } else if matches!(st, 401 | 403 | 404 | 410 | 451) {
            let msg = format!("直链返回 HTTP {}", st);
            dl.diag_retry("expired", &seg, &format!("status={}", st));
            match dl.refresh() {
                Ok(()) => {
                    attempt += 1;
                    if attempt > MAX_ATTEMPTS {
                        dl.set_error(format!("{}（多次刷新直链后仍失败）", msg));
                        seg.claimed.store(false, Ordering::Relaxed);
                        return;
                    }
                    continue;
                }
                Err(reason) => {
                    dl.set_error(format!("{}；刷新直链失败：{}", msg, reason));
                    seg.claimed.store(false, Ordering::Relaxed);
                    return;
                }
            }
        } else if st == 416 {
            let p = seg.pos.load(Ordering::Relaxed);
            let e = seg.end.load(Ordering::Relaxed);
            if p >= e {
                seg.done.store(true, Ordering::Relaxed);
            } else {
                dl.set_error("服务器返回 416（Range 不满足）".to_string());
            }
            seg.claimed.store(false, Ordering::Relaxed);
            return;
        } else if st == 429 || st >= 500 {
            attempt += 1;
            dl.diag_retry("http", &seg, &format!("status={} attempt={}", st, attempt));
            if attempt > MAX_ATTEMPTS {
                dl.set_error(format!("直链返回 HTTP {}", st));
                seg.claimed.store(false, Ordering::Relaxed);
                return;
            }
            backoff_sleep(&dl, attempt);
            continue;
        } else {
            let preview = resp.text_preview(160).replace(['\r', '\n'], " ");
            dl.set_error(format!(
                "直链返回 HTTP {}：{}",
                st,
                if preview.trim().is_empty() { "无响应体" } else { preview.trim() }
            ));
            seg.claimed.store(false, Ordering::Relaxed);
            return;
        }

        attempt = 0;
        let mut buf = vec![0u8; READ_CHUNK];
        let skip_pos: u64 = if st == 200 && pos > 0 { pos } else { 0 };
        let mut skip = skip_pos;
        let mut need_retry = false;
        loop {
            if dl.stopped() {
                seg.claimed.store(false, Ordering::Relaxed);
                return;
            }
            let cur_pos = seg.pos.load(Ordering::Relaxed);
            let cur_end = seg.end.load(Ordering::Relaxed);
            if cur_pos >= cur_end {
                break;
            }
            let cap = (cur_end - cur_pos).min(buf.len() as u64) as usize;
            let n = match resp.read(&mut buf[..cap]) {
                Ok(n) => n,
                Err(e) => {
                    attempt += 1;
                    dl.diag_retry("read", &seg, &format!("attempt={} err={}", attempt, e));
                    if attempt > MAX_ATTEMPTS {
                        dl.set_error(format!("下载中断：{}", e));
                        seg.claimed.store(false, Ordering::Relaxed);
                        return;
                    }
                    backoff_sleep(&dl, attempt);
                    need_retry = true;
                    break;
                }
            };
            if n == 0 {
                if !ranged || dl.total == 0 {
                    // 未知长度的流：EOF 即完成
                    let p = seg.pos.load(Ordering::Relaxed);
                    seg.end.store(p, Ordering::Relaxed);
                    break;
                }
                attempt += 1;
                dl.diag_retry("eof", &seg, &format!("attempt={} http={} ", attempt, st));
                if attempt > MAX_ATTEMPTS {
                    dl.set_error("连接提前结束（文件未下载完整）".to_string());
                    seg.claimed.store(false, Ordering::Relaxed);
                    return;
                }
                backoff_sleep(&dl, attempt);
                need_retry = true;
                break;
            }
            let mut data = &buf[..n];
            if skip > 0 {
                if (data.len() as u64) <= skip {
                    skip -= data.len() as u64;
                    // 跳过阶段同样受停止信号约束
                    continue;
                }
                data = &data[skip as usize..];
                skip = 0;
            }
            let cp = seg.pos.load(Ordering::Relaxed);
            let ce = seg.end.load(Ordering::Relaxed);
            if cp >= ce {
                break;
            }
            let w = ((ce - cp) as usize).min(data.len());
            if w == 0 {
                continue;
            }
            if let Err(e) = write_at(&dl.file, &data[..w], cp) {
                dl.set_error(format!("写入文件失败：{}", e));
                seg.claimed.store(false, Ordering::Relaxed);
                return;
            }
            seg.pos.fetch_add(w as u64, Ordering::Relaxed);
            dl.downloaded.fetch_add(w as u64, Ordering::Relaxed);
            dl.core.limiter.consume(w);
        }
        if need_retry {
            continue;
        }
        let p = seg.pos.load(Ordering::Relaxed);
        let e = seg.end.load(Ordering::Relaxed);
        if p >= e {
            seg.done.store(true, Ordering::Relaxed);
            seg.claimed.store(false, Ordering::Relaxed);
            return;
        }
    }
}

/* ---------------- 探测（带直链刷新） ---------------- */

fn probe_with_refresh(core: &Arc<Core>, url: &str, headers: &[(String, String)], source: &Option<SourceRef>, timeout_ms: u64) -> Result<Probe, String> {
    let mut url = url.to_string();
    let mut headers = headers.to_vec();
    let mut refresh_tried = 0;
    loop {
        match probe(&core.http, &url, &headers, timeout_ms) {
            Ok(p) => return Ok(p),
            Err(e) => {
                if e.needs_refresh() && refresh_tried < 2 {
                    if let Some(src) = source {
                        refresh_tried += 1;
                        match crate::pan::resolve_from_source(&**core, src) {
                            Ok(link) => {
                                url = link.url;
                                for (k, v) in link.headers {
                                    headers.retain(|(hk, _)| !hk.eq_ignore_ascii_case(&k));
                                    headers.push((k, v));
                                }
                                continue;
                            }
                            Err(pe) => {
                                return Err(format!("{}；刷新直链失败：{}", e, pe));
                            }
                        }
                    }
                }
                return Err(e.message);
            }
        }
    }
}

/* ---------------- 协调线程 ---------------- */

pub fn run_download(core: Arc<Core>, handle: Arc<TaskHandle>) {
    let r = std::panic::catch_unwind(AssertUnwindSafe(|| run_inner(core.clone(), handle.clone())));
    match r {
        Ok(Ok(())) => {}
        Ok(Err(msg)) => {
            finish_error(&core, &handle, msg);
        }
        Err(_) => {
            finish_error(&core, &handle, "下载线程异常退出".to_string());
        }
    }
}

fn finish_error(core: &Arc<Core>, handle: &Arc<TaskHandle>, msg: String) {
    let id = handle.rec.lock().unwrap().id.clone();
    if handle.cancel.load(Ordering::SeqCst) {
        let part = handle.rec.lock().unwrap().part_path.clone();
        let _ = std::fs::remove_file(&part);
        core.remove_task_internal(&id);
        core.on_task_finished(&id);
        return;
    }
    {
        let mut rec = handle.rec.lock().unwrap();
        rec.state = "error".into();
        rec.error = Some(msg);
        rec.finished_at = now_ms();
    }
    handle.speed.store(0, Ordering::Relaxed);
    let rec = handle.rec.lock().unwrap().clone();
    core.emit_task(&rec, 0);
    core.on_task_finished(&id);
}

fn finalize_part(handle: &Arc<TaskHandle>, segs_snapshot: Vec<SegState>) {
    let mut rec = handle.rec.lock().unwrap();
    rec.segments = segs_snapshot;
}

fn run_inner(core: Arc<Core>, handle: Arc<TaskHandle>) -> Result<(), String> {
    let rec = handle.rec.lock().unwrap().clone();
    let id = rec.id.clone();
    let conns_cfg = rec.connections.max(1);
    let chunk_kb = core.settings.lock().unwrap().chunk_size_kb;

    /* ① 探测（首次） */
    let mut url = rec.url.clone();
    let headers = rec.headers.clone();
    let mut total = rec.total;
    let mut range = rec.range_supported;
    let mut name = rec.name.clone();
    if !rec.probed {
        let p = probe_with_refresh(&core, &url, &headers, &rec.source, 20_000)?;
        total = p.total;
        range = p.range;
        if rec.name_auto {
            if let Some(n) = p.file_name {
                name = crate::util::sanitize_filename(&n);
            }
        }
        url = p.final_url;
        {
            let mut r = handle.rec.lock().unwrap();
            r.total = total;
            r.range_supported = range;
            r.name = name.clone();
            r.probed = true;
        }
    }

    /* ② 目录、临时文件 */
    let dir = PathBuf::from(&rec.dir);
    std::fs::create_dir_all(&dir).map_err(|e| format!("无法创建下载目录 {}: {}", dir.display(), e))?;
    let part = PathBuf::from(&rec.part_path);
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .open(&part)
        .map_err(|e| format!("无法打开临时文件 {}: {}", part.display(), e))?;
    if total > 0 {
        let len = file.metadata().map(|m| m.len()).unwrap_or(0);
        if len < total {
            // 预分配，避免碎片与中途空间不足；实际已下载位置由分片 pos 记录
            file.set_len(total).map_err(|e| format!("预分配文件失败：{}", e))?;
        }
    }

    /* ③ 分片（恢复 or 新建） */
    let segs: Vec<Arc<Seg>> = if total == 0 && !rec.segments.is_empty() {
        // 未知大小流：恢复为单个无限分片，pos 记录已下载字节
        let pos = rec.segments.first().map(|s| s.pos).unwrap_or(0);
        vec![Arc::new(Seg::new(pos, u64::MAX, pos))]
    } else if !rec.segments.is_empty() {
        rec.segments.iter().map(|s| Arc::new(Seg::new(s.start, s.end, s.pos))).collect()
    } else {
        build_segs(total, range, conns_cfg, chunk_kb)
    };
    let initial_downloaded: u64 = segs.iter().map(|s| s.pos.load(Ordering::Relaxed).saturating_sub(s.start)).sum();

    let dl = Arc::new(DlState {
        core: core.clone(),
        handle: handle.clone(),
        file,
        total,
        range,
        segs: Mutex::new(segs.clone()),
        url: Mutex::new((url, headers.clone())),
        orig_headers: rec.headers.clone(),
        source: rec.source.clone(),
        relink: Mutex::new(0),
        err: Mutex::new(None),
        downloaded: AtomicU64::new(initial_downloaded),
    });
    *handle.runtime_segs.lock().unwrap() = snapshot(&segs);
    {
        let mut r = handle.rec.lock().unwrap();
        r.downloaded = initial_downloaded;
        if r.total == 0 && total > 0 {
            r.total = total;
        }
    }

    /* ④ 启动工作线程 */
    let unfinished = segs.iter().filter(|s| !s.done.load(Ordering::Relaxed)).count();
    let workers = if total > 0 && range { (conns_cfg as usize).min(unfinished.max(1)) } else { 1 };
    let mut threads = Vec::new();
    for i in 0..workers {
        let dlc = dl.clone();
        let t = std::thread::Builder::new()
            .name(format!("xd-w{}-{}", id, i))
            .spawn(move || {
                while let Some(seg) = claim_work(&dlc) {
                    download_seg(dlc.clone(), seg);
                }
            })
            .map_err(|e| format!("无法创建工作线程：{}", e))?;
        threads.push(t);
    }

    /* ⑤ 监控循环 */
    let start = Instant::now();
    let mut last_tick = Instant::now();
    let mut last_dl = dl.downloaded.load(Ordering::Relaxed);
    let mut last_speed: u64 = 0;
    let mut last_emit = Instant::now() - Duration::from_secs(1);
    let mut last_persist = Instant::now();
    loop {
        sleep(Duration::from_millis(150));
        let now = Instant::now();
        let cur = dl.downloaded.load(Ordering::Relaxed);
        let dt = now.duration_since(last_tick).as_secs_f64();
        // 0.8s 窗口平均速度：比 150ms 瞬时值稳定，避免偶发空窗被显示成 0
        if dt >= 0.8 {
            last_speed = ((cur.saturating_sub(last_dl)) as f64 / dt) as u64;
            last_tick = now;
            last_dl = cur;
            handle.speed.store(last_speed, Ordering::Relaxed);
        }
        {
            let mut r = handle.rec.lock().unwrap();
            r.downloaded = cur;
        }
        // 同步实时分片 + 节流事件
        if now.duration_since(last_emit) >= Duration::from_millis(350) {
            last_emit = now;
            *handle.runtime_segs.lock().unwrap() = snapshot(&segs);
            core.emit_handle(&handle);
        }
        if now.duration_since(last_persist) >= Duration::from_millis(2000) {
            last_persist = now;
            *handle.runtime_segs.lock().unwrap() = snapshot(&segs);
            core.save_tasks();
        }
        let all_finished = threads.iter().all(|t| t.is_finished());
        if all_finished {
            break;
        }
        // 保险：全部线程都退出但 is_finished 尚未刷新时下一轮会 break；若停止标志已置位也尽快退出
        if handle.stop.load(Ordering::SeqCst) && threads.iter().all(|t| t.is_finished()) {
            break;
        }
    }
    let _ = start;
    for t in threads {
        let _ = t.join();
    }

    let seg_snapshot = snapshot(&dl.segs.lock().unwrap());
    *handle.runtime_segs.lock().unwrap() = seg_snapshot.clone();
    let final_downloaded = dl.downloaded.load(Ordering::Relaxed);
    handle.speed.store(0, Ordering::Relaxed);

    /* ⑥ 收尾：取消 / 暂停 / 失败 / 完成 */
    if handle.cancel.load(Ordering::SeqCst) {
        drop(dl);
        let _ = std::fs::remove_file(&part);
        core.remove_task_internal(&id);
        core.on_task_finished(&id);
        return Ok(());
    }
    if let Some(msg) = dl.err.lock().unwrap().clone() {
        finalize_part(&handle, seg_snapshot);
        {
            let mut r = handle.rec.lock().unwrap();
            r.downloaded = final_downloaded;
            r.state = "error".into();
            r.error = Some(msg);
            r.finished_at = now_ms();
        }
        let rec = handle.rec.lock().unwrap().clone();
        core.emit_task(&rec, 0);
        core.on_task_finished(&id);
        return Ok(());
    }
    if handle.pause.load(Ordering::SeqCst) || handle.stop.load(Ordering::SeqCst) {
        finalize_part(&handle, seg_snapshot);
        {
            let mut r = handle.rec.lock().unwrap();
            r.downloaded = final_downloaded;
            r.state = "paused".into();
            r.error = None;
            r.message = None;
        }
        let rec = handle.rec.lock().unwrap().clone();
        core.emit_task(&rec, 0);
        core.on_task_finished(&id);
        return Ok(());
    }

    let all_done = dl.segs.lock().unwrap().iter().all(|s| s.done.load(Ordering::Relaxed));
    if !all_done {
        finalize_part(&handle, seg_snapshot);
        {
            let mut r = handle.rec.lock().unwrap();
            r.downloaded = final_downloaded;
            r.state = "error".into();
            r.error = Some("下载未完成：部分分片未结束".into());
            r.finished_at = now_ms();
        }
        let rec = handle.rec.lock().unwrap().clone();
        core.emit_task(&rec, 0);
        core.on_task_finished(&id);
        return Ok(());
    }

    // 完成：截断到实际大小、落盘、重命名到最终文件名
    let final_size = if total > 0 { total } else { final_downloaded };
    {
        let f = &dl.file;
        let _ = f.set_len(final_size);
        let _ = f.sync_all();
    }
    drop(dl);
    let final_path = unique_path(&dir, &name);
    let final_name = final_path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| name.clone());
    match std::fs::rename(&part, &final_path) {
        Ok(_) => {}
        Err(e) => {
            return Err(format!("重命名下载文件失败：{}", e));
        }
    }
    {
        let mut r = handle.rec.lock().unwrap();
        r.name = final_name;
        r.state = "done".into();
        r.total = final_size;
        r.downloaded = final_size;
        r.file_path = Some(final_path.to_string_lossy().to_string());
        r.name_auto = false;
        r.segments = Vec::new();
        r.error = None;
        r.message = None;
        r.finished_at = now_ms();
    }
    let rec = handle.rec.lock().unwrap().clone();
    core.emit_task(&rec, 0);
    core.on_task_finished(&id);
    Ok(())
}

#[allow(dead_code)]
fn _unused_json() -> serde_json::Value {
    json!({})
}

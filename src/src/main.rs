//! `xd` 命令行入口。
//!
//! 子命令：
//! - `serve --home <dir> [--dl-dir <dir>]`   JSONL 协议服务（Android 核心进程 / 桌面自动化）
//! - `parse <url> [--pwd <提取码>]`           解析网盘分享并打印目录
//! - `download <url> [--pwd ..] [-o dir] [-c N] [--name 文件]` 解析 + 下载（网盘 / GitHub / 直链）
//! - `github <url> [--pick] [--name 资源]`    列出 GitHub 资源与镜像候选 / 并发测速
//! - `auth set|list|clear ...`                管理登录凭据
//! - `info`                                   版本与环境信息

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use xd_core::api::{dispatch, handle_line};
use xd_core::core::{Core, CoreOptions};
use xd_core::pan::{self, Entry, ShareSession};
use xd_core::task::{AddTaskInput, SourceRef};
use xd_core::util::fmt_size;

struct Args {
    cmd: String,
    pos: Vec<String>,
    flags: std::collections::HashMap<String, String>,
    bools: std::collections::HashSet<String>,
}

fn parse_args() -> Args {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let cmd = raw.first().cloned().unwrap_or_else(|| "help".into());
    let mut pos = Vec::new();
    let mut flags = std::collections::HashMap::new();
    let mut bools = std::collections::HashSet::new();
    let mut i = if raw.is_empty() { 0 } else { 1 };
    while i < raw.len() {
        let a = &raw[i];
        if let Some(name) = a.strip_prefix("--") {
            if let Some((k, v)) = name.split_once('=') {
                flags.insert(k.to_string(), v.to_string());
            } else if i + 1 < raw.len() && !raw[i + 1].starts_with('-') && !matches!(name, "pick" | "json" | "served") {
                flags.insert(name.to_string(), raw[i + 1].clone());
                i += 1;
            } else {
                bools.insert(name.to_string());
            }
        } else if a == "-o" || a == "-c" {
            if i + 1 < raw.len() {
                flags.insert(if a == "-o" { "out".into() } else { "conns".into() }, raw[i + 1].clone());
                i += 1;
            }
        } else {
            pos.push(a.clone());
        }
        i += 1;
    }
    Args { cmd, pos, flags, bools }
}

fn default_home() -> PathBuf {
    if let Ok(h) = std::env::var("XD_HOME") {
        if !h.trim().is_empty() {
            return PathBuf::from(h);
        }
    }
    if let Ok(h) = std::env::var("HOME") {
        return PathBuf::from(h).join(".xdowloader");
    }
    if let Ok(h) = std::env::var("USERPROFILE") {
        return PathBuf::from(h).join(".xdowloader");
    }
    PathBuf::from(".xdowloader")
}

fn make_core(args: &Args, serve: bool) -> Result<Arc<Core>, String> {
    let home = args.flags.get("home").map(PathBuf::from).unwrap_or_else(default_home);
    let dl = args
        .flags
        .get("out")
        .or_else(|| args.flags.get("dl-dir"))
        .cloned()
        .unwrap_or_default();
    Core::new(&home, CoreOptions { download_dir: dl, serve })
}

fn print_json_line(s: &str) {
    let _g = xd_core::core::stdout_lock();
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(s.as_bytes());
    let _ = out.write_all(b"\n");
    let _ = out.flush();
}

fn help() {
    println!(
        "XDowloader {} (作者 {})\n\n用法:\n  xd serve --home <dir> [--dl-dir <dir>]   JSONL 协议服务\n  xd parse <url> [--pwd 提取码]\n  xd download <url> [--pwd 提取码] [-o 目录] [-c 连接数] [--name 文件名] [--home 数据目录]\n  xd github <url> [--pick] [--name 资源名]\n  xd update [--json]                        检查更新（内置 GitHub 索引 + 镜像源）\n  xd auth set <pan> --cookie <..> | --token <..> | --authorization <..>\n  xd auth list | xd auth clear <pan>\n  xd info",
        xd_core::version(),
        xd_core::APP_AUTHOR
    );
}

fn main() {
    let args = parse_args();
    let code = match args.cmd.as_str() {
        "help" | "-h" | "--help" => {
            help();
            0
        }
        "version" | "--version" => {
            println!("xd {} ({})", xd_core::version(), xd_core::APP_AUTHOR);
            0
        }
        "serve" => cmd_serve(&args),
        "parse" => cmd_parse(&args),
        "download" => cmd_download(&args),
        "github" => cmd_github(&args),
        "update" => cmd_update(&args),
        "auth" => cmd_auth(&args),
        "info" => cmd_info(&args),
        other => {
            eprintln!("未知命令: {}\n", other);
            help();
            2
        }
    };
    std::process::exit(code);
}

/* ------------------------------------------------------------------ */
/* serve                                                               */
/* ------------------------------------------------------------------ */

fn cmd_serve(args: &Args) -> i32 {
    let core = match make_core(args, true) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("[xd] 启动失败: {}", e);
            return 1;
        }
    };
    // 事件 → stdout（与应答共用一把锁，逐行输出）
    core.set_sink(Arc::new(|event: &str, data: &Value| {
        let line = json!({"event": event, "data": data});
        if let Ok(s) = serde_json::to_string(&line) {
            print_json_line(&s);
        }
    }));
    eprintln!("[xd] XDowloader {} 核心已启动 (home={}, dl_dir={})", xd_core::version(), core.home.display(), core.dl_dir);
    let stdin = std::io::stdin();
    for line in stdin.lock().lines() {
        let line = match line {
            Ok(l) => l,
            Err(_) => break,
        };
        let line = line.trim().to_string();
        if line.is_empty() {
            continue;
        }
        // 每个请求独立线程处理：慢请求（解析/测速）不阻塞其他命令与进度事件
        let c = core.clone();
        let _ = std::thread::Builder::new().name("xd-req".into()).spawn(move || {
            let resp = handle_line(&c, &line);
            print_json_line(&resp);
        });
    }
    // stdin 关闭：退出进程（未完成任务已落盘，下次启动可继续）
    0
}

/* ------------------------------------------------------------------ */
/* parse                                                               */
/* ------------------------------------------------------------------ */

fn cmd_parse(args: &Args) -> i32 {
    let url = match args.pos.first() {
        Some(u) => u.clone(),
        None => {
            eprintln!("用法: xd parse <url> [--pwd 提取码]");
            return 2;
        }
    };
    let core = match make_core(args, false) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{}", e);
            return 1;
        }
    };
    let link = match pan::detect(&url) {
        Some(l) => l,
        None => {
            eprintln!("不是受支持的网盘链接（也可用 xd github 解析 GitHub 资源）");
            return 2;
        }
    };
    let pwd = args
        .flags
        .get("pwd")
        .cloned()
        .unwrap_or_else(|| link.passcode.clone().unwrap_or_default());
    let parser = pan::parser_for(link.kind);
    match parser.open(&*core, &link, &pwd) {
        Ok(s) => {
            println!("{} [{}] {}", link.kind.label(), s.kind.id(), s.title);
            for (i, e) in s.entries.iter().enumerate() {
                println!(
                    "{:>2}. {} {:<12} {}",
                    i + 1,
                    if e.is_dir { "[目录]" } else { "[文件]" },
                    if e.is_dir { String::new() } else { fmt_size(e.size) },
                    e.name
                );
            }
            if s.entries.is_empty() {
                println!("(空分享或没有可见条目)");
            }
            0
        }
        Err(e) => {
            eprintln!("解析失败 [{}]: {}", e.code, e.message);
            1
        }
    }
}

/* ------------------------------------------------------------------ */
/* download                                                            */
/* ------------------------------------------------------------------ */

fn find_file(parser: &dyn pan::Pan, core: &Arc<Core>, sess: &ShareSession, want: &str) -> Result<Option<Entry>, pan::PanError> {
    let mut queue: Vec<(Entry, u32)> = sess.entries.iter().cloned().map(|e| (e, 0)).collect();
    let mut first_file: Option<Entry> = None;
    let mut checked = 0;
    while let Some((e, depth)) = queue.first().cloned() {
        queue.remove(0);
        if e.is_dir {
            if depth < 4 && checked < 40 {
                checked += 1;
                match parser.list_dir(&**core, sess, &e) {
                    Ok(children) => {
                        for c in children {
                            queue.push((c, depth + 1));
                        }
                    }
                    Err(err) => {
                        if want.is_empty() && first_file.is_none() {
                            return Err(err);
                        }
                    }
                }
            }
            continue;
        }
        if !want.is_empty() {
            if e.name == want || e.name.contains(want) {
                return Ok(Some(e));
            }
        } else if first_file.is_none() {
            first_file = Some(e);
        }
    }
    if !want.is_empty() && first_file.is_none() {
        return Err(pan::PanError::new("not_found", format!("分享中未找到文件：{}", want)));
    }
    Ok(first_file)
}

fn cmd_download(args: &Args) -> i32 {
    let url = match args.pos.first() {
        Some(u) => u.clone(),
        None => {
            eprintln!("用法: xd download <url> [--pwd 提取码] [-o 目录] [-c 连接数] [--name 文件名]");
            return 2;
        }
    };
    let core = match make_core(args, false) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{}", e);
            return 1;
        }
    };
    let want_name = args.flags.get("name").cloned().unwrap_or_default();
    let conns = args.flags.get("conns").and_then(|s| s.parse::<u32>().ok());
    let out_dir = args.flags.get("out").cloned();
    let input: Option<AddTaskInput>;

    if let Some(link) = pan::detect(&url) {
        let pwd = args
            .flags
            .get("pwd")
            .cloned()
            .unwrap_or_else(|| link.passcode.clone().unwrap_or_default());
        let parser = pan::parser_for(link.kind);
        let sess = match parser.open(&*core, &link, &pwd) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("解析失败 [{}]: {}", e.code, e.message);
                return 1;
            }
        };
        eprintln!("解析成功：{}（{} 项）", sess.title, sess.entries.len());
        let entry = match find_file(parser, &core, &sess, &want_name) {
            Ok(Some(e)) => e,
            Ok(None) => {
                eprintln!("分享里没有可下载的文件");
                return 1;
            }
            Err(e) => {
                eprintln!("查找文件失败 [{}]: {}", e.code, e.message);
                return 1;
            }
        };
        eprintln!("取直链：{}（{}）", entry.name, fmt_size(entry.size));
        let dl = match parser.resolve(&*core, &sess, &entry) {
            Ok(l) => l,
            Err(e) => {
                eprintln!("取直链失败 [{}]: {}", e.code, e.message);
                return 1;
            }
        };
        let mut slim = sess.clone();
        slim.entries = Vec::new();
        input = Some(AddTaskInput {
            url: dl.url.clone(),
            headers: Some(json!(dl.headers)),
            file_name: Some(dl.file_name.clone().unwrap_or_else(|| entry.name.clone())),
            size: Some(dl.size.unwrap_or(entry.size)).filter(|s| *s > 0),
            dir: out_dir.clone(),
            connections: conns,
            source: Some(SourceRef { kind: sess.kind, session: slim, entry }),
            speed_limit_kb: None,
        });
    } else if let Ok(target) = xd_core::github::parse_target(&url) {
        let _ = target;
        let resolved = match xd_core::github::resolve(&*core, &url) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("GitHub 解析失败: {}", e);
                return 1;
            }
        };
        let entry = if want_name.is_empty() {
            resolved.entries.first().cloned()
        } else {
            resolved
                .entries
                .iter()
                .find(|e| e.name == want_name || e.name.contains(&want_name))
                .cloned()
                .or_else(|| resolved.entries.first().cloned())
        };
        let entry = match entry {
            Some(e) => e,
            None => {
                eprintln!("该 Releases 没有可下载资源");
                return 1;
            }
        };
        eprintln!("GitHub 资源：{}（共 {} 个）", entry.name, resolved.entries.len());
        let timeout = core.settings.lock().unwrap().github_probe_timeout_ms;
        let pick = match xd_core::github::pick(&*core, &entry, timeout) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("镜像测速失败: {}", e);
                return 1;
            }
        };
        eprintln!(
            "选用镜像：{}（{}ms）",
            pick.label,
            pick.probes.iter().find(|r| r.url == pick.url).map(|r| r.latency_ms).unwrap_or(0)
        );
        input = Some(AddTaskInput {
            url: pick.url.clone(),
            headers: None,
            file_name: Some(entry.name.clone()),
            size: Some(pick.size).filter(|s| *s > 0),
            dir: out_dir.clone(),
            connections: conns,
            source: None,
            speed_limit_kb: None,
        });
    } else if url.starts_with("http://") || url.starts_with("https://") {
        input = Some(AddTaskInput {
            url: url.clone(),
            headers: None,
            file_name: if want_name.is_empty() { None } else { Some(want_name.clone()) },
            size: None,
            dir: out_dir.clone(),
            connections: conns,
            source: None,
            speed_limit_kb: None,
        });
    } else {
        eprintln!("不支持的下载地址：{}", url);
        return 2;
    }

    let input = match input { Some(i) => i, None => return 1 };
    let view = match core.add_task(input) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("创建任务失败: {}", e);
            return 1;
        }
    };
    let id = view.id.clone();
    let mut last_print = std::time::Instant::now() - Duration::from_secs(1);
    loop {
        std::thread::sleep(Duration::from_millis(200));
        let t = match core.get_task(&id) {
            Some(t) => t,
            None => {
                eprintln!("\n任务已被移除");
                return 1;
            }
        };
        if last_print.elapsed() >= Duration::from_millis(500) {
            last_print = std::time::Instant::now();
            let pct = if t.total > 0 { (t.downloaded as f64 * 100.0 / t.total as f64) as u32 } else { 0 };
            eprint!(
                "\r{} {}/{} ({}%) {}",
                match t.state.as_str() {
                    "running" => "下载中",
                    "queued" => "排队中",
                    "paused" => "已暂停",
                    "done" => "已完成",
                    "error" => "失败",
                    _ => "处理中",
                },
                fmt_size(t.downloaded),
                fmt_size(t.total),
                pct,
                fmt_size(t.speed) + "/s"
            );
            let _ = std::io::stderr().flush();
        }
        if t.state == "done" {
            eprintln!(
                "\n完成：{}（{}）",
                t.file_path.clone().unwrap_or_default(),
                fmt_size(t.total)
            );
            return 0;
        }
        if t.state == "error" {
            eprintln!("\n失败：{}", t.error.unwrap_or_default());
            return 1;
        }
        if t.state == "paused" {
            eprintln!("\n已暂停（可用 serve 模式或 WebUI 继续）");
            return 0;
        }
    }
}

/* ------------------------------------------------------------------ */
/* github / auth / info                                                */
/* ------------------------------------------------------------------ */

fn cmd_github(args: &Args) -> i32 {
    let url = match args.pos.first() {
        Some(u) => u.clone(),
        None => {
            eprintln!("用法: xd github <url> [--pick] [--name 资源名]");
            return 2;
        }
    };
    let core = match make_core(args, false) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{}", e);
            return 1;
        }
    };
    match xd_core::github::resolve(&*core, &url) {
        Ok(r) => {
            let dump = serde_json::to_string_pretty(&r).unwrap_or_default();
            if args.bools.contains("pick") || args.flags.contains_key("name") {
                let want = args.flags.get("name").cloned().unwrap_or_default();
                let entry = r
                    .entries
                    .iter()
                    .find(|e| want.is_empty() || e.name == want || e.name.contains(&want))
                    .cloned();
                match entry {
                    Some(e) => {
                        let timeout = core.settings.lock().unwrap().github_probe_timeout_ms;
                        match xd_core::github::pick(&*core, &e, timeout) {
                            Ok(p) => {
                                println!("{}", serde_json::to_string_pretty(&p).unwrap_or_default());
                            }
                            Err(err) => {
                                eprintln!("测速失败: {}", err);
                                return 1;
                            }
                        }
                    }
                    None => {
                        eprintln!("未找到匹配资源");
                        return 1;
                    }
                }
            } else {
                println!("{}", dump);
            }
            0
        }
        Err(e) => {
            eprintln!("{}", e);
            1
        }
    }
}

fn cmd_auth(args: &Args) -> i32 {
    let sub = args.pos.first().map(|s| s.as_str()).unwrap_or("list");
    let core = match make_core(args, false) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{}", e);
            return 1;
        }
    };
    match sub {
        "list" => {
            println!("{}", serde_json::to_string_pretty(&core.auth_list()).unwrap_or_default());
            0
        }
        "set" => {
            let pan = match args.pos.get(1) {
                Some(p) => p.clone(),
                None => {
                    eprintln!("用法: xd auth set <pan> --cookie <..> | --token <..> | --authorization <..>");
                    return 2;
                }
            };
            let mut val = serde_json::Map::new();
            for k in ["cookie", "token", "authorization", "bduss", "stoken"] {
                if let Some(v) = args.flags.get(k) {
                    val.insert(k.to_string(), Value::String(v.clone()));
                }
            }
            if val.is_empty() {
                eprintln!("至少提供 --cookie / --token / --authorization 之一");
                return 2;
            }
            let list = core.auth_set(&pan, Value::Object(val));
            println!("{}", serde_json::to_string_pretty(&list).unwrap_or_default());
            0
        }
        "clear" => {
            let pan = match args.pos.get(1) {
                Some(p) => p.clone(),
                None => {
                    eprintln!("用法: xd auth clear <pan>");
                    return 2;
                }
            };
            let list = core.auth_clear(&pan);
            println!("{}", serde_json::to_string_pretty(&list).unwrap_or_default());
            0
        }
        other => {
            eprintln!("未知 auth 子命令: {}", other);
            2
        }
    }
}

fn cmd_info(args: &Args) -> i32 {
    let core = match make_core(args, false) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{}", e);
            return 1;
        }
    };
    match dispatch(&core, "sys.info", &json!({})) {
        Ok(v) => {
            println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
            0
        }
        Err(e) => {
            eprintln!("{}: {}", e.code, e.message);
            1
        }
    }
}


/* ------------------------------------------------------------------ */
/* update                                                              */
/* ------------------------------------------------------------------ */

/// `xd update [--json]`：用内置 GitHub 索引 + 镜像源下载器检查更新（只读，不下载）。
fn cmd_update(args: &Args) -> i32 {
    let core = match make_core(args, false) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("[xd] 启动失败: {}", e);
            return 1;
        }
    };
    match xd_core::update::check(&*core) {
        Ok(r) => {
            if args.bools.contains("json") {
                println!("{}", serde_json::to_string_pretty(&r).unwrap_or_default());
            } else {
                println!("当前版本: {}", r.current);
                println!("最新版本: {} ({})", r.latest, r.tag);
                if r.has_update {
                    println!("发现新版本: {} [{}]（索引来源: {}，耗时 {}ms）", r.latest, r.apk, r.index_source, r.checked_in_ms);
                    match (&r.download, &r.download_error) {
                        (Some(d), _) => println!("下载镜像: {} -> {}", d.label, d.url),
                        (None, Some(e)) => println!("镜像选择失败: {}", e),
                        _ => {}
                    }
                    if !r.notes.is_empty() {
                        println!("更新说明:\n{}", r.notes);
                    }
                } else {
                    println!("已是最新版本（索引来源: {}，耗时 {}ms）", r.index_source, r.checked_in_ms);
                }
            }
            0
        }
        Err(e) => {
            eprintln!("检查更新失败: {}", e);
            1
        }
    }
}

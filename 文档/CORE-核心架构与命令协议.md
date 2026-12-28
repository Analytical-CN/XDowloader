# CORE 核心架构与命令协议

## 1. Core 对象（`src/src/core.rs`）

`Arc<Core>` 是全局唯一上下文：

| 字段 | 说明 |
|---|---|
| `home: PathBuf` | 数据目录（APK：`files/core`；CLI 默认 `~/.xdowloader`，可用 `--home` / `XD_HOME`） |
| `http: Http` + `jar: Arc<CookieJar>` | 共享 HTTP 客户端与 Cookie 罐 |
| `dl_dir: String` | 生效的默认下载目录（`settings.download_dir` 非空优先，否则启动参数/平台默认） |
| `settings: Mutex<Settings>` | 设置（`settings.json`） |
| `auth: Mutex<HashMap<String, Value>>` | 各网盘登录凭据（`auth.json`） |
| `tasks: Mutex<TaskManager>` | 任务表（`tasks.json`） |
| `limiter: Arc<SpeedLimiter>` | 全局令牌时间轴限速器 |
| `sink: Mutex<Option<EventSink>>` | 事件出口（serve 模式写 stdout） |

`Core` 实现 `pan::Env`：`http()`、`auth(pan)`、`setting(key)` —— 解析器只依赖该 trait，便于单独测试。

### 持久化文件（home 目录）

| 文件 | 内容 | 写入时机 |
|---|---|---|
| `settings.json` | 设置 | `settings.set` |
| `auth.json` | `{pan: {cookie/token/authorization...}}` | `auth.set` / `auth.clear` |
| `cookies.json` | CookieJar 快照 `Vec<Cookie>` | Set-Cookie 吸收后由认证接口/登录导入触发保存 |
| `tasks.json` | `{"tasks":[TaskRecord...]}`（含分片进度） | 状态变化立即、运行中每 2s |

写入均走「临时文件 + rename」原子替换；`auth.json` 中的 `cookie` 在启动时自动导入 CookieJar。

### 设置项（Settings）

| 键 | 默认 | 含义 |
|---|---|---|
| `download_dir` | `""` | 默认保存目录（空=平台默认） |
| `connections` | `8` | 每任务默认并发连接数（1–32） |
| `max_concurrent_tasks` | `3` | 同时下载任务数（1–16） |
| `speed_limit_kb` | `0` | 全局限速 KB/s，0 不限 |
| `github_mirrors` | 12 条模板 | `{url}` 替换原始 GitHub URL；单独 `{url}` = 直连 |
| `github_mirror_auto` | `true` | 下载前并发测速选优 |
| `github_probe_timeout_ms` | `6000` | 镜像探测超时 |
| `xunlei_restore_dir` | `""` | 迅雷转存目标目录 file_id |
| `chunk_size_kb` | `0` | 分片大小，0=自动 |

默认镜像：gh-proxy.com / gh-proxy.org / ghfast.top / ghproxy.net / gh-proxy.gdpicp.top /
ghproxy.stevenzxs.cn / gh.sixyin.com / gh.dpik.top / gh.blfrp.cn / mirror.houlang.cloud /
cors.isteed.cc / 直连。

## 2. JSONL 协议

每行一个 UTF-8 JSON 对象：

```json
请求  {"id":"r1","method":"pan.parse","params":{"url":"...","pwd":"..."}}
应答  {"id":"r1","ok":true,"result":{...}}
      {"id":"r1","ok":false,"error":{"code":"login_required","message":"..."}}
事件  {"event":"task.update","data":{"task":{...}}}
```

- `serve` 模式下每个请求独立线程处理（慢解析不阻塞 ping / 事件）；stdout 写入由锁串行化。
- 应答与事件可能交错，前端按 `id` 关联请求、按 `event` 分发事件。
- 事件：`task.update`（完整 TaskView）、`task.removed {id}`、`auth.changed {pan}`、`settings.changed`。

## 3. 方法表（`src/src/api.rs`）

| 方法 | 参数 | 返回 |
|---|---|---|
| `sys.ping` | – | `{pong: ms}` |
| `sys.info` | – | `{app, author, version, home, dl_dir, platform, arch, pans[], settings}` |
| `settings.get` / `settings.set` | `{patch:{...}}` 或直接对象 | 完整设置 |
| `pan.parse` | `{url, pwd?}` | `{kind, label, share_id, passcode_required, session}` |
| `pan.list` | `{session, dir: Entry}` | `{entries: [Entry]}` |
| `pan.resolve` | `{session, entry}` | `{link: DirectLink}` |
| `pan.download` | `{session, entry, dir?, connections?}` | `{task: TaskView}`（内部 resolve + 建任务 + 保存 SourceRef） |
| `github.resolve` | `{url}` | `GhResolved {owner, repo, tag, title, source, entries[]}` |
| `github.pick` | `{entry}` | `PickResult {url, label, size, file_name, probes[]}` |
| `github.download` | `{url, entry_name?, dir?, connections?}` | `{task, entry, pick, title, source}` |
| `download.add` | `AddTaskInput`：`{url, headers?, file_name?, size?, dir?, connections?, source?, speed_limit_kb?}` | `{task}` |
| `download.list` | – | `{tasks: [TaskView]}` |
| `download.get` | `{id}` | `{task}` |
| `download.pause` / `resume` / `cancel` | `{id}` | `{ok}` |
| `download.remove` | `{id, delete_file?}` | `{ok}` |
| `download.pause_all` / `resume_all` / `clear_done` | – | `{ok, count}` |
| `auth.list` / `auth.clear` | `{pan}` | `{auth}` |
| `auth.set` | `{pan, cookie?/token?/authorization?...}` 或 `{pan, value:{...}}` | `{auth}` |
| `cookies.import` | `{domain, cookies:"a=1; b=2"}` 或 `{cookies:[{domain,name,value}]}` | `{ok, domains}` |
| `cookies.domains` | – | `{domains: [..]}` |

### 模型

- `Entry {id, name, size, is_dir, extra}`：`extra` 保存解析器私有字段（`fid_token` / `s3key_flag` / `etag` / `user_id` 等）。
- `ShareSession {kind, share_id, passcode, title, token, entries, extra}`：可序列化，可回传给后续 `pan.list/resolve`。
- `DirectLink {url, headers, file_name, size, mode}`。
- `TaskView {id, name, state, total, downloaded, speed, eta, connections, dir, file_path, error, message, created_at, finished_at, range_supported, source_kind, speed_limit_kb}`。

### 错误码（`error.code`）

`unsupported` / `bad_params` / `not_found` / `expired` / `passcode_required` / `passcode_wrong` /
`login_required` / `vip_required` / `risk_control` / `blocked` / `network` / `timeout` /
`github` / `api` / `task` / `no_bridge`（前端本地）/ `unknown_method` / `bad_json`。

## 4. 认证凭据

- `auth.json` 的 `cookie` 字段导入 CookieJar 的注册域：uc→`uc.cn`、baidu→`baidu.com`、
  123→`123pan.com`、xunlei→`xunlei.com`、quark→`quark.cn`、ilanzou→`ilanzou.com`。
- `auth.set` 的值为空字符串时删除该键。
- `cookies.import` 逐条 `set_raw` 到指定域，随后持久化 `cookies.json`。
- 解析器读取顺序：优先显式 `auth(pan)`（如 123/xunlei 的 Authorization、UC/百度的 Cookie），
  Cookie 类由 CookieJar 自动携带。

## 5. 命令行

```
xd serve --home <dir> [--dl-dir <dir>]      JSONL 服务（Android 核心进程 / 自动化）
xd parse <url> [--pwd x]                    解析分享并打印目录
xd download <url> [--pwd x] [-o 目录] [-c N] [--name 文件]   网盘/GitHub/直链 解析+下载
xd github <url> [--pick] [--name 资源]      列出资源 / 并发测速
xd auth set <pan> --cookie/--token/--authorization ... | list | clear
xd info                                     版本、平台、设置
```

CLI 与 APK 共用同一份 `Core` / `api`，桌面端用于调试和 Linux/Windows 移植验证。

# DL 多连接分片下载引擎设计

代码：`src/src/download/probe.rs`（探测）、`src/src/download/engine.rs`（调度与工作线程）、
`src/src/core.rs::SpeedLimiter`（全局限速）。

## 1. 探测（probe.rs）

`probe(http, url, headers, timeout)` 发 `GET` + `Range: bytes=0-0`（不自动解压），最多跟随 8 次重定向：

| 响应 | 结论 |
|---|---|
| 206 | 支持 Range；总大小取 `Content-Range: bytes 0-0/N`（`N=*` 视为未知 → 单流） |
| 200 | 不支持 Range；总大小取 `Content-Length`（0 = 未知，走 chunked/流式单连接） |
| 416 | 空文件，total=0 |
| 401/403/404/410/451 | `needs_refresh()` → 上层用 `SourceRef` 重新解析直链 |
| 其他 | 失败并带响应片段前 160 字符 |

文件名优先级：`Content-Disposition.filename*` → `filename` → URL 末段（百分号解码）。
任务侧：`name_auto=true`（未显式指定文件名）才允许探测结果覆盖任务名；网盘/GitHub 任务名以来源条目为准
（避免夸克 CDN 固定 `output.pdf` 之类的覆盖）。

## 2. 分片模型

```rust
struct Seg { start: u64, end: AtomicU64, pos: AtomicU64, claimed: AtomicBool, done: AtomicBool }
```

- 初始切分（支持 Range 且 total>0）：
  - 自动：`chunk = clamp(total / (connections × 4), 512KB, 16MB)`，按 4KB 对齐；
  - 指定 `chunk_size_kb` 时按指定值（≥64KB）；
  - `total <= chunk` 或单流 → 单分片 `[0, total]`（未知大小为 `[0, u64::MAX]`）。
- 每个工作线程循环 `claim_work()`：
  1. 领取第一个未领取的未完成分片（CAS `claimed: false→true`）；
  2. **尾部窃取（steal tail）**：若 Range 模式且存在被领取的分片剩余 ≥ 2×`STEAL_MIN`(1MiB)，
     选剩余最大者，切点 `split = align_up(pos + rem/2, 256KB)`（保证切后尾段 ≥1MiB），
     CAS 把原分片 `end` 从 E 改为 split，新分片 `[split, E)` 由当前线程立刻下载。
     原线程读循环每次按当前 `end` 截断，到达新 end 即认为完成；极端竞争下重叠写入的是同一段数据，无害。
  3. 无可领取工作且无可窃取 → 退出。
- `download_seg()` 每分片独立 HTTP 连接：
  - Range 头 `bytes=pos-(end-1)`；缓冲区 128KB，`write_all_at(buf, pos)`（Unix `pwrite` / Windows `seek_write`），
    写完 `pos += w`；读取上限始终取当前 `end`，因此被窃取后自然停止。
  - 服务端返回 200（忽略 Range）：从流头跳过 `pos` 字节后续写（断点/续传均正确）。
  - 未知大小流：读到 EOF 把 `end=pos`，完成。
  - 状态码：401/403/404/410/451 → `refresh()` 刷新直链（同一时刻只允许一个线程刷新，2.5s 内其他线程复用）；
    429/5xx 与网络/读超时/提前 EOF → 指数退避（300ms 起 ×2，上限 8s，最多 10 次）；
    416 且 `pos>=end` → 完成；其他 4xx → 报错并保留进度。
  - 每读一块调用 `core.limiter.consume(w)`：全局令牌时间轴，`next_allowed += n/rate`，按时间差睡眠（跨任务共享）。

## 3. 协调线程（每任务一条）

`run_download(core, handle)`（panic 捕获包装）→ `run_inner`：

1. **探测**（仅首次 `probed=false`）：`probe_with_refresh` 失败且需刷新时用 `SourceRef` 重新 resolve（最多 2 次）。
2. **文件**：目录 `create_dir_all`；临时文件 `<dir>/.xd-<taskid>.part` 以 read+write+create 打开；
   `total>0` 时 `set_len(total)` 预分配。
3. **恢复分片**：
   - 有持久化 `segments`：按 `SegState{start,end,pos}` 原样重建（含已完成分片，便于统计）；
   - 未知大小流且有 `segments`：取首段 `pos` 重建 `[pos, u64::MAX]`，靠 200 流的 skip 续传。
4. **工作线程数**：Range 模式 `min(connections, 未完成分片数)`，否则 1。
5. **监控**：每 150ms 统计速度（总字节差/时间）；每 350ms 刷新 `handle.runtime_segs` 并 `core.emit_handle`
   （`task.update`）；每 2s `core.save_tasks()`；全部工作线程结束后 join。
6. **收尾**（按优先级）：
   - `cancel`：删除 `.part`，`remove_task_internal`（发 `task.removed`，清 tasks.json）→ 启动下一排队任务；
   - 有 `err`：保存分片快照与已下载字节，状态 `error`（可「继续」）；
   - `pause` 或 `stop`：保存分片快照，状态 `paused`；
   - 未全部分片 `done`：状态 `error`（防御分支）；
   - 完成：`set_len(total)` + `sync_all` → `unique_path` 去重命名（`a (1).zip`）→ `rename(.part → 最终)` →
     状态 `done`，`file_path`、`total/downloaded` 对齐，清空 segments。

## 4. 持久化与恢复

`TaskRecord` 字段（节选）：`url, headers, dir, part_path, total, downloaded, connections, state,
error, message, created_at, finished_at, source(SourceRef), segments[], range_supported, probed,
speed_limit_kb, file_path, name_auto`。

- 运行中每 2s 由 `save_tasks` 读取 `handle.runtime_segs` 覆盖 `segments` 后原子写 `tasks.json`；
  暂停/失败/完成时立即落盘。
- 启动 `Core::load_tasks`：`running` / `queued` 一律改为 `paused`，message「上次退出时任务被中断，可点击继续」。
  由于 `.part` 为预分配完整大小，恢复以分片 `pos` 为准，不依赖文件长度。
- 明确取消或删除记录时才删 `.part`；`remove` 默认不删除已完成文件。

## 5. 速度与并发

- 单任务并发 = `connections`（默认 8，设置可改 1–32）。
- 多任务并发 = `max_concurrent_tasks`（默认 3，任务 `pump_tasks` 按 order 顺序启动，槽位释放即补位）。
- 全局限速 = `speed_limit_kb`；`SpeedLimiter` 在设置变更时重置时间轴。
- 进度事件节流 350ms，避免高频 JSON 序列化拖慢 UI；速度/ETA 由前端基于事件计算显示。

## 6. 已验证场景（2026-12-29）

- 本地 Range 服务器 24MiB 文件，8 连接 → md5 与源文件一致；
- 4 连接 + 慢速服务器：下载至 ~15% 暂停 → 杀进程（模拟 App 被杀）→ 重启 `serve` 显示 paused 且
  `downloaded=3,932,160`、16 分片进度落盘 → resume 完成，md5 一致；
- 夸克 264.62MB PDF 8 连接完成（277,471,735B）；
- 蓝奏 PDF / 蓝奏优享 TXT / GitHub Releases 资源（经镜像测速）均下载成功。

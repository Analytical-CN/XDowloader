# 00-MAP 总览与模块边界

> 基准：本文路径从项目根 `XDowloader/` 起算；跨层引用以 `CodeBuddy/` 为基准。

## 数据流

```
┌──────────────────────────── Android APK ────────────────────────────┐
│  WebView (webui/)  ──window.XD.send(id,method,params)──▶  Bridge.java │
│      ▲                                                    │          │
│      │ window.__xdOnLine(JSON行：应答/事件)                ▼          │
│  MainActivity ◀── CoreClient.java ── stdin/stdout JSONL ──▶ libxd-core.so (Rust 核心，子进程)
│  LoginActivity ── CookieManager ──cookies.import──▶ CoreClient        │
└──────────────────────────────────────────────────────────────────────┘
                                   │
          ┌────────────────────────┼─────────────────────────┐
          ▼                        ▼                         ▼
    net (HTTP/TLS)           pan/* (解析器)             download/ (引擎)
    CookieJar/Range          quark uc baidu             probe + engine
                             123 xunlei lanzou         分片/续传/重试/刷新
                             ilanzou
                    github.rs (镜像候选 + 并发测速)
                                   │
                     core.rs (设置/凭据/事件) + task.rs (任务队列/持久化)
                                   │
                        api.rs (JSON 命令分发，WebUI 与 CLI 共用)
```

## 模块边界

| 模块 | 文件 | 职责 | 不允许做 |
|---|---|---|---|
| `util` | `util/mod.rs`, `util/json.rs` | hex/md5/urlencode/时间/文件名清洗/宽松 JSON 取值 | 不访问网络、不读设置 |
| `net` | `net/http.rs`, `net/cookie.rs`, `net/mod.rs` | HTTP/1.1 客户端（rustls+ring）、gzip/deflate、chunked、重定向、CookieJar、流式响应 | 不感知网盘/任务 |
| `pan` | `pan/*.rs` | 链接识别（`detect`）→ 打开分享（`open`）→ 翻目录（`list_dir`）→ 取直链（`resolve`） | 不落盘、不管下载 |
| `github` | `github.rs` | 解析 GitHub 链接、生成镜像候选（`{url}` 模板 + jsDelivr）、并发探测选最快 | 不直接下载文件 |
| `download` | `download/probe.rs`, `download/engine.rs` | Range 探测；多连接分片下载、动态窃取、断点续传、退避重试、直链刷新、限速、完成重命名 | 不认识具体网盘协议（用 `SourceRef` 回调 `pan::resolve_from_source`） |
| `task` | `task.rs` | 任务记录/句柄、队列与并发上限、增删改查、tasks.json 持久化、事件 | 不实现下载细节 |
| `core` | `core.rs` | 运行环境（home/dl_dir/Http/CookieJar/Settings/Auth/Tasks/限速器/事件出口） | 不写具体业务 |
| `api` | `api.rs` | `method + params → result / error`；JSONL 行处理 | 无状态，全部经 `Core` |
| `main` | `main.rs` | `serve` / `parse` / `download` / `github` / `auth` / `info` | 不做协议细节 |

## 扩展点

1. **新增网盘**：
   - `pan/mod.rs`：`PanKind` 加枚举，`parsers()` 注册；
   - 新建 `pan/xxx.rs` 实现 `Pan` trait（`detect/open/list_dir/resolve`）；
   - `core.rs::auth_domain` 加域名（若需登录）；
   - `webui/js/app.js` 的 `PANS` 加展示项（可选）；`android` 侧 `LoginActivity.domainOf` 同步。
2. **新增镜像/调整顺序**：设置项 `github_mirrors`（持久化 `settings.json`），无需改代码。
3. **新增命令**：`api.rs::dispatch` 加分支，WebUI 直接 `call('method', params)`。
4. **新增平台**：`tools/build-core.sh` 加 target；`CoreOptions.download_dir` 传平台默认下载目录即可。
5. **发版/加固**：行为脚本在 `scripts/`（文件名 = 行为 ID），`chains/` 编排，`config/project.env` 放工程差异；
   修改版本规则改 `adapters/version.py`；加固参数（keep-so / VMP 清单 / 签名）在 `config/project.env`。

## 文档索引

| 文档 | 内容 |
|---|---|
| `CORE-核心架构与命令协议.md` | Core 状态、设置项、JSONL 协议、全部方法与错误码 |
| `PARSER-七家网盘协议与实测结论.md` | 各家接口、参数、签名、错误码、实测样本结果 |
| `DL-多连接分片下载引擎设计.md` | 探测、分片、窃取、续传、重试、刷新、限速、收尾 |
| `APK-手工构建与WebView桥接说明.md` | aapt2/javac/d8/zipalign/apksigner 流程、Java 类、桥与登录、保存收款码 |
| `WEBUI-界面结构与交互说明.md` | 四个页签 + 支持开发者页、首次下载支持弹窗、交互流程、设计变量、事件 |
| `RELEASE-发版链与加固流程.md` | framework dev/release 双链、版本适配器、apkshield 加固参数、产物与交付 |
| `TEST-实测记录与已知限制.md` | 实测环境、用例、真机验证、限制 |

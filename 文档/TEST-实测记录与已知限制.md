# TEST 实测记录与已知限制

测试时间：2026-12-29 · 环境：Linux x86_64 开发机（Rust 1.100.0，cargo 离线缓存 + rsproxy）、
Android 12（vivo V1981A）与 Android 16（TB322FC 平板，均为 arm64-v8a）。
样本链接来自公开分享，仅用于验证协议；部分分享可能随时失效。

## 1. 自动化测试

```
cd src && cargo test
# lib 单元测试 16 项：md5/时间/HTTP Date/文件名清洗/文件名校验/宽松 JSON/123 key 归一化与 uid 解码/
#                   acw 形状/蓝奏优享 AES 向量/GitHub URL 变体与 expanded_assets 解析/探测 Content-Range 解析...
# tests/pan_detect.rs 7 项：七家网盘链接识别与提取码解析（含百度 surl 去 1、123 多镜像域、蓝奏文件夹排除）
```

## 2. 网盘解析实测（CLI `xd parse` / `xd download`）

| 网盘 | 样本 | 结果 |
|---|---|---|
| 夸克 | `pan.quark.cn/s/9ebacacab108` pwd `ub2F` | 列表✅ 子目录✅ 直链✅ 下载 277,471,735B✅（8 连接，约 5MB/s） |
| UC | `drive.uc.cn/s/587e1f2663794?public=1` | 列表✅；匿名直链返回 31001 → 正确映射 `login_required`（需 Cookie） |
| 百度 | `pan.baidu.com/s/1mnhIu7tA1ov9qTiFS8AhBw?pwd=e9ms` | verify✅ wxlist✅（`/ai跳舞/6.24.zip`）；无登录直链 → `login_required`；错误提取码 errno -9 |
| 123 | `www.123865.com/s/qEyA-dFi3H?pwd=L2AX` | 列表✅（392MB exe）；traffic/check code 0，download/info 5112 → `login_required`；另一目录分享 `AKYRVv-lZuov` 列表✅ |
| 迅雷 | `pan.xunlei.com/s/VOnLXAa243w69cQDYnaiDNuWA1?pwd=ryuy` | 游客 captcha+分享列表✅（目录「AI指令合集」）；子文件压缩包无直链且未登录 → `login_required`；`SENSITIVE_RESOURCE` 等状态映射已覆盖 |
| 蓝奏云 | `wwbdm.lanzoub.com/iiRuo4hv1jeh` | 反爬 acw✅ iframe 签名✅ ajax✅ 302 CDN✅ **下载 3,982,142B 完成** |
| 蓝奏优享 | `www.ilanzou.com/s/gBXxe5X6` | 根目录✅ 子目录 471 项✅ 文件条目→redirect 302→CDN✅ **下载 277,271B 完成**（与 HEAD Content-Length 一致） |

## 3. GitHub 镜像实测

- `github.com/BurntSushi/ripgrep/releases/latest`：API 解析 34 个资源（tag 16.0.0）✅；
- 镜像并发探测：部分候选域名 DNS 失败被跳过，`gh-proxy.org` 822ms 胜出；
- 下载 `ripgrep-16.0.0-x86_64-unknown-linux-musl.tar.gz` → 2,230,229B，`tar tzf` 校验✅；
- `raw.githubusercontent.com/.../README.md`：jsDelivr/fastly + 镜像候选生成✅，探测选优✅。

## 4. 下载引擎实测

| 场景 | 方法 | 结果 |
|---|---|---|
| 多连接 Range 完整性 | 本地 Python Range 服务器，24MiB，8 连接 | 完成文件 md5 与源文件一致；速度 >100MB/s（本机回环） |
| 暂停/恢复落盘 | 4 连接 + 限速服务器，下载到 ~15% 暂停 | `paused` 时 segments=16、downloaded=3,932,160 写入 tasks.json |
| 杀进程后恢复 | kill -9 核心进程后重启 `serve` | 任务自动变为 `paused` 且进度保持；`resume` 后完成，md5 一致 |
| JSONL 协议 | Python 驱动 `xd serve`（add / pause / list / resume + 事件流） | 应答按 id 配对、事件推送正常、无阻塞 |
| 真实网盘 | 夸克 264.62MB / 蓝奏 PDF / 蓝奏优享 TXT / GitHub 资源 | 全部完成且大小正确 |

## 5. Android

- `tools/build-core.sh android`：交叉编译成功，产物 ELF 64-bit LSB pie executable ARM aarch64（Android 34，NDK r30），2.67MB；
- 真机运行核心二进制（adb push 到 `/data/local/tmp/xdtest`，未安装 APK）：
  - Android 12：版本输出、蓝奏解析（TLS + gzip + acw）✅；
  - Android 16：版本输出、123 解析✅；
- `bash android/build.sh`：aapt2 / javac（--release 8）/ d8 / zipalign / apksigner 全部通过；
  `aapt2 dump badging`：`com.analytical.xdowloader`，versionCode 103，versionName 0.1.3，minSdk 26，targetSdk 36；
- APK 结构确认：`classes.dex`、`lib/arm64-v8a/libxd-core.so`、`assets/web/{index.html,css,js}`、`META-INF/` 签名齐全。

## 6. WebUI

- Playwright + Chromium headless（390×844，mock `window.XD`）：四页签渲染、网盘目录栈、GitHub 解析、下载动作、
  账号状态与内联表单、设置页；JS 错误 0；无横向溢出；深色/浅色主题截图检查通过。

## 7. 已知限制与未实测项

1. **UC / 百度带登录 Cookie 的直链成功路径**：协议与解析代码已实现（UC `data[].download_url`、
   百度 `data.list[].dlink`），但开发环境没有真实登录账号，未做端到端成功实测；未登录分支已实测。
2. **123 / 迅雷带 Authorization 的成功路径**：同理未实测；返回错误码映射与提示已按文档/参考实现覆盖。
   这两个网盘的 Authorization 需在「账号 → 手动填写凭据」或 `xd auth set` 注入。
3. **迅雷转存 / rename 路径**：接口与节奏（settings → 等 1s → restore → trace_file_ids → files/{id}，
   压缩类 rename 后取链）按逆向笔记实现，未用真实 Bearer 跑通。
4. **百度子目录**：`wxlist` 传 `dir` 参数的逻辑未用多级目录样本验证。
5. **蓝奏云文件夹分享**（`/b...`、`/tp/...`）未支持。
6. **未做文件内容校验**（MD5/ETag 只记录未比对）。
7. **桌面浏览器打开 WebUI** 仅预览（无本地 HTTP 桥），实际功能需在 APK 内或使用 `xd` CLI。
8. **APK 未在真机安装验证 UI 交互**：按工作空间规则未自动安装；核心二进制与界面（mock 自动化）已分别验证。
   Android 外壳 Java 代码经编译/d8/签名通过，若安装后出现 WebView 兼容问题优先检查系统 WebView 版本。

## 8. 补充（2026-12-29 晚，v0.1.3，Y700 真机）
- 修复 Android 15+ 强制 edge-to-edge 下顶栏/底栏被系统栏遮挡：MainActivity 给根布局按 systemBars|displayCutout 加内边距。
- 修复「网页登录成功但 UI 仍显示未登录」：CoreClient 增加同步请求 `requestSync`，LoginActivity 等待 `cookies.import`
  （以及 123/迅雷 localStorage/Cookie 中的 authorToken/sso-token → `auth.set authorization`）落盘后才结束；
  `cookies.import` 现在会发 `auth.changed` 事件；前端 `login.finished` 立即刷新并延迟 500ms/1500ms 再兜底刷新，
  `app.resume` 也刷新账号状态；`onActivityResult` 仅在确实从 `openLogin` 打开登录页时才派发事件。
- Y700（TB322FC，Android 16，1904×3040）真机验证：安装 0.1.3 → 系统分享蓝奏链接自动填入 → 解析 →
  下载完成 3.80MB PDF，文件与源 md5 一致（e32b4648…）；未授权「所有文件访问」时保存到应用专属外部目录。

## 9. 补记（v0.1.4 → 0.1.6，迅雷登录态专项，Y700 真机端到端打通）
此前第 7 节「迅雷转存/rename 未用真实 Bearer 跑通」已解除，结论如下：

- **存错令牌**：旧版登录页抓 localStorage 里第一个含 token 的键，实际存成了 `USER_PRIVILEGE_USER_SECURITY_TOKEN_*`
  （`{"expired_at":..,"uid":..}`）。迅雷网页真正的凭据是 `{"token_type":"Bearer","access_token":"<JWT>"}`。
- **验证码三方一致**：登录态请求必须 `x-client-id: Xqp0kJBXWhwaTpB6`（网页端，非 alist 的 `Xp6vsxz_7IYVw2BB`），
  且 `x-device-id`、`captcha/init` 的 `client_id/device_id/meta.captcha_sign` 三者同源；否则返回
  `captcha_invalid: client_id not match`。网页端 `captcha_sign` 盐表与 alist 不同（实测无法用 alist 盐推导）。
- **解决**：`android/assets/login_hook.js` 在登录页注入 XHR/fetch 钩子，截获网页自己发出的 `captcha/init` 请求体
  （完整 `meta`）与 `Authorization` 头，点「完成登录」时随 `auth.set` 一起存为 `authorization` + `web_sign`；
  核心 `ApiCtx::login()` 用 `web_sign` 申请 `captcha_token` 并复用其 `device_id`。捕获的 `meta` 约 12 分钟后仍可换取新
  `captcha_token`（TTL 300s），过期后重新网页登录即可刷新。
- **分享列表/目录仍走游客身份**：带登录态的 `client_id` 调 `/drive/v1/share` 反而报 `client_id not match`，
  因此 `ApiCtx::guest()` 只用于 list/share，`ApiCtx::login()` 只用于取直链（files / restore / rename / delete）。
- **转存副本自动清理**：`PATCH rename` 拿到 CDN 直链后立即可 `DELETE /drive/v1/files/{id}?space=&with_folder=false`
  （`delete:/drive/v1/files`），实测删除后直链仍返回 206（CDN 直链与网盘条目解耦），云盘根目录无残留；
  同号分支（用户自己的原文件）不删。
- **真机验证（Y700，0.1.6）**：分享 `pan.xunlei.com/s/VOsLwB-...?pwd=79kt` → 解析出文件夹 `FH6` → 打开见 `FH6.zip 731MB`
  → 下载任务 8 连接 ~5 MB/s 运行 → 暂停 → 取消并删除临时文件，设备与云盘均已清理干净。
  验证手段为 `uiautomator dump` 视图树 + `logcat`（XDLogin 诊断日志 `rawJs/payloadLen/lsKeys/capLen/authLen`）+ 核心
  `tasks.json`/`auth.json`，未使用截屏。

## 10. 补记（v0.1.7，其余网盘登录态盘点）
迅雷的修复**不是**所有网盘通用的：迅雷专属的是网页 captcha 身份（`login_hook.js` + `web_sign` + 网页 `client_id`
+ 同源 `device_id` + 转存副本清理），其它家没有这套机制。但下列通用能力对所有网盘生效：登录页 Cookie/令牌
回传同步（`requestSync`）、`cookies.import` 落盘 + `auth.changed`、`auth.set` 归一化 Bearer/JSON、CookieJar 按域
自动随请求携带、UI 登录状态刷新。

各家登录态机制与状态（v0.1.7）：
| 网盘 | 机制 | 主要路径 | 现状 |
|---|---|---|---|
| 夸克 | Cookie（可选） | 游客可直链 | 网页登录 Cookie 进 Jar 自动带；无专属登录逻辑 |
| UC | Cookie（`__puus` 等） | 列表匿名，直链需登录 | 已改为纯靠 Jar 自动带 Cookie（不再手工拼）；区分「未登录」/「已登录但失效」提示；访客分支已实测 |
| 百度 | `BDUSS`/`STOKEN` Cookie | 列表匿名，直链需登录 | 新增 `Request::skip_jar_cookies`：首页/verify/分享页/wxlist/tplconfig 不带登录 Cookie（防风控），仅 loginStatus/sharedownload 携带；假 Cookie 实测列表正常、取链正确报 9019 |
| 123 | `Authorization`（authorToken/sso-token） | 列表匿名，受限/大文件需登录 | 登录页从 localStorage/Cookie 抓令牌 + `normalize_bearer_token`；真实成功路径未实测 |
| 迅雷 | 网页 `access_token` + captcha 身份 | 列表匿名，直链需登录 | 已端到端打通（见第 9 节） |
| 蓝奏云 / 蓝奏优享 | 无需登录 | 匿名全流程 | 无需处理 |

仍需真实账号验证的成功路径：UC 带真实 Cookie 取链、百度带真实 BDUSS/STOKEN 取链、123 带真实 authorToken 取链。

## 11. 补记（2026-12-29：支持开发者页面 / 首次下载弹窗 / 发版链与加固）

- **WebUI（jsdom，`node tools/ui-smoke.js`）**：35 项断言全部通过——**顶栏副标题注明「作者 Analytical_CN · 版本号」**（主标题仍为 XDowloader、保留 `#appVer`）、支持开发者页入口/返回/页签高亮、
  收款码图片存在且引用 `assets/support-wechat.jpg`、保存收款码调用 `XD.saveSupportQr()`、下载成功后弹窗
  （标题「支持开发者」、文件名、「关闭」「不再显示」两按钮）、「关闭」仅关本次并下次再弹、
  「不再显示」写入 `localStorage.xd_support_prompt_dismissed` 后不再弹、开关重开、点击弹窗收款码进入支持页、`__xdBack` 返回设置页。
- **WebUI（chromium headless 截图）**：400×860 下支持页与弹窗渲染正常，图片 `naturalWidth=1308` 加载成功，
  无横向溢出（`scrollWidth-clientWidth=0`）。
- **framework 发版链**：`runner.py check` 通过（22 行为）；dev 链 `0.1.8-dev1` / 正式候选 `0.1.9`（apkshield 加固，
  VMP 112 / 指令抽取 123 / 字符串 194 / 强制清单 4/4）；release 链发布 `0.1.9` 到 `.release/publish/` 与
  `交付/XDowloader/XDowloader-0.1.9.apk`。产物哈希、签名、包名/versionCode/versionName、加固特征与设备推送文件哈希
  由 `verify` / 校验器确认（详见 `RELEASE-发版链与加固流程.md`）。
- **未做**：加固后 APK 的真机安装与手工运行验证（R12 不自动安装；由用户安装 `交付/XDowloader/XDowloader-0.1.9.apk` 后确认）。

- **顶栏实测（chromium headless）**：360/390/400/640 宽度下顶栏副标题无溢出/无遮挡（400px 下副标题宽 166px，品牌区右缘 236px，主题按钮左缘 344px；≥640px 显示「多功能下载器」）。

## 12. 补记（2026-12-29 02:30，诊断与提示修复，本地构建 0.1.10-dev1）
- **瓶颈定位（用 Y700 当前凭据在本地核心复测）**：
  - 迅雷：设备凭据有效，`VP9kiUAM...`（春秋 Native Check 40.55MB）完整下载成功（`6.95 MB/s`，8 连接），转存副本自动清理；
  - UC：设备 Cookie 有效，`11.30.mp4`（19.27MB）下载成功（峰值 ~9.8 MB/s）；
  - 百度：设备 Cookie 中虽有 `BDUSS/STOKEN`，但 `/api/loginStatus` 的 `login_status` 为空 → 实际未登录（`BDUSS` 可能是游客 Cookie 或会话已过期），`sharedownload` 返回 errno 9019 风控；
  - 123：样本 `qEyA-dFi3H` 的 `traffic/check` 返回 `isBlocked:true`、`download/info` 返回 `code 5113 分享方提取流量包不足` —— 分享方限制，与客户端登录无关。
- **error 11**：迅雷业务错误码 `error_code 11 = task_daily_create_limit`「您今日的免费使用次数已达上限」（转存/云添加类接口每日免费限额，开源项目 kubespider#184 有同码实录）。
  已在 `xunlei.rs::map_api_error` 中按 `error_code` 映射：11→`quota` 每日免费上限；9→验证码过期；10/16/4121/4122→登录令牌过期；
  `captcha_invalid/invalid captcha_sign`→提示重新网页登录；其余错误文案带 `error {code}`。
- **百度校验**：`resolve` 先查 `loginStatus`，`login_status` 为空且无 `bdstoken` 时直接 `login_required` 并明确提示「BDUSS 可能只是游客 Cookie」，
  不再把游客 Cookie 当成已登录。
- **诊断**：`Core::diag()` 把 `pan.parse / pan.list / pan.resolve / pan.download` 的失败写入 `<home>/diag.log`（256KB 轮转），含 kind/share/file/code/msg。
- **UI**：登录态标志 Cookie：UC 改为 `UDRIVE_TRANSFER_SESS`/`__puus`，夸克 `__puus`；百度不再用 `BDUSS` 判「登录态」（游客也有）。
- 测试：cargo 29 项通过（新增迅雷错误码 4 项）；`tools/ui-smoke.js` 35 项通过；本地构建安装到 Y700（versionName 0.1.10-dev1 / code 110001）。

## 13. 补记（2026-12-29 02:40，error 11 真因 = EAGAIN + 静默刷新登录态，0.1.10-dev4）
### error 11 的真正来源（更正第 12 节推断）
- 第 12 节猜的「迅雷 error_code 11（每日免费次数）」不是用户实际遇到的报错。新加的 `diag.log` 抓到了现场：
  - `1798482645 [pan.download] kind="xunlei" ... code=network msg=Try again (os error 11)`
  - `1798482697 [pan.download] ... msg=Try again (os error 11)`
  - `1798482770 [pan.parse] kind=xunlei ... msg=Try again (os error 11)`
- `os error 11` = Linux/Android 的 `EAGAIN`（socket 读/写超时返回 `Try again`）。此前 HTTP 客户端把这类**瞬时**错误直接当致命错误抛出，
  解析/取链阶段偶发一次就整体失败（借新加的 diag.log 才定位到）。
- 修复：`net/http.rs` 的 `send`/`open` 增加瞬时错误换新连接重试（默认 2 次，250/500/1000ms 退避；`Request::retries(n)` 可调），
  把 `WouldBlock/TimedOut/Interrupted/raw os error 11|35` 归类为 `timeout`；`tests/http_retry.rs` 3 项回归（服务端收请求后断开→重试成功 / 重试耗尽 / 可关闭重试）。
- 迅雷 `error_code 11` 映射（每日免费次数上限）仍保留，但那是另一种错误，与用户看到的 `Try again (os error 11)` 无关。

### 静默刷新登录态（回答「连完成登录也脚本化、每次跑前自动刷新」）
- 新增隐藏模式：`LoginActivity` 支持 `silent=true`（透明主题 + 1x1 WebView，无 UI、无 Toast），加载网盘页后
  **轮询 hook 捕获的新鲜数据**（迅雷要求 `__xd_xunlei_cap`/`__xd_xunlei_auth` 的 `t >= 本次启动时间`，其它网盘等 onPageFinished+1s），
  自动回传 `cookies.import / auth.set` 后 `finish()`，结果码区分成功/失败；不依赖 onPageFinished（重 SPA 会很晚）。
- `MainActivity.startSilentLogin(pan,url)` + `Bridge.refreshLogin` + 前端 `ensureFreshLogin(pan)`：
  在 `pan.download` / `panDownloadAll` 取直链**之前自动调用**，成功后 2 分钟内复用；前端 `login.refreshed` 事件驱动 Promise。
- 真机验证（Y700，dev3）：直接触发隐藏页约 **2.3 秒** 完成，`auth.json` 中迅雷 `web_sign.t` 从 1798482416296 刷新到 1798482920645，
  新 `Authorization` 保存，随后回到 MainActivity。
- 说明：WebView 页面里的会话本身还在，所以静默刷新能自动完成；如果 WebView 会话也已退出（百度当前就是），
  刷新后仍会被核心校验拦下并提示重新手动网页登录 —— 这是预期行为。

### 任务停滞的观察
- 设备上 42.52MB 的迅雷任务曾在 31MB 附近停滞（进度慢至 200KB/分钟），排除 `pan.*` 解析错误（diag.log 无新增）；
  安装新包重启核心后任务自动续跑至 37MB+。若 CDN 端限速/网络抖动持续，属于源站因素，引擎已有分片重试（每片最多 10 次退避）。

## 14. 补记（2026-12-29 02:47，“连接中…/断连”的成因，0.1.10-dev5）
- **“连接中…”是把瞬时速度 0 当成文案**：`webui/js/app.js` 原来在 `running && speed==0` 显示「连接中…」；而引擎每 350ms 上报一次、速度用 150ms 窗口算，
  分片切换/新建连接握手/上游短暂停顿都会让一次采样为 0 → 文案反复闪。已改为 0.8s 平滑窗口 + 下到数据后 0 速度显示 `0 B/s`，只有尚未收到首字节才显示「连接中…」。
- **上游能力实测**（本机 curl 同一条迅雷直链）：响应 206、`Accept-Ranges: bytes`、`Connection: keep-alive`；
  取尾部 9.5MB `bytes=33000000-42520283` 用时 1.004s（≈9.5MB/s）。说明 CDN 本身不是瓶颈时能跑满。
- **平板上的真实耗时**：42.52MB 任务 `created_at 02:31:19 → finished 02:44:50`（811s，均值 ~52KB/s），中途多次停顿；最终完成且大小一致（42,520,284B）。
  该时段 diag.log 只有 02:30-02:32 的 3 条 `Try again (os error 11)`（HTTP 层重试已在 dev4 加入）。卡顿本身多为“上游不发数据/慢”，
  客户端此前 30s 读超时 + 指数退避（0.3→8s）+ 每次 Range 新建 TCP/TLS 短连接，会把一次卡顿放大成几十秒的“连接中”。
- **可观测性**：引擎在 open 失败 / read 失败 / 提前 EOF / 429|5xx / 403 刷新直链 时写 `diag.log`（`[dl.retry] task=… stage=open|read|eof|http|expired seg=… pos=… attempt=… err=…`），
  下次能直接用数据区分“上游断流 / 超时 / 403 / 自己网络”。
- 版本：本地构建 0.1.10-dev5（110005）已装 Y700；cargo 32 项 + ui-smoke 35 项通过。

## 15. 补记（2026-12-29 14:0x，下载完成后可直接打开 + 列表内直接删除文件，0.1.10-dev6）
- **打开已下载文件（只交给系统其他应用，不自己做解析）**：
  - 新增 `android/.../DownloadFileProvider.java`（ContentProvider，authorities `com.analytical.xdowloader.files`，`exported=false`、`grantUriPermissions=true`）：
    `content://com.analytical.xdowloader.files/read?path=<绝对路径>` → `openFile` 只读返回 FD；`getType` 用 `MimeTypeMap` 按扩展名给 MIME（未知 `application/octet-stream`）；
    路径白名单限定公共存储 / 应用目录，避免成为任意文件读取器。
  - `MainActivity.openDownloadedFile(path)`：校验文件存在 → `Intent.ACTION_VIEW` + `FLAG_GRANT_READ_URI_PERMISSION` + `ClipData` → `Intent.createChooser(…, "用其他应用打开")`；
    `Bridge.openFile(path)` 暴露给前端 `window.XD.openFile`。
  - WebUI：done 任务卡片新增「打开」按钮（主按钮），点击调用 `XD.openFile(file_path)`；文件不存在/无可用应用/异常都给 toast。
  - 真机（Y700）验证：`content` 读取 provider 返回 ZIP 头 `PK\x03\x04`；`am start -a VIEW -d content://… -t application/zip --grant-read-uri-permission` 弹出系统 `com.zui.resolver/.ResolverActivity` 选择器，返回后回到 XDowloader。
- **列表内直接删除已下载文件**：
  - 后端 `TaskManager::remove_task(id, delete_file)` 改为 `Result<bool, String>`：删除成品失败（非 NotFound，如被占用/无权限）返回 Err 且保留任务记录；
    实际删除 `file_path` + `.part`，成功才 `remove_task_internal` 并 emit `task.removed`。`download.remove` 返回 `{ok, deleted_file}`。
  - WebUI：done 任务卡片新增危险按钮「删除已下载的文件」（垃圾桶），确认弹窗（不可恢复）后调 `download.remove {id, delete_file:true}`；
    原「仅移除记录（保留文件）」保留（图标改为 x）。暂停/失败任务的取消按钮不变（仍删临时文件）。
  - 验证：本地 `xd serve` + Range 服务器端到端（24MB 任务完成 → `download.remove delete_file=true` → 文件消失、任务数 0）；
    Playwright（无截屏）校验界面按钮/弹窗/调用参数（open 传路径、remove `delete_file:true`、卡片移除），无 JS 报错、无横向溢出。
- 版本：本地构建 0.1.10-dev6（110006）已装 Y700（无线 adb `100.115.103.14:5354`）；cargo 32 项 + ui-smoke 35 项通过。

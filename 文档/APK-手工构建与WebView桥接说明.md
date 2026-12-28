# APK 手工构建与 WebView 桥接说明

## 1. 为什么不用 Gradle

本机 4G 虚拟内存限制下 Gradle 守护进程容易崩；项目沿用 `Workbuddy for andriod/apk/build.sh` 的
六步手工链，构建快、依赖少、完全可复现：

```
tools/build-core.sh android     →  android/out/lib/arm64-v8a/libxd-core.so（Rust release，arm64 PIE）
aapt2 compile --dir res         →  res.zip
aapt2 link -A stage/assets      →  base.apk（资源 + AndroidManifest + assets/web）
javac --release 8               →  classes/
d8 --release --min-api 26       →  dex/classes.dex
zip 进 base.apk + stage/lib     →  unsigned.apk
zipalign -P 16 -f 4             →  aligned.apk
apksigner sign（v4 关闭）        →  XD_APK_OUT（默认 交付/XDowloader/XDowloader-<version>.apk）
```

入口：`bash android/build.sh [--no-core] [--no-sign]`；**正式发版走 framework 发版链**
（`release.sh` dev 链 + `apkshield` 加固 + `publish.sh` release 链，见 `RELEASE-发版链与加固流程.md`）；
`bash tools/pack.sh` 仅作本地快速打包（不加固、不进发版记录）。

- **版本注入**：发版链经 `XD_VERSION_NAME` / `XD_VERSION_CODE` 注入（build.sh 写入临时 manifest 与 APK 文件名）；
  未注入（本地手工构建）时回退读取 `src/Cargo.toml` 的 `version`，换算
  `versionCode = major*10000 + minor*100 + patch`。注入的 `XD_VERSION_NAME` 会传给
  `tools/build-core.sh` → `src/build.rs` 编译进核心，使 `sys.info` / `xd --version` 与 APK `versionName` 一致。
- **WebUI 单一正本** 在 `webui/`；build.sh 复制到 `android/out/stage/assets/web` 再 `-A` 打进 APK
  （含 `webui/assets/support-wechat.jpg`，打包后路径 `assets/web/assets/support-wechat.jpg`）。
- **签名** `android/xdowloader.jks`（alias `xdowloader`，store/key 口令 `xdowloader2026`，RSA2048/10000 天）；
  首次构建自动生成。升级安装必须保持同一密钥（加固工具的密钥派生也绑定签名证书）。
- **工具链**：`devkit/env/android.env`（JDK/SDK/JAVA_TOOL_OPTIONS）、`devkit/env/rust.env`、
  `devkit/env/ndk.env`；build-core.sh 设置 `CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER=NDK_CC`、
  `CC/AR_aarch64_linux_android` 供 `ring` 交叉编译。产物约 2.67MB（strip 后），未加固 APK 约 1.47MB、加固后约 1.80MB。
- 环境变量覆盖：`DEVKIT`、`XD_VERSION_NAME`、`XD_VERSION_CODE`、`XD_APK_OUT`。

## 2. AndroidManifest 要点

- 包名 `com.analytical.xdowloader`，`minSdk 26 / targetSdk 36`，`extractNativeLibs=true`，`usesCleartextTraffic=true`。
- 权限：`INTERNET`、`ACCESS_NETWORK_STATE`、`MANAGE_EXTERNAL_STORAGE`（仅 Android 11+ 用于公共 Download 目录）、
  `FOREGROUND_SERVICE` + `FOREGROUND_SERVICE_SPECIAL_USE`、`POST_NOTIFICATIONS`、`WAKE_LOCK`。
- `MainActivity`：launcher + `ACTION_SEND text/plain`（分享链接进来自动填入新建页），
  `configChanges` 覆盖旋转/密度/窗口变化避免 WebView 重建，`singleTask`。
- `LoginActivity`：`exported=false`，内置网页登录。
- `DownloadService`：`foregroundServiceType="specialUse"`（附 `PROPERTY_SPECIAL_USE_FGS_SUBTYPE`）。
- 图标：`mipmap-anydpi-v26/ic_launcher.xml` 自适应图标（`#0B1220` 背景 + 向量下载箭头/托盘），无位图资源。

## 3. Java 类（`android/java/com/analytical/xdowloader/`）

### CoreClient.java（核心进程管理）
- 二进制：`ApplicationInfo.nativeLibraryDir/libxd-core.so`（Android 10+ 少数可 exec 位置）。
- 启动参数：`serve --home <filesDir/core> --dl-dir <下载目录>`；stderr 追加到 `cache/core.err.log`。
- 协议：JSONL（见 `CORE-核心架构与命令协议.md`）。读线程逐行回调主线程 `Listener.onLine`；
  写用 `synchronized` 锁串行化。写失败自动 `restartProcess()` 重试一次；崩溃后 `ensureStarted()`
  3 秒内只自动拉起一次；`shutdown()` 关闭 stdin 并销毁进程。

### Bridge.java（`window.XD`）
| 方法 | 作用 |
|---|---|
| `send(id, method, paramsJson)` | 转发核心请求；应答/事件经 `window.__xdOnLine(line)` 回到前端 |
| `openLogin(pan, url)` | 打开 `LoginActivity` |
| `deviceInfo()` | 返回 `{version, sdk, storageGranted, downloadDir, coreRunning, coreBinary}` JSON 字符串 |
| `openStorageSettings()` | 跳转 `ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION` |
| `saveSupportQr()` | 把 `assets/web/assets/support-wechat.jpg` 写入系统相册 `Pictures/XDowloader/`（API 29+ 走 MediaStore，无需权限；API<29 Toast 提示截图识别） |
| `toast(msg)` / `moveToBack()` | 原生 Toast / 退后台保活 |

### MainActivity.java
- 代码创建全屏 WebView（背景 `#0B1220`），加载 `file:///android_asset/web/index.html`；
  `addJavascriptInterface(new Bridge(this), "XD")`；开启 JS / DOM Storage / Database / mixed content；
  UA 追加 `XDowloader/<version>`；禁缩放调试；外链交给系统浏览器。
- 页面未 ready 前的 JS 调用（`window.__xdOnLine(...)` / `__xdOnEvent` / `__xdOnShare`）排队，
  `onPageFinished` 后 flush。
- 存储：`SDK>=30 && Environment.isExternalStorageManager()` 时下载目录为
  `/storage/emulated/0/Download/XDowloader`，否则退到应用专属外部目录
  `Android/data/com.analytical.xdowloader/files/Download/XDowloader`（无需权限，卸载会清除）；
  授权状态变化在 `onResume` 重新计算并通过 `app.resume` 事件与 `deviceInfo` 告知前端。
- 生命周期：`onCreate` 启动 `DownloadService`（API 33+ 请求通知权限）；返回键先问
  `window.__xdBack()`（关弹窗/回任务页），返回 false 时 `moveTaskToBack(true)` 保留前台服务继续下载；
  真正 `finish` 时停止服务并 `CoreClient.shutdown()`。
- 核心退出回调：通知前端 `core.exit`，800ms 后 `ensureStarted()` 并通知 `core.restarted`（前端重新 `boot()`）。
- `saveSupportQr()`：在 `runOnUiThread` 里把 `assets/web/assets/support-wechat.jpg` 通过 `MediaStore.Images`
  写入 `Pictures/XDowloader/xdowloader-support-wechat.jpg`（`IS_PENDING` 两段式写入，失败 Toast 提示改用截图识别）。
- 页面未 ready 前的 JS 调用统一进 `pendingJs` 队列，`onPageFinished` 后 flush（支持开发者页面/弹窗同样走 WebView 资源，无需新增原生页面）。

### LoginActivity.java（内置网页登录）
- 传参 `pan`、`url`；顶部标题栏 + 「完成登录」按钮 + WebView（JS、DOM Storage、第三方 Cookie 开启）。
- 点击完成：`CookieManager.flush()` 后对 `https://{域}/`、`https://www.{域}/`、登录 URL 调 `getCookie`
  合并 `name=value`，按 `{domain, name, value}` 数组调 `cookies.import`；Toast 提示数量并返回。
- 域名映射：uc→`uc.cn`、baidu→`baidu.com`、123→`123pan.com`、xunlei→`xunlei.com`、
  quark→`quark.cn`、lanzou→`lanzou.com`、ilanzou→`ilanzou.com`。
- 返回键优先 `goBack`；`shouldOverrideUrlLoading` 对 `baidu://` 等自定义 scheme 交系统处理。

### DownloadService.java
- 低优先级通知渠道 `xd_download`，`startForeground`（API 34+ 指定 `SPECIAL_USE`），
  `START_NOT_STICKY`；仅用于降低应用退后台后被冻结/杀进程的概率。

## 4. 真机验证

- 将 `android/out/lib/arm64-v8a/libxd-core.so` push 到 `/data/local/tmp/xdtest` 执行：
  - Android 12（V1981A）：`xd 0.1.0`；`parse` 蓝奏样本成功（TLS + acw 反爬 + gzip 均正常）；
  - Android 16（TB322FC）：`parse` 123 样本成功（TLS、JSON、签名域名正常）。
- APK 已按 `aapt2 dump badging` 校验（v0.1.3；`xd 0.1.0` 为早期核心版本号示例）：`package com.analytical.xdowloader versionCode 103 versionName 0.1.3`，
  `minSdk 26 / targetSdk 36`，arm64-v8a，v1/v2 签名（apksigner）。
- 遵循工作空间规则 R12：未自动安装到任何设备；安装与点击由用户执行。`adb push` 到设备文件目录由发版链 `deploy` 完成。
- **2026-12-29 加固与发版链**：经 framework dev 链构建并 apkshield 加固（`--keep-so libxd-core.so`），
  DEX 字符串 194 处 / VMP 112 方法（强制清单 4/4）/ 指令抽取 123 方法（跳过 0）/ 壳 so 4 ABI；
  `aapt2 dump badging` 与 `apksigner verify` 通过（详见 `RELEASE-发版链与加固流程.md`）。
  加固后的 APK 运行期首次启动验证需在设备上人工安装后确认（自动化链只做静态与设备文件哈希校验）。

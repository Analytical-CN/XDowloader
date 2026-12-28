# RELEASE 发版链与加固流程（framework + 自研 apkshield）

> 基准：本文路径从工程根 `XDowloader/` 起算；框架与加固工具在工作空间其他目录，只引用不复制。

## 1. 组件与职责

| 组件 | 位置 | 作用 |
|---|---|---|
| framework 发版链 runner | `/home/analytical-cn/Data/FrameWork/发版链规范及其框架runner`（规范 v0.3.1） | 双链执行器：锁、审计、验证记录、tag、回滚、发布 |
| 自研加固工具 apkshield | `CodeBuddy/自研混淆工具/apkshield-temp/build/out/apkshield-cli.jar` | 输入 APK → 加固 APK（DEX 字符串加密 / VMP / 指令抽取 / 壳 so 混淆 / 反调试） |
| 版本适配器 | `adapters/version.py` | dev `<基线>-devN`、release 基线下一位、versionCode 单调编码 |
| 工程配置 | `config/project.env` | 包名、产物路径、签名、keep-so、VMP 强制清单、设备推送目录、交付目录 |
| 行为脚本 | `scripts/*.sh`（22 个，文件名 = 行为 ID） | 链的最小可编排单元；入口 `source $FRAMEWORK_BOOTSTRAP` |
| 公共库 | `lib/common.sh`、`lib/obfuscate.sh` | 配置加载、versionCode 计算、apkshield 调用封装 |
| 链定义 | `chains/dev.chain`、`chains/release.chain` | dev 发版链 / release 上传链 |
| 校验器 | `tools/verify-release-apk.py` | 正式候选 APK 身份/签名/必需条目/加固特征校验 |

## 2. 两条链

### dev：`PYTHONDONTWRITEBYTECODE=1 bash "$FW/release.sh" --project "$PWD"`

```
resolve-version → fingerprint → build → obfuscate → build-release → package → commit → deploy → verify
```

| 行为 | 契约要点 | 说明 |
|---|---|---|
| resolve-version | read none / write none / idempotent | 版本由框架经适配器计算并注入 `FRAMEWORK_VERSION` |
| fingerprint | write fingerprints | 计算 `rust`（源码+工具链）/ `web`（webui）/ `apk`（外壳+签名）指纹；版本变化或 `build/core-version` 不一致时 `rust` 强制重编；与 `build/fingerprint.done.json` 比对产出 `changed` |
| build | read fingerprints / write artifacts / timeout 1200 | 交叉编译 Rust 核心（`XD_VERSION_NAME=dev 版本` → `tools/build-core.sh android`）→ `android/build.sh --no-core` 产出未加固 `dist/XDowloader.apk` |
| obfuscate | requires build / read+write artifacts / idempotent / timeout 900 | `apkshield_protect` 加固 `dist/XDowloader.apk` 并原地替换；未加固原件留在 `build/obfuscate-plain.apk` 供幂等重做 |
| build-release | requires obfuscate / write artifacts / timeout 1200 | 按正式版本号（适配器 `bump(基线)`）重编核心 + 重打 APK + 加固 → `dist/XDowloader-release.apk`，写 `build/release-candidate.json`，校验器验身份 |
| package | requires build-release / write manifest | 生成 `dist/SHA256SUMS`（dev）、`dist/SHA256SUMS-release`（候选，稳定名 `XDowloader.apk`）、`build/manifest.json`，输出 artifacts |
| commit | requires package / side-effect yes / rollback-commit | 仅本地提交 `release(dev): <version>`，不推远端 |
| deploy | requires commit / side-effect yes / rollback-deploy / timeout 420 | `adb push` dev APK 到设备 `/sdcard/Download/XDowloader/XDowloader-<version>.apk`，记录 `deploy-state.json`；**不自动安装**（R12；rollback 删除推送文件，不动用户数据） |
| verify | requires deploy / read manifest,device / timeout 300 | ① manifest 哈希/大小 ② `aapt2 badging` 包名/versionName/versionCode/minSdk ③ `apksigner verify` ④ zip 必需条目 + 加固特征（`assets/pf/c|d0`、`lib/*/libpf.so`、`c` 头 `ASV3`）⑤ WebUI 支持页标记（`#page-support`/`#supportEntry`/弹窗关键字/「不再显示」）与内嵌收款码字节一致性 ⑥ 正式候选记录与校验器 ⑦ 设备侧文件 `sha256sum` 与本地一致 |

成功结果示例（2026-12-29 首次 dev 链）：`{"ok":true,"channel":"dev","version":"0.1.8-dev1","tag":"dev-v0.1.8-dev1","commit":"830bbf3…","ms":57060}`。

### release：`PYTHONDONTWRITEBYTECODE=1 bash "$FW/publish.sh" --project "$PWD"`

```
resolve-version → verify-authorization → verify-provenance → git-sync → release-upsert → assets-upload → verify-assets → publish
```

- 不重新构建：只提升 dev 链已验证的正式候选 `dist/XDowloader-release.apk`（`verify-provenance` 校验哈希、commit、候选记录）。
- 授权：`.release/auth.json`（`enabled/token_sha256/authorizer`）+ `.release/auth.token`（权限 600，均 gitignore）；
  令牌可用环境变量 `XD_RELEASE_TOKEN` 覆盖。
- `git-sync` 推分支到本地发布远端 `origin = .release/remote.git`；`release-upsert` 建草稿；`assets-upload` 复制
  `XDowloader.apk` 与 `SHA256SUMS`；`verify-assets` 校验后 `publish` 写
  `.release/publish/releases/<version>/`、`index.json`，并把正式 APK 复制到 **`../交付/XDowloader/XDowloader-<version>.apk`**。
- 成功后框架标记验证记录已发布、bump 稳定基线、归零游标、打 `v<version>` tag 并推 `origin`。
- 首次 release 实测：`{"ok":true,"channel":"release","version":"0.1.9","tag":"v0.1.9","commit":"830bbf3…","ms":2823,"degraded":"tag-push"}`
  ——首次执行时仓库尚无 `origin` 远端导致 tag 推送降级；随后 `git remote add origin "$PWD/.release/remote.git"`，
  框架在同通道调用时自动补推成功（`.release/remote.git` 已有 `refs/tags/v0.1.9`，`pending.json` 清空）。
  **新克隆工程需先设好 `origin` 或在 publish 时传 `FRAMEWORK_GIT_REMOTE="$PWD/.release/remote.git"`。**

## 3. 版本与 versionCode

| 项 | 规则 | 示例 |
|---|---|---|
| 稳定基线 | `version-state/baseline.json`（已发布版本） | `0.1.8` → 首次发布后 `0.1.9` |
| dev 版本 | `<基线>-dev<N>`，N≤499 | `0.1.8-dev1` |
| release 版本 | 基线数值 +1（`bump` 同号） | `0.1.9` |
| versionCode | `(major*10000+minor*100+patch)*1000 + (dev?N:999)` | `0.1.8-dev1 → 108001`、`0.1.9 → 108999`、`0.1.9-dev1 → 109001` |
| 游标 | `version-state/dev` `{"dev_seq":N}`、`version-state/release` `{"rel_seq":M}` | 链失败不消耗、发布后归零 |

- 兼容性：历史手工构建 `0.1.8` 的 versionCode 为 `108`，小于任何新编码，可覆盖升级。
- 核心版本：`build.rs` 读取 `XD_VERSION_NAME` → `XD_BUILD_VERSION`，`lib.rs::version()` 优先使用，
  因此 APK `versionName`、`sys.info.version`、`xd --version` 三者一致（未注入时回退 `Cargo.toml` 的 `0.1.8`）。

## 4. 加固（apkshield）参数与效果

`lib/obfuscate.sh` 统一调用（obfuscate 与 build-release 共用）：

```sh
java -Xmx1g -XX:ActiveProcessorCount=1 -XX:+UseSerialGC -jar apkshield-cli.jar protect \
  --in <plain.apk> --out <out.apk> \
  --ks android/xdowloader.jks --ks-pass env:XD_OBF_KS_PASS --key-pass env:XD_OBF_KS_PASS \
  --ks-alias xdowloader --keep-so libxd-core.so --vmp-require config/vmp-require.txt
```

- `--keep-so libxd-core.so`：Rust 核心由 `CoreClient` 以 `nativeLibraryDir/libxd-core.so serve` 直接 exec，
  必须留在 `lib/arm64-v8a/` 原位（不加密、不搬进 assets、不清符号）。
- `--vmp-require config/vmp-require.txt`：钉住 `MainActivity` / `LoginActivity` / `Bridge` / `DownloadService`
  四个类（类级规则自动跳过 `<init>/<clinit>`），任何一条未进 VMP 即失败。
- 实测统计（dev 与正式候选一致）：字符串 194 处、holder 类 1 个；VMP 112 方法；强制清单 4/4 命中；
  指令抽取 123 方法（跳过 0）；调试信息清理 行号 563 / 源文件名 29；`--keep-so` 保留 1 个 so；壳 so 4 ABI。
- 加固后体积：1,799,631 字节（未加固约 1.47MB）；交付签名与 `android/xdowloader.jks` 一致
  （证书 SHA-256 `112a4742…89a5`）。
- 运行期说明：apkshield 壳加载后 dex 写入 `app_q2` 映射即删、so 映射后删除；`libpf.so` 在 `lib/<abi>/`。
  经典 WebView JS 桥注解得保留（VMP stub 保留方法 `.annotation`），`Bridge` 的 `@JavascriptInterface` 方法在清单内。

## 5. 产物位置

| 产物 | 路径 | 说明 |
|---|---|---|
| dev 包 | `dist/XDowloader.apk` + `dist/SHA256SUMS` | 已加固，versionName=`<基线>-devN`，验证后推到设备 `/sdcard/Download/XDowloader/` |
| 正式候选 | `dist/XDowloader-release.apk` + `dist/SHA256SUMS-release` + `build/release-candidate.json` | 已加固，versionName=正式版号；release 链唯一提升对象 |
| 未加固原件 | `build/obfuscate-plain.apk`、`build/release-plain.apk` | 幂等/复现用，gitignore |
| 发布目录 | `.release/publish/releases/<version>/{release.json, assets/XDowloader.apk, assets/SHA256SUMS}`、`index.json` | 本地发布记录 |
| 交付层 | `../交付/XDowloader/XDowloader-<version>.apk` | 工作空间规则 R3 成品位置（publish 时复制并校验哈希） |
| 状态 | `.framework/{audit.jsonl,chain.log,verified.json,pending.json,deploy-state.json}`、`version-state/` | gitignore |

## 6. 首次发版实测记录（2026-12-29）

- `runner.py check`：`{"ok":true,"behaviors":22,"hooks":0,"framework":"0.3.1"}`。
- dev 链：`0.1.8-dev1`（versionCode 108001），57s 通过；dev APK `37bf8c1f…`；正式候选 `0.1.9`（versionCode 108999）
  `d46b9939…`（1,799,631 字节）；已推送 `/sdcard/Download/XDowloader/XDowloader-0.1.8-dev1.apk`（TB322FC / Android 16）。
- release 链：`0.1.9` 发布成功；`交付/XDowloader/XDowloader-0.1.9.apk` 与 `.release/publish/.../assets/XDowloader.apk`
  同为 `d46b9939…`；`origin` 已有 `refs/tags/v0.1.9`；基线推进为 `0.1.9`。
- 静态检查：交付 APK `aapt2 badging` → `com.analytical.xdowloader versionCode 108999 versionName 0.1.9`、minSdk 26 / targetSdk 36；
  `apksigner verify --print-certs` 通过；zip 含 `classes.dex`、`lib/arm64-v8a/{libxd-core.so,libpf.so}`、`assets/pf/{c,d0,v,e}`、
  `assets/web/{index.html,js/app.js,css/app.css,assets/support-wechat.jpg}`；核心 `strings` 含 `0.1.9`。
- **未做**：未在设备上安装加固后的 APK 做运行期手工验证（遵守 R12，安装由用户执行）；
  加固包首次启动、下载、弹窗与「保存收款码到相册」需在真机确认。

## 7. 追加发版记录（2026-12-29，顶栏注明作者）

- 变更：顶栏副标题改为「作者 Analytical_CN · 版本号」（窄屏隐藏「多功能下载器」，≥640px 完整显示）；`tools/ui-smoke.js` 扩到 35 项断言。
- dev 链：`0.1.9-dev2`（versionCode 109002，commit `0876da5`，tag `dev-v0.1.9-dev2`）通过。
- release 链：`0.1.10`（versionCode 109999，tag `v0.1.10`）发布成功，无降级动作；产物
  `交付/XDowloader/XDowloader-0.1.10.apk`，基线推进为 `0.1.10`。
- **平板安装**：`adb install -r 交付/XDowloader/XDowloader-0.1.10.apk` → `Success`；设备 TB322FC 上
  `versionCode=109999 / versionName=0.1.10`；启动 `MainActivity` 后应用进程与 `libxd-core.so` 核心子进程存活，
  `AndroidRuntime:E` 无异常（加固包运行期首启通过）。
- 状态：`baseline=0.1.10`、dev/release 游标归零、验证记录 3 条全部 released、`pending=[]`。

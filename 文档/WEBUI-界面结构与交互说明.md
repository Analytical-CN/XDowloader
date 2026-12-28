# WEBUI 界面结构与交互说明

源文件：`webui/index.html`（结构 + 内联 SVG 图标精灵）、`webui/css/app.css`（设计系统）、
`webui/js/app.js`（状态与交互）。纯静态、零外部依赖、离线可用（file:// 直接加载）。

## 1. 设计系统

- **双主题**：浅色（默认 `:root`）与深色（`:root[data-theme="dark"]`），首屏 `<head>` 内联脚本按
  `localStorage.xd_theme`（auto/dark/light）或 `prefers-color-scheme` 预设 `data-theme`，避免闪屏；
  `auto` 时监听系统主题变化。
- **色彩**：主色青绿（浅色 `#0d9488` / 深色 `#2dd4bf`），辅助蓝 `#2563eb/#60a5fa`，
  状态色 success/warn/danger 各配 `-soft` 背景；页面背景带两处径向柔光渐变。
- **形态**：卡片圆角 18px、控件 14px；双层阴影（贴地 + 大范围柔和）；顶栏与底部导航胶囊
  `backdrop-filter` 毛玻璃；底部导航 `position: fixed` 居中胶囊（4 项），内容底部留
  `104px + safe-area-inset-bottom`。
- **字体**：系统字体栈；路径/镜像模板/textarea 用等宽栈；数字用 `font-variant-numeric: tabular-nums`。
- **动效**：页面切换 `pageIn`、卡片 `cardIn`、运行中进度条 `shimmer`、Toast/Modal 进出场；
  `prefers-reduced-motion` 全部降为近零；`prefers-contrast: more` 提高边框/文字对比。
- **响应式**：移动优先（≤400px 隐藏工具按钮文字；≥640px 工具栏横排、弹窗居中、内容左右 20px）。
  已在 390×844 下检查四个页签 `scrollWidth == innerWidth`（无横向溢出）。
- **顶栏**：左侧 Logo + 标题 `XDowloader` + 副标题「作者 Analytical_CN · 版本号」（`#appVer`，由 `sys.info.version` 填充）；
  窄屏（<640px）副标题隐藏「多功能下载器」只留「作者 · 版本」，≥640px 完整显示；右侧为主题切换按钮。
  360/390/400/640 宽度实测无溢出、无遮挡（400px 下副标题宽 166px）。

## 2. 页面结构（四个底部页签 + 支持开发者子页）

### ① 任务（`#page-tasks`）
- 顶部三格统计：进行中数量 / 实时总速度（running 任务 speed 求和）/ 已完成数量。
- 筛选分段控件：全部 / 进行中（running+queued）/ 已完成 / 失败；工具按钮：全部开始、全部暂停、清除已完成。
- 任务卡片：状态图标块 + 文件名（最多两行）+ 来源徽标（网盘名或「直链」）+ 连接数 / 创建时间 / 限速 +
  状态胶囊 + 进度条 + 已下载/总量/百分比/速度/ETA + 操作按钮：
  - running/queued：暂停、取消（确认后删临时文件）；
  - paused/error：继续、移除；
  - done：文件位置（弹窗显示完整路径，可复制）、移除记录（不删文件）。
- 错误信息以红色 `.task-msg.err` 展示；完成路径可点击复制（`[data-copy]`）。
- 空状态：无任务显示引导按钮跳「新建」；筛选无结果提示切换筛选。
- 更新方式：`task.update` 事件按 id 局部 `upsertTask`（不整页重绘、不重播动画），按 `created_at` 倒序插入。

### ② 新建（`#page-add`）
- 输入区：链接 textarea（提示支持的网盘/GitHub/直链）、提取码（可空）、连接数（可空=默认），
  「解析链接」主按钮 + 「直接下载」次按钮；底部提示当前保存目录。
- 解析路由：
  - `github.com` / `raw.githubusercontent.com` → `github.resolve`；
  - 其他 http(s) → `pan.parse`（无网络开销识别失败返回 `unsupported` → 自动转为直链卡片）；
  - 非 URL → 本地错误卡。
- **网盘结果卡**：类型头像 + 标题 + 徽标（网盘/提取码/条目数）+ 面包屑（可点击回上级）+ 条目列表：
  - 目录：点击行或「打开」→ `pan.list` 压栈加载（栈节点 `{id,name,entry,entries,loaded,loading}`），加载中显示占位；
  - 文件：大小 + 「下载」→ `pan.download`（内部取直链+建任务）→ Toast + 跳到任务页；
  - 底部「下载本页全部文件（N）」：确认后顺序调用 `pan.download`（>30 个仅取前 30 并提示），结束汇总成功/失败数。
- **GitHub 结果卡**：`owner/repo`、tag、数据来源（API/页面/直链）、资源列表（名称、大小、候选镜像数）；
  点「下载」→ `github.download`（后端并发测速选最快镜像）→ Toast 显示镜像名与延迟 → 跳到任务页。
- **直链卡**：URL 只读框 + 可选保存文件名 + 「开始下载」→ `download.add`。
- 错误卡按 `error.code` 给标题（需要登录/需要提取码/提取码错误/…）；`login_required` 附「去登录」按钮跳账号页；
  `passcode_required` 聚焦提取码输入框。

### ③ 账号（`#page-auth`）
- 顶部说明横幅（哪些网盘匿名可用、哪些需登录、凭据只存本机）。
- 7 个网盘卡片（夸克/百度/UC/123/迅雷/蓝奏云/蓝奏优享）：彩色缩写头像、名称、状态徽标
  （已保存凭据 / 已保存 Cookie / 未登录，依据 `auth.list` 与 `cookies.domains`）、说明文字。
- 操作：**网页登录** → `XD.openLogin(pan, url)` 打开内置 LoginActivity，完成后原生回调
  `login.finished` → 刷新状态；**手动填写凭据** 展开内联 textarea（UC/百度/夸克等为 `cookie`，
  123/迅雷为 `authorization`）→ `auth.set`；**清除**（确认）→ `auth.clear`。

### ④ 设置（`#page-settings`）
- 存储位置卡（仅 Android，从 `deviceInfo` 与 `app.resume` 更新）：显示是否已授权「所有文件访问」、
  当前实际目录；未授权时显示「授权所有文件访问」按钮 → `XD.openStorageSettings()`。
- 下载卡：默认保存目录（含当前生效目录提示）、并发连接数滑杆（1–32 实时显示）、同时任务数、
  全局限速、分片大小（0=自动，附算法说明）。
- GitHub 镜像卡：自动测速开关、探测超时、镜像模板 textarea（每行一条，`{url}` 占位，单独 `{url}`=直连）。
- 其他卡：迅雷转存目录 ID。
- 保存 → `settings.set {patch}`；「重置改动」重新从 `state.settings` 渲染；`settings.changed` 事件同步。
- 关于卡前置「支持开发者」入口卡（`#supportEntry`，心形图标 + 说明 + 右箭头）：点击/回车进入
  `#page-support` 支持开发者页（底部导航仍高亮「设置」页签）。
- 关于卡：应用名/版本/作者、核心版本/平台/架构/数据目录、说明文字。

### ⑤ 支持开发者（`#page-support`，设置子页）

- 入口：设置页「支持开发者」卡；首次成功下载弹窗内的收款码与「查看支持开发者页面」链接；返回键/「返回设置」回设置页。
- 结构：
  - 顶部「返回设置」按钮（`#btnSupportBack`）；
  - 介绍卡（心形图标 + 标题「支持开发者」+ 作者 Analytical_CN 与免费/无广告说明）；
  - 收款码卡：`webui/assets/support-wechat.jpg`（1308×1781 微信支付海报，原图内嵌、最大宽 300px 圆角展示）+
    提示「打开微信扫一扫，或保存图片后在微信「扫一扫 → 相册」中识别」+「保存收款码到相册」按钮
    （APK 内调 `XD.saveSupportQr()` 写入系统相册；非原生环境 Toast 提示截图识别）；
  - 自愿说明文字；
  - 开关卡「下载完成后提示支持开发者」（`#supportPromptToggle`，与 `localStorage.xd_support_prompt_dismissed` 双向同步）。
- **首次成功下载弹窗**（复用 `#modalWrap`）：
  - 触发：`task.update` 事件中任务由非 `done` 转为 `done`，且 `hasNative`、未设置「不再显示」、当前不在支持页、
    没有其它弹窗打开；同一任务 id 只触发一次（`state.supportShownFor`）。
  - 内容：标题「支持开发者」；「「文件名」下载完成」；收款码缩略图（点击进入支持页）；说明文字 + 「查看支持开发者页面」链接。
  - 按钮：`关闭`（仅关闭本次，下次成功下载仍会弹出）与 `不再显示`（写入 `localStorage.xd_support_prompt_dismissed = '1'`，
    此后不再弹出；支持页开关同步为关闭，可手动重新开启）。
  - 弹窗外点按/右上角关闭/返回键均等同「关闭」；停留在支持页时成功下载不弹窗。

## 3. 前端 ↔ 原生接口

| 方向 | 接口 | 说明 |
|---|---|---|
| JS → 原生 | `window.XD.send(id, method, paramsJson)` | 核心请求（Promise 包装见 `call()`，默认 120s 超时，解析/下载用 180s） |
| JS → 原生 | `window.XD.openLogin(pan, url)` | 打开内置登录页 |
| JS → 原生 | `window.XD.deviceInfo()` | 设备信息 JSON 字符串 |
| JS → 原生 | `window.XD.openStorageSettings()` | 存储授权页 |
| JS → 原生 | `window.XD.saveSupportQr()` | 保存支持开发者收款码到系统相册（Pictures/XDowloader） |
| JS → 原生 | `window.XD.toast(msg)` / `window.XD.moveToBack()` | 原生 Toast / 退后台 |
| 原生 → JS | `window.__xdOnLine(line)` | 核心输出的一行 JSON（应答按 `id` 配对；事件由 `handleEvent` 分发） |
| 原生 → JS | `window.__xdOnEvent(name, data)` | `login.finished` / `app.resume` / `core.exit` / `core.restarted` |
| 原生 → JS | `window.__xdOnShare(text)` | 系统分享文本自动填入新建页 |
| 原生 → JS | `window.__xdBack()` | 返回键询问：弹窗打开或不在任务页时消费并返回 true |

事件处理：`task.update` → `upsertTask`，并检测「非 done → done」的成功下载转换触发 `onDownloadSuccess`
（首次弹出支持弹窗）；`task.removed` → 动画移除卡片；`auth.changed` → `refreshAuth`；
`settings.changed` → 更新 `state.settings`；`core.restarted` → 重新 `boot()` 拉取全部状态。

本地持久化键：`xd_theme`（主题偏好）、`xd_support_prompt_dismissed`（`'1'` = 不再显示支持弹窗）。

## 4. 预览模式

浏览器直接打开 `webui/index.html`（无 `window.XD`）时：显示「未连接核心」横幅，不发起任何请求，
仍渲染空任务状态、账号卡与设置默认值，便于调整样式。APK 中 `window.XD` 注入后自动切换为真实模式。

## 5. 自动化验证

- **jsdom 冒烟（`tools/ui-smoke.js`，32 项断言）**：mock `window.XD` 后覆盖——收款码图片存在、支持页入口/进入/返回、
  页面高亮归属、保存收款码调用原生、支持页开关、首次成功下载弹窗（标题/文件名/收款码/两按钮）、
  「关闭」只关本次并再次弹出、「不再显示」持久化且不再弹出、重新开启后恢复、点击弹窗收款码进入支持页、`__xdBack` 返回逻辑。
- **Playwright（chromium headless，本机 /tmp 临时驱动）**：mock `XD` 渲染 400×860 截图检查支持页（浅/深色）与弹窗；
  图片 `naturalWidth=1308` 加载成功、无横向溢出（`scrollWidth - clientWidth = 0`）、弹窗按钮为「关闭」「不再显示」。
- 历史回归：注入 mock `window.XD` 与模拟应答/事件，覆盖四页签解析→下载流程、账号页、设置页；四页签无 JS 运行时错误；
  深色/浅色两套主题截图检查通过（截图仅用于临时调样式，不进项目）。

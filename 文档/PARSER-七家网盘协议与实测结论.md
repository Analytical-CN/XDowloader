# PARSER 七家网盘协议与实测结论

通用约定：默认 UA 为 Windows Chrome 131；所有解析器实现 `Pan` trait：
`detect(url) → PanLink{kind, share_id, passcode?}`；`open(env, link, passcode) → ShareSession`；
`list_dir(env, sess, dir: &Entry)`；`resolve(env, sess, entry) → DirectLink`。
登录态通过 `env.auth(pan)` 获取。

---

## 1. 夸克（`pan/quark.rs`）

- 识别：`pan.quark.cn/s/{id}`（也接受 drive.quark.cn / drive-pc.quark.cn 的 `/s/`）；提取码 `?pwd=`。
- token：`POST https://drive-pc.quark.cn/1/clouddrive/share/sharepage/token?pr=ucpro&fr=pc`
  body `{"pwd_id":id,"passcode":pwd}` → `data.stoken`；头 `Referer/Origin: https://pan.quark.cn`。
- 列表：`GET /1/clouddrive/share/sharepage/detail`，参数 `pr=ucpro&fr=pc&pwd_id&stoken&pdir_fid&force=0&_page=1&_size=100&_fetch_banner=0&_fetch_share=1&_fetch_total=1&_sort=file_type:asc,file_name:asc&share_fid_token=`。
  条目：`fid, file_name, dir(bool), size, share_fid_token`；翻子目录带父目录的 `share_fid_token`。
- 直链：`GET https://drive.quark.cn/1/clouddrive/share/sharepage/rich_text/preview`
  （`fid, fid_token, fr=h5, pr=ucpro, pwd_id, stoken`；头 `Referer/Origin: https://vt.quark.cn`、
  `x-clouddrive-st: null`）→ `data.download_url`（`dl-c-*.drive.quark.cn`，带 `auth_key` ≈6h）。
  回退：`/share/sharepage/video/preview` 的 `data.download_url / video_info.download_url / play_url`。
- 错误码：0 成功；41006 不存在；41007 提取码错误；41008 需提取码；41010 违规屏蔽；
  其余按 message 关键字归类（提取码/不存在/过期/违规/登录）。
- 实测（2026-12-29）：样本 `pan.quark.cn/s/9ebacacab108` pwd `ub2F` → 根 1 个目录，
  子目录含 `衔接新高一-数学.pdf` 264.62MB，匿名取链并 **8 连接下载完成 277,471,735 字节**；
  CDN `Content-Disposition` 固定 `output.pdf`，任务名以网盘条目名为准（`name_auto=false`）。

## 2. UC 网盘（`pan/uc.rs`）

- 识别：`drive.uc.cn/s/{id}`、`fast.uc.cn/s/{id}`；`?public=1` 忽略。
- API 基址 `https://pc-api.uc.cn`（**不能**用 `drive.uc.cn`——返回 SPA HTML），固定 `pr=UCBrowser&fr=pc`；
  头 `Origin/Referer: https://drive.uc.cn`。
- token：`POST /1/clouddrive/share/sharepage/token` body `{pwd_id, passcode}`。
- 列表：`GET /1/clouddrive/share/sharepage/detail`（`pwd_id, stoken, pdir_fid, force=0, _page=1, _size=100, _fetch_banner=1, _fetch_share=1, _fetch_total=1, share_fid_token`）。
- 直链：`POST /1/clouddrive/file/download?pr=UCBrowser&fr=pc`，body `{"fids":[id],"pwd_id":..,"stoken":..,"fids_token":[fid_token]}`。
  成功 `data` 为数组（或对象），取 `download_url / file_name / size`。
- 错误码：41006 不存在；41007 提取码错；41008 需提取码；**31001 / HTTP 401 = 需要登录**
  （游客仅允许单图）。带 `auth.uc.cookie` 重试；无 Cookie 时直接返回 `login_required`。
- 实测：样本 `drive.uc.cn/s/587e1f2663794?public=1` 列表成功（目录「百宝箱」）；
  匿名取直链返回 31001 → 映射 `login_required`（提示网页登录）。

## 3. 百度网盘（`pan/baidu.rs`）

- 识别：`pan.baidu.com/s/1{surl}`（也接受 yun.baidu.com）；`share_id = surl`（去掉前缀 `1`）；`?pwd=`。
- 流程：
  1. `GET https://pan.baidu.com/`（拿 BAIDUID 等基础 Cookie）；
  2. `POST /share/verify?surl={surl}&t={ms}&channel=chunlei&web=1&app_id=250528&clienttype=0`
     form `pwd=&vcode=&vcode_str=` → `randsk`/`BDCLND`；**errno -9 提取码错误**；
  3. `GET /s/1{surl}?pwd=`（落 BDCLND）；
  4. `POST /share/wxlist?channel=weixin&version=2.2.2&clienttype=25&web=1`（UA `netdisk`）
     form `shorturl=1{surl}&dir=&root=1&pwd=&page=1&num=100&order=time`
     → `data.list[]`（`fs_id, server_filename, size, isdir, path`）与 `shareid, uk, seckey, title`。
- 直链：
  1. 必须带登录 Cookie（`BDUSS` / `STOKEN`）——`auth.baidu.cookie` 或 CookieJar；否则 `login_required`；
  2. `GET /api/loginStatus?clienttype=0&app_id=250528&web=1` 取 `bdstoken`；
  3. `GET /share/tplconfig?surl=1{surl}&fields=sign,timestamp&channel=chunlei&web=1&app_id=250528&clienttype=0`
     —— **surl 必须带 1 前缀、fields 逗号不能编码、UA `netdisk;pan.baidu.com`** → `data.sign/timestamp`；
  4. `POST /api/sharedownload?app_id=250528&channel=chunlei&clienttype=12&sign=&timestamp=&web=1[&bdstoken=]`
     form `encrypt=0&extra={"sekey":urldecode(seckey)}&fid_list=[fs_id]&primaryid=shareid&uk=uk&product=share&type=nolimit`
     → errno 0 时 `data.list[0].dlink`；**匿名 errno 9019 need verify** → `risk_control`。
- 直链下载需要头：`User-Agent: netdisk`、`Cookie`、`Referer: https://pan.baidu.com/`。
- 实测：样本 `pan.baidu.com/s/1mnhIu7tA1ov9qTiFS8AhBw?pwd=e9ms` 列表成功（`/ai跳舞/6.24.zip` 174.52MB）；
  无登录时返回 `login_required`（带登录 Cookie 后走 sharedownload，9019 映射风控提示）。

## 4. 123 云盘（`pan/pan123.rs`）

- 识别：域名 `123pan.com` / `*.123pan.cn` / `123xxx.com`（去 `www.` 后以 `123` 开头的数字系镜像域）；
  key 经 `normalize_share_key`（去 `#`/`?`、取最后 `/` 后段、去 `.html`）。
- 分享源站：key 的 `-` 前部分用 `CODE62` 小端 base62 解码为数字 uid →
  `https://{uid}.share.123pan.cn`（如 `qEyA-dFi3H → 1657379`）；链接本身是数字 `*.share.123pan.cn` 时直接用。
- 列表：`GET {origin}/api/share/get?limit=100&next=0&orderBy=share_id&orderDirection=desc&shareKey=&SharePwd=&ParentFileId={id}&Page=1&event=homeListFile&operateType=1`
  头：`App-Version: 149`、`platform: web`、`Origin: {origin}`、`Referer: {origin}/123pan/{key}[?pwd=]`、
  UA Chrome/149 macOS、`Accept: */*`、可选 `Authorization: Bearer ...`。
  返回 `data.InfoList[]`：`FileId, FileName, Type(0 文件 / 1 目录), Size, S3KeyFlag, Etag, StorageNode`。
- 直链签名（`sign_query`）：`CHAR_MAP="adefghlmyijnopkqrstubcvwsz"`；
  `t = ms/1000` 取 UTC+8 `yyyyMMddHHmm`，每位数字 `0→CHAR_MAP[0]`、`n→CHAR_MAP[n−1]` 得 `g`；
  `y = crc32_decimal(g)`；`material = "{t}|{rand}|{path}|web|149|{y}"`；`final = crc32_decimal(material)`；
  query `?{y}={t}-{rand}-{final}`（rand = 1..10^7 × 1000）。
- 两步取链（`POST`，均带签名与 headers）：
  1. `/api/share/download/traffic/check` body `{"shareKey":key,"fileIds":[FileId]}`；
     `data.isBlocked / isPay / isTrafficExceeded` → blocked / vip_required / blocked；
  2. `/api/v2/share/download/info` body `{"ShareKey","FileID","S3keyFlag","Size","Etag"}`
     → `data.downloadPath` + `data.dispatchList[0].prefix` 拼接。
- 错误：5103/5104（带“提取码”文案时映射提取码错误/需要），5112 / 401 / 文案含“登录/注册/付费” →
  `login_required`（提示网页登录或配置 Authorization）。
- 实测：`www.123865.com/s/qEyA-dFi3H?pwd=L2AX` 列表成功（`setup_CN_2052_12.8.2.21555(新疆大学专版）.exe`
  392,492,432B）；下载返回 5112 → `login_required` 文案。目录分享 `AKYRVv-lZuov` pwd `DTAv` 解码 uid=1811633682 列表成功。

## 5. 迅雷云盘（`pan/xunlei.rs`）

- 识别：`pan.xunlei.com/s/{id}`；`?pwd=`。
- 游客身份：`client_id=Xp6vsxz_7IYVw2BB`、`client_version=8.31.0.9726`、
  `package_name=com.xunlei.downloadprovider`、Android UA 长串、`device_id` 每会话随机 32 hex（存 session.token）。
- captcha：`POST https://xluser-ssl.xunlei.com/v1/shield/captcha/init`
  （头 `content-type: text/plain;charset=UTF-8`、`x-client-id`、`x-device-id`、UA；
  body `{client_id, action, device_id, meta:{package_name, client_version, captcha_sign, timestamp, user_id:"0",...}, redirect_uri}`）。
  `captcha_sign = "1." + 逐盐 md5`：`h = client_id+client_version+package_name+device_id+timestamp_ms`，
  再对 10 条盐依次 `h = md5(h + salt)`。每次调用现取 token（TTL 300s，绑定 action）。
- 分享：`GET https://api-pan.xunlei.com/drive/v1/share?share_id=&pass_code=&limit=50&pass_code_token=&page_token=&scene=NORMAL&order=DEFAULT_ORDER&thumbnail_size=SIZE_MEDIUM`
  （action `get:/drive/v1/share`）→ `share_status`（`OK` / `PASS_CODE_EMPTY` / `SENSITIVE_RESOURCE` …）、
  `files[]`（`id,name,size,kind:drive#folder|drive#file,mime_type,web_content_link,links`）、`pass_code_token`。
- 子目录：`GET /drive/v1/share/detail?share_id=&parent_id=&pass_code_token=&limit=50&keyword=&page_token=&scene=NORMAL&order=MODIFY_TIME_DESC_V2&thumbnail_size=SIZE_MEDIUM`
  （action `get:/drive/v1/share/detail`）。
- 直链：
  - 若条目 `web_content_link` 非空 → 直接返回；
  - 否则必须 `auth.xunlei.authorization`（或 `token`，自动补 `Bearer `）：
    1) 同号：`GET /drive/v1/files/{id}?space=&usage=CONSUME`（action `get:/drive/v1/files`）→
       链接优先级 `links[*].url → web_content_link → medias[].link.url`；
    2) 压缩类（zip/7z/rar）无直链需先 `PATCH /drive/v1/files/{id}` body `{name:"原名.NNN",space:""}` 再取；
    3) 非同号：`POST /drive/v1/settings` `{item:"restore_path",value:parent_id}` → 等 1s →
       `POST /drive/v1/share/restore` `{parent_id,share_id,pass_code_token,ancestor_ids:[],file_ids:[id],specify_parent_id:true}`
       → `params.trace_file_ids` 映射我盘 id → 等 1s → `GET /files/{mapped}`。
- 实测：样本 `pan.xunlei.com/s/VOnLXAa243w69cQDYnaiDNuWA1?pwd=ryuy` 游客列表成功（目录「AI指令合集」）；
  子文件 `ai.zhiling.zip` 无直链 → 未登录返回 `login_required`。

## 6. 蓝奏云（`pan/lanzou.rs`）

- 识别：域名含 `lanzou`、`lanzn.com`、`lanzv` 等；路径首段为文件 id（`b*` 文件夹不支持）；
- 反爬 `acw_sc__v2`：页面返回 <12KB 且含 `arg1='…'` 时为挑战页，按位置表
  `POS[40]` 将 arg1 重排后与 `MASK=3000176000856006061501533003690027800375` 逐字节异或成 40 hex Cookie
  `acw_sc__v2`，带 Cookie 重放（最多 3 次）。
- 流程：
  1. `GET https://{host}/{fid}[?pwd=]`（若页面有密码表单则 POST `pwd=…`）→ `<title>xxx - 蓝奏云</title>`、`fid = 334060287;`、`<iframe src="/fn?…">`；
  2. `GET` iframe 页 → `wp_sign`、`ajaxdata`、`kdns`、`ajaxfiles.php?file={fid}`；
  3. `POST https://{host}/ajaxfiles.php?file={fid}`（form `action=downprocess&websignkey=&signs=&sign=&websign=&kd=&ves=1`；
     头 `Referer: iframe_url`、`Origin`、`X-Requested-With`）→ `{zt:1, dom, url}`；
  4. `GET {dom}/file/{url}`（不跟随重定向、带 acw 处理）→ 302 `Location` 即 CDN 直链。
  `dom` / 目标域可能再触发 acw，同样处理。
- 实测：`wwbdm.lanzoub.com/iiRuo4hv1jeh` → `ProcessBook_3.0.12.3Documentation.pdf` 3,982,142 字节，
  **全流程匿名下载完成并校验大小一致**。

## 7. 蓝奏优享（`pan/ilanzou.rs`）

- 识别：`ilanzou.com` / `ilanzou.cn` 的 `/s/{code}`。
- 匿名 API `https://api.ilanzou.com/unproved/`（头 `Origin/Referer: https://www.ilanzou.com/`）。
- 时间戳参数 `timestamp` 为 `AES/ECB/PKCS5Padding(ms 字符串)` 的 hex，密钥 `lanZouY-disk-app`（16 字节），
  用 `aes` crate 手写 PKCS7 + hex（测试向量：`"1234567890"` → `34ac5a001247886cdc0708c3d6c9fd2e`）。
  用响应 `Date` 头计算 `offset_ms`，遇 `code:-1 系统时间不正确` 自动校时重试一次；`uuid` 每会话生成。
- 列表：
  - 根：`POST recommend/list?devType=6&devModel=Chrome&uuid=&extra=2&timestamp=&shareId=&type=0&offset=1&limit=60[&code=]`
    → `list[0].fileList[]`（目录：`fileType 2, folderId, name`；文件：`fileType 1, fileIds/fileId, fileName, fileSize(KB)`；
    用户 id 取条目或 `list[0].userId`）；
  - 子目录：`POST share/list?devType=6&devModel=Chrome&uuid=&extra=2&timestamp=&shareId=&folderId=&offset=&limit=`
    → `list[]`（最多翻 10 页 × 100）。
- 直链：`GET file/redirect?downloadId=hex(fileId|userId)&enable=1&devType=6&uuid=&timestamp=hex(ms)&auth=hex(fileId|ms)&shareId=`
  （`no_redirect`！）→ 302 `Location` 即 CDN 地址。
- 实测：`www.ilanzou.com/s/gBXxe5X6` 根目录「打包合集」→ 子目录 471 项，取到
  `…蛋卷.txt`，302 跳转 CDN，**下载完成 277,271 字节与 Content-Length 一致**。

---

## 8. GitHub（`github.rs`）

- 目标类型：`Asset`（`/releases/download/tag/file`）、`Release`（`/releases/tag/x`、`/releases/latest`、`/releases`）、
  `Repo`（→ 最新 Release）、`Raw`（`raw.githubusercontent.com`、`/blob/`、`/raw/`）、`Archive`（`/archive/…` → `.zip`）。
- Releases 解析：
  - 优先 `GET https://api.github.com/repos/{o}/{r}/releases/[tags/{tag}|latest]`（`Accept: application/vnd.github+json`）→ `assets[].name/size/browser_download_url`，`source:"api"`；
  - 失败/为空回退：`/releases/latest` 跟随后从 URL 取 tag，`GET /releases/expanded_assets/{tag}` 解析 HTML 中的
    `/releases/download/` 链接（`source:"html"`）。
- 候选镜像：
  - Raw（有路径）：`cdn.jsdelivr.net/gh/{o}/{r}@{ref}/{path}`、`fastly.jsdelivr.net/…` + `github_mirrors` 前缀 + 直连；
  - 其余：`github_mirrors` 逐条把 `{url}` 替换为原始地址 + 直连。
- 选优：`pick()` 对每个候选线程并发 `probe`（Range 0-0，`timeout_ms`）；首个成功后仅再等 200ms 收尾，
  在成功者中取延迟最小；全部失败返回各镜像错误摘要。3.4 测试中 12 条候选里部分域名 DNS 失败会被跳过，
  `gh-proxy.org` 822ms 胜出并成功下载 `ripgrep-16.0.0-x86_64-unknown-linux-musl.tar.gz`（2,230,229B，tar 可解）。

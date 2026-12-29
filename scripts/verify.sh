#!/usr/bin/env bash
# @behavior: verify
# @requires: deploy
# @reads: manifest, device
# @writes: none
# @side-effect: no
# @idempotent: yes
# @timeout: 300
# dev 验证：产物哈希、APK 身份/签名/加固特征/支持开发者页面资源、正式候选、设备侧推送文件哈希。
source "${FRAMEWORK_BOOTSTRAP:?runner 未注入}"
# shellcheck disable=SC1091
source "$FRAMEWORK_PROJECT/lib/common.sh"
ADB="$XD_ADB"

# 设备侧推送文件哈希（deploy 记录的 remote_path）；设备离线或文件缺失直接失败
STATE_FILE="$FW_FRAMEWORK_DIR/deploy-state.json"
REMOTE_PATH="$(PYTHONDONTWRITEBYTECODE=1 python3 -c 'import json,sys; st=json.load(open(sys.argv[1])); print(st.get("remote_path","") if st.get("pushed") else "")' "$STATE_FILE" 2>/dev/null || true)"
REMOTE_SHA=""
if [ -n "$REMOTE_PATH" ]; then
  REMOTE_SHA="$(timeout 40 sh "$ADB" shell "sha256sum '$REMOTE_PATH' 2>/dev/null" 2>/dev/null | tr -d '\r' | awk '{print $1}' | head -1)" || true
fi
export FW_REMOTE_PATH="$REMOTE_PATH" FW_REMOTE_SHA="$REMOTE_SHA"

PYTHONDONTWRITEBYTECODE=1 python3 - "$FW_ROOT" "$FRAMEWORK_VERSION" <<'PY' > "$FW_BUILD/verify.json"
import hashlib, importlib.util, json, os, subprocess, sys, zipfile
from pathlib import Path

root = Path(sys.argv[1]); version = sys.argv[2]

def fail(msg):
    print(json.dumps({"error": msg}, ensure_ascii=False)); sys.exit(0)

def sha_file(p):
    h = hashlib.sha256()
    with open(p, "rb") as f:
        for c in iter(lambda: f.read(1 << 20), b""):
            h.update(c)
    return h.hexdigest()

manifest = json.loads((root / os.environ["XD_MANIFEST"]).read_text(encoding="utf-8"))
if manifest.get("version") != version:
    fail(f"manifest 版本 {manifest.get('version')} != {version}")
for f in manifest["files"]:
    p = root / f["path"]
    if not p.is_file(): fail(f"产物缺失: {f['path']}")
    if sha_file(p) != f["sha256"]: fail(f"产物哈希不符: {f['path']}")
    if p.stat().st_size != f["size"]: fail(f"产物大小不符: {f['path']}")

apk = root / os.environ["XD_APK"]
spec = importlib.util.spec_from_file_location("xd_adapter", root / os.environ["XD_VERSION_ADAPTER"])
amod = importlib.util.module_from_spec(spec); spec.loader.exec_module(amod)
adapter = amod.Adapter()
if not adapter.validate(version): fail(f"版本号不符合适配器规则: {version}")
want_code = adapter.version_code(version)

bt = Path(os.environ["XD_ANDROID_BT"])
p = subprocess.run([str(bt / "aapt2"), "dump", "badging", str(apk)], capture_output=True, text=True, timeout=60)
if p.returncode != 0: fail("aapt2 dump badging 失败")
badge = p.stdout
if f"package: name='{os.environ['XD_PACKAGE']}'" not in badge: fail("APK 包名不符")
if f"versionCode='{want_code}'" not in badge: fail(f"APK versionCode 不符（期望 {want_code}）")
if f"versionName='{version}'" not in badge: fail(f"APK versionName 不符（期望 {version}）")
if "minSdkVersion:'26'" not in badge: fail("APK minSdk 不符（期望 26）")
p = subprocess.run([os.environ["XD_JAVA"], "-jar", str(bt / "lib/apksigner.jar"), "verify", str(apk)],
                   capture_output=True, text=True, timeout=90)
if p.returncode != 0: fail("APK 签名校验失败: " + (p.stderr or p.stdout)[-200:])

web_qr_sha = sha_file(root / "webui/assets/support-wechat.jpg")

def check_guarded(apk_path, label):
    """加固产物特征 + 功能资源（支持开发者页面与二维码）都在。"""
    with zipfile.ZipFile(apk_path) as z:
        names = set(z.namelist())
        for req in os.environ["XD_APK_REQUIRED"].split():
            if req not in names: fail(f"{label} 缺少 {req}")
        # apkshield 加固标记：加密负载 + 壳 so；Rust 核心按 keep-so 原位保留
        for mark in ("assets/pf/c", "assets/pf/d0", "lib/arm64-v8a/libpf.so"):
            if mark not in names: fail(f"{label} 未加固（缺少 {mark}）")
        if z.read("assets/pf/c")[:4] != b"ASV3": fail(f"{label} 加固负载头异常")
        # 支持开发者页面资源：index.html 有入口与页面，app.js 有首次成功下载弹窗逻辑，二维码与源文件逐字节一致
        html = z.read("assets/web/index.html").decode("utf-8", "ignore")
        js = z.read("assets/web/js/app.js").decode("utf-8", "ignore")
        for token in ('id="page-support"', 'id="supportEntry"', 'assets/support-wechat.jpg'):
            if token not in html: fail(f"{label} WebUI 缺少支持开发者页面标记: {token}")
        for token in ("maybeShowSupportPrompt", "xd_support_prompt_dismissed", "不再显示", "下载完成"):
            if token not in js: fail(f"{label} WebUI 缺少首次下载支持弹窗逻辑: {token}")
        if hashlib.sha256(z.read("assets/web/assets/support-wechat.jpg")).hexdigest() != web_qr_sha:
            fail(f"{label} 内嵌收款码与 webui/assets/support-wechat.jpg 不一致")
        # 应用更新：内置 GitHub 索引资源 + 打开自动检查/更新横幅/立即更新/安装引导
        for token in ('id="updateBanner"', 'id="btnUpdateNow"', 'id="btnUpdateLater"', 'id="updateStatus"', 'id="btnCheckUpdate"'):
            if token not in html: fail(f"{label} WebUI 缺少更新界面标记: {token}")
        for token in ("update.check", "update.download", "立即更新", "稍后", "更新已下载", "立即安装"):
            if token not in js: fail(f"{label} WebUI 缺少应用更新逻辑: {token}")
        idx = json.loads(z.read("assets/update-index.json").decode("utf-8"))
        if idx.get("owner") != "Analytical-CN" or idx.get("repo") != "XDowloader" or not str(idx.get("index_url", "")).endswith("/releases/latest/download/update.json"):
            fail(f"{label} 内置 GitHub 更新索引内容不符: {idx.get('owner')}/{idx.get('repo')}")
        if idx.get("index_url") != json.loads((root / "src/assets/update-index.json").read_text(encoding="utf-8")).get("index_url"):
            fail(f"{label} 内置 GitHub 更新索引与 src/assets/update-index.json 不一致")
        # 核心二进制应内嵌更新索引（include_str!）
        so_core = z.read("lib/arm64-v8a/libxd-core.so")
        if b"releases/latest/download/update.json" not in so_core:
            fail(f"{label} Rust 核心未内嵌更新索引")

check_guarded(apk, "dev APK")

# 正式版候选（release 链唯一提升对象）：记录、身份、签名、必需条目、加固、支持页面全部随 dev 验证。
rel_apk = root / os.environ["XD_APK_RELEASE"]
cand_p = root / os.environ["XD_RELEASE_CANDIDATE"]
if not cand_p.is_file():
    fail("缺少正式版候选记录 build/release-candidate.json（build-release 未执行）")
cand = json.loads(cand_p.read_text(encoding="utf-8"))
base = os.environ.get("FRAMEWORK_BASELINE", "")
if cand.get("baseline") != base or cand.get("version") != adapter.bump(base):
    fail(f"正式版候选记录与当前基线不符: {cand.get('version')} / {cand.get('baseline')}，期望基线 {base}")
if cand.get("dev_version") != version:
    fail(f"正式版候选来源 dev 版本 {cand.get('dev_version')} != {version}")
if not rel_apk.is_file() or cand.get("sha256") != sha_file(rel_apk):
    fail("正式版候选 APK 缺失或哈希与候选记录不符")
check_guarded(rel_apk, "正式版候选")
cp = subprocess.run([sys.executable, str(root / "tools/verify-release-apk.py"), str(rel_apk), cand["version"]],
                    capture_output=True, text=True, timeout=180, env=os.environ)
try:
    co = json.loads(cp.stdout.strip().splitlines()[-1])
except Exception:
    fail("正式版候选校验器输出异常: " + (cp.stdout + cp.stderr)[-200:])
if co.get("error"):
    fail("正式版候选校验失败: " + co["error"])
if co.get("sha256") != cand.get("sha256"):
    fail("正式版候选哈希复算不一致")

# 设备侧推送文件：hash 与本地 dev 包一致
remote_path = os.environ.get("FW_REMOTE_PATH", "")
remote_sha = os.environ.get("FW_REMOTE_SHA", "")
if not remote_path:
    fail("缺少设备部署记录（deploy 未成功推送）")
if not remote_sha:
    fail(f"无法读取设备侧文件哈希（设备离线或文件不存在）: {remote_path}")
if remote_sha != sha_file(apk):
    fail(f"设备侧推送 APK 哈希不一致: {remote_sha}")

print(json.dumps({"verified": True, "version": version, "version_code": want_code,
                  "obfuscated": True, "support_page": True,
                  "device_file": remote_path, "release_version": cand["version"]}, ensure_ascii=False))
PY
OUT="$(cat "$FW_BUILD/verify.json")"
if echo "$OUT" | grep -q '"error"'; then emit "$OUT"; exit 10; fi
emit "$OUT"

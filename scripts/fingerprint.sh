#!/usr/bin/env bash
# @behavior: fingerprint
# @requires: resolve-version
# @reads: none
# @writes: fingerprints
# @side-effect: no
# @idempotent: yes
# 计算指纹（rust 核心 / webui / android 外壳），与上次完成记录比对，产出需重编组件清单。
source "${FRAMEWORK_BOOTSTRAP:?runner 未注入}"
# shellcheck disable=SC1091
source "$FRAMEWORK_PROJECT/lib/common.sh"
mkdir -p "$FW_BUILD"
TOOLCHAIN_VER=$(sh -c ". \"$XD_DEVKIT/env/rust.env\" >/dev/null 2>&1; rustc --version 2>/dev/null" || true)
[ -n "$TOOLCHAIN_VER" ] || TOOLCHAIN_VER="rustc-unknown"
PYTHONDONTWRITEBYTECODE=1 python3 - "$FW_ROOT" "$FRAMEWORK_VERSION" "$TOOLCHAIN_VER" <<'PY' > "$FW_BUILD/fingerprint.current.json"
import hashlib, json, os, sys
from pathlib import Path

root = Path(sys.argv[1]); version = sys.argv[2]; toolchain = sys.argv[3]
apk_dir = os.environ["XD_APK_DIR"]

def sha_file(p):
    h = hashlib.sha256()
    with open(p, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()

def collect(base, skip=()):
    base_p = root / base
    items = []
    if not base_p.exists():
        return items
    if base_p.is_file():
        return [base]
    for dirpath, dirnames, filenames in os.walk(base_p):
        dirnames[:] = sorted(d for d in dirnames if d not in ("__pycache__", ".git"))
        for fn in sorted(filenames):
            rel = (Path(dirpath) / fn).relative_to(root).as_posix()
            if rel not in skip:
                items.append(rel)
    return items

def comp_hash(files, extra=""):
    h = hashlib.sha256()
    for rel in sorted(set(files)):
        full = root / rel
        if not full.is_file():
            continue
        h.update(rel.encode()); h.update(b"\0"); h.update(sha_file(full).encode()); h.update(b"\0")
    h.update(extra.encode())
    return h.hexdigest()

rust_files = []
for b in os.environ["XD_FP_RUST_PATHS"].split():
    rust_files += collect(b)
web_files = []
for b in os.environ.get("XD_FP_WEB_PATHS", "webui").split():
    web_files += collect(b)
apk_files = []
for b in os.environ["XD_FP_APK_PATHS"].split():
    apk_files += collect(f"{apk_dir}/{b}")
fps = {
    "rust": comp_hash(rust_files, toolchain),
    "web": comp_hash(web_files),
    "apk": comp_hash(apk_files, version),
}
old = {}
done = root / "build" / "fingerprint.done.json"
if done.is_file():
    try:
        old = json.loads(done.read_text(encoding="utf-8"))
    except Exception:
        old = {}
changed = []
if old.get("rust") != fps["rust"] or not (root / os.environ["XD_APK_OUT_REL"] / os.environ["XD_RUST_LIB"]).is_file():
    changed.append("rust")
if old.get("web") != fps["web"]:
    changed.append("web")
if old.get("apk") != fps["apk"] or not (root / os.environ["XD_APK"]).is_file():
    changed.append("apk")
# 版本号变化时核心需按新版本重编（build 步骤写 build/core-version 记录上次编译版本）
cv = root / "build" / "core-version"
cur_ver = cv.read_text(encoding="utf-8").strip() if cv.is_file() else ""
if cur_ver != version and "rust" not in changed:
    changed.append("rust")
print(json.dumps({"version": version, "fingerprints": fps, "changed": changed}, ensure_ascii=False))
PY
emit "$(cat "$FW_BUILD/fingerprint.current.json")"

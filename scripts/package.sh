#!/usr/bin/env bash
# @behavior: package
# @requires: build-release
# @reads: artifacts
# @writes: manifest
# @side-effect: no
# @idempotent: yes
# 汇总产物：dist/SHA256SUMS（dev）+ dist/SHA256SUMS-release（正式候选）+ build/manifest.json，
# 输出 artifacts（相对工程根路径→sha256）。正式候选与候选记录一并纳入清单，
# 使其哈希被 dev 验证记录锁定、release 只能提升这份字节。
source "${FRAMEWORK_BOOTSTRAP:?runner 未注入}"
# shellcheck disable=SC1091
source "$FRAMEWORK_PROJECT/lib/common.sh"
mkdir -p "$FW_BUILD"
OUT="$(PYTHONDONTWRITEBYTECODE=1 python3 - "$FW_ROOT" "$FRAMEWORK_VERSION" "$FRAMEWORK_CHANNEL" "$FRAMEWORK_BASELINE" <<'PY'
import hashlib, json, os, sys
from pathlib import Path
root = Path(sys.argv[1]); version, channel, baseline = sys.argv[2:5]
apk = os.environ["XD_APK"]
rel_apk = os.environ["XD_APK_RELEASE"]
candidate = os.environ["XD_RELEASE_CANDIDATE"]

def sha(p):
    h = hashlib.sha256()
    with open(p, "rb") as f:
        for c in iter(lambda: f.read(1 << 20), b""):
            h.update(c)
    return h.hexdigest()

def write_sums(rel, lines):
    p = root / rel
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_text("".join(f"{h}  {name}\n" for h, name in lines), encoding="utf-8")
    return p

arts = {}
for rel, label in ((apk, "dev APK"), (rel_apk, "正式版候选 APK"), (candidate, "正式版候选记录")):
    full = root / rel
    if not full.is_file():
        print(json.dumps({"error": f"缺少产物: {rel}（{label}）"}, ensure_ascii=False)); sys.exit(0)
    arts[rel] = sha(full)

# dev 校验和：只列 dev 包（dev 包不对外发布）
sums_rel = os.environ["XD_SHA256SUMS"]
sums_path = write_sums(sums_rel, [(arts[apk], Path(apk).name)])
arts[sums_rel] = sha(sums_path)

# 发布校验和：只列正式候选，文件名用正式版本身份（XDowloader-<release>.apk）
rel_sums_rel = os.environ["XD_RELEASE_SHA256SUMS"]
cand = json.loads((root / candidate).read_text(encoding="utf-8"))
apk_name = f"{os.environ.get('XD_GH_ASSET_APK_PREFIX', 'XDowloader-')}{cand.get('version', version)}.apk"
rel_sums_path = write_sums(rel_sums_rel, [(arts[rel_apk], apk_name)])
arts[rel_sums_rel] = sha(rel_sums_path)

manifest = {
    "version": version, "channel": channel, "baseline": baseline,
    "files": [{"path": k, "sha256": v, "size": (root / k).stat().st_size} for k, v in arts.items()],
}
(root / os.environ["XD_MANIFEST"]).write_text(
    json.dumps(manifest, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
print(json.dumps({"ok": True, "artifacts": arts, "manifest": os.environ["XD_MANIFEST"]}, ensure_ascii=False))
PY
)"
if echo "$OUT" | grep -q '"error"'; then emit "$OUT"; exit 10; fi
emit "$OUT"

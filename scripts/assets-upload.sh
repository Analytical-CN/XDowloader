#!/usr/bin/env bash
# @behavior: assets-upload
# @requires: release-upsert
# @reads: draft
# @writes: assets
# @side-effect: yes
# @rollback: rollback-assets-upload
# @idempotent: yes
# 上传（复制）验证过的产物到草稿资产目录；内部按资产并行，逐个校验哈希。
source "${FRAMEWORK_BOOTSTRAP:?runner 未注入}"
# shellcheck disable=SC1091
source "$FRAMEWORK_PROJECT/lib/common.sh"
OUT="$(PYTHONDONTWRITEBYTECODE=1 python3 - "$FW_ROOT" "$FRAMEWORK_VERSION" <<'PY'
import concurrent.futures, hashlib, json, os, shutil, sys
from pathlib import Path
root = Path(sys.argv[1]); version = sys.argv[2]
pub = root / os.environ["XD_RELEASE_PUBLISH_DIR"]
draft = pub / "drafts" / version
rel = draft / "release.json"
if not rel.is_file():
    print(json.dumps({"error": f"缺少草稿: {rel}"}, ensure_ascii=False)); sys.exit(0)
rec = json.loads(rel.read_text(encoding="utf-8"))
arts = rec.get("artifacts") or {}
if not arts:
    print(json.dumps({"error": "草稿缺少产物清单"}, ensure_ascii=False)); sys.exit(0)
names = rec.get("asset_names") or {}
if len({names.get(k, Path(k).name) for k in arts}) != len(arts):
    print(json.dumps({"error": "草稿资产目标名重复"}, ensure_ascii=False)); sys.exit(0)
assets_dir = draft / "assets"
assets_dir.mkdir(parents=True, exist_ok=True)

def upload(item):
    relpath, want = item
    src = root / relpath
    if not src.is_file():
        return relpath, f"产物缺失: {relpath}"
    dst = assets_dir / names.get(relpath, Path(relpath).name)
    shutil.copy2(src, dst)
    h = hashlib.sha256()
    with open(dst, "rb") as f:
        for c in iter(lambda: f.read(1 << 20), b""):
            h.update(c)
    if h.hexdigest() != want:
        return relpath, f"上传后哈希不符: {relpath}"
    return relpath, None

uploaded, errors = [], []
with concurrent.futures.ThreadPoolExecutor(max_workers=max(1, len(arts))) as ex:
    for relpath, err in ex.map(upload, list(arts.items())):
        if err:
            errors.append(err)
        else:
            uploaded.append(relpath)
if errors:
    print(json.dumps({"error": "; ".join(errors)}, ensure_ascii=False)); sys.exit(0)
print(json.dumps({"assets": uploaded, "count": len(uploaded), "draft": str(draft.relative_to(root))}, ensure_ascii=False))
PY
)"
if echo "$OUT" | grep -q '"error"'; then emit "$OUT"; exit 30; fi
emit "$OUT"

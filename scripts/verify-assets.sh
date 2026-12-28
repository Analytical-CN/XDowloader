#!/usr/bin/env bash
# @behavior: verify-assets
# @requires: assets-upload
# @reads: assets
# @writes: none
# @side-effect: no
# @idempotent: yes
# 资产校验：草稿内每个资产存在、非空、sha256 与 dev 验证记录一致，全部通过才可 publish。
source "${FRAMEWORK_BOOTSTRAP:?runner 未注入}"
# shellcheck disable=SC1091
source "$FRAMEWORK_PROJECT/lib/common.sh"
OUT="$(PYTHONDONTWRITEBYTECODE=1 python3 - "$FW_ROOT" "$FRAMEWORK_VERSION" <<'PY'
import hashlib, json, os, sys
from pathlib import Path
root = Path(sys.argv[1]); version = sys.argv[2]
pub = root / os.environ["XD_RELEASE_PUBLISH_DIR"]
draft = pub / "drafts" / version
rel = draft / "release.json"
if not rel.is_file():
    print(json.dumps({"error": "缺少发布草稿"}, ensure_ascii=False)); sys.exit(0)
rel_text = json.loads(rel.read_text(encoding="utf-8"))
arts = rel_text.get("artifacts") or {}
if not arts:
    print(json.dumps({"error": "草稿无产物清单"}, ensure_ascii=False)); sys.exit(0)
names = rel_text.get("asset_names") or {}
for relpath, want in arts.items():
    name = names.get(relpath, Path(relpath).name)
    p = draft / "assets" / name
    if not p.is_file():
        print(json.dumps({"error": f"草稿缺少资产: {name}"}, ensure_ascii=False)); sys.exit(0)
    if p.stat().st_size == 0:
        print(json.dumps({"error": f"资产为空: {name}"}, ensure_ascii=False)); sys.exit(0)
    h = hashlib.sha256()
    with open(p, "rb") as f:
        for c in iter(lambda: f.read(1 << 20), b""):
            h.update(c)
    if h.hexdigest() != want:
        print(json.dumps({"error": f"资产哈希不符: {name}"}, ensure_ascii=False)); sys.exit(0)
print(json.dumps({"assets": "ok", "count": len(arts)}, ensure_ascii=False))
PY
)"
if echo "$OUT" | grep -q '"error"'; then emit "$OUT"; exit 10; fi
emit "$OUT"

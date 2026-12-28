#!/usr/bin/env bash
# @behavior: rollback-publish
# @reads: published
# @writes: none
# @side-effect: no
# @idempotent: yes
# 下架半成品发布页：移除 releases/<version>（及临时目录）、从 index.json 摘除，
# 并删除交付层副本 交付/XDowloader/XDowloader-<version>.apk。
source "${FRAMEWORK_BOOTSTRAP:?runner 未注入}"
# shellcheck disable=SC1091
source "$FRAMEWORK_PROJECT/lib/common.sh"
PYTHONDONTWRITEBYTECODE=1 python3 - "$FW_ROOT" "$FRAMEWORK_VERSION" "$XD_DELIVER_DIR" <<'PY' >&2
import json, os, shutil, sys
from pathlib import Path
root = Path(sys.argv[1]); version = sys.argv[2]; deliver_rel = sys.argv[3]
pub = root / os.environ["XD_RELEASE_PUBLISH_DIR"]
for p in (pub / "releases" / version, pub / "releases" / (".tmp-" + version)):
    if p.exists():
        shutil.rmtree(p, ignore_errors=True)
idx_path = pub / "index.json"
if idx_path.is_file():
    try:
        idx = json.loads(idx_path.read_text(encoding="utf-8"))
        rels = [r for r in idx.get("releases", []) if r.get("version") != version]
        idx["releases"] = rels
        idx["latest"] = rels[-1]["version"] if rels else None
        idx_path.write_text(json.dumps(idx, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    except Exception:
        pass
dst = (root / deliver_rel).resolve() / f"XDowloader-{version}.apk"
if dst.is_file():
    dst.unlink()
PY
emit '{"rolled":"publish"}'

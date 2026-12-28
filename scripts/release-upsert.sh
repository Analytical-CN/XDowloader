#!/usr/bin/env bash
# @behavior: release-upsert
# @requires: git-sync
# @reads: repository, verified-record
# @writes: draft
# @side-effect: yes
# @rollback: rollback-release-upsert
# @idempotent: yes
# 创建发布草稿（本地发布目录 drafts/<version>/release.json），资产校验通过前不公开。
source "${FRAMEWORK_BOOTSTRAP:?runner 未注入}"
# shellcheck disable=SC1091
source "$FRAMEWORK_PROJECT/lib/common.sh"
OUT="$(PYTHONDONTWRITEBYTECODE=1 python3 - "$FW_ROOT" "$FRAMEWORK_VERSION" "$FRAMEWORK_BASELINE" <<'PY'
import json, os, subprocess, sys, time
from pathlib import Path
root = Path(sys.argv[1]); version, baseline = sys.argv[2], sys.argv[3]
def bad(m):
    print(json.dumps({"error": m}, ensure_ascii=False)); sys.exit(0)

rec = json.loads(os.environ.get("FRAMEWORK_VERIFIED") or "{}")
all_arts = rec.get("artifacts") or {}
if not all_arts:
    bad("缺少 dev 验证产物记录")
# 发布资产只取正式版候选与其发布校验和（dev 包与候选记录仅留作溯源，不进入发布目录）。
rel_apk = os.environ["XD_APK_RELEASE"]
rel_sums = os.environ["XD_RELEASE_SHA256SUMS"]
arts = {}
for k in (rel_apk, rel_sums):
    if not all_arts.get(k):
        bad(f"验证记录缺少正式版发布资产: {k}")
    arts[k] = all_arts[k]
asset_names = {rel_apk: os.environ["XD_RELEASE_ASSET_APK"],
               rel_sums: os.environ["XD_RELEASE_ASSET_SUMS"]}
try:
    head = subprocess.run(["git", "-C", str(root), "rev-parse", "HEAD"], capture_output=True,
                          text=True, timeout=60, check=True).stdout.strip()
except Exception as e:
    bad(f"无法获取 HEAD: {e}")
pub = root / os.environ["XD_RELEASE_PUBLISH_DIR"]
draft = pub / "drafts" / version
draft.mkdir(parents=True, exist_ok=True)
payload = {
    "version": version, "baseline": baseline, "commit": head,
    "dev_version": rec.get("version"), "artifacts": arts, "asset_names": asset_names,
    "dev_artifacts": all_arts,
    "status": "draft", "created_at": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
}
(draft / "release.json").write_text(json.dumps(payload, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
print(json.dumps({"target": "local-publish", "draft": str((draft / "release.json").relative_to(root))}, ensure_ascii=False))
PY
)"
if echo "$OUT" | grep -q '"error"'; then echo "$OUT"; exit 10; fi
emit "$OUT"

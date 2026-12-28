#!/usr/bin/env bash
# @behavior: publish
# @requires: verify-assets
# @reads: assets, draft
# @writes: published
# @side-effect: yes
# @rollback: rollback-publish
# @idempotent: yes
# 公开发布（本地发布目录 releases/<version>/ + index.json）；并把正式 APK 复制到
# 工作空间交付层 交付/XDowloader/XDowloader-<version>.apk（R3）。成功后链条即成功、不可逆。
source "${FRAMEWORK_BOOTSTRAP:?runner 未注入}"
# shellcheck disable=SC1091
source "$FRAMEWORK_PROJECT/lib/common.sh"
OUT="$(PYTHONDONTWRITEBYTECODE=1 python3 - "$FW_ROOT" "$FRAMEWORK_VERSION" "$XD_DELIVER_DIR" "$XD_RELEASE_ASSET_APK" <<'PY'
import hashlib, json, os, shutil, sys, time
from pathlib import Path
root = Path(sys.argv[1]); version = sys.argv[2]; deliver_rel = sys.argv[3]; apk_name = sys.argv[4]
pub = root / os.environ["XD_RELEASE_PUBLISH_DIR"]
draft = pub / "drafts" / version
rel = draft / "release.json"
if not rel.is_file():
    print(json.dumps({"error": "缺少发布草稿"}, ensure_ascii=False)); sys.exit(0)
rec = json.loads(rel.read_text(encoding="utf-8"))
final = pub / "releases" / version
(final.parent).mkdir(parents=True, exist_ok=True)
tmp = pub / "releases" / (".tmp-" + version)
if tmp.exists():
    shutil.rmtree(tmp)
shutil.copytree(draft, tmp)
rec2 = json.loads((tmp / "release.json").read_text(encoding="utf-8"))
rec2["status"] = "published"
rec2["published_at"] = time.strftime("%Y-%m-%dT%H:%M:%S%z")
(tmp / "release.json").write_text(json.dumps(rec2, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
if final.exists():
    shutil.rmtree(final)
tmp.rename(final)
shutil.rmtree(draft, ignore_errors=True)
idx_path = pub / "index.json"
try:
    idx = json.loads(idx_path.read_text(encoding="utf-8"))
except Exception:
    idx = {"releases": []}
releases = [r for r in idx.get("releases", []) if r.get("version") != version]
releases.append({"version": version, "baseline": rec.get("baseline"), "commit": rec.get("commit"),
                 "published_at": rec2["published_at"], "path": str(final.relative_to(root))})
idx["releases"] = releases
idx["latest"] = version
idx_path.write_text(json.dumps(idx, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")

# 交付层副本（工作空间规则 R3：成品只放 交付/<项目短名>/，文件名带版本）
deliver_dir = (root / deliver_rel).resolve()
deliver_dir.mkdir(parents=True, exist_ok=True)
src_apk = final / "assets" / apk_name
dst_apk = deliver_dir / f"XDowloader-{version}.apk"
def sha_file(p):
    h = hashlib.sha256()
    with open(p, "rb") as f:
        for c in iter(lambda: f.read(1 << 20), b""):
            h.update(c)
    return h.hexdigest()
shutil.copy2(src_apk, dst_apk)
want = rec.get("artifacts", {}).get(os.environ["XD_APK_RELEASE"])
if want and sha_file(dst_apk) != want:
    dst_apk.unlink(missing_ok=True)
    print(json.dumps({"error": "交付层 APK 哈希与发布资产不一致"}, ensure_ascii=False)); sys.exit(0)

fw = root / ".framework"
fw.mkdir(exist_ok=True)
(fw / ".last-publish-target.json").write_text(
    json.dumps({"version": version, "path": str(final.relative_to(root)),
                "deliver": str(dst_apk)}, ensure_ascii=False) + "\n", encoding="utf-8")
print(json.dumps({"target": "local-publish", "version": version, "published": True,
                  "path": str(final.relative_to(root)),
                  "deliver": f"{apk_name.replace('.apk', '')}-{version}.apk", "sha256": sha_file(dst_apk)},
                 ensure_ascii=False))
PY
)"
if echo "$OUT" | grep -q '"error"'; then emit "$OUT"; exit 30; fi
emit "$OUT"

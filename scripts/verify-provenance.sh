#!/usr/bin/env bash
# @behavior: verify-provenance
# @requires: verify-authorization
# @reads: verified-record, authorization
# @writes: none
# @side-effect: no
# @idempotent: yes
# release 溯源（§2）：校验 dev 验证记录、产物哈希一致、HEAD 等于验证 commit（全哈希），
# 只允许提升 dev 链随验证产出的「正式版本身份」候选。
source "${FRAMEWORK_BOOTSTRAP:?runner 未注入}"
# shellcheck disable=SC1091
source "$FRAMEWORK_PROJECT/lib/common.sh"
OUT="$(PYTHONDONTWRITEBYTECODE=1 python3 - "$FW_ROOT" "$FRAMEWORK_BASELINE" "$FRAMEWORK_VERSION" <<'PY'
import hashlib, json, os, subprocess, sys
from pathlib import Path
root = Path(sys.argv[1]); baseline, version = sys.argv[2], sys.argv[3]

def bad(m):
    print(json.dumps({"error": m}, ensure_ascii=False)); sys.exit(0)

def sha_file(p):
    h = hashlib.sha256()
    with open(p, "rb") as f:
        for c in iter(lambda: f.read(1 << 20), b""):
            h.update(c)
    return h.hexdigest()

raw = (os.environ.get("FRAMEWORK_VERIFIED") or "").strip()
if not raw:
    bad("无 dev 验证记录，拒绝发布")
try:
    rec = json.loads(raw)
except Exception as e:
    bad(f"验证记录解析失败: {e}")
if rec.get("baseline") != baseline:
    bad(f"验证记录基线 {rec.get('baseline')} != 当前基线 {baseline}")
if rec.get("released"):
    bad("该验证记录已发布过，拒绝重复发布")
arts = rec.get("artifacts") or {}
if not isinstance(arts, dict) or not arts:
    bad("验证记录缺少产物清单，拒绝发布")
for k, want in arts.items():
    p = Path(k)
    if p.is_absolute() or ".." in p.parts:
        bad(f"验证记录产物路径非法: {k}")
    full = root / p
    if not full.is_file():
        bad(f"产物缺失: {k}")
    if sha_file(full) != want:
        bad(f"产物哈希与 dev 验证记录不一致: {k}")
try:
    head = subprocess.run(["git", "-C", str(root), "rev-parse", "HEAD"], capture_output=True,
                          text=True, timeout=60, check=True).stdout.strip()
except Exception as e:
    bad(f"无法获取 HEAD: {e}")
if head != rec.get("commit"):
    bad(f"HEAD {head} 与验证记录 commit {rec.get('commit')} 不一致，拒绝发布")

rel_apk_rel = os.environ["XD_APK_RELEASE"]
rel_sums_rel = os.environ["XD_RELEASE_SHA256SUMS"]
if rel_apk_rel not in arts or rel_sums_rel not in arts:
    bad("验证记录缺少正式版候选产物（先跑含 build-release 的 dev 链，禁止发布 dev 包字节）")
cand_p = root / os.environ["XD_RELEASE_CANDIDATE"]
if not cand_p.is_file():
    bad("缺少正式版候选记录 build/release-candidate.json，拒绝发布")
try:
    cand = json.loads(cand_p.read_text(encoding="utf-8"))
except Exception as e:
    bad(f"正式版候选记录不可解析: {e}")
if cand.get("version") != version:
    bad(f"发布版本 {version} 与 dev 阶段构建的正式候选 {cand.get('version')} 不一致")
if cand.get("baseline") != baseline:
    bad(f"正式版候选基线 {cand.get('baseline')} != 当前基线 {baseline}")
if cand.get("dev_version") != rec.get("version"):
    bad(f"正式版候选来源 dev 版本 {cand.get('dev_version')} != 验证记录 {rec.get('version')}")
if cand.get("sha256") != arts.get(rel_apk_rel):
    bad("正式版候选记录哈希与验证记录不一致")
rel_apk = root / rel_apk_rel
sums_p = root / rel_sums_rel
apk_name = f"{os.environ.get('XD_GH_ASSET_APK_PREFIX', 'XDowloader-')}{version}.apk"
want_line = f"{arts.get(rel_apk_rel)}  {apk_name}"
try:
    lines = [x.strip() for x in sums_p.read_text(encoding="utf-8").splitlines() if x.strip()]
except Exception as e:
    bad(f"发布校验和不可读: {e}")
if lines != [want_line]:
    bad("发布校验和内容与正式版候选不一致")

# 身份/签名/必需条目复核（与 dev 链 build-release 同一校验器）
cp = subprocess.run([sys.executable, str(root / "tools/verify-release-apk.py"), str(rel_apk), version],
                    capture_output=True, text=True, timeout=180, env=os.environ)
try:
    co = json.loads(cp.stdout.strip().splitlines()[-1])
except Exception:
    bad("正式版候选校验器输出异常: " + (cp.stdout + cp.stderr)[-200:])
if co.get("error"):
    bad("正式版候选身份校验失败: " + co["error"])
if co.get("sha256") != cand.get("sha256"):
    bad("正式版候选哈希复算不一致")
print(json.dumps({"provenance": "ok", "dev_version": rec.get("version"), "commit": head,
                  "release_version": version, "apk_version_name": version,
                  "release_apk": rel_apk_rel, "release_sha256": co.get("sha256"),
                  "artifacts_count": len(arts)}, ensure_ascii=False))
PY
)"
if echo "$OUT" | grep -q '"error"'; then emit "$OUT"; exit 10; fi
emit "$OUT"

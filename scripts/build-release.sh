#!/usr/bin/env bash
# @behavior: build-release
# @requires: obfuscate
# @reads: none
# @writes: artifacts
# @side-effect: no
# @idempotent: yes
# @timeout: 1200
# 用同一源码、同一工具链与同一加固策略，按「正式版本身份」重打包并加固出发布候选 APK。
#
# 发版规范要求 release 链只提升 dev 验证过的产物、不重新构建；dev 包 versionName 带 -devN，
# 直接提升会让正式发布 APK 内部仍是 dev 版本。因此 dev 链在构建/加固 dev 包之后，额外产出
# 正式版本身份的候选（dist/XDowloader-release.apk），随 dev 链一起验证并写入验证记录；
# release 链只提升这份候选（见 scripts/verify-provenance.sh / release-upsert.sh）。
source "${FRAMEWORK_BOOTSTRAP:?runner 未注入}"
# shellcheck disable=SC1091
source "$FRAMEWORK_PROJECT/lib/common.sh"
# shellcheck disable=SC1091
source "$FW_ROOT/lib/obfuscate.sh"

APK="$FW_ROOT/$XD_APK"
REL_OUT="$FW_ROOT/$XD_APK_RELEASE"
[ -f "$APK" ] || { emit '{"error":"缺少 dev APK 产物（build/obfuscate 未完成）"}'; exit 10; }

# 正式版本号 = 适配器对当前稳定基线的 bump（与 release 链 next("release") 同号，纯函数不写状态）。
REL="$(PYTHONDONTWRITEBYTECODE=1 python3 - "$ADAPTER_PY" "$FRAMEWORK_BASELINE" <<'PY'
import importlib.util, sys
spec = importlib.util.spec_from_file_location("xd_version_adapter", sys.argv[1])
mod = importlib.util.module_from_spec(spec); spec.loader.exec_module(mod)
ad = mod.Adapter()
base = sys.argv[2]
v = ad.bump(base)
r = ad.resolve(v)
if not r or r["channel"] != "release" or r["baseline"] != base:
    raise SystemExit(f"适配器 bump 结果不是当前基线的正式版本: {v}")
print(v)
PY
)" || { emit '{"error":"正式版本号计算失败（适配器 bump）"}'; exit 20; }
REL_CODE="$(fw_version_code "$REL")" || { emit '{"error":"正式版 versionCode 计算失败"}'; exit 20; }

log "build-release: 构建正式版候选 version=$REL code=$REL_CODE（候选版本，源码与 dev=$FRAMEWORK_VERSION 相同）"
# 核心按正式版号重编，保证 sys.info/--version 与 APK versionName 一致。
if ! XD_VERSION_NAME="$REL" bash "$FW_ROOT/scripts/build-core.sh" android >&2; then
  emit '{"error":"正式版候选 Rust 核心编译失败"}'; exit 20
fi
printf '%s\n' "$REL" > "$FW_BUILD/core-version"
if ! XD_VERSION_NAME="$REL" XD_VERSION_CODE="$REL_CODE" XD_APK_OUT="$XD_APK_RELEASE" \
     bash "$FW_ROOT/$XD_APK_DIR/build.sh" --no-core >&2; then
  emit '{"error":"正式版候选 APK 构建失败"}'; exit 20
fi
[ -f "$REL_OUT" ] || { emit '{"error":"正式版候选 APK 未产出"}'; exit 20; }

PLAIN="$FW_BUILD/release-plain.apk"
TMP="$REL_OUT.obf.tmp"
mkdir -p "$FW_BUILD"
cp -f "$REL_OUT" "$PLAIN"
rm -f "$TMP"
if ! apkshield_protect "$PLAIN" "$TMP" >&2; then
  rm -f "$TMP"
  emit '{"error":"正式版候选加固失败（详见 .framework/chain.log）"}'
  exit 20
fi
[ -f "$TMP" ] || { emit '{"error":"apkshield 未产出正式版候选"}'; exit 20; }
mv -f "$TMP" "$REL_OUT"

# 身份/签名/必需条目校验（与 dev verify 同一实现）
CHECK="$(PYTHONDONTWRITEBYTECODE=1 python3 "$FW_ROOT/tools/verify-release-apk.py" "$REL_OUT" "$REL" 2>&1)" || { emit '{"error":"正式版候选校验执行失败"}'; exit 20; }
if echo "$CHECK" | grep -q '"error"'; then
  emit "$CHECK"; exit 20
fi

SHA="$(sha256sum "$REL_OUT" | cut -d' ' -f1)"
SIZE="$(stat -c %s "$REL_OUT")"
PYTHONDONTWRITEBYTECODE=1 python3 - "$FW_ROOT/$XD_RELEASE_CANDIDATE" "$REL" "$FRAMEWORK_BASELINE" "$REL_CODE" \
  "$FRAMEWORK_VERSION" "$XD_APK_RELEASE" "$SHA" "$SIZE" <<'PY'
import json, os, sys
path, rel, base, code, dev, apk, sha, size = sys.argv[1:9]
os.makedirs(os.path.dirname(path), exist_ok=True)
rec = {"version": rel, "baseline": base, "version_code": int(code),
       "dev_version": dev, "apk": apk, "sha256": sha, "size": int(size)}
open(path, "w", encoding="utf-8").write(json.dumps(rec, ensure_ascii=False, indent=2) + "\n")
PY

log "build-release: 候选 version=$REL sha256=$SHA size=$SIZE"
emit "$(python3 - "$REL" "$REL_CODE" "$XD_APK_RELEASE" "$SHA" "$SIZE" <<'PY'
import json, sys
rel, code, apk, sha, size = sys.argv[1:6]
print(json.dumps({"release_candidate": {"version": rel, "version_code": int(code)},
                  "apk": apk, "sha256": sha, "size": int(size),
                  "artifacts": {apk: sha}}, ensure_ascii=False))
PY
)"

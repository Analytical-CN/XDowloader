#!/usr/bin/env bash
# @behavior: assets-upload
# @requires: release-upsert
# @reads: draft
# @writes: assets
# @side-effect: yes
# @rollback: rollback-assets-upload
# @idempotent: yes
# @timeout: 300
# 上传发布资产到 GitHub 草稿 Release：
#   XDowloader-<version>.apk（加固后的正式候选）+ SHA256SUMS + update.json（更新索引，供 APK 经镜像源检查更新）。
# 同名旧资产先删再传（幂等重跑）；本地留 build/update.json 供 verify-assets 比对。
source "${FRAMEWORK_BOOTSTRAP:?runner 未注入}"
# shellcheck disable=SC1091
source "$FRAMEWORK_PROJECT/lib/common.sh"
APK="$FW_ROOT/$XD_APK_RELEASE"
SUMS="$FW_ROOT/$XD_RELEASE_SHA256SUMS"
[ -f "$APK" ] || { emit '{"error":"缺少正式候选 APK（build-release 未完成）"}'; exit 10; }
[ -f "$SUMS" ] || { emit '{"error":"缺少发布校验和（package 未完成）"}'; exit 10; }
OUT="$(xd_gh upload --root "$FW_ROOT" --repo "$XD_GH_REPO" --version "$FRAMEWORK_VERSION" \
  --apk "$APK" --sums "$SUMS" --update-json "$FW_BUILD/update.json" 2>/dev/null)" && RC=0 || RC=$?
if [ "${RC:-0}" -ne 0 ] || echo "$OUT" | grep -q '"error"'; then
  [ -n "$OUT" ] || OUT='{"error":"GitHub 资产上传失败"}'
  emit "$OUT"; exit 30
fi
log "assets-upload: $OUT"
emit "$OUT"

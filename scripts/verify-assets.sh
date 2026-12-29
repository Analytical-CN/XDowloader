#!/usr/bin/env bash
# @behavior: verify-assets
# @requires: assets-upload
# @reads: assets
# @writes: none
# @side-effect: no
# @idempotent: yes
# @timeout: 300
# 重新拉取 GitHub Release：逐资产校验存在/大小/sha256（优先 digest，缺失则下载复算），
# 并校验 update.json 与 SHA256SUMS 内容自洽；全部通过才可 publish。
source "${FRAMEWORK_BOOTSTRAP:?runner 未注入}"
# shellcheck disable=SC1091
source "$FRAMEWORK_PROJECT/lib/common.sh"
OUT="$(xd_gh verify-assets --root "$FW_ROOT" --repo "$XD_GH_REPO" --version "$FRAMEWORK_VERSION" \
  --apk "$FW_ROOT/$XD_APK_RELEASE" --sums "$FW_ROOT/$XD_RELEASE_SHA256SUMS" \
  --update-json "$FW_BUILD/update.json" 2>/dev/null)" && RC=0 || RC=$?
if [ "${RC:-0}" -ne 0 ] || echo "$OUT" | grep -q '"error"'; then
  [ -n "$OUT" ] || OUT='{"error":"GitHub 资产校验失败"}'
  emit "$OUT"; exit 10
fi
log "verify-assets: $OUT"
emit "$OUT"

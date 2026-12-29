#!/usr/bin/env bash
# @behavior: publish
# @requires: verify-assets
# @reads: assets, draft
# @writes: published
# @side-effect: yes
# @rollback: rollback-publish
# @idempotent: yes
# @timeout: 120
# 公开发布：GitHub 草稿 Release 转正式（make_latest），复制正式 APK 到工作空间交付层
# 交付/XDowloader/XDowloader-<version>.apk 并写本地发布记录。成功后链条即成功、不可逆。
source "${FRAMEWORK_BOOTSTRAP:?runner 未注入}"
# shellcheck disable=SC1091
source "$FRAMEWORK_PROJECT/lib/common.sh"
HEAD_SHA="$(git -C "$FW_ROOT" rev-parse HEAD)"
OUT="$(xd_gh publish --root "$FW_ROOT" --repo "$XD_GH_REPO" --version "$FRAMEWORK_VERSION" \
  --tag "v$FRAMEWORK_VERSION" --apk "$FW_ROOT/$XD_APK_RELEASE" --head "$HEAD_SHA" \
  --deliver-dir "$XD_DELIVER_DIR" 2>/dev/null)" && RC=0 || RC=$?
if [ "${RC:-0}" -ne 0 ] || echo "$OUT" | grep -q '"error"'; then
  [ -n "$OUT" ] || OUT='{"error":"GitHub Release 发布失败"}'
  emit "$OUT"; exit 30
fi
emit "$OUT"

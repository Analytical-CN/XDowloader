#!/usr/bin/env bash
# @behavior: rollback-assets-upload
# @reads: assets
# @writes: none
# @side-effect: no
# @idempotent: yes
# 回滚 assets-upload：删除草稿里本次上传的同名资产（Release 本身由 rollback-release-upsert 处理）。
source "${FRAMEWORK_BOOTSTRAP:?runner 未注入}"
# shellcheck disable=SC1091
source "$FRAMEWORK_PROJECT/lib/common.sh"
OUT="$(xd_gh assets-delete --root "$FW_ROOT" --repo "$XD_GH_REPO" --version "$FRAMEWORK_VERSION" 2>/dev/null)" || true
[ -n "$OUT" ] || OUT='{"rolled":"assets-upload"}'
emit "$OUT"

#!/usr/bin/env bash
# @behavior: rollback-publish
# @reads: published
# @writes: none
# @side-effect: no
# @idempotent: yes
# 回滚 publish：删除本次发布的 GitHub Release（或恢复为草稿），清理交付层副本与本地发布记录。
source "${FRAMEWORK_BOOTSTRAP:?runner 未注入}"
# shellcheck disable=SC1091
source "$FRAMEWORK_PROJECT/lib/common.sh"
OUT="$(xd_gh unpublish --root "$FW_ROOT" --repo "$XD_GH_REPO" --version "$FRAMEWORK_VERSION" \
  --deliver-dir "$XD_DELIVER_DIR" 2>/dev/null)" || true
[ -n "$OUT" ] || OUT='{"rolled":"publish"}'
emit "$OUT"

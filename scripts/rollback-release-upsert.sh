#!/usr/bin/env bash
# @behavior: rollback-release-upsert
# @reads: draft
# @writes: none
# @side-effect: no
# @idempotent: yes
# 回滚 release-upsert：删除本次新建的 GitHub 草稿 Release（复用已有草稿则保留）。
source "${FRAMEWORK_BOOTSTRAP:?runner 未注入}"
# shellcheck disable=SC1091
source "$FRAMEWORK_PROJECT/lib/common.sh"
OUT="$(xd_gh draft-delete --root "$FW_ROOT" --repo "$XD_GH_REPO" 2>/dev/null)" || true
[ -n "$OUT" ] || OUT='{"rolled":"release-upsert"}'
emit "$OUT"

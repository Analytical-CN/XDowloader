#!/usr/bin/env bash
# @behavior: verify-authorization
# @requires: resolve-version
# @reads: none
# @writes: authorization
# @side-effect: no
# @idempotent: yes
# 发布授权校验（§0/§8）：按预配置 GitHub 发布令牌校验（XD_GH_TOKEN_FILE / XD_GH_TOKEN），不现场询问。
# 校验项：令牌可读 → 令牌账号 == 仓库 owner → 对仓库有推送权限。
source "${FRAMEWORK_BOOTSTRAP:?runner 未注入}"
# shellcheck disable=SC1091
source "$FRAMEWORK_PROJECT/lib/common.sh"
OUT="$(xd_gh auth-check --repo "$XD_GH_REPO" 2>/dev/null)" && RC=0 || RC=$?
if [ "${RC:-0}" -ne 0 ] || echo "$OUT" | grep -q '"error"'; then
  [ -n "$OUT" ] || OUT='{"error":"GitHub 发布授权校验失败（令牌缺失或网络不可用）"}'
  emit "$OUT"; exit 10
fi
emit "$OUT"

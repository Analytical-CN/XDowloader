#!/usr/bin/env bash
# @behavior: rollback-commit
# @reads: none
# @writes: none
# @side-effect: no
# @idempotent: yes
# 回滚 commit：本地 reset --soft 回提交前（不涉远端历史）。
source "${FRAMEWORK_BOOTSTRAP:?runner 未注入}"
# shellcheck disable=SC1091
source "$FRAMEWORK_PROJECT/lib/common.sh"
MARK="$FW_FRAMEWORK_DIR/.commit-prev"
if [ -f "$MARK" ]; then
  PREV="$(tr -d '\r\n' < "$MARK")"
  if [ -n "$PREV" ] && [ "$PREV" != "$(git -C "$FW_ROOT" rev-parse HEAD 2>/dev/null || true)" ]; then
    git -C "$FW_ROOT" reset --soft "$PREV" >&2 || true
  fi
  rm -f "$MARK"
fi
emit '{"rolled":"commit"}'

#!/usr/bin/env bash
# @behavior: commit
# @requires: package
# @reads: artifacts
# @writes: none
# @side-effect: yes
# @rollback: rollback-commit
# @idempotent: yes
# 仅本地提交、不推远端（规范 §8）；回滚回提交前状态（reset --soft）。
source "${FRAMEWORK_BOOTSTRAP:?runner 未注入}"
# shellcheck disable=SC1091
source "$FRAMEWORK_PROJECT/lib/common.sh"
PREV="$(git -C "$FW_ROOT" rev-parse HEAD 2>/dev/null)" || { emit '{"error":"工程不是 git 仓库或 HEAD 无效"}'; exit 10; }
mkdir -p "$FW_FRAMEWORK_DIR"
printf '%s\n' "$PREV" > "$FW_FRAMEWORK_DIR/.commit-prev"
git -C "$FW_ROOT" add -A >&2
if git -C "$FW_ROOT" diff --cached --quiet; then
  log "commit: 无待提交变更"
else
  if ! git -C "$FW_ROOT" commit -qm "release(dev): $FRAMEWORK_VERSION" >&2; then
    emit '{"error":"git commit 失败"}'; exit 20
  fi
fi
NEW="$(git -C "$FW_ROOT" rev-parse HEAD)"
emit "$(python3 - "$NEW" "$PREV" <<'PY'
import json, sys
print(json.dumps({"commit": sys.argv[1], "previous": sys.argv[2]}, ensure_ascii=False))
PY
)"

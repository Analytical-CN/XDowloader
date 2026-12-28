#!/usr/bin/env bash
# @behavior: rollback-git-sync
# @reads: repository
# @writes: none
# @side-effect: no
# @idempotent: yes
# 回滚 git-sync：把发布远端分支恢复到同步前（此前无分支则删除）。
source "${FRAMEWORK_BOOTSTRAP:?runner 未注入}"
# shellcheck disable=SC1091
source "$FRAMEWORK_PROJECT/lib/common.sh"
STATE="$FW_FRAMEWORK_DIR/.git-sync-prev.json"
REMOTE="$FW_ROOT/$XD_RELEASE_REMOTE"
if [ -f "$STATE" ] && [ -d "$REMOTE" ]; then
  BRANCH="$(python3 -c 'import json,sys;print(json.load(open(sys.argv[1]))["branch"])' "$STATE")"
  PREV="$(python3 -c 'import json,sys;print(json.load(open(sys.argv[1])).get("prev") or "")' "$STATE")"
  if [ -n "$PREV" ]; then
    git -C "$FW_ROOT" push -f "$REMOTE" "$PREV:refs/heads/$BRANCH" >&2 || true
  else
    git -C "$REMOTE" update-ref -d "refs/heads/$BRANCH" >&2 || true
  fi
fi
emit '{"rolled":"git-sync"}'

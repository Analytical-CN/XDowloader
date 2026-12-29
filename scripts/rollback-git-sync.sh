#!/usr/bin/env bash
# @behavior: rollback-git-sync
# @reads: repository
# @writes: none
# @side-effect: no
# @idempotent: yes
# 回滚 git-sync：把 GitHub 分支恢复到同步前（此前无分支则删除远端 ref）。
source "${FRAMEWORK_BOOTSTRAP:?runner 未注入}"
# shellcheck disable=SC1091
source "$FRAMEWORK_PROJECT/lib/common.sh"
STATE="$FW_FRAMEWORK_DIR/.git-sync-prev.json"
if [ -f "$STATE" ]; then
  BRANCH="$(python3 -c 'import json,sys;print(json.load(open(sys.argv[1]))["branch"])' "$STATE")"
  PREV="$(python3 -c 'import json,sys;print(json.load(open(sys.argv[1])).get("prev") or "")' "$STATE")"
  REPO="$(python3 -c 'import json,sys;print(json.load(open(sys.argv[1]))["repo"])' "$STATE")"
  if [ -n "$PREV" ]; then
    xd_gh_git_push "$REPO" "$PREV:refs/heads/$BRANCH" -f >&2 || log "回滚 git-sync：恢复远端旧头失败（忽略）"
  else
    xd_gh ref-delete --repo "$REPO" --branch "$BRANCH" >&2 || log "回滚 git-sync：删除远端分支失败（忽略）"
  fi
fi
emit '{"rolled":"git-sync"}'

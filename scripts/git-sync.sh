#!/usr/bin/env bash
# @behavior: git-sync
# @requires: verify-provenance
# @reads: verified-record
# @writes: repository
# @side-effect: yes
# @rollback: rollback-git-sync
# @idempotent: yes
# @timeout: 120
# 同步代码与提交到发布远端，不推 tag（tag 是框架动作，§2）。
source "${FRAMEWORK_BOOTSTRAP:?runner 未注入}"
# shellcheck disable=SC1091
source "$FRAMEWORK_PROJECT/lib/common.sh"
REMOTE="$FW_ROOT/$XD_RELEASE_REMOTE"
if [ ! -d "$REMOTE" ]; then
  git init --bare "$REMOTE" >&2 || { emit '{"error":"无法初始化发布远端仓库"}'; exit 30; }
fi
BRANCH="$(git -C "$FW_ROOT" rev-parse --abbrev-ref HEAD)"
HEAD_SHA="$(git -C "$FW_ROOT" rev-parse HEAD)"
PREV="$(git -C "$REMOTE" rev-parse --verify "refs/heads/$BRANCH" 2>/dev/null || true)"
mkdir -p "$FW_FRAMEWORK_DIR"
PYTHONDONTWRITEBYTECODE=1 python3 - "$FW_FRAMEWORK_DIR/.git-sync-prev.json" "$BRANCH" "$PREV" <<'PY'
import json, sys
open(sys.argv[1], "w", encoding="utf-8").write(
    json.dumps({"branch": sys.argv[2], "prev": sys.argv[3] or None}))
PY
if ! timeout 60 git -C "$FW_ROOT" push "$REMOTE" "HEAD:refs/heads/$BRANCH" >&2; then
  emit '{"error":"git push 到发布远端失败"}'; exit 30
fi
REMOTE_HEAD="$(git -C "$REMOTE" rev-parse "refs/heads/$BRANCH")"
if [ "$REMOTE_HEAD" != "$HEAD_SHA" ]; then
  emit '{"error":"远端分支头与本地 HEAD 不一致"}'; exit 30
fi
emit "$(python3 - "$BRANCH" "$REMOTE_HEAD" <<'PY'
import json, sys
print(json.dumps({"synced": True, "branch": sys.argv[1], "remote_head": sys.argv[2]}, ensure_ascii=False))
PY
)"

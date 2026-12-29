#!/usr/bin/env bash
# @behavior: git-sync
# @requires: verify-provenance
# @reads: verified-record
# @writes: repository
# @side-effect: yes
# @rollback: rollback-git-sync
# @idempotent: yes
# @timeout: 180
# 同步代码与提交到 GitHub 仓库分支（不推 tag：tag 由框架在发布成功后统一创建并推 origin）。
# 令牌经 HTTP Basic 头临时传入，不写入 git config / URL；记录远端旧头供回滚。
source "${FRAMEWORK_BOOTSTRAP:?runner 未注入}"
# shellcheck disable=SC1091
source "$FRAMEWORK_PROJECT/lib/common.sh"
REPO="$XD_GH_REPO"
BRANCH="$XD_GH_BRANCH"
HEAD_SHA="$(git -C "$FW_ROOT" rev-parse HEAD)"

OUT="$(xd_gh ref-get --repo "$REPO" --branch "$BRANCH" 2>/dev/null)" || { emit '{"error":"无法读取 GitHub 远端分支头"}'; exit 30; }
if echo "$OUT" | grep -q '"error"'; then emit "$OUT"; exit 30; fi
PREV="$(python3 -c 'import json,sys; print(json.loads(sys.argv[1]).get("sha",""))' "$OUT" 2>/dev/null || true)"
mkdir -p "$FW_FRAMEWORK_DIR"
PYTHONDONTWRITEBYTECODE=1 python3 - "$FW_FRAMEWORK_DIR/.git-sync-prev.json" "$BRANCH" "$PREV" "$REPO" <<'PY'
import json, sys
open(sys.argv[1], "w", encoding="utf-8").write(json.dumps(
    {"branch": sys.argv[2], "prev": sys.argv[3] or None, "repo": sys.argv[4]}))
PY

log "git-sync: push HEAD $HEAD_SHA -> github:$REPO $BRANCH（旧头 ${PREV:-<无>}）"
if ! xd_gh_git_push "$REPO" "HEAD:refs/heads/$BRANCH" >&2; then
  emit '{"error":"git push 到 GitHub 失败"}'; exit 30
fi
OUT2="$(xd_gh ref-get --repo "$REPO" --branch "$BRANCH" 2>/dev/null)" || true
REMOTE_HEAD="$(python3 -c 'import json,sys; print(json.loads(sys.argv[1]).get("sha",""))' "$OUT2" 2>/dev/null || true)"
if [ "$REMOTE_HEAD" != "$HEAD_SHA" ]; then
  emit '{"error":"GitHub 分支头与本地 HEAD 不一致"}'; exit 30
fi
emit "$(python3 - "$REPO" "$BRANCH" "$REMOTE_HEAD" <<'PY'
import json, sys
print(json.dumps({"synced": True, "remote": "github", "repo": sys.argv[1],
                  "branch": sys.argv[2], "remote_head": sys.argv[3]}, ensure_ascii=False))
PY
)"

#!/usr/bin/env bash
# @behavior: release-upsert
# @requires: git-sync
# @reads: repository, verified-record
# @writes: draft
# @side-effect: yes
# @rollback: rollback-release-upsert
# @idempotent: yes
# @timeout: 120
# 建/复用 GitHub 草稿 Release（tag v<version>）；生成发布说明（.framework/release-notes.txt）。
# 资产校验通过前不公开；草稿为本次新建时写 .framework/draft-created 供回滚删除。
source "${FRAMEWORK_BOOTSTRAP:?runner 未注入}"
# shellcheck disable=SC1091
source "$FRAMEWORK_PROJECT/lib/common.sh"
HEAD_SHA="$(git -C "$FW_ROOT" rev-parse HEAD)"
TAG="v$FRAMEWORK_VERSION"
mkdir -p "$FW_FRAMEWORK_DIR"
PREV_TAG="$(git -C "$FW_ROOT" describe --tags --abbrev=0 --exclude 'dev-*' HEAD 2>/dev/null || true)"
if [ -n "$PREV_TAG" ]; then RANGE="$PREV_TAG..HEAD"; else RANGE="HEAD"; fi
{
  echo "### XDowloader $TAG"
  echo
  git -C "$FW_ROOT" log "$RANGE" --pretty=format:'- %s' 2>/dev/null | head -20 || true
  echo
  echo
  echo "**下载 / Downloads**"
  echo
  echo "- \`XDowloader-$FRAMEWORK_VERSION.apk\`（arm64-v8a，Android 8.0+）"
  echo "- \`SHA256SUMS\`（APK 校验和）"
  echo "- \`$XD_GH_INDEX_ASSET\`（更新索引，应用内自动检查更新使用）"
  echo
  echo "下载后按系统提示安装即可；应用内每次打开会通过镜像源自动检查更新。"
} > "$FW_FRAMEWORK_DIR/release-notes.txt"

OUT="$(xd_gh draft-upsert --root "$FW_ROOT" --repo "$XD_GH_REPO" --version "$FRAMEWORK_VERSION" \
  --tag "$TAG" --notes-file "$FW_FRAMEWORK_DIR/release-notes.txt" --head "$HEAD_SHA" 2>/dev/null)" && RC=0 || RC=$?
if [ "${RC:-0}" -ne 0 ] || echo "$OUT" | grep -q '"error"'; then
  [ -n "$OUT" ] || OUT='{"error":"release-upsert 失败（创建/复用 GitHub 草稿 Release）"}'
  emit "$OUT"; exit 30
fi
log "release-upsert: $OUT"
emit "$OUT"

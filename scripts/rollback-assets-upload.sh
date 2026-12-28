#!/usr/bin/env bash
# @behavior: rollback-assets-upload
# @reads: assets
# @writes: none
# @side-effect: no
# @idempotent: yes
# 回滚 assets-upload：清理已上传到草稿的资产。
source "${FRAMEWORK_BOOTSTRAP:?runner 未注入}"
# shellcheck disable=SC1091
source "$FRAMEWORK_PROJECT/lib/common.sh"
rm -rf "$FW_ROOT/$XD_RELEASE_PUBLISH_DIR/drafts/$FRAMEWORK_VERSION/assets" >&2 || true
emit '{"rolled":"assets-upload"}'

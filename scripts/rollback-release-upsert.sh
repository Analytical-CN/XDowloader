#!/usr/bin/env bash
# @behavior: rollback-release-upsert
# @reads: draft
# @writes: none
# @side-effect: no
# @idempotent: yes
# 回滚 release-upsert：删除发布草稿目录，不留半成品。
source "${FRAMEWORK_BOOTSTRAP:?runner 未注入}"
# shellcheck disable=SC1091
source "$FRAMEWORK_PROJECT/lib/common.sh"
rm -rf "$FW_ROOT/$XD_RELEASE_PUBLISH_DIR/drafts/$FRAMEWORK_VERSION" >&2 || true
emit '{"rolled":"release-upsert"}'

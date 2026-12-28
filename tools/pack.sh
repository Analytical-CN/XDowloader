#!/usr/bin/env bash
# XDowloader 发版打包：单元/回归测试 → 交叉编译核心 → 手工构建 APK → 输出到 交付/XDowloader/。
# 用法：bash tools/pack.sh [--skip-test]（本地快速打包，不走发版链；正式发版走 framework 的 release.sh）
# 版本号唯一来源：src/Cargo.toml；产物文件名：XDowloader-<version>.apk。
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
DEVKIT="${DEVKIT:-/home/analytical-cn/Data/devkit}"
SKIP_TEST=0
for a in "$@"; do [ "$a" = "--skip-test" ] && SKIP_TEST=1; done

VERSION=$(sed -n 's/^version = "\([^"]*\)"/\1/p' "$ROOT/src/Cargo.toml" | head -1)
[ -n "$VERSION" ] || { echo "无法读取版本号"; exit 1; }

if [ "$SKIP_TEST" = "0" ]; then
    echo "== 回归测试 =="
    ( . "$DEVKIT/env/rust.env" && cd "$ROOT/src" && cargo test --quiet )
fi

echo "== 构建 APK v$VERSION =="
bash "$ROOT/android/build.sh"

OUT="$ROOT/../交付/XDowloader/XDowloader-$VERSION.apk"
[ -f "$OUT" ] || { echo "未找到产物：$OUT"; exit 1; }

echo "== 产物校验 =="
sha256sum "$OUT"
ls -lh "$OUT"
echo "交付完成：$OUT"

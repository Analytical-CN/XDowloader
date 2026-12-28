#!/usr/bin/env bash
# XDowloader 本地快速打包：单元/回归测试 → 交叉编译核心 → 手工构建 APK → 输出到 dist/local/。
# 仅作本地自检（不加固、不进发版记录、不覆盖交付层成品）。
# 用法：bash tools/pack.sh [--skip-test]
# 正式发版请走 framework 发版链：bash "$FW/release.sh" --project "$PWD"（见 文档/RELEASE-发版链与加固流程.md）。
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
DEVKIT="${DEVKIT:-/home/analytical-cn/Data/devkit}"
SKIP_TEST=0
for a in "$@"; do [ "$a" = "--skip-test" ] && SKIP_TEST=1; done

VERSION=$(sed -n 's/^version = "\([^"]*\)"/\1/p' "$ROOT/src/Cargo.toml" | head -1)
[ -n "$VERSION" ] || { echo "无法读取版本号"; exit 1; }
OUT_REL="dist/local/XDowloader-$VERSION-local.apk"

if [ "$SKIP_TEST" = "0" ]; then
    echo "== 回归测试 =="
    ( . "$DEVKIT/env/rust.env" && cd "$ROOT/src" && cargo test --quiet )
fi

echo "== 构建本地 APK v$VERSION =="
XD_APK_OUT="$OUT_REL" bash "$ROOT/android/build.sh"

OUT="$ROOT/$OUT_REL"
[ -f "$OUT" ] || { echo "未找到产物：$OUT"; exit 1; }

echo "== 产物校验 =="
sha256sum "$OUT"
ls -lh "$OUT"
echo "本地包完成（未加固，非交付物）：$OUT"

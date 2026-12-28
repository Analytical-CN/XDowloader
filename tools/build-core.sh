#!/usr/bin/env bash
# 构建 XDowloader Rust 核心。
# 用法（工程根执行）：
#   tools/build-core.sh host      # 本机可执行（Linux 调试 / CLI）
#   tools/build-core.sh android   # Android arm64-v8a（产物 android/out/lib/arm64-v8a/libxd-core.so）
# 路径全部从本脚本位置推导；工具链使用 devkit 的环境脚本（见 devkit/env）。
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
DEVKIT="${DEVKIT:-/home/analytical-cn/Data/devkit}"
MODE="${1:-host}"

. "$DEVKIT/env/rust.env"
# 发版链注入的版本号：build.rs 把它编译进核心（sys.info / xd --version 与 APK versionName 一致）；未注入时回退 Cargo.toml。
export XD_VERSION_NAME="${XD_VERSION_NAME:-}"

cd "$ROOT/src"

if [ "$MODE" = "android" ]; then
    . "$DEVKIT/env/ndk.env"
    TARGET="aarch64-linux-android"
    TOOLBIN="$(dirname "$NDK_CC")"
    export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$NDK_CC"
    export CC_aarch64_linux_android="$NDK_CC"
    export CXX_aarch64_linux_android="$NDK_CXX"
    export AR_aarch64_linux_android="$TOOLBIN/llvm-ar"
    export RANLIB_aarch64_linux_android="$TOOLBIN/llvm-ranlib"
    export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}"
    cargo build --release --target "$TARGET" --bin xd
    OUT="$ROOT/android/out/lib/arm64-v8a"
    mkdir -p "$OUT"
    cp "target/$TARGET/release/xd" "$OUT/libxd-core.so"
    chmod 755 "$OUT/libxd-core.so"
    echo "[build-core] $OUT/libxd-core.so"
    ls -l "$OUT/libxd-core.so"
else
    cargo build --release --bin xd
    echo "[build-core] $ROOT/src/target/release/xd"
    ls -l "$ROOT/src/target/release/xd"
fi

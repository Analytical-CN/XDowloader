#!/usr/bin/env bash
# 手工构建 XDowloader APK（不依赖 Gradle，避免 4G 虚拟内存限制下 Gradle 守护进程崩溃）。
# 流程：build-core(android) → aapt2 compile → aapt2 link → javac → d8 → 打包 assets/lib → zipalign → apksigner。
#
# 用法：
#   bash android/build.sh [--no-core] [--no-sign]
#   --no-core    复用已有的 android/out/lib/arm64-v8a/libxd-core.so
#   --no-sign    只产出未签名 APK
# 版本来源：发版链（framework）经 XD_VERSION_NAME / XD_VERSION_CODE 注入；
#   未注入时回退读取 src/Cargo.toml（本地手工构建），versionCode = major*10000 + minor*100 + patch。
# 产物默认输出到 交付/XDowloader/XDowloader-<version>.apk（可用 XD_APK_OUT 覆盖，相对工程根或绝对路径）。
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
APK="$ROOT/android"
OUT="$APK/out"
DEVKIT="${DEVKIT:-/home/analytical-cn/Data/devkit}"
NO_CORE=0
NO_SIGN=0
for a in "$@"; do
    case "$a" in
        --no-core) NO_CORE=1 ;;
        --no-sign) NO_SIGN=1 ;;
    esac
done

. "$DEVKIT/env/android.env"

# 版本号：优先用发版链注入的 XD_VERSION_NAME / XD_VERSION_CODE；否则读 src/Cargo.toml（本地手工构建）
if [ -n "${XD_VERSION_NAME:-}" ]; then
    VERSION_NAME="$XD_VERSION_NAME"
    if [ -n "${XD_VERSION_CODE:-}" ]; then
        VERSION_CODE="$XD_VERSION_CODE"
    else
        IFS=. read -r V_MAJ V_MIN V_PAT <<< "${VERSION_NAME%%-*}"
        VERSION_CODE=$(( ${V_MAJ:-0} * 10000 + ${V_MIN:-0} * 100 + ${V_PAT:-0} ))
    fi
else
    VERSION_NAME=$(sed -n 's/^version = "\([^"]*\)"/\1/p' "$ROOT/src/Cargo.toml" | head -1)
    [ -n "$VERSION_NAME" ] || { echo "无法从 src/Cargo.toml 读取版本号"; exit 1; }
    IFS=. read -r V_MAJ V_MIN V_PAT <<< "$VERSION_NAME"
    VERSION_CODE=$(( ${V_MAJ:-0} * 10000 + ${V_MIN:-0} * 100 + ${V_PAT:-0} ))
fi
export XD_VERSION_NAME="$VERSION_NAME"

APK_OUT_PATH="${XD_APK_OUT:-$ROOT/../交付/XDowloader/XDowloader-$VERSION_NAME.apk}"
case "$APK_OUT_PATH" in
    /*) APK_FINAL="$APK_OUT_PATH" ;;
    *)  APK_FINAL="$ROOT/$APK_OUT_PATH" ;;
esac

SDK="${ANDROID_HOME:-$DEVKIT/toolchain/android-sdk}"
BT=""
for b in 37.0.0 36.0.0 35.0.0 34.0.0; do
    [ -x "$SDK/build-tools/$b/aapt2" ] && BT="$SDK/build-tools/$b" && break
done
[ -n "$BT" ] || { echo "找不到 build-tools（aapt2）"; exit 1; }
PLATFORM_JAR=""
for v in 37.2 37.0 36 35 34; do
    [ -f "$SDK/platforms/android-$v/android.jar" ] && PLATFORM_JAR="$SDK/platforms/android-$v/android.jar" && break
done
[ -n "$PLATFORM_JAR" ] || { echo "找不到 android.jar"; exit 1; }
JAVA="${JAVA_HOME:-$DEVKIT/jdk/17}"
JAVA_BIN="$JAVA/bin/java"
JAVAC="$JAVA/bin/javac"
JOPTS=(-Xmx512m -XX:ActiveProcessorCount=1 -XX:+UseSerialGC)
[ -x "$JAVA_BIN" ] || { echo "找不到 JDK：$JAVA"; exit 1; }

echo "[0/7] 构建 Rust 核心"
if [ "$NO_CORE" = "0" ]; then
    bash "$ROOT/tools/build-core.sh" android
fi
[ -f "$OUT/lib/arm64-v8a/libxd-core.so" ] || { echo "缺少 android/out/lib/arm64-v8a/libxd-core.so"; exit 1; }

rm -rf "$OUT/gen" "$OUT/classes" "$OUT/dex" "$OUT/stage" "$OUT/base.apk" "$OUT/unsigned.apk" "$OUT/aligned.apk"
mkdir -p "$OUT/gen" "$OUT/classes" "$OUT/dex" "$OUT/stage/assets/web" "$(dirname "$APK_FINAL")"

# WebUI 源（webui/）复制到打包暂存区 assets/web（保持单一正本）
cp -r "$ROOT/webui/." "$OUT/stage/assets/web/"
# 平台专用 assets（如登录页注入钩子 login_hook.js）
if [ -d "$APK/assets" ]; then cp -r "$APK/assets/." "$OUT/stage/assets/"; fi
# 内置 GitHub 更新索引（与核心 include_str! 的 src/assets/update-index.json 同一份正本）
if [ -f "$ROOT/src/assets/update-index.json" ]; then
    cp "$ROOT/src/assets/update-index.json" "$OUT/stage/assets/update-index.json"
fi

# manifest 版本替换（源码 AndroidManifest.xml 不动）
python3 - "$APK/AndroidManifest.xml" "$OUT/AndroidManifest.xml" "$VERSION_CODE" "$VERSION_NAME" <<'PYM'
import re, sys
src, dst, code, name = sys.argv[1:5]
s = open(src, encoding="utf-8").read()
s = re.sub(r'android:versionCode="[^"]*"', f'android:versionCode="{code}"', s, count=1)
s = re.sub(r'android:versionName="[^"]*"', f'android:versionName="{name}"', s, count=1)
open(dst, "w", encoding="utf-8").write(s)
PYM

echo "[1/7] 编译资源"
"$BT/aapt2" compile --dir "$APK/res" -o "$OUT/res.zip"

echo "[2/7] 链接资源与 assets"
"$BT/aapt2" link -o "$OUT/base.apk" \
    -I "$PLATFORM_JAR" \
    --manifest "$OUT/AndroidManifest.xml" \
    -R "$OUT/res.zip" \
    -A "$OUT/stage/assets" \
    --java "$OUT/gen" \
    --min-sdk-version 26 --target-sdk-version 36 \
    --version-code "$VERSION_CODE" --version-name "$VERSION_NAME" \
    --auto-add-overlay

echo "[3/7] 编译 Java"
mapfile -t JSRCS < <(find "$APK/java" "$OUT/gen" -name '*.java')
"$JAVAC" -J-Xmx512m -J-XX:ActiveProcessorCount=1 -J-XX:+UseSerialGC \
    --release 8 -Xlint:-options -encoding UTF-8 \
    -cp "$PLATFORM_JAR" -d "$OUT/classes" "${JSRCS[@]}"

echo "[4/7] 转 dex（d8）"
(cd "$OUT/classes" && find . -name '*.class' | sed 's|^\./||' > "$OUT/d8-args.txt" && \
    "$JAVA_BIN" "${JOPTS[@]}" -cp "$BT/lib/d8.jar" com.android.tools.r8.D8 \
    --release --min-api 26 --lib "$PLATFORM_JAR" \
    --output "$OUT/dex" @"$OUT/d8-args.txt")

echo "[5/7] 打包 dex 与 native 库"
cp "$OUT/base.apk" "$OUT/unsigned.apk"
(cd "$OUT/dex" && zip -q -j "$OUT/unsigned.apk" classes.dex)
mkdir -p "$OUT/stage/lib/arm64-v8a"
cp "$OUT/lib/arm64-v8a/libxd-core.so" "$OUT/stage/lib/arm64-v8a/libxd-core.so"
chmod 755 "$OUT/stage/lib/arm64-v8a/libxd-core.so"
(cd "$OUT/stage" && zip -q -r "$OUT/unsigned.apk" lib)

echo "[6/7] zipalign"
"$BT/zipalign" -P 16 -f 4 "$OUT/unsigned.apk" "$OUT/aligned.apk"

echo "[7/7] 签名"
if [ "$NO_SIGN" = "1" ]; then
    cp "$OUT/aligned.apk" "$APK_FINAL"
else
    KS="$APK/xdowloader.jks"
    if [ ! -f "$KS" ]; then
        "$JAVA/bin/keytool" -J-Xmx384m -J-XX:ActiveProcessorCount=1 -J-XX:+UseSerialGC \
            -genkeypair -keystore "$KS" -alias xdowloader -keyalg RSA -keysize 2048 -validity 10000 \
            -storepass xdowloader2026 -keypass xdowloader2026 \
            -dname "CN=XDowloader, OU=Analytical_CN, O=Analytical_CN, C=CN" >/dev/null
        echo "已生成签名密钥：$KS（口令 xdowloader2026，请妥善保管）"
    fi
    "$JAVA_BIN" -Xmx256m -XX:ActiveProcessorCount=1 -XX:+UseSerialGC -jar "$BT/lib/apksigner.jar" sign \
        --ks "$KS" --ks-pass pass:xdowloader2026 --key-pass pass:xdowloader2026 \
        --ks-key-alias xdowloader --v4-signing-enabled false \
        --out "$APK_FINAL" "$OUT/aligned.apk"
fi

echo "== 构建完成 =="
"$BT/aapt2" dump badging "$APK_FINAL" | head -3
ls -l "$APK_FINAL"

#!/usr/bin/env bash
# @behavior: obfuscate
# @requires: build
# @reads: artifacts
# @writes: artifacts
# @side-effect: no
# @idempotent: yes
# @timeout: 900
# 加固（放宽档，纯产物变换）：对 dev APK 做 DEX 字符串加密 + VMP + 指令抽取 + so 非运行节清理，
# 用同一签名密钥重签后原地替换（包名/版本/组件不变）。
# build 增量跳过时 dist 是上次的加固包：从未加固原件 build/obfuscate-plain.apk 重新加固，保证幂等。
source "${FRAMEWORK_BOOTSTRAP:?runner 未注入}"
# shellcheck disable=SC1091
source "$FRAMEWORK_PROJECT/lib/common.sh"
# shellcheck disable=SC1091
source "$FW_ROOT/lib/obfuscate.sh"

APK="$FW_ROOT/$XD_APK"
[ -f "$APK" ] || { emit '{"error":"缺少 APK 产物（build 未产出）"}'; exit 10; }
PLAIN="$FW_BUILD/obfuscate-plain.apk"
TMP="$APK.obf.tmp"

is_guarded() {
  PYTHONDONTWRITEBYTECODE=1 python3 - "$1" <<'PY'
import sys, zipfile
with zipfile.ZipFile(sys.argv[1]) as z:
    sys.exit(0 if "assets/pf/c" in z.namelist() else 1)
PY
}

mkdir -p "$FW_BUILD"
if is_guarded "$APK"; then
  if [ ! -f "$PLAIN" ]; then
    emit '{"error":"dist APK 已是加固版但缺少未加固原件 build/obfuscate-plain.apk；重跑 build 后再试"}'
    exit 10
  fi
  SRC="$PLAIN"
  log "obfuscate: dist 已是加固版，用未加固原件重新加固"
else
  SRC="$APK"
  cp -f "$APK" "$PLAIN"
fi

rm -f "$TMP"
log "obfuscate: $XD_APK（keep-so=$XD_OBF_KEEP_SO）"
# CLI 输出写 stderr：stdout 只留给行为结果 JSON（§5.4）。参数与检查统一在 lib/obfuscate.sh。
if ! apkshield_protect "$SRC" "$TMP" >&2; then
  rm -f "$TMP"
  emit '{"error":"apkshield protect 失败（详见 .framework/chain.log）"}'
  exit 20
fi
[ -f "$TMP" ] || { emit '{"error":"apkshield 未产出加固 APK"}'; exit 20; }
mv -f "$TMP" "$APK"

SHA="$(sha256sum "$APK" | cut -d' ' -f1)"
SIZE="$(stat -c %s "$APK")"
log "obfuscate: $XD_APK sha256=$SHA size=$SIZE"
emit "{\"obfuscated\":true,\"apk\":\"$XD_APK\",\"sha256\":\"$SHA\",\"size\":$SIZE,\"artifacts\":{\"$XD_APK\":\"$SHA\"}}"

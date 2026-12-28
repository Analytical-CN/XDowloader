#!/usr/bin/env bash
# @behavior: build
# @requires: fingerprint
# @reads: fingerprints
# @writes: artifacts
# @side-effect: no
# @idempotent: yes
# @timeout: 1200
# 按指纹清单构建变更组件（rust 核心 → APK），产出 dev 包 dist/XDowloader.apk（未加固，加固由 obfuscate 完成）。
source "${FRAMEWORK_BOOTSTRAP:?runner 未注入}"
# shellcheck disable=SC1091
source "$FRAMEWORK_PROJECT/lib/common.sh"

CUR="$FW_BUILD/fingerprint.current.json"
[ -f "$CUR" ] || { emit '{"error":"缺少 build/fingerprint.current.json（fingerprint 未执行）"}'; exit 10; }
changed="$(python3 -c 'import json,sys; print(" ".join(json.load(open(sys.argv[1],encoding="utf-8")).get("changed",[])))' "$CUR")"
log "build: version=$FRAMEWORK_VERSION changed=[$changed]"
has() { case " $changed " in *" $1 "*) return 0;; *) return 1;; esac; }

APK_OUT="$FW_ROOT/$XD_APK_OUT_REL"
mkdir -p "$FW_BUILD" "$APK_OUT" "$(dirname "$FW_ROOT/$XD_APK")"

if has rust || [ ! -f "$APK_OUT/$XD_RUST_LIB" ]; then
  log "build: 交叉编译 Rust 核心（$XD_RUST_TARGET，版本 $FRAMEWORK_VERSION）"
  if ! XD_VERSION_NAME="$FRAMEWORK_VERSION" bash "$FW_ROOT/scripts/build-core.sh" android >&2; then
    emit '{"error":"Rust 核心交叉编译失败"}'; exit 20
  fi
  printf '%s\n' "$FRAMEWORK_VERSION" > "$FW_BUILD/core-version"
fi

if has apk || has web || has rust || [ ! -f "$FW_ROOT/$XD_APK" ]; then
  VCODE="$(fw_version_code "$FRAMEWORK_VERSION")" || { emit '{"error":"versionCode 计算失败"}'; exit 20; }
  log "build: 构建 APK（version=$FRAMEWORK_VERSION code=$VCODE）"
  if ! XD_VERSION_NAME="$FRAMEWORK_VERSION" XD_VERSION_CODE="$VCODE" XD_APK_OUT="$XD_APK" \
       bash "$FW_ROOT/$XD_APK_DIR/build.sh" --no-core >&2; then
    emit '{"error":"APK 构建失败"}'; exit 20
  fi
fi
[ -f "$FW_ROOT/$XD_APK" ] || { emit '{"error":"缺少 APK 产物 dist/XDowloader.apk"}'; exit 20; }

# 仅记录各组件指纹（mark done）；下次 fingerprint 与之比对，未变组件跳过。
PYTHONDONTWRITEBYTECODE=1 python3 - "$CUR" "$FW_BUILD/fingerprint.done.json" <<'PYM'
import json, sys
cur = json.load(open(sys.argv[1], encoding="utf-8"))
open(sys.argv[2], "w", encoding="utf-8").write(json.dumps(cur.get("fingerprints", {}), ensure_ascii=False))
PYM
SHA="$(sha256sum "$FW_ROOT/$XD_APK" | cut -d' ' -f1)"
emit "$(python3 - "$changed" "$FRAMEWORK_VERSION" "$XD_APK" "$SHA" <<'PY'
import json, sys
changed, version, apk, sha = sys.argv[1:5]
print(json.dumps({"built": changed.split(), "version": version, "artifacts": {apk: sha}}, ensure_ascii=False))
PY
)"

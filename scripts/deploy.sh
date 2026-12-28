#!/usr/bin/env bash
# @behavior: deploy
# @requires: commit
# @reads: artifacts
# @writes: device
# @side-effect: yes
# @rollback: rollback-deploy
# @idempotent: yes
# @timeout: 420
# 部署到设备：把 dev APK 推到设备文件目录（/sdcard/Download/XDowloader/XDowloader-<version>.apk）。
# 遵循工作空间规则 R12：只复制到设备，不自动安装；安装与点击由用户执行。
source "${FRAMEWORK_BOOTSTRAP:?runner 未注入}"
# shellcheck disable=SC1091
source "$FRAMEWORK_PROJECT/lib/common.sh"

ADB="$XD_ADB"; REMOTE_DIR="$XD_DEVICE_PUSH_DIR"
APK="$FW_ROOT/$XD_APK"
REMOTE_APK="$REMOTE_DIR/XDowloader-$FRAMEWORK_VERSION.apk"
STATE_FILE="$FW_FRAMEWORK_DIR/deploy-state.json"
mkdir -p "$FW_FRAMEWORK_DIR"
[ -f "$APK" ] || { emit '{"error":"缺少 APK 产物（build/obfuscate 未完成）"}'; exit 10; }

# 设备可用性 + 建目录 + 机型（一次 adb shell）
PROBE="$(timeout 45 sh "$ADB" shell "mkdir -p '$REMOTE_DIR' && getprop ro.product.model" 2>/dev/null | tr -d '\r')" || true
MODEL="$(printf '%s\n' "$PROBE" | tail -n 1 | tr -d ' \r\n')"
[ -n "$MODEL" ] || { emit '{"error":"目标设备不可用（adb 未连接或超时）"}'; exit 30; }

LOCAL_SHA="$(sha256sum "$APK" | cut -d' ' -f1)"
LOCAL_SIZE="$(stat -c %s "$APK")"
log "deploy: push $XD_APK -> $REMOTE_APK (device=$MODEL)"
if ! timeout 180 sh "$ADB" push "$APK" "$REMOTE_APK" >&2; then
  emit '{"error":"adb push 失败"}'; exit 30
fi

PYTHONDONTWRITEBYTECODE=1 python3 - "$STATE_FILE" "$MODEL" "$REMOTE_APK" "$FRAMEWORK_VERSION" "$LOCAL_SHA" "$LOCAL_SIZE" <<'PY'
import json, sys, time
path, model, remote, version, sha, size = sys.argv[1:7]
st = {"pushed": True, "model": model, "remote_path": remote, "version": version,
      "sha256": sha, "size": int(size), "deployed_at": time.strftime("%Y-%m-%dT%H:%M:%S%z")}
open(path, "w", encoding="utf-8").write(json.dumps(st, ensure_ascii=False, indent=2) + "\n")
PY

emit "$(python3 - "$MODEL" "$REMOTE_APK" "$LOCAL_SHA" <<'PY'
import json, sys
print(json.dumps({"target": f"device:{sys.argv[1]}", "pushed": True, "remote_path": sys.argv[2],
                  "sha256": sys.argv[3]}, ensure_ascii=False))
PY
)"

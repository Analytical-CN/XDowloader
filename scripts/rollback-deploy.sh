#!/usr/bin/env bash
# @behavior: rollback-deploy
# @reads: device
# @writes: none
# @side-effect: no
# @idempotent: yes
# 回滚部署：删除本次推到设备上的 APK 文件（不卸载、不清理用户数据）。
source "${FRAMEWORK_BOOTSTRAP:?runner 未注入}"
# shellcheck disable=SC1091
source "$FRAMEWORK_PROJECT/lib/common.sh"
STATE_FILE="$FW_FRAMEWORK_DIR/deploy-state.json"
ADB="$XD_ADB"
[ -f "$STATE_FILE" ] || { emit '{"rolled":"deploy","note":"无部署状态，跳过"}'; exit 0; }
REMOTE_PATH="$(PYTHONDONTWRITEBYTECODE=1 python3 -c 'import json,sys; st=json.load(open(sys.argv[1])); print(st.get("remote_path","") if st.get("pushed") else "")' "$STATE_FILE")"
if [ -n "$REMOTE_PATH" ]; then
  if ! timeout 45 sh "$ADB" shell "rm -f '$REMOTE_PATH'" >&2; then
    emit '{"error":"删除设备上的推送 APK 失败"}'; exit 30
  fi
fi
PYTHONDONTWRITEBYTECODE=1 python3 - "$STATE_FILE" <<'PY'
import json, sys
path = sys.argv[1]
try:
    st = json.load(open(path, encoding="utf-8"))
except Exception:
    st = {}
st["pushed"] = False
open(path, "w", encoding="utf-8").write(json.dumps(st, ensure_ascii=False, indent=2) + "\n")
PY
emit '{"rolled":"deploy"}'

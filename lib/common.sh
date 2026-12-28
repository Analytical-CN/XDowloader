#!/usr/bin/env bash
# 工程公共库（lib/，非行为脚本，不被 runner 注册）。
# 用法：行为脚本 source bootstrap 之后 `source "$FRAMEWORK_PROJECT/lib/common.sh"`。
if [ -z "${FRAMEWORK_PROJECT:-}" ]; then
    echo "common.sh 只能在行为脚本中 source（需要 runner 注入 FRAMEWORK_PROJECT）" >&2
    exit 10
fi
set -a
# shellcheck disable=SC1091
. "$FRAMEWORK_PROJECT/config/project.env"
set +a

FW_ROOT="$FRAMEWORK_PROJECT"
FW_BUILD="$FRAMEWORK_PROJECT/build"
FW_FRAMEWORK_DIR="$FRAMEWORK_PROJECT/.framework"
ADAPTER_PY="$FRAMEWORK_PROJECT/$XD_VERSION_ADAPTER"

# 版本号 → 适配器计算的 versionCode
fw_version_code() {
    PYTHONDONTWRITEBYTECODE=1 python3 - "$ADAPTER_PY" "$1" <<'PY'
import importlib.util, sys
spec = importlib.util.spec_from_file_location("xd_version_adapter", sys.argv[1])
mod = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mod)
print(mod.Adapter().version_code(sys.argv[2]))
PY
}

# 当前时间（ISO8601 本地）
fw_now() { date '+%Y-%m-%dT%H:%M:%S%z'; }

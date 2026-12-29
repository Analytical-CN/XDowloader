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

# —— GitHub 发布辅助（token 只从文件/环境读取，不打印、不写进受版本控制文件） ——

# 读取发布令牌（XD_GH_TOKEN 环境变量优先，其次 XD_GH_TOKEN_FILE）
xd_gh_token() {
    local t="${XD_GH_TOKEN:-}"
    if [ -z "$t" ] && [ -f "${XD_GH_TOKEN_FILE:-}" ]; then
        t="$(tr -d '\r\n' < "$XD_GH_TOKEN_FILE")"
    fi
    printf '%s' "$t"
}

# 调用 tools/gh_release.py（令牌经环境变量 XD_GH_TOKEN_RAW 传入，不进命令行参数）
xd_gh() {
    XD_GH_TOKEN_RAW="$(xd_gh_token)" PYTHONDONTWRITEBYTECODE=1 python3 "$FW_ROOT/tools/gh_release.py" "$@"
}

# 带令牌头的 git push 到 GitHub（HTTPS Basic: x-access-token:<token>，不写进 git config/URL）
xd_gh_git_push() {
    local repo="$1" refspec="$2"; shift 2
    local tok auth
    tok="$(xd_gh_token)"
    [ -n "$tok" ] || { echo "缺少 GitHub 发布令牌" >&2; return 20; }
    auth="$(printf 'x-access-token:%s' "$tok" | base64 -w0)"
    # HTTP/1.1 + 低速超时：github.com 偶发 TLS 卡死时 20s 内快速失败，交给框架幂等重试（不长时间挂起）
    timeout 90 git -C "$FW_ROOT" \
        -c http.version=HTTP/1.1 \
        -c http.lowSpeedLimit=1000 -c http.lowSpeedTime=20 \
        -c http.extraHeader="Authorization: Basic $auth" \
        push "https://github.com/$repo.git" "$refspec" "$@"
}

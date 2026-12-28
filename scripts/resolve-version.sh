#!/usr/bin/env bash
# @behavior: resolve-version
# @reads: none
# @writes: none
# @side-effect: no
# @idempotent: yes
# 版本由框架经适配器计算并注入；本行为只确认并输出结果数据（规范 §5.3）。
source "${FRAMEWORK_BOOTSTRAP:?runner 未注入}"
emit "$(python3 - "$FRAMEWORK_VERSION" "$FRAMEWORK_CHANNEL" "$FRAMEWORK_BASELINE" <<'PY'
import json, sys
version, channel, baseline = sys.argv[1:4]
print(json.dumps({"version": version, "channel": channel, "baseline": baseline}, ensure_ascii=False))
PY
)"

#!/usr/bin/env bash
# @behavior: verify-authorization
# @requires: resolve-version
# @reads: none
# @writes: authorization
# @side-effect: no
# @idempotent: yes
# 发布授权校验（§0/§8）：按预配置凭据校验（.release/auth.json + 令牌），不现场询问。
source "${FRAMEWORK_BOOTSTRAP:?runner 未注入}"
# shellcheck disable=SC1091
source "$FRAMEWORK_PROJECT/lib/common.sh"
TOKEN="${XD_RELEASE_TOKEN:-}"
if [ -z "$TOKEN" ] && [ -f "$FW_ROOT/$XD_RELEASE_TOKEN_FILE" ]; then
  TOKEN="$(tr -d '\r\n' < "$FW_ROOT/$XD_RELEASE_TOKEN_FILE")"
fi
OUT="$(PYTHONDONTWRITEBYTECODE=1 python3 - "$FW_ROOT/$XD_RELEASE_AUTH_FILE" "$TOKEN" <<'PY'
import hashlib, json, sys
path, token = sys.argv[1], sys.argv[2]
try:
    cfg = json.load(open(path, encoding="utf-8"))
except Exception as e:
    print(json.dumps({"error": f"发布授权文件不可读: {path} ({e})"}, ensure_ascii=False)); sys.exit(0)
if not cfg.get("enabled"):
    print(json.dumps({"error": "发布授权未启用（release auth disabled）"}, ensure_ascii=False)); sys.exit(0)
if not token.strip():
    print(json.dumps({"error": "缺少发布令牌（XD_RELEASE_TOKEN 或授权令牌文件）"}, ensure_ascii=False)); sys.exit(0)
if cfg.get("token_sha256") != hashlib.sha256(token.strip().encode()).hexdigest():
    print(json.dumps({"error": "发布令牌不匹配（授权校验失败）"}, ensure_ascii=False)); sys.exit(0)
print(json.dumps({"authorized": True, "authorizer": cfg.get("authorizer", "release-auth")}, ensure_ascii=False))
PY
)"
if echo "$OUT" | grep -q '"error"'; then emit "$OUT"; exit 10; fi
emit "$OUT"

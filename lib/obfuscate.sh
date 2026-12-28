#!/usr/bin/env bash
# 工程公共库（lib/，非行为脚本，不被 runner 注册）：自研加固工具 apkshield 调用封装。
# obfuscate 与 build-release 共用同一组参数，避免 dev 包与正式候选的加固策略漂移。
#
# 用法（行为脚本 source common.sh 之后再 source 本文件）：
#   apkshield_protect <in.apk> <out.apk>
# 返回 0 成功；非 0 失败，原因写 stderr。调用方负责把 stdout 留给行为结果 JSON。
apkshield_protect() {
    local in_apk="$1" out_apk="$2"
    [ -x "$XD_JAVA" ] || { echo "找不到 java（XD_JAVA）" >&2; return 20; }
    [ -f "$XD_OBF_JAR" ] || { echo "找不到 apkshield CLI（XD_OBF_JAR，先跑 apkshield-src/build.sh）" >&2; return 20; }
    local ks="$FW_ROOT/$XD_OBF_KS"
    [ -f "$ks" ] || { echo "找不到签名 keystore（XD_OBF_KS）" >&2; return 20; }
    local req=()
    if [ -n "${XD_OBF_VMP_REQUIRE:-}" ]; then
        local rq="$FW_ROOT/$XD_OBF_VMP_REQUIRE"
        [ -f "$rq" ] || { echo "找不到 VMP 强制清单（XD_OBF_VMP_REQUIRE）" >&2; return 20; }
        req=(--vmp-require "$rq")
    fi
    # shellcheck disable=SC2086
    "$XD_JAVA" $XD_OBF_JVM_OPTS -jar "$XD_OBF_JAR" protect \
        --in "$in_apk" --out "$out_apk" \
        --ks "$ks" --ks-pass env:XD_OBF_KS_PASS --key-pass env:XD_OBF_KS_PASS \
        --ks-alias "$XD_OBF_KS_ALIAS" \
        --keep-so "$XD_OBF_KEEP_SO" "${req[@]}" $XD_OBF_EXTRA_ARGS
}

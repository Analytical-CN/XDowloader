#!/usr/bin/env python3
"""校验一个「正式版本身份」的候选 APK（dev 链 build-release / verify / release 链 verify-provenance 共用）。

用法: python3 tools/verify-release-apk.py <apk> <expected_version>
配置从 config/project.env 导出的环境变量读取（XD_*）。

输出一行 JSON：成功 {"ok":true,"version":...,"version_code":...,"sha256":...,"size":...}，
失败 {"error":"..."}（退出码 0，调用方按 error 字段判定，与其他行为脚本一致）。
"""
import hashlib
import importlib.util
import json
import os
import subprocess
import sys
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def fail(msg):
    print(json.dumps({"error": msg}, ensure_ascii=False))
    sys.exit(0)


def sha_file(p):
    h = hashlib.sha256()
    with open(p, "rb") as f:
        for c in iter(lambda: f.read(1 << 20), b""):
            h.update(c)
    return h.hexdigest()


def expected_code(version):
    spec = importlib.util.spec_from_file_location(
        "xd_release_adapter", ROOT / os.environ.get("XD_VERSION_ADAPTER", "adapters/version.py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod.Adapter().version_code(version)


def main():
    if len(sys.argv) != 3:
        fail("用法: verify-release-apk.py <apk> <version>")
    apk = Path(sys.argv[1])
    version = sys.argv[2]
    if not apk.is_file():
        fail(f"APK 不存在: {apk}")
    try:
        want_code = expected_code(version)
    except Exception as e:
        fail(f"版本号非法或 versionCode 计算失败: {version} ({e})")

    package = os.environ.get("XD_PACKAGE", "com.analytical.xdowloader")
    bt = Path(os.environ.get("XD_ANDROID_BT", ""))
    java = os.environ.get("XD_JAVA", "")
    aapt2 = bt / "aapt2"
    if not aapt2.is_file():
        fail(f"找不到 aapt2: {aapt2}")
    p = subprocess.run([str(aapt2), "dump", "badging", str(apk)], capture_output=True, text=True, timeout=60)
    if p.returncode != 0:
        fail("aapt2 dump badging 失败")
    badge = p.stdout
    if f"package: name='{package}'" not in badge:
        fail(f"APK 包名不符（期望 {package}）")
    if f"versionName='{version}'" not in badge:
        fail(f"APK versionName 不符（期望 {version}）")
    if f"versionCode='{want_code}'" not in badge:
        fail(f"APK versionCode 不符（期望 {want_code}）")

    apksigner = bt / "lib" / "apksigner.jar"
    if not Path(java).is_file() or not apksigner.is_file():
        fail("找不到 apksigner（XD_JAVA / build-tools）")
    p = subprocess.run([java, "-jar", str(apksigner), "verify", str(apk)],
                       capture_output=True, text=True, timeout=90)
    if p.returncode != 0:
        fail("APK 签名校验失败: " + (p.stderr or p.stdout)[-200:])

    with zipfile.ZipFile(apk) as z:
        names = set(z.namelist())
        for req in os.environ.get("XD_APK_REQUIRED", "").split():
            if req not in names:
                fail(f"APK 缺少 {req}")
        for mark in ("assets/pf/c", "assets/pf/d0", "lib/arm64-v8a/libpf.so"):
            if mark not in names:
                fail(f"APK 未加固（缺少 {mark}）")

    print(json.dumps({"ok": True, "version": version, "version_code": want_code,
                      "apk": str(apk), "sha256": sha_file(apk), "size": apk.stat().st_size},
                     ensure_ascii=False))


if __name__ == "__main__":
    main()

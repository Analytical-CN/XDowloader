#!/usr/bin/env python3
"""GitHub Releases 发布工具（release 链行为脚本调用；token 只从环境变量 XD_GH_TOKEN_RAW 读取，不落盘、不打印）。

子命令：
  auth-check        校验令牌身份 == 仓库 owner 且对仓库有推送权限
  ref-get           取远端分支头 sha（不存在输出空行）
  draft-upsert      建/复用草稿 Release（写 .framework/release-meta / draft-created）
  draft-delete      回滚：删除本次新建的草稿 Release
  assets-delete     回滚：删除草稿里本次上传的同名资产
  upload            上传版本化 APK + SHA256SUMS + update.json（生成 build/update.json）
  verify-assets     重新拉取 Release，逐资产校验大小与 sha256，并校验 update.json 内容
  publish           草稿转正式（make_latest）+ 复制正式 APK 到交付层 + 写本地发布记录
  unpublish         回滚 publish：删除本次发布（或恢复为草稿）+ 清理交付层副本与记录

约定：成功时 stdout 一行 JSON；失败时 stdout 一行 {"error":"..."} 并以退出码 1 结束（行为脚本负责转 emit）。
"""
import argparse
import hashlib
import json
import os
import shutil
import sys
import time
import urllib.error
import urllib.parse
import urllib.request

API = "https://api.github.com"


def token():
    t = (os.environ.get("XD_GH_TOKEN_RAW") or "").strip()
    if not t:
        fail("缺少 GitHub 发布令牌（环境变量 XD_GH_TOKEN_RAW 为空）")
    return t


def fail(msg):
    print(json.dumps({"error": msg}, ensure_ascii=False))
    sys.exit(1)


def sha_file(p):
    h = hashlib.sha256()
    with open(p, "rb") as f:
        for c in iter(lambda: f.read(1 << 20), b""):
            h.update(c)
    return h.hexdigest()


def sha_bytes(b):
    return hashlib.sha256(b).hexdigest()


def api(method, url, tok, body=None, raw=None, content_type=None, accept=None, timeout=40):
    """返回 (status, data)。data 为解析后的 JSON 或原始 bytes。网络异常返回 (0, {"message": str(e)})。"""
    h = {
        "Authorization": "Bearer " + tok,
        "Accept": accept or "application/vnd.github+json",
        "X-GitHub-Api-Version": "2022-11-28",
        "User-Agent": "xdowloader-release",
    }
    data = None
    if body is not None:
        data = json.dumps(body).encode("utf-8")
        h["Content-Type"] = "application/json"
    elif raw is not None:
        data = raw
        h["Content-Type"] = content_type or "application/octet-stream"
    req = urllib.request.Request(url, data=data, method=method, headers=h)
    try:
        with urllib.request.urlopen(req, timeout=timeout) as r:
            txt = r.read()
            if accept == "application/octet-stream":
                return r.status, txt
            if not txt:
                return r.status, None
            try:
                return r.status, json.loads(txt)
            except Exception:
                return r.status, txt
    except urllib.error.HTTPError as e:
        try:
            msg = e.read().decode("utf-8", "ignore")
        except Exception:
            msg = ""
        return e.code, {"message": msg[:300]}
    except Exception as e:  # 网络/超时
        return 0, {"message": str(e)}


def err_msg(data):
    if isinstance(data, dict):
        return str(data.get("message") or data.get("error") or data)[:300]
    return str(data)[:300]


def meta_path(root):
    return os.path.join(root, ".framework", "release-meta")


def marker_path(root):
    return os.path.join(root, ".framework", "draft-created")


def notes_path(root):
    return os.path.join(root, ".framework", "release-notes.txt")


def read_meta(root):
    p = meta_path(root)
    if not os.path.isfile(p):
        fail("缺少 .framework/release-meta（先执行 release-upsert）")
    lines = [x.rstrip("\n") for x in open(p, encoding="utf-8").read().splitlines()]
    while len(lines) < 3:
        lines.append("")
    return {"upload_url": lines[0], "id": lines[1], "draft": lines[2] == "true"}


def write_meta(root, upload_url, rid, draft):
    os.makedirs(os.path.join(root, ".framework"), exist_ok=True)
    open(meta_path(root), "w", encoding="utf-8").write(f"{upload_url}\n{rid}\n{'true' if draft else 'false'}\n")


def asset_apk_name(root, version):
    prefix = os.environ.get("XD_GH_ASSET_APK_PREFIX", "XDowloader-")
    return f"{prefix}{version}.apk"


def cmd_auth_check(a):
    tok = token()
    repo = a.repo
    owner = repo.split("/")[0]
    st, me = api("GET", f"{API}/user", tok, timeout=20)
    if st != 200:
        fail(f"GitHub 令牌校验失败（HTTP {st}）：{err_msg(me)}")
    login = me.get("login", "")
    if login.lower() != owner.lower():
        fail(f"令牌账号 {login} 与仓库 owner {owner} 不一致")
    st, r = api("GET", f"{API}/repos/{repo}", tok, timeout=20)
    if st != 200:
        fail(f"仓库 {repo} 不可访问（HTTP {st}）：{err_msg(r)}")
    perms = r.get("permissions") or {}
    if not (perms.get("push") or perms.get("admin") or perms.get("maintain")):
        fail(f"令牌对仓库 {repo} 无推送权限（permissions={perms}）")
    print(json.dumps({"authorized": True, "authorizer": login, "repo": repo, "can_push": True}, ensure_ascii=False))


def cmd_ref_get(a):
    tok = token()
    st, r = api("GET", f"{API}/repos/{a.repo}/git/ref/heads/{a.branch}", tok, timeout=20)
    if st == 200 and isinstance(r, dict):
        print(json.dumps({"sha": (r.get("object") or {}).get("sha", "")}))
    elif st == 404:
        print(json.dumps({"sha": ""}))
    else:
        fail(f"读取 GitHub 分支 {a.branch} 失败（HTTP {st}）：{err_msg(r)}")


def cmd_ref_delete(a):
    tok = token()
    st, r = api("DELETE", f"{API}/repos/{a.repo}/git/refs/heads/{a.branch}", tok, timeout=20)
    if st in (204, 422, 404):
        print(json.dumps({"deleted": True, "note": f"HTTP {st}"}))
    else:
        fail(f"删除 GitHub 分支 {a.branch} 失败（HTTP {st}）：{err_msg(r)}")


def _notes(a):
    p = a.notes_file or notes_path(a.root)
    if not os.path.isfile(p):
        fail(f"缺少发布说明文件: {p}")
    return open(p, encoding="utf-8").read().rstrip()


def cmd_draft_upsert(a):
    tok = token()
    note = _notes(a)
    tag = a.tag or ("v" + a.version)
    r = None
    tok_url = f"{API}/repos/{a.repo}/releases/tags/{urllib.parse.quote(tag)}"
    st, r = api("GET", tok_url, tok, timeout=20)
    created = False
    if st == 200 and isinstance(r, dict):
        if not r.get("draft"):
            fail(f"Release {tag} 已公开发布（id={r.get('id')}），拒绝重复发布")
        rid, upload_url, draft = r.get("id"), (r.get("upload_url") or "").split("{")[0], True
    elif st == 404:
        payload = {
            "tag_name": tag,
            "target_commitish": a.head or "master",
            "name": f"XDowloader {tag}",
            "body": note,
            "draft": True,
            "prerelease": False,
        }
        st, r = api("POST", f"{API}/repos/{a.repo}/releases", tok, body=payload, timeout=30)
        if st != 201 or not isinstance(r, dict) or not r.get("id"):
            fail(f"创建草稿 Release 失败（HTTP {st}）：{err_msg(r)}")
        rid, upload_url, draft = r.get("id"), (r.get("upload_url") or "").split("{")[0], True
        created = True
    else:
        fail(f"查询 Release {tag} 失败（HTTP {st}）：{err_msg(r)}")
    if not upload_url:
        fail("Release 缺少 upload_url")
    write_meta(a.root, upload_url, rid, draft)
    m = marker_path(a.root)
    if created:
        open(m, "w", encoding="utf-8").write("1\n")
    elif os.path.isfile(m):
        os.remove(m)  # 复用已有草稿：回滚时不应删除它
    # 本地记录
    pub = os.path.join(a.root, os.environ.get("XD_RELEASE_PUBLISH_DIR", ".release/publish"))
    d = os.path.join(pub, "drafts", a.version)
    os.makedirs(d, exist_ok=True)
    json.dump(
        {"version": a.version, "tag": tag, "repo": a.repo, "release_id": rid,
         "release_url": f"https://github.com/{a.repo}/releases/tag/{urllib.parse.quote(tag)}",
         "status": "draft", "created_at": time.strftime("%Y-%m-%dT%H:%M:%S%z")},
        open(os.path.join(d, "release.json"), "w", encoding="utf-8"), ensure_ascii=False, indent=2,
    )
    print(json.dumps({"release": "draft", "id": rid, "tag": tag, "created": created,
                      "target": f"github:{a.repo}"}, ensure_ascii=False))


def cmd_draft_delete(a):
    tok = token()
    m = marker_path(a.root)
    if not os.path.isfile(m):
        print(json.dumps({"rolled": "release-upsert", "note": "草稿非本次新建，保留"}))
        return
    meta = read_meta(a.root)
    st, r = api("DELETE", f"{API}/repos/{a.repo}/releases/{meta['id']}", tok, timeout=20)
    os.remove(m)
    for p in (meta_path(a.root),):
        if os.path.isfile(p):
            os.remove(p)
    if st not in (204, 404):
        fail(f"删除 GitHub 草稿 Release 失败（HTTP {st}）：{err_msg(r)}")
    print(json.dumps({"rolled": "release-upsert", "deleted_release": meta["id"]}))


def build_update_json(root, version, apk_name):
    cand = json.load(open(os.path.join(root, os.environ.get("XD_RELEASE_CANDIDATE", "build/release-candidate.json")), encoding="utf-8"))
    notes = ""
    nf = notes_path(root)
    if os.path.isfile(nf):
        notes = open(nf, encoding="utf-8").read().rstrip()
    tag = "v" + version
    return {
        "schema": 1,
        "app": "XDowloader",
        "version": version,
        "version_code": cand.get("version_code"),
        "tag": tag,
        "apk": apk_name,
        "size": cand.get("size"),
        "sha256": cand.get("sha256"),
        "released_at": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
        "notes": notes,
        "repo": os.environ.get("XD_GH_REPO", ""),
    }


def cmd_upload(a):
    tok = token()
    meta = read_meta(a.root)
    rid, upload_url = meta["id"], meta["upload_url"]
    apk_name = asset_apk_name(a.root, a.version)
    sums_name = os.environ.get("XD_GH_ASSET_SUMS", "SHA256SUMS")
    index_name = os.environ.get("XD_GH_INDEX_ASSET", "update.json")
    if not os.path.isfile(a.apk):
        fail(f"APK 产物不存在: {a.apk}")
    if not os.path.isfile(a.sums):
        fail(f"校验和文件不存在: {a.sums}")

    # 生成 update.json（本地留一份 build/update.json 供 verify-assets 比对）
    upd = build_update_json(a.root, a.version, apk_name)
    upd_path = a.update_json or os.path.join(a.root, "build", "update.json")
    os.makedirs(os.path.dirname(upd_path), exist_ok=True)
    with open(upd_path, "w", encoding="utf-8") as f:
        json.dump(upd, f, ensure_ascii=False, indent=2)
        f.write("\n")

    # 已有同名资产先删除（幂等重跑）
    st, rel = api("GET", f"{API}/repos/{a.repo}/releases/{rid}", tok, timeout=20)
    if st != 200 or not isinstance(rel, dict):
        fail(f"读取 Release {rid} 失败（HTTP {st}）：{err_msg(rel)}")
    existing = {x.get("name"): x.get("id") for x in rel.get("assets", [])}
    plan = [
        (a.apk, apk_name, "application/vnd.android.package-archive"),
        (a.sums, sums_name, "text/plain; charset=utf-8"),
        (upd_path, index_name, "application/json"),
    ]
    for _, name, _ in plan:
        aid = existing.get(name)
        if aid:
            dst, dr = api("DELETE", f"{API}/repos/{a.repo}/releases/assets/{aid}", tok, timeout=20)
            if dst not in (204, 404):
                fail(f"删除旧资产 {name} 失败（HTTP {dst}）：{err_msg(dr)}")

    uploaded = []
    for path, name, ctype in plan:
        data = open(path, "rb").read()
        url = f"{upload_url}?name={urllib.parse.quote(name)}"
        last = None
        for attempt in range(2):
            ust, ur = api("POST", url, tok, raw=data, content_type=ctype, timeout=180)
            if ust in (200, 201) and isinstance(ur, dict) and ur.get("id"):
                uploaded.append({"name": name, "id": ur.get("id"), "size": ur.get("size"), "state": ur.get("state")})
                last = None
                break
            last = f"HTTP {ust}：{err_msg(ur)}"
        if last:
            fail(f"上传资产 {name} 失败：{last}")
    print(json.dumps({"assets": [x["name"] for x in uploaded], "count": len(uploaded),
                      "release_id": rid, "target": f"github:{a.repo}"}, ensure_ascii=False))


def cmd_verify_assets(a):
    tok = token()
    meta = read_meta(a.root)
    rid = meta["id"]
    apk_name = asset_apk_name(a.root, a.version)
    sums_name = os.environ.get("XD_GH_ASSET_SUMS", "SHA256SUMS")
    index_name = os.environ.get("XD_GH_INDEX_ASSET", "update.json")
    st, rel = api("GET", f"{API}/repos/{a.repo}/releases/{rid}", tok, timeout=20)
    if st != 200 or not isinstance(rel, dict):
        fail(f"读取 Release {rid} 失败（HTTP {st}）：{err_msg(rel)}")
    assets = {x.get("name"): x for x in rel.get("assets", [])}
    upd_path = a.update_json or os.path.join(a.root, "build", "update.json")
    expected = [
        (a.apk, apk_name),
        (a.sums, sums_name),
        (upd_path, index_name),
    ]
    checked = []
    for local_path, name in expected:
        if not os.path.isfile(local_path):
            fail(f"本地文件缺失: {local_path}")
        asset = assets.get(name)
        if not asset:
            fail(f"Release 缺少资产: {name}")
        local_sha = sha_file(local_path)
        local_size = os.path.getsize(local_path)
        if int(asset.get("size") or 0) != local_size:
            fail(f"资产大小不符: {name}（远端 {asset.get('size')} / 本地 {local_size}）")
        digest = (asset.get("digest") or "").lower()
        if digest.startswith("sha256:"):
            if digest[7:] != local_sha:
                fail(f"资产 sha256 不符: {name}（远端 {digest[7:12]}… / 本地 {local_sha[:5]}…）")
            checked.append({"name": name, "size": local_size, "verified": "digest"})
        else:
            dst, raw = api("GET", f"{API}/repos/{a.repo}/releases/assets/{asset.get('id')}", tok,
                           accept="application/octet-stream", timeout=180)
            if dst != 200 or not isinstance(raw, (bytes, bytearray)):
                fail(f"下载资产 {name} 校验失败（HTTP {dst}）：{err_msg(raw)}")
            if sha_bytes(raw) != local_sha:
                fail(f"资产下载后 sha256 不符: {name}")
            checked.append({"name": name, "size": local_size, "verified": "download"})

    # update.json 内容自洽校验
    upd = json.load(open(upd_path, encoding="utf-8"))
    cand = json.load(open(os.path.join(a.root, os.environ.get("XD_RELEASE_CANDIDATE", "build/release-candidate.json")), encoding="utf-8"))
    if upd.get("version") != a.version or upd.get("tag") != "v" + a.version:
        fail("update.json 版本/tag 与本次发布不符")
    if upd.get("apk") != apk_name or int(upd.get("size") or 0) != os.path.getsize(a.apk):
        fail("update.json apk/size 与本地 APK 不符")
    if upd.get("sha256") != sha_file(a.apk) or upd.get("sha256") != cand.get("sha256"):
        fail("update.json sha256 与本地 APK/候选记录不符")
    sums_lines = [x.strip() for x in open(a.sums, encoding="utf-8").read().splitlines() if x.strip()]
    if sums_lines != [f"{sha_file(a.apk)}  {apk_name}"]:
        fail("SHA256SUMS 内容与本地 APK 不符")
    print(json.dumps({"assets": "ok", "count": len(checked), "release_id": rid,
                      "tag": "v" + a.version, "checked": checked}, ensure_ascii=False))


def cmd_assets_delete(a):
    """回滚 assets-upload：删除本次上传到草稿的同名资产（不删 Release 本身）。"""
    tok = token()
    meta = read_meta(a.root)
    rid = meta["id"]
    names = [asset_apk_name(a.root, a.version),
             os.environ.get("XD_GH_ASSET_SUMS", "SHA256SUMS"),
             os.environ.get("XD_GH_INDEX_ASSET", "update.json")]
    st, rel = api("GET", f"{API}/repos/{a.repo}/releases/{rid}", tok, timeout=20)
    if st == 200 and isinstance(rel, dict):
        for x in rel.get("assets", []):
            if x.get("name") in names and x.get("id"):
                api("DELETE", f"{API}/repos/{a.repo}/releases/assets/{x.get('id')}", tok, timeout=20)
    print(json.dumps({"rolled": "assets-upload", "release_id": rid}))


def cmd_publish(a):
    tok = token()
    meta = read_meta(a.root)
    rid = meta["id"]
    tag = a.tag or ("v" + a.version)
    st, r = api("PATCH", f"{API}/repos/{a.repo}/releases/{rid}", tok,
                body={"draft": False, "make_latest": "true"}, timeout=30)
    if st != 200 or not isinstance(r, dict) or r.get("draft"):
        fail(f"发布 Release 失败（HTTP {st}）：{err_msg(r)}")
    apk_name = asset_apk_name(a.root, a.version)
    cand = json.load(open(os.path.join(a.root, os.environ.get("XD_RELEASE_CANDIDATE", "build/release-candidate.json")), encoding="utf-8"))
    # 交付层副本（工作空间规则 R3：成品只放 交付/<项目短名>/，文件名带版本）
    deliver_dir = os.path.abspath(os.path.join(a.root, a.deliver_dir))
    os.makedirs(deliver_dir, exist_ok=True)
    dst = os.path.join(deliver_dir, apk_name)
    shutil.copy2(a.apk, dst)
    if sha_file(dst) != cand.get("sha256"):
        os.remove(dst)
        fail("交付层 APK 哈希与候选记录不一致")
    rel_url = f"https://github.com/{a.repo}/releases/tag/{urllib.parse.quote(tag)}"
    published_at = time.strftime("%Y-%m-%dT%H:%M:%S%z")
    # 本地发布记录（.release/publish/releases/<version>/release.json + index.json）
    pub = os.path.join(a.root, os.environ.get("XD_RELEASE_PUBLISH_DIR", ".release/publish"))
    final = os.path.join(pub, "releases", a.version)
    draft = os.path.join(pub, "drafts", a.version)
    if os.path.isdir(draft):
        if os.path.isdir(final):
            shutil.rmtree(final)
        shutil.move(draft, final)
    else:
        os.makedirs(final, exist_ok=True)
    rec = {
        "version": a.version, "tag": tag, "repo": a.repo, "release_id": rid,
        "release_url": rel_url, "apk": apk_name, "sha256": cand.get("sha256"),
        "size": cand.get("size"), "commit": a.head or "", "published_at": published_at,
        "deliver": os.path.relpath(dst, a.root),
    }
    json.dump(rec, open(os.path.join(final, "release.json"), "w", encoding="utf-8"), ensure_ascii=False, indent=2)
    idx_p = os.path.join(pub, "index.json")
    try:
        idx = json.load(open(idx_p, encoding="utf-8"))
    except Exception:
        idx = {"releases": []}
    rels = [x for x in idx.get("releases", []) if x.get("version") != a.version]
    rels.append({"version": a.version, "tag": tag, "repo": a.repo, "release_url": rel_url,
                 "published_at": published_at, "path": os.path.relpath(final, a.root)})
    idx["releases"] = rels
    idx["latest"] = a.version
    json.dump(idx, open(idx_p, "w", encoding="utf-8"), ensure_ascii=False, indent=2)
    json.dump({"version": a.version, "tag": tag, "release_url": rel_url, "deliver": dst},
              open(os.path.join(a.root, ".framework", ".last-publish-target.json"), "w", encoding="utf-8"),
              ensure_ascii=False)
    # 发布成功后清除草稿标记（此后链条成功，不可回滚）
    m = marker_path(a.root)
    if os.path.isfile(m):
        os.remove(m)
    print(json.dumps({"target": f"github:{a.repo}", "version": a.version, "tag": tag, "published": True,
                      "release_url": rel_url, "deliver": apk_name, "sha256": rec["sha256"]}, ensure_ascii=False))


def cmd_unpublish(a):
    tok = token()
    meta = read_meta(a.root)
    rid = meta["id"]
    marker = marker_path(a.root)
    apk_name = asset_apk_name(a.root, a.version)
    deliver_dir = os.path.abspath(os.path.join(a.root, a.deliver_dir))
    dst = os.path.join(deliver_dir, apk_name)
    if os.path.isfile(dst):
        os.remove(dst)
    # 本地发布记录回退
    pub = os.path.join(a.root, os.environ.get("XD_RELEASE_PUBLISH_DIR", ".release/publish"))
    for p in (os.path.join(pub, "releases", a.version), os.path.join(pub, "releases", ".tmp-" + a.version)):
        if os.path.isdir(p):
            shutil.rmtree(p, ignore_errors=True)
    idx_p = os.path.join(pub, "index.json")
    if os.path.isfile(idx_p):
        try:
            idx = json.load(open(idx_p, encoding="utf-8"))
            rels = [x for x in idx.get("releases", []) if x.get("version") != a.version]
            idx["releases"] = rels
            idx["latest"] = rels[-1]["version"] if rels else None
            json.dump(idx, open(idx_p, "w", encoding="utf-8"), ensure_ascii=False, indent=2)
        except Exception:
            pass
    if os.path.isfile(marker):
        st, r = api("DELETE", f"{API}/repos/{a.repo}/releases/{rid}", tok, timeout=20)
        if st not in (204, 404):
            fail(f"回滚删除 Release 失败（HTTP {st}）：{err_msg(r)}")
        os.remove(marker)
        print(json.dumps({"rolled": "publish", "deleted_release": rid}))
    else:
        st, r = api("PATCH", f"{API}/repos/{a.repo}/releases/{rid}", tok, body={"draft": True}, timeout=20)
        if st != 200:
            fail(f"回滚恢复草稿失败（HTTP {st}）：{err_msg(r)}")
        print(json.dumps({"rolled": "publish", "restored_draft": rid}))


def main():
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd", required=True)

    def add(name, fn, **opts):
        p = sub.add_parser(name)
        p.set_defaults(func=fn)
        for k, v in opts.items():
            if k == "flags":
                for f in v:
                    p.add_argument(f, action="store_true")
            else:
                p.add_argument("--" + k.replace("_", "-"), default=v)

    add("auth-check", cmd_auth_check, repo="")
    add("ref-get", cmd_ref_get, repo="", branch="master")
    add("ref-delete", cmd_ref_delete, repo="", branch="master")
    add("draft-upsert", cmd_draft_upsert, root=".", repo="", version="", tag="", notes_file="", head="")
    add("draft-delete", cmd_draft_delete, root=".", repo="")
    add("assets-delete", cmd_assets_delete, root=".", repo="", version="")
    add("upload", cmd_upload, root=".", repo="", version="", apk="", sums="", update_json="")
    add("verify-assets", cmd_verify_assets, root=".", repo="", version="", apk="", sums="", update_json="")
    add("publish", cmd_publish, root=".", repo="", version="", tag="", apk="", head="", deliver_dir="../交付/XDowloader")
    add("unpublish", cmd_unpublish, root=".", repo="", version="", deliver_dir="../交付/XDowloader")
    a = ap.parse_args()
    a.func(a)


if __name__ == "__main__":
    main()

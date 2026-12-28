"""XDowloader Android 版本适配器（发版链规范 §3）。

版本规则：
- version-state/baseline.json 存「当前稳定基线」（已发布版本号，形如 x.y.z，minor/patch≤99）。
- dev：基于当前基线递增序号，产出 `<baseline>-dev<N>`（N=1,2,…，无点号）；
  例如 0.1.8 → 0.1.8-dev1 → 0.1.8-dev2。
- release：发布当前基线的下一个版本号（patch+1，含进位）；例如 0.1.8-dev1 → 0.1.9。
  发布成功后框架 bump 基线到该正式版号（0.1.9）并归零游标，下一轮 dev 从 0.1.9-dev1 继续。
- versionCode（Android 单调编码，兼容安装/升级，绝不在 release→下一轮 dev 回退）：
  B = (major*10000 + minor*100 + patch) * 1000，取 resolve 归属的基线；
  dev = B + N（N ∈ [1, 499]），release = B + 999。
  例：0.1.8-dev12 (108012) < 0.1.9 (108999) < 0.1.9-dev1 (109001)。
  （历史手工构建的 0.1.8 为 108，小于任何新编码，可直接覆盖升级。）
- compare：全序 (归属基线数值, 通道 dev<release, 序号)。正式版归属「上一个基线」
  （即版本号数值 - 1，如 0.1.9→0.1.8、0.2.0→0.1.99），使同轮 dev < release、
  下一轮 dev > 本轮 release，全局严格单调（含 patch=99 进位边界）。
- 五个操作均为纯函数，不写文件、不发网络。
"""

import re


class Adapter:
    PAT = re.compile(r"^(\d+)\.(\d+)\.(\d+)(?:-dev\.?(\d+))?$")
    MAX_DEV_SEQ = 499

    def _parse_base(self, base: str):
        """校验 x.y.z（minor/patch≤99）并返回 (major, minor, patch)。"""
        m = re.fullmatch(r"(\d+)\.(\d+)\.(\d+)", base) if isinstance(base, str) else None
        if not m or int(m.group(2)) > 99 or int(m.group(3)) > 99:
            raise ValueError(f"基线非法（须为 x.y.z，minor/patch≤99）: {base}")
        return int(m.group(1)), int(m.group(2)), int(m.group(3))

    @staticmethod
    def _num(major: int, minor: int, patch: int) -> int:
        return major * 10000 + minor * 100 + patch

    @staticmethod
    def _fmt(n: int) -> str:
        return f"{n // 10000}.{(n // 100) % 100}.{n % 100}"

    def resolve(self, v: str):
        if not isinstance(v, str):
            return None
        m = self.PAT.match(v.strip())
        if not m:
            return None
        major, minor, patch = int(m.group(1)), int(m.group(2)), int(m.group(3))
        if minor > 99 or patch > 99:
            return None
        if m.group(4) is not None:
            seq = int(m.group(4))
            if seq < 1 or seq > self.MAX_DEV_SEQ:
                return None
            return {"baseline": f"{major}.{minor}.{patch}", "channel": "dev", "seq": seq}
        # 正式版归属「上一个基线」（版本号数值 - 1），0.0.0 无前驱视为非法。
        n = self._num(major, minor, patch) - 1
        if n < 0:
            return None
        return {"baseline": self._fmt(n), "channel": "release", "seq": 0}

    def validate(self, v: str) -> bool:
        return self.resolve(v) is not None

    def next(self, channel: str, cursor: dict) -> str:
        base = cursor["baseline"]
        self._parse_base(base)
        if channel == "dev":
            seq = int(cursor.get("dev_seq", 0)) + 1
            if seq > self.MAX_DEV_SEQ:
                raise ValueError(
                    f"dev 序号溢出（>{self.MAX_DEV_SEQ}）：需先 release 推进基线后再继续"
                )
            cursor["dev_seq"] = seq
            return f"{base}-dev{seq}"
        if channel == "release":
            cursor["rel_seq"] = int(cursor.get("rel_seq", 0)) + 1
            major, minor, patch = self._parse_base(base)
            return self._fmt(self._num(major, minor, patch) + 1)
        raise ValueError(f"未知通道: {channel}")

    def bump(self, baseline: str) -> str:
        """发布成功后推进基线：版本号 +1（与 next('release') 同号）。"""
        major, minor, patch = self._parse_base(baseline)
        return self._fmt(self._num(major, minor, patch) + 1)

    def compare(self, a: str, b: str) -> int:
        ra, rb = self.resolve(a), self.resolve(b)
        if ra is None or rb is None:
            raise ValueError(f"无法比较: {a}, {b}")
        ka = (
            self._num(*map(int, ra["baseline"].split("."))),
            0 if ra["channel"] == "dev" else 1,
            ra["seq"],
        )
        kb = (
            self._num(*map(int, rb["baseline"].split("."))),
            0 if rb["channel"] == "dev" else 1,
            rb["seq"],
        )
        return (ka > kb) - (ka < kb)

    def version_code(self, v: str) -> int:
        """Android versionCode 编码（供 build/verify 使用；不在五项接口内，纯函数）。"""
        r = self.resolve(v)
        if r is None:
            raise ValueError(f"无法编码 versionCode，非法版本: {v}")
        base = self._num(*map(int, r["baseline"].split("."))) * 1000
        return base + (r["seq"] if r["channel"] == "dev" else 999)

    def version_name(self, v: str) -> str:
        return v.strip()

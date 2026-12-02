#!/usr/bin/env python3
"""重新记录 `HareParse man` 的对拍 fixture（`tests/manual.rs` 用）。

用例表就在 `tests/manual.rs` 里（`check("名字", &[参数…])`），这里直接解析它，
不另存一份，避免两边走样。

    python tools/gen_man_fixtures.py            # 用仓库 build/bin 的二进制重录
    python tools/gen_man_fixtures.py --check    # 只报告哪些用例对不上

被驱动的二进制按 `HAREPARSE_BIN` → `build/bin/HareParse[.exe]` → `target/release/…`
的顺序查找（与 `tools/gen_cli_fixtures.py` 一致）。

注意：这些 fixture 在 v1.5.0 之前是「C++ 版实跑输出」，本身就带着当时的文档正文；
文档改了之后它必然过期——重录就是**接受当前输出作为新基线**，所以只在确认变化
是有意的时候跑。
"""

import os
import re
import shutil
import subprocess
import sys
import tempfile

ROOT = os.path.normpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
TEST = os.path.join(ROOT, "tests", "manual.rs")
FIXTURES = os.path.join(ROOT, "tests", "fixtures")

CALL = re.compile(r'check\("([^"]+)",\s*&\[([^\]]*)\]\)')


def exe_names():
    """候选可执行文件名。"""
    return ["HareParse.exe", "HareParse"] if os.name == "nt" else ["HareParse"]


def find_exe():
    """定位要被驱动的二进制。"""
    env = os.environ.get("HAREPARSE_BIN")
    if env:
        if not os.path.isfile(env):
            raise SystemExit("HAREPARSE_BIN 指向的文件不存在：%s" % env)
        return os.path.abspath(env)
    for sub in (("build", "bin"), ("target", "release"), ("target", "debug")):
        for name in exe_names():
            path = os.path.join(ROOT, *sub, name)
            if os.path.isfile(path):
                return path
    found = shutil.which("HareParse")
    if found:
        return found
    raise SystemExit("找不到 HareParse 可执行文件；先跑 `sh build.sh`")


def cases():
    """从 `tests/manual.rs` 解析用例表。"""
    with open(TEST, encoding="utf-8", newline="") as handle:
        text = handle.read().replace("\r\n", "\n")
    out = []
    for name, args in CALL.findall(text):
        items = re.findall(r'"([^"]*)"', args)
        out.append((name, items))
    if not out:
        raise SystemExit("tests/manual.rs 里没解析到 check(...) 用例")
    return out


def main():
    check_only = "--check" in sys.argv
    exe = find_exe()
    directory = tempfile.mkdtemp(prefix="hareparse_man_")
    stale = 0
    try:
        for name, args in cases():
            env = dict(os.environ)
            env.pop("HAREPARSE_LANG", None)
            done = subprocess.run(
                [exe, "man"] + args, cwd=ROOT, env=env, capture_output=True
            )
            rows = {
                "out": done.stdout.decode("utf-8").replace("\r\n", "\n"),
                "err": done.stderr.decode("utf-8").replace("\r\n", "\n"),
                "code": "%d\n" % done.returncode,
            }
            # 程序名归一成 <EXE>，与 tests/manual.rs 的比较规则一致
            for key in ("out", "err"):
                lines = []
                for line in rows[key].splitlines(keepends=True):
                    at = line.find("HareParse.exe")
                    if at < 0:
                        lines.append(line)
                        continue
                    head = line[:at]
                    cut = max(head.rfind(" "), head.rfind('"')) + 1
                    lines.append(line[:cut] + "<EXE>" + line[at + len("HareParse.exe"):])
                rows[key] = "".join(lines)
            for kind, content in rows.items():
                path = os.path.join(FIXTURES, "man_%s.%s" % (name, kind))
                current = None
                if os.path.exists(path):
                    with open(path, encoding="utf-8", newline="") as handle:
                        current = handle.read()
                if current == content:
                    continue
                stale += 1
                if check_only:
                    print("过期：%s" % os.path.relpath(path, ROOT))
                else:
                    with open(path, "w", encoding="utf-8", newline="\n") as handle:
                        handle.write(content)
    finally:
        shutil.rmtree(directory, ignore_errors=True)
    total = len(cases())
    if check_only:
        if stale:
            raise SystemExit("man fixture 有 %d 处与当前二进制不一致" % stale)
        print("man fixture 全是新的（%d 条用例）" % total)
        return
    print("已更新 %d 处（共 %d 条用例，二进制 %s）" % (stale, total, exe))


if __name__ == "__main__":
    main()

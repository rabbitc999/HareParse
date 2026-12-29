#!/usr/bin/env python3
"""【迁移期工具，v1.5.0 起不在正常构建链上】

从 C++ 版 `source/src/main.cpp` 的 `printUsage` 抽取命令行用法正文，生成
Rust 常量 `src/cli_usage.rs`。C++ 实现已在 v1.5.0 从仓库删除，所以这里
必须用 `HAREPARSE_CPP_ROOT` 指向一个 **v1.4.x 及更早的检出**：

    HAREPARSE_CPP_ROOT=/path/to/HareParse-1.4.7 python tools/legacy/embed_usage.py --check

命令行用法正文在 C++ 里是一串相邻的字符串字面量（中间夹着 `program`），
逐字重写一遍容易出错；这里按行解析 `<<` 拼接，把字符串字面量原样搬过来，
`program` 换成占位符 `@@PROGRAM@@`（Rust 侧用 `replace` 填程序名）。
"""

import os
import re
import sys

MARK_BEGIN = "    std::cout\n"   # 正文起点的上一行
MARK_END = '这种从 CSV 追加字面量别名的写法）见 doc/07-grammar-usage.md 与 doc/05-grammar.md。\\n";'

ESCAPES = {
    "n": "\n",
    "t": "\t",
    "r": "\r",
    "\\": "\\",
    '"': '"',
    "0": "\0",
}


def cpp_root():
    """定位 C++ 参照检出（必须由 HAREPARSE_CPP_ROOT 指定）。"""
    setting = os.environ.get("HAREPARSE_CPP_ROOT")
    if not setting:
        raise SystemExit(
            "请用 HAREPARSE_CPP_ROOT 指定一个 v1.4.x 及更早的 HareParse 检出"
            "（C++ 版 source/src/main.cpp 就在那里）。"
        )
    main_cpp = os.path.join(setting, "source", "src", "main.cpp")
    if not os.path.isfile(main_cpp):
        raise SystemExit("HAREPARSE_CPP_ROOT 下找不到 source/src/main.cpp：%s" % setting)
    return setting


def read_main():
    """读 `source/src/main.cpp` 的所有行。"""
    path = os.path.join(cpp_root(), "source", "src", "main.cpp")
    with open(path, "r", encoding="utf-8", newline="") as handle:
        return handle.read().replace("\r\n", "\n").split("\n")


def unescape(literal):
    """把 C++ 字符串字面量正文（已去掉首尾引号）还原成实际字符。"""
    out = []
    index = 0
    while index < len(literal):
        ch = literal[index]
        if ch == "\\" and index + 1 < len(literal):
            nxt = literal[index + 1]
            out.append(ESCAPES.get(nxt, nxt))
            index += 2
            continue
        out.append(ch)
        index += 1
    return "".join(out)


def body_lines(lines):
    """取出用法正文那一段（从 `std::cout` 下一行到最后一句）。"""
    start = None
    for index, line in enumerate(lines):
        if start is None and line + "\n" == MARK_BEGIN:
            start = index + 1
            break
    if start is None:
        raise SystemExit("找不到用法正文起点（std::cout）")
    end = None
    for index in range(start, len(lines)):
        if MARK_END in lines[index]:
            end = index
            break
    if end is None:
        raise SystemExit("找不到用法正文终点")
    return lines[start:end + 1]


def pieces(lines):
    """按 `<<` 切开每一行，还原字符串字面量与 `program` 插值。"""
    out = []
    for line in lines:
        text = line.strip()
        if not text.startswith("<<"):
            raise SystemExit("用法正文的行不以 << 开头：%r" % line)
        text = text[2:]
        for raw in text.split("<<"):
            item = raw.strip()
            if not item:
                continue
            if item == "program":
                out.append("@@PROGRAM@@")
                continue
            match = re.fullmatch(r'"(.*)";?', item, re.S)
            if not match:
                raise SystemExit("无法识别的片段：%r" % item)
            out.append(unescape(match.group(1)))
    return "".join(out)


def render(text):
    """生成 `src/cli_usage.rs` 的内容。"""
    if '"#' in text:
        raise SystemExit("正文里出现 '\"#'，不能用 r#\"…\"# 原始字符串")
    head = [
        "//! C++ 版 `printUsage` 的中文正文（由 `tools/legacy/embed_usage.py` 生成，勿手改）。",
        "//!",
        "//! 与 C++ 版逐字一致；`@@PROGRAM@@` 是程序名占位（对应 C++ 里的 `program`），",
        "//! 打印时用实际程序名替换。重新生成需要一个 v1.4.x 检出：",
        "//! `HAREPARSE_CPP_ROOT=<旧检出> python tools/legacy/embed_usage.py`。",
        "",
        "/// 中文用法正文（`@@PROGRAM@@` 为程序名占位）。",
        'pub const HELP_BODY_ZH: &str = r#"' + text + '"#;',
        "",
    ]
    return "\n".join(head)


def main():
    """入口。"""
    text = pieces(body_lines(read_main()))
    rendered = render(text)
    target = os.path.normpath(
        os.path.join(
            os.path.dirname(os.path.abspath(__file__)), "..", "..", "src", "cli_usage.rs"
        )
    )
    if "--check" in sys.argv:
        with open(target, "r", encoding="utf-8", newline="") as handle:
            current = handle.read().replace("\r\n", "\n")
        if current != rendered:
            raise SystemExit("src/cli_usage.rs 与 C++ 版不一致，请重新生成")
        print("用法正文一致")
        return
    with open(target, "w", encoding="utf-8", newline="\n") as handle:
        handle.write(rendered)
    print("已写出 %s（%d 字符）" % (target, len(text)))


if __name__ == "__main__":
    main()

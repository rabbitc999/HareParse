#!/usr/bin/env python3
"""【迁移期工具，v1.5.0 起不在正常构建链上】

把 C++ 版的 Unicode 属性数据表转成 Rust 源码。

输入（都在 `HAREPARSE_CPP_ROOT` 指向的 v1.4.x 检出里）：
  1. source/templates/regex_unicode_data.h.tmpl（PeUnicode* 扁平区间数组、
     PeUnicodeCasePairs 大小写折叠对、PeUnicodeProperty 的 strcmp 别名表）
  2. source/src/regex_dfa.cpp 里手写的 propertyRanges 粗粒度表（非 Unicode
     模式的 \\p{...} 用）

输出 src/regex_unicode_data.rs：静态区间表 + pe_unicode_property /
coarse_property_ranges 两个查表函数。数据值逐字节照搬，不做任何改写。

C++ 实现已在 v1.5.0 从仓库删除，数据本身冻结在 Unicode 17.0.0，所以这个脚本
平时不用跑；要按新版 Unicode 数据重生成时，先从历史 tag（v1.4.x）取回
`source/templates/regex_unicode_data.h.tmpl` 与 `source/src/regex_dfa.cpp`：

    git worktree add /tmp/hp-147 v1.4.7
    HAREPARSE_CPP_ROOT=/tmp/hp-147 python tools/legacy/gen_unicode_data.py
"""

import os
import re
import sys

ROOT = os.path.normpath(
    os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..")
)
OUT = os.path.join(ROOT, "src", "regex_unicode_data.rs")


def cpp_root():
    """定位 C++ 参照检出（必须由 HAREPARSE_CPP_ROOT 指定）。"""
    setting = os.environ.get("HAREPARSE_CPP_ROOT")
    if not setting:
        raise SystemExit(
            "请用 HAREPARSE_CPP_ROOT 指定一个 v1.4.x 及更早的 HareParse 检出"
            "（source/templates/regex_unicode_data.h.tmpl 与 source/src/regex_dfa.cpp 就在那里）。"
        )
    for rel in (
        os.path.join("source", "templates", "regex_unicode_data.h.tmpl"),
        os.path.join("source", "src", "regex_dfa.cpp"),
    ):
        if not os.path.isfile(os.path.join(setting, rel)):
            raise SystemExit("HAREPARSE_CPP_ROOT 下找不到 %s：%s" % (rel, setting))
    return setting



def snake_upper(name: str) -> str:
    """PeUnicodeLu -> PE_UNICODE_LU，PeUnicodeWhite_Space -> PE_UNICODE_WHITE_SPACE。"""
    assert name.startswith("PeUnicode"), name
    body = name[len("PeUnicode"):]
    # 在小写->大写、大写序列开头处插下划线
    out = []
    for i, ch in enumerate(body):
        if ch.isupper() and i > 0 and (body[i - 1].islower() or body[i - 1].isdigit()):
            out.append("_")
        out.append(ch)
    return "PE_UNICODE_" + "".join(out).upper()


def main() -> None:
    """脚本入口：生成 Unicode 数据表。"""
    root = cpp_root()
    text = open(
        os.path.join(root, "source", "templates", "regex_unicode_data.h.tmpl"),
        encoding="utf-8",
    ).read()
    cpp = open(os.path.join(root, "source", "src", "regex_dfa.cpp"), encoding="utf-8").read()

    arrays: dict[str, list[tuple[int, int]]] = {}

    # 扁平数组：static const uint32_t PeUnicodeXxx[] = { 0x41u, 0x5Au, ... };
    for m in re.finditer(
        r"static const uint32_t (Pe\w+)\[\]\s*=\s*\{(.*?)\};", text, re.S
    ):
        name = m.group(1)
        body = m.group(2)
        nums = re.findall(r"0x[0-9A-Fa-f]+u|\d+u", body)
        values = [int(n.rstrip("u"), 16 if n.lower().startswith("0x") else 10) for n in nums]
        assert len(values) % 2 == 0, name
        pairs = [(values[i], values[i + 1]) for i in range(0, len(values), 2)]
        arrays[name] = pairs

    # 二维数组：PeUnicodeCasePairs[][2] = { { 0x41u, 0x61u }, ... };
    m = re.finditer(
        r"static const uint32_t (Pe\w+)\[\]\[2\]\s*=\s*\{(.*?)\};", text, re.S
    )
    for m2 in m:
        name = m2.group(1)
        pairs = [
            (int(a.rstrip("u"), 16 if a.lower().startswith("0x") else 10),
             int(b.rstrip("u"), 16 if b.lower().startswith("0x") else 10))
            for a, b in re.findall(r"\{\s*(0x[0-9A-Fa-f]+u|\d+u)\s*,\s*(0x[0-9A-Fa-f]+u|\d+u)\s*\}", m2.group(2))
        ]
        arrays[name] = pairs

    assert "PeUnicodeCasePairs" in arrays

    # 别名表：strcmp(name, "Lu") == 0 || strcmp(name, "Uppercase_Letter") == 0)
    #   { *count = sizeof(PeUnicodeLu) / ...; return PeUnicodeLu; }
    aliases: list[tuple[list[str], str]] = []
    for m in re.finditer(
        r'if \((.*?)\) \{ \*count = sizeof\((Pe\w+)\)', text
    ):
        names = re.findall(r'strcmp\(name, "([^"]+)"\)', m.group(1))
        target = m.group(2)
        assert target in arrays, target
        aliases.append((names, target))

    # 手写粗粒度表（regex_dfa.cpp 的 propertyRanges）
    coarse: dict[str, list[tuple[int, int]]] = {}
    block = cpp[cpp.index("bool propertyRanges"):cpp.index("bool posixClassRanges")]
    for m in re.finditer(
        r'if \(((?:\(name == "\w+"\)(?: \|\| )?)+)\)\s*\{\s*out = \{(.*?)\};\s*return true;',
        block, re.S,
    ):
        primary = re.findall(r'\(name == "(\w+)"\)', m.group(1))[0]
        pairs = [
            (int(a.rstrip("u"), 16 if a.lower().startswith("0x") else 10),
             int(b.rstrip("u"), 16 if b.lower().startswith("0x") else 10))
            for a, b in re.findall(
                r"\{\s*(0x[0-9A-Fa-f]+u|\d+u)\s*,\s*(0x[0-9A-Fa-f]+u|\d+u)\s*\}",
                m.group(2),
            )
        ]
        coarse[primary] = pairs
    assert set(coarse) == {"L", "Lu", "Ll", "N", "Nd", "Z", "Zs", "P", "S", "C"}, sorted(coarse)

    lines: list[str] = []
    lines.append("//! Unicode 17.0.0 码点属性数据（生成文件，勿手改）。")
    lines.append("//!")
    lines.append("//! 由 tools/legacy/gen_unicode_data.py 从 C++ 版（v1.4.x）的")
    lines.append("//! `source/templates/regex_unicode_data.h.tmpl` 与 `regex_dfa.cpp`")
    lines.append("//! 手写粗粒度表机械转换而来；数据值与 C++ 版逐项一致。")
    lines.append("//!")
    lines.append("//! 数据本身是冻结的（Unicode 17.0.0）：C++ 实现已在 v1.5.0 删除，")
    lines.append("//! 平时不需要重新生成，改这份文件就是改唯一来源。")
    lines.append("//!")
    lines.append("//! UNICODE LICENSE V3：数据来自 Unicode Data Files，授权条款见 Unicode 官方")
    lines.append("//! 许可（https://www.unicode.org/license.txt）。")
    lines.append("")
    lines.append("#![allow(clippy::excessive_precision)]")
    lines.append("")

    order = []
    for name in arrays:
        if name != "PeUnicodeCasePairs":
            order.append(name)
    for name in order:
        rust_name = snake_upper(name)
        lines.append(f"/// `{name[9:]}` 码点区间表（闭区间对）。")
        lines.append(f"pub static {rust_name}: &[(u32, u32)] = &[")
        for a, b in arrays[name]:
            lines.append(f"    (0x{a:X}, 0x{b:X}),")
        lines.append("];")
        lines.append("")

    lines.append("/// 简单大小写折叠对（首列已排序，供二分 / 扫描使用）。")
    lines.append("pub static PE_UNICODE_CASE_PAIRS: &[(u32, u32)] = &[")
    for a, b in arrays["PeUnicodeCasePairs"]:
        lines.append(f"    (0x{a:X}, 0x{b:X}),")
    lines.append("];")
    lines.append("")

    lines.append("/// Unicode 属性查表（与 C++ 版 `PeUnicodeProperty` 的别名表一致）。")
    lines.append("pub fn pe_unicode_property(name: &str) -> Option<&'static [(u32, u32)]> {")
    lines.append("    match name {")
    for names, target in aliases:
        arms = " | ".join(f'"{n}"' for n in names)
        lines.append(f"        {arms} => Some({snake_upper(target)}),")
    lines.append("        _ => None,")
    lines.append("    }")
    lines.append("}")
    lines.append("")

    lines.append("/// 非 Unicode 模式的粗粒度属性表（C++ 版 `propertyRanges` 的手写数据）。")
    lines.append("pub fn coarse_property_ranges(name: &str) -> Option<&'static [(u32, u32)]> {")
    lines.append("    match name {")
    for primary, pairs in coarse.items():
        lines.append(f"        \"{primary}\" => Some(&[")
        for a, b in pairs:
            lines.append(f"            (0x{a:X}, 0x{b:X}),")
        lines.append("        ]),")
    lines.append("        _ => None,")
    lines.append("    }")
    lines.append("}")
    lines.append("")

    with open(OUT, "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(lines))
    print(f"写出 {OUT}：{len(order)} 个属性表，{len(aliases)} 组别名，"
          f"{len(arrays['PeUnicodeCasePairs'])} 个折叠对，粗粒度表 {len(coarse)} 项")


if __name__ == "__main__":
    sys.exit(main())

#!/usr/bin/env python3
"""校验并内嵌 HareParse 的中英双语消息，生成 Rust 消息表。

与 C++ 版 tools/embed_hareparse_i18n.py 同一套校验与排序规则：
目录格式是 `中文|English`；`|` 左侧既是运行时查找的键，也是中文原文；
按 UTF-8 字节排序，供运行时二分查找。
"""

import json
import re
import sys
from pathlib import Path

TSV = Path(__file__).resolve().parents[1] / "i18n" / "messages.tsv"
OUT = Path(__file__).resolve().parents[1] / "src" / "i18n_messages.rs"


def load() -> dict[str, str]:
    """读取中英双语消息；保持 printf 参数顺序和换行原样。"""
    rows: dict[str, str] = {}
    for line in TSV.read_text(encoding="utf-8-sig").splitlines():
        if not line or line.startswith("#"):
            continue
        parts = [
            x.replace(r"\p", "|").replace(r"\n", "\n").replace(r"\x20", " ")
            for x in line.split("|")
        ]
        if len(parts) != 2 or not all(parts):
            raise ValueError(f"消息需要两个非空字段：{line}")
        if parts[0] in rows and rows[parts[0]] != parts[1]:
            raise ValueError(f"重复键：{parts[0]}")
        # 中英两版的 printf 格式符必须逐一对应，否则运行时按序填参会错位甚至崩溃。
        formats = lambda s: re.findall(
            r"%(?:[-+ #0]*\d*(?:\.\d+)?(?:z|ll|l|h)?[sduifgxX])(?![A-Za-z_])", s
        )
        if formats(parts[0]) != formats(parts[1]):
            raise ValueError(f"格式参数不一致：{line}")
        # 命名占位符集合也要一致，保证模板按名字取值时两版都可解析。
        placeholders = lambda value: set(
            re.findall(r"\{([A-Za-z_][A-Za-z_0-9]*)\}", value)
        )
        if placeholders(parts[0]) != placeholders(parts[1]):
            raise ValueError(f"命名占位符不一致：{line}")
        rows[parts[0]] = parts[1]
    return rows


def quote(text: str) -> str:
    """Rust 字符串字面量转义（含 \n / \t / 反斜杠 / 引号）。"""
    return json.dumps(text, ensure_ascii=False)


def main() -> None:
    """脚本入口：生成国际化消息源文件。"""
    rows = load()
    lines = []
    lines.append("//! 自动生成的中英双语消息表（生成文件，勿手改）。")
    lines.append("//!")
    lines.append("//! 由 tools/gen_i18n.py 从 `i18n/messages.tsv` 生成；")
    lines.append("//! 按 UTF-8 字节排序，运行时按中文键二分查找。")
    lines.append("")
    lines.append("/// (中文键, English) 消息对，按中文键的 UTF-8 字节排序。")
    lines.append("pub static MESSAGES: &[(&str, &str)] = &[")
    for key in sorted(rows, key=lambda value: value.encode("utf-8")):
        lines.append(f"    ({quote(key)}, {quote(rows[key])}),")
    lines.append("];")
    lines.append("")
    OUT.write_text("\n".join(lines), encoding="utf-8", newline="\n")
    print(f"embedded {len(rows)} Chinese / English messages -> {OUT}")


if __name__ == "__main__":
    sys.exit(main())

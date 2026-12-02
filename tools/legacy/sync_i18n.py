#!/usr/bin/env python3
"""【迁移期工具，v1.5.0 起不在正常构建链上】

把 C++ 版内嵌消息表同步回 Rust 的 `i18n/messages.tsv`。

C++ 运行期用的是生成产物 `source/include/HareParse/i18n_messages.hpp`（同一个
`messages.tsv` 编出来的表），二进制里印出来的英文就是它的内容；Rust 侧那份
`i18n/messages.tsv` 偶尔会落后于这个头文件，于是英文帮助文本对不上。这里按
`embed_hareparse_i18n.py` 的编码规则（`\\p` = 竖线、`\\n` = 换行、`\\x20` =
行尾空格）把 hpp 还原成 tsv，再跑 `tools/gen_i18n.py` 生成 Rust 表。

C++ 实现已在 v1.5.0 从仓库删除，所以这里必须用 `HAREPARSE_CPP_ROOT` 指向一个
v1.4.x 及更早的检出。（`i18n/messages.tsv` 现在是唯一权威来源，日常改文案直接
改它再跑 `tools/gen_i18n.py` 即可。）

用法：
    HAREPARSE_CPP_ROOT=<旧检出> python tools/legacy/sync_i18n.py          # 覆盖 i18n/messages.tsv
    HAREPARSE_CPP_ROOT=<旧检出> python tools/legacy/sync_i18n.py --check  # 只报告差异，不写文件
"""

import json
import os
import sys

ROOT = os.path.normpath(
    os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..")
)
BS = chr(92)
QUOTE = chr(34)


def cpp_root():
    """定位 C++ 参照检出（必须由 HAREPARSE_CPP_ROOT 指定）。"""
    setting = os.environ.get("HAREPARSE_CPP_ROOT")
    if not setting:
        raise SystemExit(
            "请用 HAREPARSE_CPP_ROOT 指定一个 v1.4.x 及更早的 HareParse 检出"
            "（C++ 版 source/include/HareParse/i18n_messages.hpp 就在那里）。"
        )
    header = os.path.join(setting, "source", "include", "HareParse", "i18n_messages.hpp")
    if not os.path.isfile(header):
        raise SystemExit("HAREPARSE_CPP_ROOT 下找不到 i18n_messages.hpp：%s" % setting)
    return setting


def read_pairs():
    """解析 C++ 消息头，按 UTF-8 字节序返回 (中文, 英文) 列表。"""
    path = os.path.join(
        cpp_root(), "source", "include", "HareParse", "i18n_messages.hpp"
    )
    text = open(path, encoding="utf-8").read()
    pairs = []
    for line in text.splitlines():
        line = line.strip()
        if not line.startswith("{"):
            continue
        body = line[1:]
        # 逐个取出两个 JSON 字符串字面量
        fields = []
        index = 0
        while index < len(body) and len(fields) < 2:
            while index < len(body) and body[index] in " ,":
                index += 1
            if index >= len(body) or body[index] != QUOTE:
                break
            start = index
            index += 1
            while index < len(body):
                if body[index] == BS:
                    index += 2
                    continue
                if body[index] == QUOTE:
                    index += 1
                    break
                index += 1
            fields.append(json.loads(body[start:index]))
        if len(fields) != 2:
            raise SystemExit("无法解析的消息行：%r" % line)
        pairs.append((fields[0], fields[1]))
    return pairs


def encode(text):
    """把消息正文编码成 tsv 字段。"""
    out = text.replace("|", BS + "p").replace("\n", BS + "n")
    stripped = out.rstrip(" ")
    return stripped + (BS + "x20") * (len(out) - len(stripped))


def render(pairs):
    """生成 tsv 全文。"""
    rows = [encode(chinese) + "|" + encode(english) for chinese, english in pairs]
    head = "# 中文|English；\\n 为换行，\\p 为竖线，\\x20 为尾部空格。\n"
    return head + "".join(row + "\n" for row in rows)


def main():
    """入口。"""
    pairs = read_pairs()
    rendered = render(pairs)
    target = os.path.join(ROOT, "i18n", "messages.tsv")
    with open(target, encoding="utf-8", newline="") as handle:
        current = handle.read().replace("\r\n", "\n")
    if "--check" in sys.argv:
        if current != rendered:
            print("i18n/messages.tsv 与 C++ 内嵌表不一致，请重新生成")
            raise SystemExit(1)
        print("消息表一致（%d 条）" % len(pairs))
        return
    if current == rendered:
        print("消息表已是最新（%d 条）" % len(pairs))
        return
    with open(target, "w", encoding="utf-8", newline="\n") as handle:
        handle.write(rendered)
    print("已同步 %d 条消息 -> %s" % (len(pairs), target))


if __name__ == "__main__":
    main()

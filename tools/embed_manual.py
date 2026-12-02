#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""把 `doc/` 文档、`doc/en/` 英文版与示例清单内联成 Rust 源码（仅构建期使用）。

对应 C++ 版 `tools/embed_manual.py`：同一套抽取规则（页面元信息、`%指令` 表、
模式矩阵、目标语言表、示例清单），产物换成 `src/manual_data.rs`，供
`HareParse man` 子命令在终端离线查询。

与 C++ 版的差别只在**正文的存放方式**：C++ 把全部正文拼成一段再用
`library/lztext` 压缩内联；Rust 版没有这个附属库，改成 `include_str!` 直接
把 Markdown 原文编进可执行文件——同样是「运行时不读仓库文件」，但改文档
之后重新编译即可，不用再跑压缩工具。元信息（标题 / 摘要 / 表格抽取结果）
照旧由本脚本生成。

    python tools/embed_manual.py
"""

import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
DOC_DIR = os.path.join(ROOT, "doc")
EN_DIR = os.path.join(DOC_DIR, "en")
MANIFEST = os.path.join(ROOT, "example", "manifest.tsv")
OUT_RS = os.path.join(ROOT, "src", "manual_data.rs")

#: 十六种生成模式名，顺序与文档矩阵表一致（`src/analysis_mode.rs` 也认这一组）。
MODE_NAMES = ["ll0", "ll1", "llk", "lr0", "slr", "slrk", "lalr", "lalrk",
              "lr1", "lrk", "ielr", "glr", "earley", "cyk", "dd", "lex"]


def read_text(path):
    """读一份 UTF-8 文本并把换行归一成 LF（仓库开了 core.autocrlf）。"""
    with open(path, "r", encoding="utf-8", errors="replace") as handle:
        return handle.read().replace("\r\n", "\n").replace("\r", "\n")


def plain(text):
    """去掉 Markdown 行内标记，留出能放进一行的纯文本摘要。

    只处理反引号、链接与星号强调：下划线在标识符里太常见（`INT_MAX`、
    `FIRST_k`），当成强调处理会把名字吃坏。
    """
    text = re.sub(r"`([^`]*)`", r"\1", text)
    text = re.sub(r"\[([^\]]*)\]\([^)]*\)", r"\1", text)
    text = re.sub(r"\*\*\*([^*]+)\*\*\*", r"\1", text)
    text = re.sub(r"\*\*([^*]+)\*\*", r"\1", text)
    text = re.sub(r"\*([^*\n]+)\*", r"\1", text)
    text = text.replace("\\|", "|").replace("&nbsp;", " ")
    text = re.sub(r"<br\s*/?>", " ", text)
    return re.sub(r"\s+", " ", text).strip()


def page_summary(body, title):
    """取正文里第一段能当摘要的普通文字（跳过标题、引用、表格、代码块、列表）。"""
    in_fence = False
    for line in body.split("\n"):
        stripped = line.strip()
        if stripped.startswith("```"):
            in_fence = not in_fence
            continue
        if in_fence or not stripped:
            continue
        if stripped.startswith(("#", ">", "|", "-", "*", "+", "<", "!", "[")):
            continue
        if stripped == title:
            continue
        text = plain(stripped)
        if len(text) >= 8:
            return text[:200] + ("…" if len(text) > 200 else "")
    return ""


def page_title(body, fallback):
    """取正文里第一个一级标题。"""
    for line in body.split("\n"):
        if line.startswith("# "):
            return plain(line[2:])
    return fallback


def pages():
    """按「索引优先、再按编号」排序收集文档页。"""
    result = []
    for name in sorted(os.listdir(DOC_DIR)):
        if not name.endswith(".md"):
            continue
        body = read_text(os.path.join(DOC_DIR, name))
        stem = name[:-3]
        title = page_title(body, name)
        english = ""
        english_path = os.path.join(EN_DIR, name)
        if os.path.isfile(english_path):
            english = read_text(english_path)
        # 有英文版时也取英文标题：`man --lang en` 的目录与页头得是英文，
        # 不然正文切了语言、标题还留在中文。
        result.append(dict(stem=stem, file=name, title=title,
                           titleEn=page_title(english, "") if english else "",
                           summary=page_summary(body, title), en=english))
    # 短编号只发给第一份同号文件（本仓库里 09 有两份），免得 `man 09` 指向不定。
    used = set()
    for page in result:
        match = re.match(r"^(\d+)-", page["stem"])
        number = match.group(1) if match else ""
        if number and number not in used:
            used.add(number)
            page["id"] = number
        else:
            page["id"] = ""

    def order(page):
        """索引页排最前，其余按短编号、再按文件名。"""
        if page["stem"].lower() == "readme":
            return (0, 0, page["stem"])
        return (1, int(page["id"]) if page["id"] else 999, page["stem"])

    result.sort(key=order)
    return result


def tables(path):
    """把一份 Markdown 里的表格拆成「表头 -> 行」的列表。

    单元格里的 `\\|` 是转义过的竖线（`doc/11-grammar-usage.md` 的字面量表格
    里到处都是），只按没转义的 `|` 切。
    """
    if not os.path.isfile(path):
        return []
    result = []
    header = None
    for line in read_text(path).split("\n"):
        stripped = line.strip()
        if stripped.startswith("|") and stripped.endswith("|"):
            cells = [cell.strip() for cell in re.split(r"(?<!\\)\|", stripped)[1:-1]]
            if header is None:
                header = cells
            elif all(re.fullmatch(r":?-{2,}:?", cell) for cell in cells):
                continue
            else:
                result.append((header, cells))
        else:
            header = None
    return result


def directives():
    """从 `doc/11-grammar-usage.md` 与英文版抽 `%指令`，按指令名对齐中英说明。"""
    found = {}

    def collect(path, key):
        for _, cells in tables(path):
            if len(cells) < 2 or "%" not in cells[0]:
                continue
            match = re.match(r"`(%[A-Za-z_][A-Za-z0-9_]*)", cells[0])
            if not match:
                continue
            name = match.group(1)
            entry = found.setdefault(name, dict(name=name, usage="", summary="", summaryEn=""))
            if not entry["usage"]:
                entry["usage"] = plain(cells[0])
            if not entry[key]:
                entry[key] = plain(cells[-1])

    collect(os.path.join(DOC_DIR, "11-grammar-usage.md"), "summary")
    collect(os.path.join(EN_DIR, "11-grammar-usage.md"), "summaryEn")
    return [found[name] for name in sorted(found)]


def mode_matrix(path):
    r"""读支持矩阵：表头给目标语言，行给模式。

    返回（语言表, 模式名 -> 算法或用途）。表头那一行的数据行（`ll0`）也要
    收进模式表，所以见到表头只是记下语言，不跳过这一行。
    """
    languages = []
    totals = []
    descriptions = {}
    for header, cells in tables(path):
        if len(cells) < 3 or len(header) != len(cells):
            continue
        first = plain(header[0]) if header else ""
        isMatrix = "模式" in first or first.lower().startswith("mode")
        if not languages:
            # 矩阵的第一条数据行是 `ll0`；靠它确认这确实是要找的那张表。
            if not isMatrix or plain(cells[0]).lower() != MODE_NAMES[0]:
                continue
            for cell in header[2:]:
                match = re.search(r"`([A-Za-z][A-Za-z0-9]*)`", cell)
                label = plain(re.sub(r"`[^`]*`", "", cell)).strip()
                languages.append(dict(name=match.group(1) if match else "",
                                      usage=label if label.isascii() else "",
                                      summary="", summaryEn=""))
            if len(languages) < 3:
                languages = []
                continue
        total = plain(cells[0])
        if "合计" in total or total.lower().startswith("total"):
            totals = [plain(cell) for cell in cells[2:]]
            continue
        name = plain(cells[0]).lower()
        if name in MODE_NAMES:
            descriptions.setdefault(name, plain(cells[1]))
    for index, language in enumerate(languages):
        count = totals[index] if index < len(totals) else ""
        if language["name"] == "gram":
            language["summary"] = "文法导出档：只写文法原文与 RESULT.md，不生成解析器"
            language["summaryEn"] = "Grammar export: writes the grammar text and RESULT.md only; no parser"
        elif count:
            language["summary"] = "支持 %s 种模式中的 %s 种" % (len(MODE_NAMES), count)
            language["summaryEn"] = "Supports %s of the %s modes" % (count, len(MODE_NAMES))
    return languages, descriptions


def modes():
    """模式名与算法取自支持矩阵；用途一句取自模式文档（中英各一遍）。"""
    _, descriptions = mode_matrix(os.path.join(DOC_DIR, "10-language-mode-support.md"))
    _, descriptions_en = mode_matrix(os.path.join(EN_DIR, "10-language-mode-support.md"))
    purposes, purposes_en = {}, {}
    for path, target in ((os.path.join(DOC_DIR, "08-modes.md"), purposes),
                         (os.path.join(EN_DIR, "08-modes.md"), purposes_en)):
        for _, cells in tables(path):
            if len(cells) >= 3:
                name = plain(cells[0]).lower()
                if name in MODE_NAMES:
                    target.setdefault(name, plain(cells[-1]))
    result = []
    for name in MODE_NAMES:
        summary = purposes.get(name, "") or descriptions.get(name, "")
        summary_en = purposes_en.get(name, "") or descriptions_en.get(name, "")
        result.append(dict(name=name, usage=descriptions.get(name, ""),
                           summary=summary, summaryEn=summary_en))
    return result


def examples():
    """读 `example/manifest.tsv`：示例名、验证过的语言档与固定输入。"""
    result = []
    if not os.path.isfile(MANIFEST):
        return result
    with open(MANIFEST, "r", encoding="utf-8", errors="replace") as handle:
        for line in handle:
            if line.startswith("#") or not line.strip():
                continue
            cells = line.rstrip("\n").split("\t")
            if len(cells) < 2 or not cells[0].strip():
                continue
            result.append(dict(name=cells[0].strip(), usage=cells[1].strip(),
                               summary=cells[2].strip() if len(cells) > 2 else "",
                               summaryEn=""))
    return result


def quote(text):
    """Rust 字符串字面量（转义反斜线、引号与控制字符，中文按 UTF-8 原样写入）。"""
    out = ['"']
    for ch in text:
        if ch == '"':
            out.append('\\"')
        elif ch == "\\":
            out.append("\\\\")
        elif ch == "\n":
            out.append("\\n")
        elif ch == "\r":
            out.append("\\r")
        elif ch == "\t":
            out.append("\\t")
        elif ord(ch) < 0x20:
            out.append("\\u{%x}" % ord(ch))
        else:
            out.append(ch)
    out.append('"')
    return "".join(out)


def pages_array(entries):
    """把文档页元信息写成 Rust 记录表。"""
    lines = ["/// 全部文档页（索引页排最前，其余按短编号）。",
             "pub static PAGES: &[ManualPage] = &["]
    for entry in entries:
        lines.append("    ManualPage {")
        lines.append("        id: %s," % quote(entry["id"]))
        lines.append("        stem: %s," % quote(entry["stem"]))
        lines.append("        file: %s," % quote(entry["file"]))
        lines.append("        title: %s," % quote(entry["title"]))
        lines.append("        title_en: %s," % quote(entry["titleEn"]))
        lines.append("        summary: %s," % quote(entry["summary"]))
        lines.append("        has_english: %s," % ("true" if entry["en"] else "false"))
        lines.append("    },")
    lines.append("];")
    return "\n".join(lines)


def entries_array(name, doc, entries):
    """把一批「名字 / 用法 / 说明（中英）」条目写成 Rust 记录表。"""
    lines = ["/// %s" % doc, "pub static %s: &[ManualEntry] = &[" % name]
    for entry in entries:
        lines.append("    ManualEntry {")
        lines.append("        name: %s," % quote(entry["name"]))
        lines.append("        usage: %s," % quote(entry["usage"]))
        lines.append("        summary: %s," % quote(entry["summary"]))
        lines.append("        summary_en: %s," % quote(entry.get("summaryEn", "")))
        lines.append("    },")
    lines.append("];")
    return "\n".join(lines)


def body_function(page_list):
    """生成按文件名取正文的函数（正文用 include_str! 直接编进来）。"""
    lines = ["/// 取一页正文；`english` 为真且没有英文版时退回中文。",
             "pub fn page_body(file: &str, english: bool) -> &'static str {"]
    english_pages = [page for page in page_list if page["en"]]
    lines.append("    if english {")
    lines.append("        match file {")
    for page in english_pages:
        lines.append('            %s => include_str!("../doc/en/%s"),'
                     % (quote(page["file"]), page["file"]))
    lines.append('            _ => "",')
    lines.append("        }")
    lines.append("    } else {")
    lines.append("        match file {")
    for page in page_list:
        lines.append('            %s => include_str!("../doc/%s"),'
                     % (quote(page["file"]), page["file"]))
    lines.append('            _ => "",')
    lines.append("        }")
    lines.append("    }")
    lines.append("}")
    return "\n".join(lines)


def main():
    """生成内联手册数据源文件。"""
    page_list = pages()
    directive_list = directives()
    mode_list = modes()
    language_list, _ = mode_matrix(os.path.join(DOC_DIR, "14-language-mode-support.md"))
    example_list = examples()

    with open(OUT_RS, "w", encoding="utf-8", newline="\n") as handle:
        handle.write("// 本文件由 tools/embed_manual.py 生成，请勿手工修改。\n")
        handle.write("// 生成命令：python tools/embed_manual.py\n")
        handle.write("// 文档正文用 include_str! 直接编进可执行文件（Rust 版不做压缩），\n")
        handle.write("// 元信息（标题 / 摘要 / 表格抽取结果）由脚本在构建期写好。\n\n")
        handle.write("#![allow(clippy::all)]\n\n")
        handle.write("/// 一页文档的元信息。\n")
        handle.write("pub struct ManualPage {\n")
        handle.write("    /// 短编号（`01`）；只发给第一份同号文件，其余为空串。\n")
        handle.write("    pub id: &'static str,\n")
        handle.write("    /// 去后缀的文件名。\n")
        handle.write("    pub stem: &'static str,\n")
        handle.write("    /// 文件名（含 `.md`）。\n")
        handle.write("    pub file: &'static str,\n")
        handle.write("    /// 中文字标题。\n")
        handle.write("    pub title: &'static str,\n")
        handle.write("    /// 英文标题；没有英文版时为空串。\n")
        handle.write("    pub title_en: &'static str,\n")
        handle.write("    /// 一句话摘要。\n")
        handle.write("    pub summary: &'static str,\n")
        handle.write("    /// 是否有 `doc/en/` 下的英文版。\n")
        handle.write("    pub has_english: bool,\n")
        handle.write("}\n\n")
        handle.write("/// 一条清单条目（文法指令 / 生成模式 / 目标语言 / 示例）。\n")
        handle.write("pub struct ManualEntry {\n")
        handle.write("    /// 名字。\n")
        handle.write("    pub name: &'static str,\n")
        handle.write("    /// 用法（示例条目的「用法」是验证过的语言档）。\n")
        handle.write("    pub usage: &'static str,\n")
        handle.write("    /// 中文说明。\n")
        handle.write("    pub summary: &'static str,\n")
        handle.write("    /// 英文说明；没有时为空串。\n")
        handle.write("    pub summary_en: &'static str,\n")
        handle.write("}\n\n")
        handle.write(pages_array(page_list) + "\n\n")
        handle.write(entries_array(
            "ENTRIES", "全部文法指令（按名字排序）。", directive_list) + "\n\n")
        handle.write(entries_array(
            "MODES", "十六种生成模式（顺序与支持矩阵一致）。", mode_list) + "\n\n")
        handle.write(entries_array(
            "LANGUAGES", "全部目标语言（`--lang` 取值）。", language_list) + "\n\n")
        handle.write(entries_array(
            "EXAMPLES", "`example/manifest.tsv` 里登记过的示例文法。", example_list) + "\n\n")
        handle.write(body_function(page_list) + "\n")

    print("wrote %s (%d pages, %d directives, %d modes, %d languages, %d examples)"
          % (os.path.relpath(OUT_RS, ROOT), len(page_list), len(directive_list),
             len(mode_list), len(language_list), len(example_list)))


if __name__ == "__main__":
    sys.exit(main())

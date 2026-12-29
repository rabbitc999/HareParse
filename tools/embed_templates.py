#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""把 templates/ 下的模板内联成 Rust 源码（对应 C++ 版 tools/embed_templates.py）。

模板后缀有两种：

  - `.tmpl`     模板引擎格式（`{{ 变量 }}` / `{% if %}` / `{% for %}` / `{# 注释 #}`）；
  - `.template` 老格式（`__占位符__` + 生成器里的 replaceAll），还没迁移的先用着。

两者按"去掉后缀的名字"共享同一个键（生成器里 `load_template("csharp_token.cs")`
两种后缀都能命中）；同名时 `.tmpl` 优先，并打印一句提醒——正常迁移完就该把
老的 `.template` 删掉。

Rust 版不再做 lztext 压缩：模板以 `include_str!` 内联，.gitattributes 强制
LF，与 C++ 版内联时归一 LF 的行为一致；文本由编译期直接嵌入，产物同样
不依赖外部文件。
"""

import os
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def main():
    """脚本入口：把模板嵌入为 Rust 源文件。"""
    template_dir = os.path.join(ROOT, "templates")
    out_path = os.path.join(ROOT, "src", "templates_data.rs")

    # 键 = 去掉后缀的模板名；同名时 .tmpl 覆盖 .template
    picked = {}
    for name in sorted(os.listdir(template_dir)):
        for suffix in (".template", ".tmpl"):
            if not name.endswith(suffix):
                continue
            key = name[: -len(suffix)]
            old = picked.get(key)
            if old is None or suffix == ".tmpl":
                if old is not None and old[1] != suffix:
                    print("注意：%s 同时有 %s 和 %s，用 %s（老模板该删了）"
                          % (key, old[0], name, name), file=sys.stderr)
                picked[key] = (name, suffix)

    names = [picked[key][0] for key in sorted(picked)]
    keys = [key for key in sorted(picked)]

    lines = [
        "// 本文件由 tools/embed_templates.py 生成，请勿手工修改。",
        "// 生成命令：python tools/embed_templates.py",
        "// 模板文本以 include_str! 内联（编译期嵌入，仓库强制 LF）。",
        "",
        "//! 内联在可执行文件里的模板表（由 tools/embed_templates.py 生成）。",
        "",
        "/// 取内联模板文本；键为不带 .tmpl / .template 后缀的模板名。",
        "/// 找不到名字（生成器自身组装有问题）返回 None，调用方按内部错误处理。",
        "pub fn embedded_template(name: &str) -> Option<&'static str> {",
        "    match name {",
    ]
    for key in keys:
        lines.append('        "%s" => Some(include_str!("../templates/%s")),' % (key, picked[key][0]))
    lines += [
        '        _ => None,',
        '    }',
        '}',
        '',
    ]

    with open(out_path, "w", encoding="utf-8", newline="") as handle:
        handle.write("\n".join(lines))
    print("wrote %s (%d templates)" % (out_path, len(keys)))


if __name__ == "__main__":
    sys.exit(main())

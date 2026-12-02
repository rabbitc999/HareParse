#!/usr/bin/env python3
"""生成 `HareParse` 命令行对拍 fixture 与用例表。

`tests/cli.rs` 用同一张用例表把生成器跑一遍，再和 fixture 里的
stdout / stderr / 退出码逐字比较。用例表只在这里维护，生成到
`tests/support/cli_cases.rs`，避免两边各写一份走样。

fixture 的**历史来源是 C++ 版**（v1.4.x）的输出，这正是这套基线要守住的东西；
v1.5.0 起仓库里只剩 Rust 版，所以这个脚本改成驱动本仓库自己构建的二进制：
只有在**故意**改变命令行行为时，才重跑它把新行为固化成基线，其余时候只应
`--check`（或干脆交给 `cargo test`）。

用法：
    python tools/gen_cli_fixtures.py           # 重新生成 fixture 与用例表（会覆盖 C++ 基线）
    python tools/gen_cli_fixtures.py --check   # 只校验 fixture 是否过期

被驱动的二进制按以下顺序查找：
    --from <路径> / 环境变量 HAREPARSE_BIN
    仓库根 build/bin/HareParse[.exe]（`sh build.sh` 的产物）
    target/release/HareParse[.exe]、target/debug/HareParse[.exe]
    PATH 里的 HareParse
"""

import json
import os
import re
import shutil
import subprocess
import sys
import tempfile

ROOT = os.path.normpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
FIXTURES = os.path.join(ROOT, "tests", "fixtures")
CASES_OUT = os.path.join(ROOT, "tests", "support", "cli_cases.rs")


def exe_names():
    """候选可执行文件名（Windows 带 .exe）。"""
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
    raise SystemExit("找不到 HareParse 可执行文件；先跑 `sh build.sh` 或用 HAREPARSE_BIN 指定")


# (用例名, 显示语言, 参数表)；参数里的 @OUT@ 会换成临时输出目录
CASES = [
    ("help_zh", "zh", ["--help"]),
    ("help_en", "en", ["--help"]),
    ("no_args_zh", "zh", []),
    ("no_args_en", "en", []),
    ("unknown_arg_zh", "zh", ["--nonexistent"]),
    ("two_grammars_zh", "zh", ["a.gram", "b.gram"]),
    ("bad_mode_zh", "zh", ["tests/gram/parse_c.gram", "--mode", "nope"]),
    ("bad_lang_zh", "zh", ["tests/gram/parse_c.gram", "--lang", "nope"]),
    ("bad_lookahead_zh", "zh", ["tests/gram/parse_c.gram", "--lookahead", "abc"]),
    ("lookahead_overflow_zh", "zh", ["tests/gram/parse_c.gram", "--lookahead", "99999999999"]),
    ("bad_namespace_zh", "zh", ["tests/gram/parse_c.gram", "--namespace", "a::b"]),
    ("bad_namespace_kw_zh", "zh", ["tests/gram/parse_c.gram", "--namespace", "class"]),
    ("bad_class_zh", "zh", ["tests/gram/parse_c.gram", "--class", "class"]),
    ("bad_prefix_zh", "zh", ["tests/gram/parse_c.gram", "--prefix", "ParserX"]),
    ("bad_naming_zh", "zh", ["tests/gram/parse_c.gram", "--naming-style", "weird"]),
    ("bad_cpp_lexer_zh", "zh", ["tests/gram/parse_c.gram", "--cpp-lexer", "weird"]),
    ("bad_rust_lexer_zh", "zh", ["tests/gram/parse_c.gram", "--rust-lexer", "weird"]),
    ("bad_cache_dir_zh", "zh", ["tests/gram/parse_c.gram", "--cache-dir"]),
    ("bad_define_zh", "zh", ["tests/gram/parse_c.gram", "--define", "=1"]),
    ("clear_with_check_zh", "zh", ["clear", "--check"]),
    ("clear_with_grammar_zh", "zh", ["clear", "--grammar-file", "tests/gram/parse_c.gram"]),
    ("clear_bad_mode_zh", "zh", ["clear", "--mode", "slr"]),
    ("ui_lang_en_help", "zh", ["--ui-lang", "en", "--help"]),
    ("ui_lang_zh_help", "en", ["--ui-lang", "zh", "--help"]),
    ("ui_lang_bad_zh", "zh", ["--ui-lang", "xx", "--help"]),
    ("zip_help_zh", "zh", ["zip", "help"]),
    ("zip_bad_zh", "zh", ["zip", "out"]),
    ("zip_extra_zh", "zh", ["zip", "out", "a.zip", "extra"]),
    ("eq_outdir_zh", "zh", ["tests/gram/parse_c.gram", "--out-dir=@OUT@", "--lang=c"]),
    ("positional_last_zh", "zh", ["--out-dir", "@OUT@", "--lang", "c", "tests/gram/parse_c.gram"]),
    ("naming_eq_zh", "zh", ["tests/gram/parse_c.gram", "--out-dir", "@OUT@", "--lang", "cpp17", "--naming-style=snake_case"]),
    ("default_grammar_zh", "zh", ["--out-dir", "@OUT@", "--lang", "c"]),
    ("default_grammar_en", "en", ["--out-dir", "@OUT@", "--lang", "c"]),
    ("define_eq_zh", "zh", ["tests/gram/parse_c.gram", "--out-dir", "@OUT@", "--lang", "c", "--define=FOO=0"]),
    ("mermaid_off_zh", "zh", ["tests/gram/parse_c.gram", "--out-dir", "@OUT@", "--lang", "c", "--mermaid", "--no-mermaid"]),
    ("build_off_eq_zh", "zh", ["tests/gram/parse_c.gram", "--out-dir", "@OUT@", "--lang", "c", "--build-files=false"]),
    ("strict_alias_zh", "zh", ["tests/gram/parse_c.gram", "--out-dir", "@OUT@", "--lang", "c", "--check", "--strict"]),
    ("clear_empty_zh", "zh", ["clear", "--out-dir", "@OUT@"]),
    ("missing_file_zh", "zh", ["tests/gram/no_such.gram", "--out-dir", "@OUT@"]),
    ("missing_file_en", "en", ["tests/gram/no_such.gram", "--out-dir", "@OUT@"]),
    ("gen_c_zh", "zh", ["tests/gram/parse_c.gram", "--out-dir", "@OUT@", "--lang", "c"]),
    ("gen_c_en", "en", ["tests/gram/parse_c.gram", "--out-dir", "@OUT@", "--lang", "c"]),
    ("gen_python_zh", "zh", ["tests/gram/parse_python.gram", "--out-dir", "@OUT@", "--lang", "python"]),
    ("gen_rust_zh", "zh", ["tests/gram/parse_rust.gram", "--out-dir", "@OUT@", "--lang", "rust"]),
    ("gen_go_zh", "zh", ["tests/gram/parse_go.gram", "--out-dir", "@OUT@", "--lang", "go"]),
    ("gen_csharp_zh", "zh", ["tests/gram/parse_csharp.gram", "--out-dir", "@OUT@", "--lang", "csharp"]),
    ("gen_java_zh", "zh", ["tests/gram/parse_java.gram", "--out-dir", "@OUT@", "--lang", "java"]),
    ("gen_gram_zh", "zh", ["tests/gram/export_gram.gram", "--out-dir", "@OUT@", "--lang", "gram"]),
    ("gen_lex_zh", "zh", ["tests/gram/lex_c.gram", "--out-dir", "@OUT@", "--lang", "c"]),
    ("gen_lex_rust_zh", "zh", ["tests/gram/lex_rust.gram", "--out-dir", "@OUT@", "--lang", "rust"]),
    ("gen_buildoff_zh", "zh", ["tests/gram/parse_c_buildoff.gram", "--out-dir", "@OUT@"]),
    ("gen_nobuild_zh", "zh", ["tests/gram/parse_c.gram", "--out-dir", "@OUT@", "--lang", "c", "--no-build-files"]),
    ("gen_snake_zh", "zh", ["tests/gram/parse_c_snake.gram", "--out-dir", "@OUT@", "--lang", "cpp17"]),
    ("gen_check_zh", "zh", ["tests/gram/parse_c.gram", "--out-dir", "@OUT@", "--lang", "c", "--check"]),
    ("gen_check_strict_zh", "zh", ["tests/gram/parse_c.gram", "--out-dir", "@OUT@", "--lang", "c", "--check", "--strict-regex"]),
    ("gen_report_zh", "zh", ["tests/gram/parse_c.gram", "--out-dir", "@OUT@", "--lang", "c", "--report", "@OUT@/report.txt"]),
    ("gen_fullreport_zh", "zh", ["tests/gram/parse_c.gram", "--out-dir", "@OUT@", "--lang", "c", "--full-report"]),
    ("gen_mermaid_zh", "zh", ["tests/gram/parse_c.gram", "--out-dir", "@OUT@", "--lang", "c", "--mermaid"]),
    ("gen_teach_zh", "zh", ["tests/gram/parse_c.gram", "--out-dir", "@OUT@", "--lang", "c", "--teach"]),
    ("gen_syntaxonly_zh", "zh", ["tests/gram/parse_c.gram", "--out-dir", "@OUT@", "--lang", "c", "--syntax-only"]),
    ("gen_incremental_zh", "zh", ["tests/gram/parse_c.gram", "--out-dir", "@OUT@", "--lang", "c", "--incremental"]),
    ("gen_defines_zh", "zh", ["tests/gram/parse_c.gram", "--out-dir", "@OUT@", "--lang", "c", "--define", "FOO=1", "--define", "BAR"]),
    ("gen_dumpsections_zh", "zh", ["tests/gram/parse_c.gram", "--dump-sections"]),
    ("gen_preprocess_zh", "zh", ["tests/gram/parse_c.gram", "--preprocess-only"]),
    ("gen_dumplr_zh", "zh", ["tests/gram/parse_c.gram", "--out-dir", "@OUT@", "--lang", "c", "--dump-lr-automaton"]),
    ("gen_dumptables_zh", "zh", ["tests/gram/parse_c.gram", "--out-dir", "@OUT@", "--lang", "c", "--dump-slr-tables"]),
    ("gen_dumpmermaid_zh", "zh", ["tests/gram/parse_c.gram", "--out-dir", "@OUT@", "--lang", "c", "--dump-mermaid"]),
    ("lex_dump_zh", "zh", ["tests/gram/lex_c.gram", "--out-dir", "@OUT@", "--lang", "c", "--dump-lr-automaton"]),
    ("err_ll1_error_zh", "zh", ["tests/gram/err_ll1_error.gram", "--out-dir", "@OUT@", "--lang", "c"]),
    ("err_ll1_error_en", "en", ["tests/gram/err_ll1_error.gram", "--out-dir", "@OUT@", "--lang", "c"]),
    ("err_dd_error_zh", "zh", ["tests/gram/err_ll1_error.gram", "--out-dir", "@OUT@", "--lang", "c", "--mode", "dd"]),
    ("err_dd_destructor_zh", "zh", ["tests/gram/err_dd_destructor.gram", "--out-dir", "@OUT@", "--lang", "c"]),
    ("err_cpp_only_zh", "zh", ["tests/gram/err_cpp_only.gram", "--out-dir", "@OUT@", "--lang", "python"]),
    ("err_cpp_only_gram_zh", "zh", ["tests/gram/err_cpp_only.gram", "--out-dir", "@OUT@", "--lang", "gram"]),
    ("err_python_union_zh", "zh", ["tests/gram/err_python_union.gram", "--out-dir", "@OUT@", "--lang", "python"]),
    ("note_namespace_c_zh", "zh", ["tests/gram/note_namespace_c.gram", "--out-dir", "@OUT@", "--lang", "c"]),
    ("note_namespace_pkg_zh", "zh", ["tests/gram/note_namespace_c.gram", "--out-dir", "@OUT@", "--lang", "csharp"]),
    ("note_prefix_zh", "zh", ["tests/gram/parse_c.gram", "--out-dir", "@OUT@", "--lang", "python", "--prefix", "my"]),
    ("note_class_zh", "zh", ["tests/gram/parse_python.gram", "--out-dir", "@OUT@", "--lang", "c"]),
    ("note_class_gram_zh", "zh", ["tests/gram/parse_python.gram", "--out-dir", "@OUT@", "--lang", "gram"]),
    ("note_cpp_lexer_zh", "zh", ["tests/gram/parse_c.gram", "--out-dir", "@OUT@", "--lang", "rust", "--cpp-lexer", "vm"]),
    ("note_rust_lexer_zh", "zh", ["tests/gram/parse_rust.gram", "--out-dir", "@OUT@", "--lang", "go", "--rust-lexer", "dfa"]),
    ("note_teach_ll1_zh", "zh", ["tests/gram/note_lookahead.gram", "--out-dir", "@OUT@", "--lang", "c", "--teach"]),
    ("note_lookahead_ll1_zh", "zh", ["tests/gram/note_lookahead.gram", "--out-dir", "@OUT@", "--lang", "c"]),
    ("note_lookahead_k_zh", "zh", ["tests/gram/parse_c.gram", "--out-dir", "@OUT@", "--lang", "c", "--lookahead", "30"]),
    ("note_lookahead_k_en", "en", ["tests/gram/parse_c.gram", "--out-dir", "@OUT@", "--lang", "c", "--lookahead", "30"]),
    ("progress_zh", "zh", ["tests/gram/parse_c.gram", "--out-dir", "@OUT@", "--lang", "c", "--progress"]),
]


def rust_string(value):
    """把参数转成 Rust 字符串字面量（转义反斜线与引号）。"""
    return json.dumps(value, ensure_ascii=False)


def run_case(exe, name, lang, args):
    """跑一条用例，返回 (stdout, stderr, code)。"""
    directory = tempfile.mkdtemp(prefix="hareparse_cli_")
    try:
        out_dir = os.path.join(directory, "out")
        os.makedirs(out_dir)
        real = [item.replace("@OUT@", out_dir) for item in args]
        env = dict(os.environ)
        env["HAREPARSE_LANG"] = lang
        env.pop("HAREPARSE_PROGRESS", None)
        if "--progress" in real:
            real.remove("--progress")
            env["HAREPARSE_PROGRESS"] = "1"
        done = subprocess.run(
            [exe] + real, cwd=ROOT, env=env, capture_output=True
        )
        # 控制台/管道里 CRT 会把换行翻成 CRLF；fixture 统一存 LF
        stdout = normalize(exe, done.stdout.decode("utf-8"), out_dir, directory)
        stderr = normalize(exe, done.stderr.decode("utf-8"), out_dir, directory)
        stdout = stdout.replace("\r\n", "\n")
        stderr = stderr.replace("\r\n", "\n")
        return stdout, stderr, done.returncode
    finally:
        shutil.rmtree(directory, ignore_errors=True)


def canonical_separator(text):
    """把 `<OUT>` 后面紧跟的分隔符统一成 `/`。

    产物路径由生成器自己拼：Windows 上拼出 `\\`、Linux 上拼出 `/`，而 `<OUT>`
    只吃掉了目录那一段，末尾的分隔符留在原地。基线要与录制平台无关，就得把这里
    收敛掉（`tests/cli.rs` 的 `canonical_separator` 是同一套规则）。
    """
    placeholder = "<OUT>"
    parts = []
    rest = text
    while True:
        at = rest.find(placeholder)
        if at < 0:
            parts.append(rest)
            return "".join(parts)
        end = at + len(placeholder)
        parts.append(rest[:end])
        rest = rest[end:]
        if rest[:1] in ("\\", "/"):
            parts.append("/")
            rest = rest[1:]


def normalize(exe, text, out_dir, directory):
    """把程序名与临时目录换成占位符。"""
    for path in (out_dir, directory):
        text = text.replace(path, "<OUT>")
        text = text.replace(path.replace(os.sep, "/"), "<OUT>")
        text = text.replace(path.replace("/", os.sep), "<OUT>")
    exe = os.path.abspath(exe)
    for path in (exe, exe.replace(os.sep, "/")):
        text = text.replace(path, "<EXE>")
    # 兜底：任何以 HareParse(.exe) 结尾的路径
    name = os.path.basename(exe)
    lines = []
    for line in text.splitlines(keepends=True):
        at = line.find(name)
        if at < 0:
            lines.append(line)
            continue
        head = line[:at]
        cut = max(head.rfind(" "), head.rfind('"')) + 1
        lines.append(line[:cut] + "<EXE>" + line[at + len(name):])
    # 耗时是环境相关的，不能进 fixture
    return canonical_separator(re.sub(r"[0-9]+ ms", "<MS>", "".join(lines)))


def render_cases():
    """生成 `tests/support/cli_cases.rs`。"""
    lines = [
        "//! `tests/cli.rs` 的用例表（由 `tools/gen_cli_fixtures.py` 生成，勿手改）。",
        "",
        "/// 一条命令行对拍用例。",
        "pub struct Case {",
        "    /// 用例名（fixture 文件名的后缀）",
        "    pub name: &'static str,",
        "    /// 显示语言（`HAREPARSE_LANG`）",
        "    pub lang: &'static str,",
        "    /// 参数表；`@OUT@` 换成临时输出目录",
        "    pub args: &'static [&'static str],",
        "}",
        "",
        "/// 全部用例。",
        "pub const CASES: &[Case] = &[",
    ]
    for name, lang, args in CASES:
        joined = ", ".join(rust_string(item) for item in args)
        lines.append(
            "    Case { name: %s, lang: %s, args: &[%s] }," % (rust_string(name), rust_string(lang), joined)
        )
    lines.append("];")
    lines.append("")
    return "\n".join(lines)


def main():
    """入口。"""
    check = "--check" in sys.argv
    if "--from" in sys.argv:
        index = sys.argv.index("--from")
        if index + 1 >= len(sys.argv):
            raise SystemExit("--from 后面要跟可执行文件路径")
        os.environ["HAREPARSE_BIN"] = sys.argv[index + 1]
    exe = find_exe()
    os.makedirs(FIXTURES, exist_ok=True)
    os.makedirs(os.path.dirname(CASES_OUT), exist_ok=True)
    stale = 0
    for name, lang, args in CASES:
        stdout, stderr, code = run_case(exe, name, lang, args)
        rows = {
            "out": stdout,
            "err": stderr,
            "code": "%d\n" % code,
        }
        for kind, content in rows.items():
            path = os.path.join(FIXTURES, "cli_%s.%s" % (name, kind))
            current = None
            if os.path.exists(path):
                with open(path, encoding="utf-8", newline="") as handle:
                    current = handle.read()
            if current != content:
                stale += 1
                if check:
                    print("过期：%s" % path)
                else:
                    with open(path, "w", encoding="utf-8", newline="\n") as handle:
                        handle.write(content)
    rendered = render_cases()
    current = None
    if os.path.exists(CASES_OUT):
        with open(CASES_OUT, encoding="utf-8", newline="") as handle:
            current = handle.read().replace("\r\n", "\n")
    if current != rendered:
        stale += 1
        if check:
            print("过期：%s" % CASES_OUT)
        else:
            with open(CASES_OUT, "w", encoding="utf-8", newline="\n") as handle:
                handle.write(rendered)
    if check:
        if stale:
            raise SystemExit("fixture 与当前二进制不一致（%d 处）" % stale)
        print("fixture 全是新的（%d 条用例，二进制 %s）" % (len(CASES), exe))
        return
    print("已更新 %d 处（共 %d 条用例，二进制 %s）" % (stale, len(CASES), exe))


if __name__ == "__main__":
    main()

//! 命令行入口：参数解析、用法打印与生成主流程（对应 C++ 版 `source/src/main.cpp`）。
//!
//! 所有诊断文本都走 [`crate::i18n`]（`--ui-lang` 决定中英），与 C++ 版逐字节
//! 一致：打印顺序、空行、行尾换行都不能变，否则对拍会露馅。
//!
//! `main.rs` 只做三件事：装控制台守卫、调用 [`run`]、把退出码交给进程。
//!
//! # 与 C++ 版的一处已知差异
//!
//! * 只声明了 `%mode lex`、一条产生式都没有的词法文法，被强行用
//!   `--mode lr0` 这类解析模式驱动时，C++ 版会因未捕获的 `std::out_of_range`
//!   直接 abort；Rust 版按「生成器自身一致性错误」走 [`crate::error::fatal_internal`]
//!   （GLR 家族下窄后端则会照常产出）。两侧都不会给出可用产物，退出码与
//!   提示文本不同，属已知差异。
//!
//! 语言服务器（`HareParse lsp`）由 [`crate::lsp`] 提供，参数、退出码与诊断格式
//! 与生成器其余子命令同一套风格。

use std::collections::BTreeMap;
use std::io::{IsTerminal, Write};
use std::path::PathBuf;

use crate::analysis::{self, AnalysisResult};
use crate::analysis_mode::{
    is_dd_mode, is_glr_mode, is_lex_mode, is_lr_mode, mode_label_text, normalize_mode_name,
};
use crate::cli_usage::HELP_BODY_ZH;
use crate::error::Error;
use crate::generation_cache::GenerationCache;
use crate::grammar_loader::GrammarLoader;
use crate::grammar_types::{DefineMap, GrammarConfig, LexSpec};
use crate::i18n;
use crate::mermaid;
use crate::preprocessor::Preprocessor;
use crate::project::{self, LineInfo, ProjectRequest};
use crate::regex_compatibility;

/// 命令行参数解析结果（对应 C++ 的 `struct CommandLine`）。
#[derive(Debug)]
struct CommandLine {
    /// 输出目录（默认当前目录，不再多套一层 `out/`）
    out_dir: String,
    /// 文法文件
    grammar_file: Option<String>,
    /// 报告另存路径
    report: Option<String>,
    /// 命令行模式
    mode: Option<String>,
    /// 命令行目标语言
    lang: Option<String>,
    /// 命令行命名空间（`--namespace`）
    cpp_namespace: Option<String>,
    /// 命令行 C 符号前缀（`--prefix`）
    c_prefix: Option<String>,
    /// 命令行 C++17 词法引擎（`--cpp-lexer`）
    cpp_lexer: Option<String>,
    /// 命令行 Rust 词法引擎（`--rust-lexer`）
    rust_lexer: Option<String>,
    /// 命令行解析器类名（`--class`）
    python_class: Option<String>,
    /// 教学模式（`--teach` / `--no-teach`）
    teach: Option<bool>,
    /// 状态机图示（`--mermaid` / `--no-mermaid`）
    mermaid: Option<bool>,
    /// 是否导出工程构建文件（`--build-files` / `--no-build-files`；缺省打开）
    build_files: Option<bool>,
    /// LR(k) / LALR(k) 的 k（`--lookahead`）
    lookahead: Option<i32>,
    /// 条件编译变量（`--define NAME[=VALUE]`）
    defines: DefineMap,
    /// 打印 LR 状态 / 项集 / 转移
    dump_lr_automaton: bool,
    /// 打印 ACTION / GOTO 表
    dump_slr_tables: bool,
    /// 打印 Mermaid 状态机图
    dump_mermaid: bool,
    /// [调试] 只跑条件编译预处理并打印结果
    preprocess_only: bool,
    /// [调试] 只打印收集到的 `%epilogue` / `%main` 段
    dump_sections: bool,
    /// 启用持久化二进制分析缓存
    incremental: bool,
    /// 跳过缓存读取并重新发布分析结果
    rebuild: bool,
    /// 可跨输出目录共享的缓存目录
    cache_dir: Option<String>,
    /// 使用下划线风格生成 C/C++ 接口
    snake_case: Option<bool>,
    /// 在内存中校验，不写出产物
    check: bool,
    /// 严格校验共享正则语义
    strict_regex: bool,
    /// 只保留词法 / 产生式，供解析预览生成纯语法树
    syntax_only: bool,
    /// RESULT.md 里带完整分析报告（`--full-report`）
    full_report: bool,
    /// 使用位置子命令 `clear`
    clear_command: bool,
    /// 是否请求帮助
    help: bool,
}

impl Default for CommandLine {
    fn default() -> Self {
        CommandLine {
            out_dir: ".".to_string(),
            grammar_file: None,
            report: None,
            mode: None,
            lang: None,
            cpp_namespace: None,
            c_prefix: None,
            cpp_lexer: None,
            rust_lexer: None,
            python_class: None,
            teach: None,
            mermaid: None,
            build_files: None,
            lookahead: None,
            defines: DefineMap::new(),
            dump_lr_automaton: false,
            dump_slr_tables: false,
            dump_mermaid: false,
            preprocess_only: false,
            dump_sections: false,
            incremental: false,
            rebuild: false,
            cache_dir: None,
            snake_case: None,
            check: false,
            strict_regex: false,
            syntax_only: false,
            full_report: false,
            clear_command: false,
            help: false,
        }
    }
}

/// 取选项的值：`--x=v` 取等号右边，`--x v` 取下一个参数（没有就空串）。
fn take_value(argument: &str, arguments: &[String], index: &mut usize) -> String {
    if let Some(equal) = argument.find('=') {
        return argument[equal + 1..].to_string();
    }
    if *index + 1 >= arguments.len() {
        return String::new();
    }
    *index += 1;
    arguments[*index].clone()
}

/// 往控制台写一段文本（stdout）。
fn write_stdout(text: &str) {
    let mut out = std::io::stdout();
    let _ = out.write_all(text.as_bytes());
    let _ = out.flush();
}

/// 往控制台写一段文本（stderr）。
fn write_stderr(text: &str) {
    let mut err = std::io::stderr();
    let _ = err.write_all(text.as_bytes());
    let _ = err.flush();
}

/// 打印用法说明。
fn print_usage(program: &str) {
    let body = if i18n::language() != i18n::Language::Zh {
        format!(
            "{}{}{}{}",
            i18n::text("用法："),
            program,
            i18n::text(" [文法文件] [选项]\n"),
            i18n::text("HareParse 帮助正文")
        )
    } else {
        HELP_BODY_ZH.replace("@@PROGRAM@@", program)
    };
    write_stdout(&body);
}

/// 打印一条错误（格式与提示语与旧版一致）。
fn print_error(error: &Error) {
    let mut text = String::new();
    text.push_str(i18n::text("错误："));
    if error.line > 0 {
        text.push_str(i18n::text("第 "));
        text.push_str(&error.line.to_string());
        text.push_str(i18n::text(" 行："));
    }
    text.push_str(&i18n::diagnostic(&error.message));
    text.push('\n');
    write_stderr(&text);
}

/// 产物目录里那份「生成结果」文档的路径（控制台提示用）。
fn result_doc_path(out_dir: &str, written: &[String]) -> String {
    const NAME: &str = "RESULT.md";
    for path in written {
        if path.len() >= NAME.len() && path.ends_with(NAME) {
            return path.clone();
        }
    }
    if out_dir.is_empty() {
        return NAME.to_string();
    }
    if out_dir.ends_with('/') || out_dir.ends_with('\\') {
        return format!("{out_dir}{NAME}");
    }
    format!("{out_dir}/{NAME}")
}

/// 读一个文本文件的全部内容（二进制模式，不去动行尾）。
fn read_grammar_text(path: &str) -> Result<String, Error> {
    let bytes = std::fs::read(path).map_err(|_| {
        Error::new(
            format!("{}{}", i18n::text("无法打开文法文件: "), path),
            0,
        )
    })?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// 往「已忽略的指令」清单里追加一项（`、` 分隔，与 C++ 版一致）。
fn add_ignored(ignored: &mut String, what: &str) {
    if !ignored.is_empty() {
        ignored.push('、');
    }
    ignored.push_str(what);
}

/// 解析 `argv`；选项非法时打印说明并返回 `None`。
fn parse_arguments(arguments: &[String]) -> Option<CommandLine> {
    let mut parsed = CommandLine::default();
    let mut index = 1usize;
    while index < arguments.len() {
        let arg = arguments[index].clone();
        if arg == "-h" || arg == "--help" {
            parsed.help = true;
        } else if arg == "--dump-lr-automaton" {
            parsed.dump_lr_automaton = true;
        } else if arg == "--dump-mermaid" {
            parsed.dump_mermaid = true;
        } else if arg == "--mermaid" {
            parsed.mermaid = Some(true);
        } else if arg == "--no-mermaid" {
            parsed.mermaid = Some(false);
        } else if arg == "--build-files" || arg == "--build-files=1" || arg == "--build-files=true"
        {
            parsed.build_files = Some(true);
        } else if arg == "--no-build-files"
            || arg == "--build-files=0"
            || arg == "--build-files=false"
        {
            parsed.build_files = Some(false);
        } else if arg == "--dump-slr-tables" {
            parsed.dump_slr_tables = true;
        } else if arg == "--teach" {
            parsed.teach = Some(true);
        } else if arg == "--no-teach" {
            parsed.teach = Some(false);
        } else if arg == "--full-report" {
            parsed.full_report = true;
        } else if arg.starts_with("--out-dir") {
            parsed.out_dir = take_value(&arg, arguments, &mut index);
        } else if arg.starts_with("--grammar-file") {
            let value = take_value(&arg, arguments, &mut index);
            if value.is_empty() {
                write_stderr(i18n::text("错误：--grammar-file 后面要跟文法文件名\n"));
                return None;
            }
            if let Some(existing) = parsed.grammar_file.as_ref() {
                write_stderr(&format!(
                    "{}{}{}{}{}",
                    i18n::text("错误：文法文件给了两个（"),
                    existing,
                    i18n::text(" 与 "),
                    value,
                    i18n::text("），只能留一个\n")
                ));
                return None;
            }
            parsed.grammar_file = Some(value);
        } else if arg.starts_with("--report") {
            parsed.report = Some(take_value(&arg, arguments, &mut index));
        } else if arg.starts_with("--mode") {
            parsed.mode = Some(take_value(&arg, arguments, &mut index));
        } else if arg.starts_with("--lookahead") {
            let value = take_value(&arg, arguments, &mut index);
            if value.is_empty() || value.chars().any(|ch| !ch.is_ascii_digit()) {
                write_stderr(&format!(
                    "{}{}{}",
                    i18n::text("错误：--lookahead 后应跟非负整数 k，实际得到 '"),
                    value,
                    "'\n"
                ));
                return None;
            }
            // 手工累加而不是直接解析：要与 C++ 版一样在乘 10 之前拦溢出
            let mut parsed_value: i32 = 0;
            let mut overflow = false;
            for ch in value.bytes() {
                let digit = i32::from(ch - b'0');
                if parsed_value > (i32::MAX - digit) / 10 {
                    overflow = true;
                    break;
                }
                parsed_value = parsed_value * 10 + digit;
            }
            if overflow {
                write_stderr(&format!(
                    "{}{}{}",
                    i18n::text("错误：--lookahead 超出了 int 的范围：'"),
                    value,
                    "'\n"
                ));
                return None;
            }
            parsed.lookahead = Some(parsed_value);
        } else if arg.starts_with("--lang") {
            parsed.lang = Some(take_value(&arg, arguments, &mut index));
        } else if arg.starts_with("--namespace") {
            let name = take_value(&arg, arguments, &mut index);
            // 空串 = 退化成现状（命名空间 Parser、文件名不带前缀）
            if !name.is_empty() && !crate::grammar_parser::is_valid_cpp_namespace_name(&name) {
                if name.contains("::") {
                    write_stderr(&format!(
                        "{}{}{}",
                        i18n::text("错误：--namespace 只支持单级名字，不支持 '::'（实际得到 '"),
                        name,
                        "'）\n"
                    ));
                } else {
                    write_stderr(&format!(
                        "{}{}{}",
                        i18n::text(
                            "错误：--namespace 的名字必须是 C++ 标识符（[A-Za-z_][A-Za-z0-9_]*）\
                             且不能是 C++ 关键字，实际得到 '"
                        ),
                        name,
                        "'\n"
                    ));
                }
                return None;
            }
            parsed.cpp_namespace = Some(name);
        } else if arg == "--naming-style" || arg.starts_with("--naming-style=") {
            let value = take_value(&arg, arguments, &mut index);
            if value != "legacy" && value != "snake_case" {
                write_stderr(i18n::text(
                    "错误：--naming-style 只接受 legacy 或 snake_case\n",
                ));
                return None;
            }
            parsed.snake_case = Some(value == "snake_case");
        } else if arg.starts_with("--cpp-lexer") {
            let value = take_value(&arg, arguments, &mut index);
            if value != "std" && value != "dfa" && value != "vm" {
                write_stderr(&format!(
                    "{}{}{}",
                    i18n::text("错误：--cpp-lexer 只接受 std、dfa 或 vm，实际得到 '"),
                    value,
                    "'\n"
                ));
                return None;
            }
            parsed.cpp_lexer = Some(value);
        } else if arg.starts_with("--rust-lexer") {
            let value = take_value(&arg, arguments, &mut index);
            if value != "std" && value != "dfa" {
                write_stderr(&format!(
                    "{}{}{}",
                    i18n::text("错误：--rust-lexer 只接受 std 或 dfa，实际得到 '"),
                    value,
                    "'\n"
                ));
                return None;
            }
            parsed.rust_lexer = Some(value);
        } else if arg.starts_with("--prefix") {
            let name = take_value(&arg, arguments, &mut index);
            if !name.is_empty() && !crate::grammar_parser::is_valid_c_prefix_name(&name) {
                write_stderr(&format!(
                    "{}{}{}",
                    i18n::text(
                        "错误：--prefix 的名字必须是 C 标识符且不能以 Parser/PARSER 开头，\
                         实际得到 '"
                    ),
                    name,
                    "'\n"
                ));
                return None;
            }
            parsed.c_prefix = Some(name);
        } else if arg.starts_with("--class") {
            let name = take_value(&arg, arguments, &mut index);
            // 空串 = 用缺省类名 Parser
            if !name.is_empty() && !crate::grammar_parser::is_valid_python_class_name(&name) {
                write_stderr(&format!(
                    "{}{}{}",
                    i18n::text(
                        "错误：--class 的名字必须是标识符（[A-Za-z_][A-Za-z0-9_]*）\
                         且不能是 Python 关键字，实际得到 '"
                    ),
                    name,
                    "'\n"
                ));
                return None;
            }
            parsed.python_class = Some(name);
        } else if arg.starts_with("--define") {
            let text = take_value(&arg, arguments, &mut index);
            match Preprocessor::parse_define_argument(&text) {
                Ok((name, value)) => {
                    // 同名后传覆盖先传
                    parsed.defines.insert(name, value);
                }
                Err(define_error) => {
                    print_error(&define_error);
                    return None;
                }
            }
        } else if arg == "--preprocess-only" {
            parsed.preprocess_only = true;
        } else if arg == "--incremental" {
            parsed.incremental = true;
        } else if arg == "--no-incremental" {
            parsed.incremental = false;
        } else if arg == "--rebuild" {
            parsed.rebuild = true;
        } else if arg == "--cache-dir" || arg.starts_with("--cache-dir=") {
            let value = take_value(&arg, arguments, &mut index);
            if value.is_empty() {
                write_stderr(i18n::text("错误：--cache-dir 后面要跟目录名\n"));
                return None;
            }
            parsed.cache_dir = Some(value);
            parsed.incremental = true;
        } else if arg == "--check" {
            parsed.check = true;
        } else if arg == "--strict-regex" || arg == "--strict" {
            parsed.strict_regex = true;
        } else if arg == "--syntax-only" {
            parsed.syntax_only = true;
        } else if arg == "--dump-sections" {
            parsed.dump_sections = true;
        } else if arg == "clear" && index == 1 && parsed.grammar_file.is_none() {
            parsed.clear_command = true;
        } else if !arg.is_empty() && !arg.starts_with('-') {
            // 位置参数就是文法文件，等价于 --grammar-file；两者只能给一个
            if let Some(existing) = parsed.grammar_file.as_ref() {
                write_stderr(&format!(
                    "{}{}{}{}{}",
                    i18n::text("错误：文法文件给了两个（--grammar-file "),
                    existing,
                    i18n::text(" 与位置参数 "),
                    arg,
                    i18n::text("），只能留一个\n")
                ));
                return None;
            }
            parsed.grammar_file = Some(arg);
        } else {
            write_stderr(&format!("{}{}\n", i18n::text("错误：无法识别的参数 "), arg));
            return None;
        }
        index += 1;
    }
    if parsed.clear_command {
        let mode = parsed
            .mode
            .clone()
            .unwrap_or_else(|| "clear".to_string())
            .to_ascii_lowercase();
        if mode != "clear" {
            write_stderr(&format!(
                "{}{}{}",
                i18n::text("错误：位置子命令 clear 不能与 --mode "),
                mode,
                i18n::text(" 同时使用\n")
            ));
            return None;
        }
        parsed.mode = Some("clear".to_string());
    }
    Some(parsed)
}

/// 从文法配置里取出词法扩展配置（对应 C++ 的 `lexSpecFromConfig`）。
fn lex_spec_from_config(config: &GrammarConfig) -> LexSpec {
    LexSpec {
        regex: config.regex_defs.clone(),
        identifier: config.identifier_pattern.clone(),
        commits: config.commits.clone(),
        token_lex_order: config.token_lex_order.clone(),
        token_aliases: config.token_aliases.clone(),
        post_lex: config.post_lex.clone(),
        post_tokens: config.post_tokens.clone(),
    }
}

/// `--dump-lr-automaton` 的模式分派（与 C++ 版的分支顺序一致）。
fn dump_automaton(mode: &str, analysis: &AnalysisResult) -> String {
    match mode {
        "lr1" => analysis::format_lr1_automaton(analysis),
        "lrk" | "lalrk" | "slrk" => analysis::format_lrk_family_automaton(analysis),
        "lalr" => analysis::format_lalr_automaton(analysis),
        "ielr" => analysis::format_ielr_automaton(analysis),
        "lr0" => analysis::format_lr0_automaton(analysis),
        _ => analysis::format_slr_automaton(analysis),
    }
}

/// `--dump-slr-tables` 的模式分派。
fn dump_tables(mode: &str, analysis: &AnalysisResult) -> String {
    match mode {
        "lr1" => analysis::format_lr1_tables(analysis),
        "lrk" | "lalrk" | "slrk" => analysis::format_lrk_tables(analysis),
        "ielr" => analysis::format_ielr_tables(analysis),
        "lalr" => analysis::format_lalr_tables(analysis),
        "lr0" => analysis::format_lr0_tables(analysis),
        _ => analysis::format_slr_tables(analysis),
    }
}

/// 报告文本的模式分派（`glr` 家族另有分支，不走这里）。
fn analysis_report(mode: &str, analysis: &AnalysisResult, priority: &crate::grammar_types::PriorityConfig) -> String {
    match mode {
        "dd" => {
            let mut report = analysis::format_dd_report(analysis);
            // 递归下降按产生式声明顺序逐条试，优先级指令与 %expect 都没有落点
            if !priority.precedence.is_empty() || priority.expect_conflicts.is_some() {
                report.push_str(
                    "\n[提示] DD（递归下降）忽略 %left / %right / %nonassoc / %prec 优先级\
                     指令与 %expect：回溯式解析按产生式的声明顺序逐条试，没有「同一格里有几个\
                     动作要挑一个」的场合；要控制歧义文法的取法，请把想要的产生式写在前面\n",
                );
            }
            report
        }
        "ielr" => analysis::format_ielr_report(analysis),
        "lalr" => analysis::format_lalr_report(analysis),
        "lrk" => analysis::format_lrk_report(analysis),
        "lalrk" => analysis::format_lalrk_report(analysis),
        "slrk" => analysis::format_slrk_report(analysis),
        "llk" | "ll0" => analysis::format_llk_report(analysis),
        "lr1" => analysis::format_lr1_report(analysis),
        "slr" => analysis::format_slr_report(analysis),
        "lr0" => analysis::format_lr0_report(analysis),
        _ => {
            let mut report = analysis::format_grammar_report(analysis);
            if !priority.precedence.is_empty() || priority.expect_conflicts.is_some() {
                report.push_str(
                    "\n[提示] LL(1) 模式忽略 %left / %right / %nonassoc / %prec 优先级指令与 %expect\n",
                );
            }
            report
        }
    }
}

/// 跑一遍命令行（返回进程退出码：0 成功 / 1 生成失败 / 2 参数错误）。
pub fn run() -> i32 {
    let _console = crate::console::Session::new();
    let mut arguments: Vec<String> = std::env::args_os()
        .map(|item| item.to_string_lossy().into_owned())
        .collect();
    if arguments.is_empty() {
        arguments.push("HareParse".to_string());
    }
    if let Err(locale_error) = i18n::configure(&mut arguments) {
        write_stderr(&format!("{}{}\n", i18n::text("错误："), locale_error));
        return 2;
    }
    let program = arguments[0].clone();
    if arguments.len() > 1 && arguments[1] == "zip" {
        if arguments.len() == 3
            && (arguments[2] == "help" || arguments[2] == "--help" || arguments[2] == "-h")
        {
            print_usage(&program);
            return 0;
        }
        let mut output = String::new();
        if arguments.len() == 4 && (arguments[2] == "out" || arguments[2] == "--out") {
            output = arguments[3].clone();
        } else if arguments.len() != 2 {
            write_stderr(i18n::text("错误：zip 只接受 out FILE.zip 或 --out FILE.zip\n"));
            return 2;
        }
        return crate::package::package_executable(&program, &output);
    }
    // `lsp` 内嵌在生成器里：同一个可执行文件既是解析器生成器、又是 `.gram` 语言
    // 服务器（VS Code 插件就是用 `HareParse lsp --stdio` 启动它的）。
    if arguments.len() > 1 && arguments[1] == "lsp" {
        return crate::lsp::run_command_line(&arguments[2..]);
    }
    if arguments.len() > 1 && arguments[1] == "man" {
        return crate::manual::run_command_line(&program, &arguments[2..]);
    }
    let Some(options) = parse_arguments(&arguments) else {
        return 2;
    };
    if options.help || arguments.len() <= 1 {
        print_usage(&program);
        return 0;
    }

    let command_mode = options.mode.clone().unwrap_or_default().to_ascii_lowercase();
    if command_mode == "clear" {
        if options.check || options.strict_regex {
            write_stderr(i18n::text(
                "错误：clear 不能与 --check / --strict-regex 同时使用\n",
            ));
            return 2;
        }
        if options.grammar_file.is_some() {
            write_stderr(i18n::text(
                "错误：clear 模式不读取文法文件；请只指定 --out-dir\n",
            ));
            return 2;
        }
        match project::clear_parser_project(&options.out_dir) {
            Ok(removed) => {
                write_stdout(&format!(
                    "{}{}{}",
                    i18n::text("清理完成，共删除 "),
                    removed,
                    i18n::text(" 个生成文件\n")
                ));
                return 0;
            }
            Err(clear_error) => {
                print_error(&clear_error);
                return 1;
            }
        }
    }

    let structured_progress = std::env::var("HAREPARSE_PROGRESS")
        .map(|value| value == "1")
        .unwrap_or(false);
    let terminal_progress = std::io::stderr().is_terminal();
    let show_progress = (structured_progress || terminal_progress)
        && !options.check
        && !options.preprocess_only
        && !options.dump_sections
        && !options.dump_lr_automaton
        && !options.dump_slr_tables
        && !options.dump_mermaid;
    // 百分比按四个已完成的里程碑计算，阶段名表示下一项工作。
    let report_progress = |completed: i32, stage: &str, label: &str| {
        if !show_progress {
            return;
        }
        let percent = completed * 25;
        if structured_progress {
            write_stderr(&format!(
                "@hareparse-progress-v1 {} {}\n",
                percent, stage
            ));
        } else {
            write_stderr(&format!("[{}%] {}\n", percent, i18n::text(label)));
        }
    };

    // [调试] 只跑条件编译预处理：打印处理后的文本与行号映射，不生成产物
    if options.preprocess_only {
        let mut raw_text = GrammarLoader::default_load_text();
        if let Some(path) = options.grammar_file.as_ref() {
            match read_grammar_text(path) {
                Ok(text) => raw_text = text,
                Err(preprocess_error) => {
                    print_error(&preprocess_error);
                    return 1;
                }
            }
        }
        let result = match Preprocessor::run(&raw_text, &options.defines) {
            Ok(result) => result,
            Err(preprocess_error) => {
                print_error(&preprocess_error);
                return 1;
            }
        };
        let mut text = String::new();
        text.push_str(i18n::text("[预处理后文本]\n"));
        text.push_str(&result.text);
        if result.text.is_empty() || !result.text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(i18n::text("[行号映射]\n"));
        for (index, line) in result.line_map.iter().enumerate() {
            text.push_str(&format!("{} {}\n", index + 1, line));
        }
        write_stdout(&text);
        return 0;
    }

    report_progress(0, "grammar", "读取并准备文法");
    let loaded = match options.grammar_file.as_ref() {
        Some(path) => GrammarLoader::load_grammar_file_with_defines(path, &options.defines),
        None => GrammarLoader::load_grammar_text_with_defines(
            &GrammarLoader::default_load_text(),
            &options.defines,
        ),
    };
    let mut config = match loaded {
        Ok(config) => config,
        Err(load_error) => {
            print_error(&load_error);
            return 1;
        }
    };
    // [调试] 只看两个段被收集成什么样（不生成产物）
    if options.dump_sections {
        let mut text = String::new();
        text.push_str("[%epilogue]");
        text.push_str(if config.has_epilogue {
            i18n::text(" 有")
        } else {
            i18n::text(" 无")
        });
        text.push('\n');
        if config.has_epilogue {
            text.push_str(&config.epilogue);
            if config.epilogue.is_empty() || !config.epilogue.ends_with('\n') {
                text.push('\n');
            }
        }
        text.push_str(&format!(
            "{}{}{}",
            i18n::text("[%main] 共 "),
            config.main_blocks.len(),
            i18n::text(" 段\n")
        ));
        for index in 0..config.main_blocks.len() {
            let line = config
                .main_block_lines
                .get(index)
                .copied()
                .unwrap_or(0);
            text.push_str(&format!(
                "--- %main #{}{}{}{}",
                index + 1,
                i18n::text("（第 "),
                line,
                i18n::text(" 行）---\n")
            ));
            text.push_str(&config.main_blocks[index]);
            if config.main_blocks[index].is_empty() || !config.main_blocks[index].ends_with('\n') {
                text.push('\n');
            }
        }
        // #line 用到的行号（动作 / %code / %union），便于核对
        text.push_str("[%union] ");
        if config.union_line > 0 {
            text.push_str(&format!(
                "{}{}{}",
                i18n::text("第 "),
                config.union_line,
                i18n::text(" 行\n")
            ));
        } else {
            text.push_str(i18n::text("无\n"));
        }
        text.push_str(&format!(
            "{}{}{}",
            i18n::text("[%code] 共 "),
            config.user_block_lines.len(),
            i18n::text(" 块:")
        ));
        for line in &config.user_block_lines {
            text.push_str(&format!(" {}", line));
        }
        text.push('\n');
        text.push_str(i18n::text("[动作行号]\n"));
        for (lhs, productions) in &config.grammar.rules {
            for (index, production) in productions.iter().enumerate() {
                if production.action_line == 0 {
                    continue;
                }
                text.push_str(&format!(
                    "  {}[{}{}{}{}",
                    lhs,
                    index,
                    i18n::text("] 第 "),
                    production.action_line,
                    i18n::text(" 行\n")
                ));
            }
        }
        write_stdout(&text);
        return 0;
    }

    // 编辑器解析预览只需要词法结果和具体语法树。
    if options.syntax_only {
        config.tree = true;
        config.cpp_only = false;
        config.user_code.clear();
        config.user_blocks.clear();
        config.user_block_lines.clear();
        config.has_epilogue = false;
        config.epilogue.clear();
        config.epilogue_line = 0;
        config.main_blocks.clear();
        config.main_block_lines.clear();
        config.has_class_body = false;
        config.class_body.clear();
        config.class_body_line = 0;
        config.package_name.clear();
        config.package_declared = false;
        config.imports.clear();
        config.import_lines.clear();
        config.destructors.clear();
        config.destructor_lines.clear();
        config.value_type = None;
        config.has_union = false;
        config.union_body.clear();
        config.union_members.clear();
        config.symbol_value_member.clear();
        config.copies.clear();
        for productions in config.grammar.rules.values_mut() {
            for production in productions.iter_mut() {
                production.action.clear();
                production.action_line = 0;
            }
        }
    }
    let grammar = config.grammar.clone();
    let tokens = config.tokens.clone();

    // 模式策略：命令行优先。
    let mut mode = if config.mode.is_empty() {
        "ll1".to_string()
    } else {
        config.mode.clone()
    };
    let mut mode_lookahead: i32 = -1;
    if let Some(requested) = options.mode.as_ref() {
        let Some((normalized, inline_k)) = normalize_mode_name(requested) else {
            write_stderr(&format!(
                "{}{}{}",
                i18n::text("错误：未知的生成模式 "),
                requested,
                i18n::text(
                    "（支持 lex / ll0 / ll1 / llk / lr0 / slr / slrk / lalr / lalrk / lr1 / \
                     lrk / ielr / glr / earley / cyk / dd，也接受 LL(1) / LL(2) / LALR(k) \
                     这种带 k 的写法）\n"
                )
            ));
            return 2;
        };
        mode = normalized;
        mode_lookahead = inline_k;
    }
    if mode != "ll1"
        && mode != "llk"
        && mode != "ll0"
        && !is_lr_mode(&mode)
        && !is_lex_mode(&mode)
        && !is_dd_mode(&mode)
    {
        write_stderr(&format!(
            "{}{}{}",
            i18n::text("错误：未知的生成模式 "),
            mode,
            i18n::text(
                "（只支持 lex / ll1 / lr0 / slr / lalr / lr1 / ielr / glr / earley / cyk / \
                 dd / lrk / lalrk / slrk / llk）\n"
            )
        ));
        return 2;
    }
    // `%mode lex`：只导出词法器，解析相关的指令都不参与产物
    if is_lex_mode(&mode) {
        if !config.post_tokens.is_empty() {
            write_stderr("错误：%posttokens 需要语法分析入口，不能用于 lex 模式\n");
            return 2;
        }
        let mut rule_count = 0usize;
        for productions in config.grammar.rules.values() {
            rule_count += productions.len();
        }
        let mut ignored = String::new();
        if rule_count > 0 {
            add_ignored(
                &mut ignored,
                &format!("{}{}{}", i18n::text("产生式 "), rule_count, i18n::text(" 条")),
            );
        }
        if config.tree {
            add_ignored(&mut ignored, "%tree");
        }
        if config.uses_sync {
            add_ignored(&mut ignored, "%sync");
        }
        if !config.destructors.is_empty() {
            add_ignored(&mut ignored, "%destructor");
        }
        if config.error_context_declared {
            add_ignored(
                &mut ignored,
                i18n::text("%error_context（词法产物的错误没有上下文行）"),
            );
        }
        if !ignored.is_empty() {
            write_stderr(&format!(
                "{}{}{}",
                i18n::text("提示：%mode lex 只导出词法器，已忽略："),
                ignored,
                i18n::text("（产物里没有解析器；要解析请换成别的 --mode）\n")
            ));
        }
    }
    // LR(k) / LALR(k) 的 k：命令行 --lookahead 覆盖 %lookahead，缺省 2
    let lookahead_mode = matches!(mode.as_str(), "lrk" | "lalrk" | "slrk" | "llk" | "ll0");
    let mut lookahead_k = 1i32;
    if lookahead_mode {
        lookahead_k = if let Some(value) = options.lookahead {
            value
        } else if mode_lookahead >= 0 {
            mode_lookahead
        } else if config.lookahead_declared {
            config.lookahead
        } else {
            2
        };
    }
    if mode == "ll0" {
        // ll0 就是「不看 lookahead」，写别的值没意义
        lookahead_k = 0;
    }
    if lookahead_mode {
        let encoding_max = analysis::lookahead_encoding_max_k(tokens.len());
        if lookahead_k > encoding_max {
            write_stderr(&format!(
                "{}{}{}{}{}{}{}",
                i18n::text("错误：k = "),
                lookahead_k,
                i18n::text(" 太大——"),
                tokens.len(),
                i18n::text(" 个 Token 的 k 元组列编码放不进 64 位（这个文法最多 k = "),
                encoding_max,
                i18n::text("）\n")
            ));
            return 2;
        }
    }
    if !is_lex_mode(&mode)
        && !lookahead_mode
        && (options.lookahead.is_some() || config.lookahead_declared)
    {
        write_stderr(&format!(
            "{}{}{}",
            i18n::text(
                "错误：展望符长度（%lookahead / --lookahead）只对 lrk / lalrk / slrk / llk \
                 有意义，当前模式是 "
            ),
            mode_label_text(&mode),
            i18n::text("：要按 k 元组建表请用 --mode lrk / lalrk / slrk / llk\n")
        ));
        return 2;
    }

    // error 产生式 / %sync 的模式限制要按「实际生效的模式」判
    if config.uses_error && mode == "ll1" {
        let failure = Error::new(
            i18n::text(
                "当前模式是 LL(1)，不支持 error 产生式：自顶向下分析没有「弹栈到最近的\
                 恢复点」这个动作，请改用 --mode lr0 / slr / lalr / lr1 / ielr，或把恢复\
                 改成 %sync SEMI 这种同步 Token",
            ),
            0,
        );
        print_error(&failure);
        return 1;
    }
    if is_dd_mode(&mode) && config.uses_error {
        let failure = Error::new(
            i18n::text(
                "当前模式是 DD（递归下降），不支持 error 产生式：递归下降是「照产生式右部\
                 往下调用」，没有「弹栈到最近的恢复点」这个动作；请改用 --mode lalr / ielr，\
                 或把恢复改成 %sync SEMI 这种同步 Token（DD 下 %sync 是允许的）",
            ),
            0,
        );
        print_error(&failure);
        return 1;
    }
    if is_dd_mode(&mode) && !config.destructors.is_empty() {
        let failure = Error::new(
            i18n::text(
                "当前模式是 DD（递归下降），不支持 %destructor：回溯式解析会把同一条产生式\
                 试很多遍，哪些值被丢弃、丢几次都没有确定答案；请改用 --mode lalr / ielr",
            ),
            0,
        );
        print_error(&failure);
        return 1;
    }
    // 目标语言策略同样命令行优先：--lang 覆盖 %lang，缺省 cpp17
    let mut lang = if config.lang.is_empty() {
        "cpp17".to_string()
    } else {
        config.lang.clone()
    };
    if let Some(requested) = options.lang.as_ref() {
        lang = requested.clone();
    }
    if !matches!(
        lang.as_str(),
        "c" | "cpp17" | "python" | "csharp" | "rust" | "go" | "java" | "js" | "lepus" | "gram"
    ) {
        write_stderr(&format!(
            "{}{}{}",
            i18n::text("错误：未知的目标语言 "),
            lang,
            i18n::text(
                "（只支持 c / cpp17 / python / csharp / rust / go / java / js / lepus / \
                 gram）\n"
            )
        ));
        return 2;
    }
    // C 与显式 vm 必须能编译共享正则；原生路径保留诊断提醒
    if !config.regex_diagnostics.is_empty() {
        let cpp_lexer = options.cpp_lexer.clone().unwrap_or_else(|| config.cpp_lexer.clone());
        if !options.check && (lang == "c" || (lang == "cpp17" && cpp_lexer == "vm")) {
            print_error(&config.regex_diagnostics[0]);
            return 1;
        }
        if !options.check {
            let mut text = String::new();
            for item in &config.regex_diagnostics {
                text.push_str(i18n::text("警告："));
                if item.line > 0 {
                    text.push_str(&format!(
                        "{}{}{}",
                        i18n::text("第 "),
                        item.line,
                        i18n::text(" 行：")
                    ));
                }
                text.push_str(&item.message);
                text.push('\n');
            }
            text.push_str(i18n::text(
                "      以上是生成器自带的正则编译器（C99 用来编表的那一个）给的判断：\n      ",
            ));
            text.push_str(&lang);
            text.push_str(i18n::text(
                " 的产物把正则原样交给该语言自带的正则库（C++ 的 std::regex / Python 的 \
                 re / C# 的 Regex / Rust 的 regex / Java 的 Pattern / JS 的 RegExp），\n      \
                 它不认识不等于目标语言不认——若你对该语言的正则语法十分了解、确认这条\
                 正则没问题，可以忽略本警告。\n",
            ));
            write_stderr(&text);
        }
    }
    // `--lang gram`：只导出「文法原文件 + 分析报告」，没有解析器 / 词法器代码
    let gram_target = lang == "gram";
    if config.cpp_only && lang != "cpp17" && !gram_target {
        let failure = Error::new(
            format!(
                "{}{}{}",
                i18n::text(
                    "这份文法写了 %cpp_only：只能生成 C++17 产物，不能用 --lang "
                ),
                lang,
                i18n::text("；要么换目标语言，要么删掉文法里的 %cpp_only")
            ),
            0,
        );
        print_error(&failure);
        return 1;
    }
    if config.cpp_only && gram_target {
        write_stderr(i18n::text(
            "提示：%cpp_only 约束的是代码生成，--lang gram 只导出文法与分析报告，已忽略\n",
        ));
    }

    // Python 产物没有 C 系列的语义值模型：这些写法一律直接报错
    if lang == "python" {
        let reject = i18n::text("Python 产物不支持 ");
        if config.value_type.is_some() {
            print_error(&Error::new(
                format!(
                    "{}{}",
                    reject,
                    i18n::text(
                        "%value_type：Python 的语义值是任意对象（词法器直接给出 str / int / \
                         float），不需要声明类型"
                    )
                ),
                0,
            ));
            return 1;
        }
        if config.has_union {
            print_error(&Error::new(
                format!(
                    "{}{}",
                    reject,
                    i18n::text(
                        "%union / %token <成员>：Python 的语义值是任意对象，没有联合体成员这一层"
                    )
                ),
                0,
            ));
            return 1;
        }
    }

    // `%namespace` / `--namespace` 只对 C++17 产物有效
    let name_space = options
        .cpp_namespace
        .clone()
        .unwrap_or_else(|| config.cpp_namespace.clone());
    if lang == "c" && !name_space.is_empty() {
        print_error(&Error::new(
            format!(
                "{}{}{}",
                i18n::text("命名空间（%namespace / --namespace "),
                name_space,
                i18n::text(
                    "）只对 C++17 产物有效：C 产物没有命名空间，文件名也不带前缀；要么去掉 \
                     --lang c，要么删掉命名空间设置"
                )
            ),
            0,
        ));
        return 1;
    }
    // `%class` / `--class` 反过来只对 Python 产物有效
    let python_class = options
        .python_class
        .clone()
        .unwrap_or_else(|| config.python_class.clone());
    if lang != "python" && !gram_target && !python_class.is_empty() {
        print_error(&Error::new(
            format!(
                "{}{}{}",
                i18n::text("解析器类名（%class / --class "),
                python_class,
                i18n::text(
                    "）只对 Python 产物有效：C / C++17 产物的接口是固定名字，要改命名空间\
                     请用 %namespace / --namespace"
                )
            ),
            0,
        ));
        return 1;
    }
    if gram_target && !python_class.is_empty() {
        write_stderr(&format!(
            "{}{}{}",
            i18n::text("提示：解析器类名（%class / --class "),
            python_class,
            i18n::text("）只对 Python 产物有效，--lang gram 下已忽略\n")
        ));
    }

    // `%package` / `%import` / `%class_body` 是 csharp / rust / go 专属指令
    {
        let package_like = matches!(lang.as_str(), "csharp" | "rust" | "go");
        let mut ignored = String::new();
        if config.package_declared {
            ignored.push_str("%package");
        }
        if !config.imports.is_empty() {
            ignored.push_str(if ignored.is_empty() { "" } else { " / " });
            ignored.push_str("%import");
        }
        if config.has_class_body {
            ignored.push_str(if ignored.is_empty() { "" } else { " / " });
            ignored.push_str("%class_body");
        }
        if !package_like && !ignored.is_empty() {
            write_stderr(&format!(
                "{}{}{}{}{}",
                i18n::text("提示："),
                ignored,
                i18n::text(" 只对 --lang csharp / rust / go 有意义，"),
                lang,
                i18n::text(" 下已忽略\n")
            ));
        }
        if (package_like || gram_target) && !name_space.is_empty() {
            write_stderr(&format!(
                "{}{}{}{}{}",
                i18n::text("提示：命名空间（%namespace / --namespace "),
                name_space,
                i18n::text("）只对 C++17 产物有效，"),
                lang,
                i18n::text(" 下已忽略（请改用 %package）\n")
            ));
        }
        // %destructor 靠 C 的「手工释放」语义：C# / Rust 没有落点
        if package_like && !config.destructors.is_empty() {
            let tail = if lang == "rust" {
                i18n::text(
                    " 的语义值按值拷贝、由所有权回收，不需要手工释放（这条边界写在 \
                     README 与 doc/07-codegen.md 里）",
                )
            } else {
                i18n::text(
                    " 的语义值靠 GC 回收，不需要手工释放（这条边界写在 README 与 \
                     doc/07-codegen.md 里）",
                )
            };
            print_error(&Error::new(
                format!(
                    "{}{}{}",
                    i18n::text("%destructor 只对 C / C++17 产物有效："),
                    lang,
                    tail
                ),
                0,
            ));
            return 1;
        }
        if gram_target && !config.destructors.is_empty() {
            write_stderr(i18n::text(
                "提示：%destructor 只对 C / C++17 产物有效，--lang gram 下已忽略\n",
            ));
        }
    }

    // 教学模式策略：命令行优先（--teach / --no-teach 覆盖 %teach），缺省关闭
    let mut teach = config.teach;
    if let Some(value) = options.teach {
        teach = value;
    }
    if teach && mode == "ll1" {
        write_stderr(&format!(
            "{}{}{}",
            i18n::text("提示：教学模式只对 lr0 / slr / lalr / lr1 / ielr 有意义，"),
            mode_label_text(&mode),
            i18n::text(" 下已忽略\n")
        ));
        teach = false;
    }
    // 状态机图示的开关（命令行优先，覆盖 %mermaid）
    let mut mermaid_enabled = config.mermaid;
    if let Some(value) = options.mermaid {
        mermaid_enabled = value;
    }
    // 工程构建文件的开关（命令行优先，覆盖 %build_files）
    let mut build_files = config.build_files;
    if let Some(value) = options.build_files {
        build_files = value;
    }

    let priority = config.priority.clone();
    let lex_spec = lex_spec_from_config(&config);

    let mut analysis_result = AnalysisResult::default();
    let mut report = String::new();
    let analysis_started = std::time::Instant::now();
    let cache_enabled = options.incremental && !is_lex_mode(&mode);
    let cache_directory = options.cache_dir.clone().unwrap_or_else(|| {
        PathBuf::from(&options.out_dir)
            .join(".hareparse-cache")
            .to_string_lossy()
            .into_owned()
    });
    let mut cache_key = String::new();
    let mut cache_reason = String::new();
    let mut cache_hit = false;
    if cache_enabled {
        report_progress(1, "cache", "查找分析缓存");
        let build = GenerationCache::build_id(&arguments[0]);
        if !build.is_empty() {
            cache_key = GenerationCache::key(
                &grammar,
                &tokens,
                &priority,
                &mode,
                lookahead_k,
                teach,
                if lang == "java" || lang == "js" {
                    "narrow"
                } else {
                    "wide"
                },
                &build,
            );
            if !options.rebuild {
                match GenerationCache::load(&cache_directory, &cache_key, &grammar) {
                    Ok((restored, restored_report)) => {
                        analysis_result = restored;
                        report = restored_report;
                        cache_hit = true;
                    }
                    Err(reason) => cache_reason = reason,
                }
            } else {
                cache_reason = "强制重新分析".to_string();
            }
        } else {
            cache_reason = "无法读取生成器内容标识".to_string();
        }
    }
    if !cache_hit {
        if is_lex_mode(&mode) {
            report_progress(1, "prepare", "准备词法器生成");
            // 词法模式没有分析层：不建表、不算 FIRST/FOLLOW、不做冲突检查
            report = if gram_target {
                "词法模式（%mode lex）：只做词法分析（Token 表 / 最长匹配），不生成解析器\n"
            } else {
                "词法模式（%mode lex）：只导出词法器，不生成解析器\n"
            }
            .to_string();
        } else {
            report_progress(1, "analysis", "分析文法");
            match analysis::analyze(&grammar, &tokens, &mode, Some(&priority), teach, lookahead_k)
            {
                Ok(result) => analysis_result = result,
                Err(analysis_error) => {
                    print_error(&analysis_error);
                    return 1;
                }
            }
            if is_glr_mode(&mode) {
                if mode == "earley" || mode == "cyk" {
                    let chart = analysis::build_chart_grammar(&analysis_result);
                    report = format!("[生成模式] {} 图表解析\n", mode_label_text(&mode));
                    if mode == "earley" {
                        report.push_str(&format!(
                            "[图表] 对原文法做预测、扫描与完成；产生式 {} 条\n",
                            chart.lhs.len()
                        ));
                    } else {
                        report.push_str(&format!(
                            "[CNF] 生成期消除空产生式与单元规则并二分长规则：终结符规则 {} \
                             条，二元规则 {} 条；空串{}\n",
                            chart.terminal_rules.len(),
                            chart.binary_rules.len(),
                            if chart.accepts_empty {
                                "可接受"
                            } else {
                                "不可接受"
                            }
                        ));
                    }
                    if lang == "java" || lang == "js" {
                        report.push_str(
                            "[结果] Earley 图表保留第一棵派生树；窄后端不执行语义动作\n",
                        );
                    } else {
                        report.push_str(
                            "[结果] 图表判定后复用 GLR 运行时重建歧义树与执行原语义动作\n",
                        );
                    }
                }
            } else {
                report = analysis_report(&mode, &analysis_result, &priority);
            }
        }
    }
    if cache_enabled {
        let milliseconds = analysis_started.elapsed().as_millis();
        let mut text = String::new();
        text.push_str(i18n::text("[增量生成] "));
        text.push_str(if cache_hit {
            i18n::text("分析缓存命中")
        } else {
            i18n::text("分析缓存未命中")
        });
        text.push_str(&format!(" / {} ms", milliseconds));
        if !cache_hit {
            text.push_str(&format!(" / {}", cache_reason));
        }
        text.push('\n');
        write_stderr(&text);
        if !cache_hit && !cache_key.is_empty() && !options.check {
            if let Err(save_reason) =
                GenerationCache::save(&cache_directory, &cache_key, &analysis_result, &report)
            {
                write_stderr(&format!(
                    "{}{}\n",
                    i18n::text("[增量生成] 缓存写入失败，继续生成："),
                    save_reason
                ));
            }
        }
    }
    // %sync 不进分析层，但报告里单列一节
    if !is_lex_mode(&mode) && !config.sync_tokens.is_empty() {
        report.push_str("\n[同步 Token]\n%sync 恢复锚点（运行时按声明顺序查）:");
        for token in &config.sync_tokens {
            report.push(' ');
            report.push_str(token);
        }
        report.push('\n');
    }
    // 生成期警告：error 列上的冲突（按 yacc 惯例取移进优先，不中止生成）
    for message in &analysis_result.warnings {
        write_stderr(&format!("{}{}\n", i18n::text("警告："), message));
    }
    // %union 下没给 NUMBER 绑成员时，内建数字词法解析出的数值没地方放
    let number_from_builtin =
        !config.token_defs.contains_key("NUMBER") && !lex_spec.regex.contains_key("NUMBER");
    let uses_number = analysis_result
        .productions
        .iter()
        .any(|production| production.rhs.iter().any(|symbol| symbol == "NUMBER"));
    if config.has_union
        && number_from_builtin
        && uses_number
        && !config.symbol_value_member.contains_key("NUMBER")
    {
        write_stderr(i18n::text(
            "警告：%union 下 NUMBER 没有绑语义值成员，数字 Token 的语义值恒为零值；要用\
             它的值请写 %token <成员> NUMBER\n",
        ));
    }
    // 冲突不中止生成时在终端上明确提醒一声
    let allow_conflicts = mode == "lr0" || mode == "lr1" || (teach && is_lr_mode(&mode));
    if allow_conflicts && !analysis_result.unresolved.is_empty() {
        write_stderr(&format!(
            "{}{}{}{}{}{}{}",
            i18n::text("警告：该文法不是 "),
            mode_label_text(&mode),
            i18n::text(" 文法，表里有 "),
            analysis_result.unresolved.len(),
            i18n::text(" 处未消解冲突；已按移进优先写表继续生成"),
            if teach {
                i18n::text("（详见报告里的「教学提示」）")
            } else {
                i18n::text("（详见报告里的「未消解冲突」）")
            },
            "\n"
        ));
    }
    if let Some(path) = options.report.as_ref() {
        if std::fs::write(path, report.as_bytes()).is_err() {
            write_stderr(&format!(
                "{}{}\n",
                i18n::text("错误：无法写入报告文件 "),
                path
            ));
            return 2;
        }
    }
    if options.dump_lr_automaton || options.dump_slr_tables {
        if is_lex_mode(&mode) {
            write_stderr(i18n::text(
                "错误：--dump-lr-automaton / --dump-slr-tables 需要语法分析，%mode lex 只导出\
                 词法器、没有表可看\n",
            ));
            return 2;
        }
        if !is_lr_mode(&mode) {
            write_stderr(i18n::text(
                "错误：--dump-lr-automaton / --dump-slr-tables 只在 --mode lr0 / slr / lalr / \
                 lr1 / ielr / lrk / lalrk 下可用\n",
            ));
            return 2;
        }
        if options.dump_lr_automaton {
            let text = dump_automaton(&mode, &analysis_result);
            write_stdout(&text);
        }
        if options.dump_slr_tables {
            let text = dump_tables(&mode, &analysis_result);
            write_stdout(&text);
        }
    }

    if options.dump_mermaid {
        // lex 模式没有自动机图，只画词法 DFA
        let mut diagrams = if is_lex_mode(&mode) {
            Vec::new()
        } else {
            mermaid::Mermaid::grammar_diagrams(&analysis_result)
        };
        match mermaid::Mermaid::lexer_diagrams(&lex_spec) {
            Ok(lexer) => diagrams.extend(lexer),
            Err(mermaid_error) => {
                print_error(&mermaid_error);
                return 1;
            }
        }
        if diagrams.is_empty() {
            write_stderr(&format!(
                "{}{}{}",
                i18n::text("提示："),
                mode_label_text(&mode),
                i18n::text(
                    " 没有可画的状态机（LL(1) 的预测分析表不是状态机），文法里也没有 \
                     %token regex / %identifier 的 DFA\n"
                )
            ));
        }
        write_stdout(&mermaid::Mermaid::markdown_fences(&diagrams));
    }

    report_progress(2, "generate", "生成产物");
    let mut request = ProjectRequest::new(&grammar, &tokens);
    request.strict_regex = options.strict_regex;
    request.token_defs = Some(&config.token_defs);
    request.tree = config.tree;
    request.max_stack_depth = config.max_stack_depth;
    request.max_errors = config.max_errors;
    request.error_recovery_tokens = config.error_recovery_tokens;
    request.error_context = config.error_context;
    request.destructors = Some(&config.destructors);
    request.has_epilogue = config.has_epilogue;
    request.epilogue = Some(&config.epilogue);
    request.space_chars = if config.space_declared {
        Some(config.space_chars.as_str())
    } else {
        None
    };
    request.main_blocks = Some(&config.main_blocks);
    request.main_block_lines = Some(&config.main_block_lines);
    request.mode = mode.clone();
    request.lookahead_k = lookahead_k;
    request.lang = lang.clone();
    request.example_input = config.example_input.clone();
    // 命令行 --namespace 覆盖 %namespace；都没有就是空串（退化成现状）
    request.cpp_namespace = options
        .cpp_namespace
        .clone()
        .unwrap_or_else(|| config.cpp_namespace.clone());
    request.snake_case = options.snake_case.unwrap_or(config.snake_case);
    request.cpp_lexer = options
        .cpp_lexer
        .clone()
        .unwrap_or_else(|| config.cpp_lexer.clone());
    if lang != "cpp17" {
        // 非 C++17 目标根本不用这个字段；只在用户显式指定过时提一句
        if options.cpp_lexer.is_some() || config.cpp_lexer_declared {
            write_stderr(&format!(
                "{}{}{}",
                i18n::text("提示：%cpp_lexer / --cpp-lexer 只对 --lang cpp17 有意义，"),
                lang,
                i18n::text(" 下已忽略\n")
            ));
        }
        request.cpp_lexer = "dfa".to_string();
    }
    request.rust_lexer = options
        .rust_lexer
        .clone()
        .unwrap_or_else(|| config.rust_lexer.clone());
    if lang != "rust" && (options.rust_lexer.is_some() || config.rust_lexer_declared) {
        write_stderr(&format!(
            "{}{}{}",
            i18n::text("提示：%rust_lexer / --rust-lexer 只对 --lang rust 有意义，"),
            lang,
            i18n::text(" 下已忽略\n")
        ));
    }
    // 统一 %lexer 的 vm 只有 C++17 支持；Rust / Go 忽略该取值，回退 std。
    if lang == "rust"
        && config.lexer_declared
        && !config.rust_lexer_declared
        && options.rust_lexer.is_none()
        && request.rust_lexer == "vm"
    {
        request.rust_lexer = "std".to_string();
    }
    request.go_lexer = config.go_lexer.clone();
    if lang == "go"
        && config.lexer_declared
        && !config.go_lexer_declared
        && request.go_lexer == "vm"
    {
        request.go_lexer = "std".to_string();
    }
    if lang != "go" && config.go_lexer_declared {
        write_stderr(&format!(
            "{}{}{}",
            i18n::text("提示：%go_lexer 只对 --lang go 有意义，"),
            lang,
            i18n::text(" 下已忽略\n")
        ));
    }
    request.c_prefix = options
        .c_prefix
        .clone()
        .unwrap_or_else(|| config.c_prefix.clone());
    if !request.c_prefix.is_empty() && lang != "c" {
        write_stderr(&format!(
            "{}{}{}",
            i18n::text("提示：%prefix / --prefix 只对 --lang c 有意义，"),
            lang,
            i18n::text(" 下已忽略\n")
        ));
        request.c_prefix.clear();
    }
    // 命令行 --class 覆盖 %class；都没有就是空串（缺省类名 Parser）
    request.python_class = options
        .python_class
        .clone()
        .unwrap_or_else(|| config.python_class.clone());
    // %package / %import / %class_body：只对 --lang csharp / rust / go 生效
    request.package_name = config.package_name.clone();
    request.imports = Some(&config.imports);
    request.class_body = Some(&config.class_body);
    request.class_body_line = config.class_body_line;
    request.source_name = options.grammar_file.clone().unwrap_or_default();
    // #line 的行号信息（.gram 路径 + 各段的起始行）
    let line_info = LineInfo {
        grammar_path: request.source_name.clone(),
        union_line: config.union_line,
        epilogue_line: config.epilogue_line,
        user_block_lines: &config.user_block_lines,
        main_lines: &config.main_block_lines,
        user_blocks: &config.user_blocks,
    };
    request.lines = Some(line_info);
    request.report_text = report;
    // RESULT.md 默认是简化版（到「未消解冲突」为止）
    request.full_report = options.full_report;
    // --lang gram：把文法原文件导出到产物目录，所以这里留一份原文
    let grammar_source_text: String = if gram_target {
        match options.grammar_file.as_ref() {
            Some(path) => match read_grammar_text(path) {
                Ok(text) => text,
                Err(source_error) => {
                    print_error(&source_error);
                    return 1;
                }
            },
            None => GrammarLoader::default_load_text(),
        }
    } else {
        String::new()
    };
    if gram_target {
        request.grammar_text = Some(&grammar_source_text);
    }
    request.priority = Some(&priority);
    request.teach = teach;
    request.mermaid = mermaid_enabled;
    request.uses_error = config.uses_error;
    request.sync_tokens = Some(&config.sync_tokens);
    request.lex_spec = Some(&lex_spec);
    request.user_code = config.user_code.clone();
    if let Some(value_type) = config.value_type.as_deref() {
        // %value_type：语义值类型由生成器补 typedef，用户不用自己写
        request.value_type = Some(value_type);
    }
    if config.has_union {
        // %union：语义值类型由生成器追加到 parser_user.h，$n / $$ 按符号成员展开
        request.union_body = Some(&config.union_body);
        request.union_members = Some(&config.union_members);
        request.symbol_value_member = Some(&config.symbol_value_member);
    }
    // 分析表已经为报告算过一次，生成阶段直接复用（lex 模式没有分析表）
    request.analysis = if is_lex_mode(&mode) {
        None
    } else {
        Some(&analysis_result)
    };
    request.copies = Some(&config.copies);

    if options.check {
        let compatibility = regex_compatibility::analyze(
            &lex_spec,
            &request.lang,
            &request.cpp_lexer,
        );
        write_stdout(&regex_compatibility::markdown(&compatibility));
    }
    let mut generated: BTreeMap<String, String> = BTreeMap::new();
    if let Err(generate_error) = project::generate_parser_project(&mut request, &mut generated) {
        print_error(&generate_error);
        return 1;
    }
    if options.check {
        write_stdout(i18n::text("校验通过；未写出生成产物。\n"));
        return 0;
    }
    if !build_files {
        // 只写目标语言源码与 RESULT.md：构建工程文件不导出
        generated.retain(|name, _| !project::is_build_file_name(name));
        write_stdout(i18n::text(
            "已按 --no-build-files / %build_files off 跳过工程构建文件\n",
        ));
    }
    report_progress(3, "write", "写入文件");
    let mut written: Vec<String> = Vec::new();
    if let Err(write_error) =
        project::write_parser_project(&options.out_dir, &generated, &mut written, !build_files)
    {
        print_error(&write_error);
        return 1;
    }
    write_stdout(&format!(
        "{}{}\n",
        i18n::text("解析完成，解析详情参考 "),
        result_doc_path(&options.out_dir, &written)
    ));
    report_progress(4, "done", "生成完成");
    0
}

//! 临时对拍工具：用 Rust 侧组装层生成整份工程，落到指定目录。
//!
//! 用法：`gen_project <gram文件> <输出目录> [lang] [mode]`
//!
//! 语义与 C++ CLI 的「只给 `--grammar-file` + `--out-dir`」一致：`%lang` /
//! `%mode` 没写时取缺省（cpp17 / ielr）；命令行给的两个参数只做覆盖。

use hareparse::analysis::AnalysisResult;
use hareparse::analysis_mode::is_lex_mode;
use hareparse::grammar_loader::GrammarLoader;
use hareparse::grammar_types::LexSpec;
use hareparse::project::{generate_parser_project, write_parser_project, LineInfo, ProjectRequest};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        panic!("用法：gen_project <gram文件> <输出目录> [lang] [mode]");
    }
    let config = GrammarLoader::load_grammar_file(&args[1]).expect("文法加载失败");
    let lang = args.get(3).cloned().unwrap_or_else(|| config.lang.clone());
    let mode = args.get(4).cloned().unwrap_or_else(|| config.mode.clone());
    let lex_spec = LexSpec {
        regex: config.regex_defs.clone(),
        identifier: config.identifier_pattern.clone(),
        commits: config.commits.clone(),
        token_lex_order: config.token_lex_order.clone(),
        token_aliases: config.token_aliases.clone(),
        post_lex: config.post_lex.clone(),
        post_tokens: config.post_tokens.clone(),
    };
    // LR(k) / LALR(k) 的 k：只有 lrk / lalrk / slrk / llk / ll0 用得上，
    // 其余模式一律 k = 1（与 C++ CLI 的取值规则一致）
    let lookahead_mode = matches!(mode.as_str(), "lrk" | "lalrk" | "slrk" | "llk" | "ll0");
    let mut lookahead_k = 1;
    if lookahead_mode {
        lookahead_k = if config.lookahead_declared { config.lookahead } else { 2 };
    }
    if mode == "ll0" {
        lookahead_k = 0;
    }
    // 词法模式没有分析表（C++ 那边一律传 nullptr）
    let analysis: Option<AnalysisResult> = if is_lex_mode(&mode) {
        None
    } else {
        Some(
            hareparse::analysis::analyze(
                &config.grammar,
                &config.tokens,
                &mode,
                Some(&config.priority),
                config.teach,
                lookahead_k,
            )
            .expect("分析失败"),
        )
    };
    let grammar_text = std::fs::read_to_string(&args[1]).expect("读取文法原文失败");
    // 分析报告文本（--lang gram 与 --full-report 会把它钉进产物文档）
    let mut report = String::new();
    if let Some(analysis) = analysis.as_ref() {
        report = match mode.as_str() {
            "dd" => hareparse::analysis::format_dd_report(analysis),
            "glr" | "earley" | "cyk" => hareparse::analysis::format_glr_report(analysis),
            "ielr" => hareparse::analysis::format_ielr_report(analysis),
            "lalr" => hareparse::analysis::format_lalr_report(analysis),
            "lr0" => hareparse::analysis::format_lr0_report(analysis),
            "lr1" => hareparse::analysis::format_lr1_report(analysis),
            "lrk" => hareparse::analysis::format_lrk_report(analysis),
            "lalrk" => hareparse::analysis::format_lalrk_report(analysis),
            "slrk" => hareparse::analysis::format_slrk_report(analysis),
            "slr" => hareparse::analysis::format_slr_report(analysis),
            "llk" | "ll0" => hareparse::analysis::format_llk_report(analysis),
            _ => hareparse::analysis::format_grammar_report(analysis),
        };
    } else if lang == "gram" {
        report = "词法模式（%mode lex）：只做词法分析（Token 表 / 最长匹配），不生成解析器\n"
            .to_string();
    } else {
        report = "词法模式（%mode lex）：只导出词法器，不生成解析器\n".to_string();
    }
    if !is_lex_mode(&mode) && !config.sync_tokens.is_empty() {
        report.push_str("\n[同步 Token]\n%sync 恢复锚点（运行时按声明顺序查）:");
        for token in &config.sync_tokens {
            report.push(' ');
            report.push_str(token);
        }
        report.push('\n');
    }
    let lines = LineInfo {
        grammar_path: args[1].clone(),
        union_line: config.union_line,
        epilogue_line: config.epilogue_line,
        user_block_lines: &config.user_block_lines,
        user_blocks: &config.user_blocks,
        main_lines: &config.main_block_lines,
    };
    let mut request = ProjectRequest::new(&config.grammar, &config.tokens);
    request.token_defs = Some(&config.token_defs);
    request.tree = config.tree;
    request.teach = config.teach;
    request.mermaid = config.mermaid;
    request.uses_error = config.uses_error;
    request.error_context = config.error_context;
    request.destructors = Some(&config.destructors);
    request.sync_tokens = Some(&config.sync_tokens);
    request.has_epilogue = config.has_epilogue;
    request.epilogue = Some(&config.epilogue);
    request.space_chars = if config.space_declared {
        Some(config.space_chars.as_str())
    } else {
        None
    };
    request.lines = Some(lines);
    request.main_blocks = Some(&config.main_blocks);
    request.main_block_lines = Some(&config.main_block_lines);
    request.max_stack_depth = config.max_stack_depth;
    request.max_errors = config.max_errors;
    request.error_recovery_tokens = config.error_recovery_tokens;
    request.mode = mode.clone();
    request.lookahead_k = lookahead_k;
    request.lang = lang.clone();
    request.example_input = config.example_input.clone();
    request.cpp_namespace = config.cpp_namespace.clone();
    request.c_prefix = config.c_prefix.clone();
    request.cpp_lexer = config.cpp_lexer.clone();
    request.rust_lexer = config.rust_lexer.clone();
    request.snake_case = config.snake_case;
    request.python_class = config.python_class.clone();
    request.package_name = config.package_name.clone();
    request.imports = Some(&config.imports);
    request.class_body = Some(&config.class_body);
    request.class_body_line = config.class_body_line;
    request.source_name = args[1].clone();
    request.report_text = report;
    request.priority = Some(&config.priority);
    request.lex_spec = Some(&lex_spec);
    request.user_code = config.user_code.clone();
    request.grammar_text = Some(&grammar_text);
    request.value_type = config.value_type.as_deref();
    if config.has_union {
        request.union_body = Some(&config.union_body);
        request.union_members = Some(&config.union_members);
        request.symbol_value_member = Some(&config.symbol_value_member);
    }
    request.analysis = analysis.as_ref();
    request.copies = Some(&config.copies);

    let mut project = std::collections::BTreeMap::new();
    generate_parser_project(&mut request, &mut project).expect("工程组装失败");
    if !config.build_files {
        project.retain(|name, _| !hareparse::project::is_build_file_name(name));
    }
    let mut written: Vec<String> = Vec::new();
    write_parser_project(&args[2], &project, &mut written, !config.build_files)
        .expect("写盘失败");
    println!("写出 {} 个文件", written.len());
    for path in &written {
        println!("  {}", path);
    }
}

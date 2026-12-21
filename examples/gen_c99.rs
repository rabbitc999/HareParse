//! 临时对拍工具：用 Rust 侧 C99 后端生成 parser.c，落到 tmp_diff/rust_c99_<名>/。
//!
//! 用法：cargo run --example gen_c99 -- <gram文件> <输出目录>

use hareparse::analysis::AnalysisResult;
use hareparse::code_gen_c99::custom_parser;
use hareparse::grammar_loader::GrammarLoader;
use hareparse::grammar_types::LexSpec;
use hareparse::utils::collapse_blank_lines;

/// 程序入口。
fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 3 {
        panic!("用法：gen_c99 <gram文件> <输出目录>");
    }
    let config = GrammarLoader::load_grammar_file(&args[1]).expect("文法加载失败");
    let analysis: AnalysisResult = hareparse::analysis::analyze(
        &config.grammar,
        &config.tokens,
        &config.mode,
        Some(&config.priority),
        config.teach,
        config.lookahead,
    )
    .expect("分析失败");
    let lex_spec = LexSpec {
        regex: config.regex_defs.clone(),
        identifier: config.identifier_pattern.clone(),
        commits: config.commits.clone(),
        token_lex_order: config.token_lex_order.clone(),
        token_aliases: config.token_aliases.clone(),
        post_lex: config.post_lex.clone(),
        post_tokens: config.post_tokens.clone(),
    };
    let output = custom_parser(
        &config.grammar,
        &config.tokens,
        &config.token_defs,
        &config.mode,
        config.tree,
        Some(&config.priority),
        &lex_spec,
        if config.space_declared { Some(config.space_chars.as_str()) } else { None },
        config.teach,
        &config.user_code,
        &config.union_body,
        "",
        if config.has_union { Some(&config.symbol_value_member) } else { None },
        Some(&config.destructors),
        Some(&config.sync_tokens),
        Some(&analysis),
    )
    .expect("parser.c 生成失败");
    let out = collapse_blank_lines(&output);
    std::fs::create_dir_all(&args[2]).expect("建目录失败");
    let path = format!("{}/parser.c", args[2]);
    std::fs::write(&path, out).expect("写文件失败");
    println!("写入 {}", path);

    // parser_table.c：tablesText（LR/LL 表体）→ stripStaticConst → 模板包装
    let tables_text = if hareparse::analysis_mode::is_lr_mode(&config.mode) {
        hareparse::code_gen_c99::lr_tables(&analysis)
    } else {
        hareparse::code_gen_c99::ll_tables(
            &analysis,
            analysis.terminals.len(),
            analysis.nonterms.len(),
        )
    };
    let table_body = strip_static_const(&tables_text);
    let tree_body = String::new();
    let parser_table = hareparse::template_engine::render_values(
        hareparse::utils::load_template("c99_parser_table.c").as_str(),
        vec![
            ("mode_name".to_string(), hareparse::template_engine::Value::str(hareparse::analysis_mode::mode_label_text(&config.mode))),
            ("table_text".to_string(), hareparse::template_engine::Value::str(table_body)),
            ("tree_tables".to_string(), hareparse::template_engine::Value::str(tree_body)),
        ],
    )
    .expect("parser_table.c 渲染失败");
    let table_path = format!("{}/parser_table.c", args[2]);
    std::fs::write(&table_path, collapse_blank_lines(&parser_table)).expect("写文件失败");
    println!("写入 {}", table_path);
}

/// project.cpp 的 stripStaticConst：行首 "static const " 改成 "const "（分文件
/// 布局下表不再是 static）。
fn strip_static_const(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut position = 0usize;
    while position <= text.len() {
        let line_end = text[position..].find('\n').map(|offset| position + offset);
        let stop = line_end.unwrap_or(text.len());
        let mut line = text[position..stop].to_string();
        if line.starts_with("static const ") {
            line = format!("const {}", &line[13..]);
        }
        result.push_str(&line);
        match line_end {
            None => break,
            Some(at) => {
                result.push('\n');
                position = at + 1;
            }
        }
    }
    result
}

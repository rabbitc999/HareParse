//! 对拍工具：生成 rust 产物到指定目录。
//!
//! 用法：`cargo run --example gen_rs -- <mode> <grammar-file> <outdir> [k]`
//! 组装逻辑与 tests/code_gen_rust.rs 相同（%main 行号注释、%epilogue、
//! 占位符落地、cargo_toml 在 parser_rs 之后取用）。

use hareparse::analysis::AnalysisResult;
use hareparse::code_gen::GRAMMAR_FILE_PLACEHOLDER;
use hareparse::code_gen_rust::{
    cargo_toml, lexer_main_rs, lexer_rs, main_rs, parser_rs, token_rs, with_line_markers,
};
use hareparse::grammar_loader::GrammarLoader;
use hareparse::grammar_types::LexSpec;
use hareparse::project::{LineInfo, ProjectRequest};

/// 从文法配置中提取词法规格。
fn lex_spec_of(config: &hareparse::grammar_types::GrammarConfig) -> LexSpec {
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

/// 演示从文法生成 Rust 代码。
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mode = args[1].clone();
    let grammar_file = args[2].clone();
    let outdir = args[3].clone();
    let k: i32 = if args.len() > 4 {
        args[4].parse().unwrap_or(1)
    } else {
        1
    };
    let text = std::fs::read_to_string(&grammar_file).expect("读取文法失败");
    let config = GrammarLoader::load_grammar_text(&text).expect("文法加载失败");
    let analysis: AnalysisResult = hareparse::analysis::analyze(
        &config.grammar,
        &config.tokens,
        &mode,
        Some(&config.priority),
        config.teach,
        k,
    )
    .expect("分析失败");
    let lex_spec = lex_spec_of(&config);
    let mut request = ProjectRequest::new(&config.grammar, &config.tokens);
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
    request.example_input = config.example_input.clone();
    request.source_name = grammar_file.clone();
    request.teach = config.teach;
    request.mermaid = config.mermaid;
    request.uses_error = config.uses_error;
    request.sync_tokens = Some(&config.sync_tokens);
    request.lex_spec = Some(&lex_spec);
    request.user_code = config.user_code.clone();
    request.cpp_namespace = config.cpp_namespace.clone();
    request.value_type = config.value_type.as_deref();
    request.lexer = config.lexer.clone();
    request.package_name = config.package_name.clone();
    request.imports = Some(&config.imports);
    if config.has_class_body {
        request.class_body = Some(config.class_body.as_str());
        request.class_body_line = config.class_body_line;
    }
    if config.has_union {
        request.union_body = Some(config.union_body.as_str());
        request.union_members = Some(&config.union_members);
        request.symbol_value_member = Some(&config.symbol_value_member);
    }
    request.analysis = Some(&analysis);
    request.copies = Some(&config.copies);
    request.lookahead_k = k;
    request.lines = Some(LineInfo {
        grammar_path: grammar_file.clone(),
        union_line: config.union_line,
        epilogue_line: config.epilogue_line,
        user_block_lines: &config.user_block_lines,
        main_lines: &config.main_block_lines,
        user_blocks: &config.user_blocks,
    });

    let main_body = || -> String {
        let mut body = if config.main_blocks.len() == 1 {
            config.main_blocks[0].clone()
        } else {
            String::new()
        };
        let marker_line = config.main_block_lines.first().copied().unwrap_or(0);
        if !body.is_empty() && marker_line != 0 {
            body = with_line_markers(&body, marker_line + 1, "", "main.rs");
        }
        body
    };

    let finish = |mut parser_text: String, token_text: String, main_text: String| -> (String, String, String) {
        if config.has_epilogue && !config.epilogue.is_empty() {
            if !parser_text.is_empty() && !parser_text.ends_with('\n') {
                parser_text.push('\n');
            }
            parser_text.push_str("\n// ---------- %epilogue（用户正文）----------\n");
            let line = config.epilogue_line;
            let wrapped = with_line_markers(
                &config.epilogue,
                if line == 0 { 0 } else { line + 1 },
                "",
                "parser.rs",
            );
            parser_text.push_str(&wrapped);
        }
        let parser_text = parser_text.replace(GRAMMAR_FILE_PLACEHOLDER, &grammar_file);
        let token_text = token_text.replace(GRAMMAR_FILE_PLACEHOLDER, &grammar_file);
        let main_text = main_text.replace(GRAMMAR_FILE_PLACEHOLDER, &grammar_file);
        (parser_text, token_text, main_text)
    };

    let (parser_text, token_text, main_text) = if mode == "lex" {
        let mut terminals: Vec<String> = Vec::new();
        for name in hareparse::grammar_types::DEFAULT_TOKEN_NAMES {
            if !terminals.iter().any(|existing| existing == name) {
                terminals.push(name.to_string());
            }
        }
        for name in &config.tokens {
            if !terminals.contains(name) {
                terminals.push(name.clone());
            }
        }
        terminals.push("END".to_string());
        let parser = lexer_rs(&mut request, &terminals).expect("词法 parser.rs 生成失败");
        let token = token_rs(&request, &terminals);
        let main = lexer_main_rs(&request, &main_body());
        finish(parser, token, main)
    } else {
        let parser = parser_rs(&mut request, &mode, &analysis).expect("parser.rs 生成失败");
        let token = token_rs(&request, &analysis.terminals);
        let main = main_rs(&request, &mode, &main_body());
        finish(parser, token, main)
    };
    let cargo_text = cargo_toml(&request);
    let _ = std::fs::create_dir_all(format!("{}/src", outdir));
    std::fs::write(format!("{}/Cargo.toml", outdir), cargo_text).expect("写出失败");
    std::fs::write(format!("{}/src/parser.rs", outdir), parser_text).expect("写出失败");
    std::fs::write(format!("{}/src/token.rs", outdir), token_text).expect("写出失败");
    std::fs::write(format!("{}/src/main.rs", outdir), main_text).expect("写出失败");
}

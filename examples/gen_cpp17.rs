//! 对拍工具：生成 cpp17 产物到指定目录。
//!
//! 用法：`cargo run --example gen_cpp17 -- <mode> <grammar-file> <outdir> [k]`
//! 组装逻辑与 tests/code_gen_cpp17.rs 相同（%main 正文、#line 占位符回填）。

use hareparse::analysis::AnalysisResult;
use hareparse::code_gen::{resolve_line_directives, GRAMMAR_FILE_PLACEHOLDER, LINE_BACK_PLACEHOLDER};
use hareparse::code_gen_cpp17::{
    hpp_name, lexer_cpp, lexer_hpp, lexer_main_cpp, main_cpp, main_source_name, parser_cpp,
    parser_hpp, parser_source_name, user_header,
};
use hareparse::grammar_loader::GrammarLoader;
use hareparse::grammar_types::LexSpec;
use hareparse::project::{LineInfo, ProjectRequest};

/// `%union` 正文前后的 `#line`（与 project.cpp 的 unionBodyWithLines 同构）。
fn union_body_with_lines(request: &ProjectRequest<'_>, union_body: &str) -> String {
    let lines = match &request.lines {
        Some(lines) => lines,
        None => return union_body.to_string(),
    };
    if union_body.is_empty() || lines.union_line == 0 {
        return union_body.to_string();
    }
    let mut text = String::new();
    text.push('\n');
    text.push_str(&format!("#line {} \"{}\"\n", lines.union_line, GRAMMAR_FILE_PLACEHOLDER));
    text.push_str(union_body);
    if !union_body.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(&format!(
        "#line {} \"{}\"\n",
        LINE_BACK_PLACEHOLDER,
        hareparse::code_gen_cpp17::user_header_name(request)
    ));
    text
}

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
    request.lang = "cpp17".to_string();
    request.example_input = config.example_input.clone();
    request.source_name = grammar_file.clone();
    request.teach = config.teach;
    request.mermaid = config.mermaid;
    request.uses_error = config.uses_error;
    request.sync_tokens = Some(&config.sync_tokens);
    request.lex_spec = Some(&lex_spec);
    request.user_code = config.user_code.clone();
    request.cpp_namespace = config.cpp_namespace.clone();
    request.cpp_lexer = config.cpp_lexer.clone();
    request.snake_case = config.snake_case;
    request.value_type = config.value_type.as_deref();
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
        if config.main_blocks.len() == 1 {
            config.main_blocks[0].clone()
        } else {
            String::new()
        }
    };

    let _ = std::fs::create_dir_all(&outdir);
    if mode == "lex" {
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
        let hpp = lexer_hpp(&request, &terminals, "").expect("lexer.hpp 生成失败");
        let source = lexer_cpp(&request, &terminals, "").expect("lexer.cpp 生成失败");
        let main_text = lexer_main_cpp(&request, &main_body());
        let hpp_text = resolve_line_directives(
            &hpp,
            &grammar_file,
            &hareparse::code_gen_cpp17::lexer_hpp_name(&request),
        );
        let source_text = resolve_line_directives(
            &source,
            &grammar_file,
            &hareparse::code_gen_cpp17::lexer_source_name(&request),
        );
        let main_text = resolve_line_directives(
            &main_text,
            &grammar_file,
            &hareparse::code_gen_cpp17::main_source_name(&request),
        );
        std::fs::write(
            format!("{}/{}", outdir, hareparse::code_gen_cpp17::lexer_hpp_name(&request)),
            hpp_text,
        )
        .expect("写出失败");
        std::fs::write(
            format!("{}/{}", outdir, hareparse::code_gen_cpp17::lexer_source_name(&request)),
            source_text,
        )
        .expect("写出失败");
        std::fs::write(format!("{}/{}", outdir, main_source_name(&request)), main_text)
            .expect("写出失败");
        return;
    }
    let union_body = union_body_with_lines(&request, config.union_body.as_str());
    let hpp = parser_hpp(&request, &mode, &analysis, &union_body).expect("parser.hpp 生成失败");
    let source = parser_cpp(&request, &mode, &analysis).expect("parser.cpp 生成失败");
    let main_text = main_cpp(&request, &mode, &main_body());
    let hpp_text = resolve_line_directives(&hpp, &grammar_file, &hpp_name(&request));
    let source_text = resolve_line_directives(&source, &grammar_file, &parser_source_name(&request));
    let main_text = resolve_line_directives(&main_text, &grammar_file, &main_source_name(&request));
    std::fs::write(format!("{}/{}", outdir, hpp_name(&request)), hpp_text).expect("写出失败");
    std::fs::write(
        format!("{}/{}", outdir, parser_source_name(&request)),
        source_text,
    )
    .expect("写出失败");
    std::fs::write(format!("{}/{}", outdir, main_source_name(&request)), main_text)
        .expect("写出失败");
    if let Some(header) = user_header(&request, &config.user_code) {
        let header_text =
            resolve_line_directives(&header, &grammar_file, &hareparse::code_gen_cpp17::user_header_name(&request));
        std::fs::write(
            format!("{}/{}", outdir, hareparse::code_gen_cpp17::user_header_name(&request)),
            header_text,
        )
        .expect("写出失败");
    }
}

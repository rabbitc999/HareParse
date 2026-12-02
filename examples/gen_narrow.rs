//! 对拍工具：生成 java / js / lepus 产物到指定目录。
//!
//! 用法：`cargo run --example gen_narrow -- <lang> <mode> <grammar-file> <outdir> [k]`

use hareparse::analysis::AnalysisResult;
use hareparse::grammar_loader::GrammarLoader;
use hareparse::grammar_types::{GrammarConfig, LexSpec};
use hareparse::project::ProjectRequest;

fn lex_spec_of(config: &GrammarConfig) -> LexSpec {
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

fn make_request<'a>(
    config: &'a GrammarConfig,
    lex_spec: &'a LexSpec,
    analysis: &'a AnalysisResult,
    mode: &str,
    source_name: &str,
) -> ProjectRequest<'a> {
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
    request.mode = mode.to_string();
    request.example_input = config.example_input.clone();
    request.cpp_lexer = config.cpp_lexer.clone();
    request.rust_lexer = config.rust_lexer.clone();
    request.source_name = source_name.to_string();
    request.teach = config.teach;
    request.mermaid = config.mermaid;
    request.uses_error = config.uses_error;
    request.sync_tokens = Some(&config.sync_tokens);
    request.lex_spec = Some(lex_spec);
    request.user_code = config.user_code.clone();
    request.value_type = config.value_type.as_deref();
    if config.has_union {
        request.union_body = Some(config.union_body.as_str());
        request.union_members = Some(&config.union_members);
        request.symbol_value_member = Some(&config.symbol_value_member);
    }
    request.analysis = Some(analysis);
    request.copies = Some(&config.copies);
    request
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let lang = args[1].clone();
    let mode = args[2].clone();
    let grammar_file = args[3].clone();
    let outdir = args[4].clone();
    let k: i32 = if args.len() > 5 {
        args[5].parse().unwrap_or(1)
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
    let mut request = make_request(&config, &lex_spec, &analysis, &mode, &grammar_file);
    request.lookahead_k = k;
    let project = match lang.as_str() {
        "java" => hareparse::code_gen_java::generate_java_project(&request, &analysis),
        "js" => hareparse::code_gen_js::generate_js_project(&request, &analysis),
        "lepus" => hareparse::code_gen_lepus::generate_lepus_project(&request, &analysis),
        other => panic!("未知语言 {}", other),
    }
    .expect("生成失败");
    let _ = std::fs::create_dir_all(&outdir);
    let mut names: Vec<&String> = project.keys().collect();
    names.sort();
    for name in names {
        std::fs::write(format!("{}/{}", outdir, name), &project[name]).expect("写出失败");
    }
}

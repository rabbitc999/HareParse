//! C99 后端整段 parser.c 的对拍测试。
//!
//! 期望文本 = C++ 版对同一份文法实际生成的 parser.c（tmp_diff/cpp_c99_g1），
//! 经过「CRLF 归一成 LF + #line 占位符反解」存进 fixtures。Rust 侧的
//! `custom_parser_c` 输出同样经过拼装管线里的 `collapse_blank_lines`
//! （project.cpp 写文件前唯一改变正文的步骤，%epilogue / 前缀为空时是
//! 恒等变换），逐字对拍。

use hareparse::analysis::AnalysisResult;
use hareparse::code_gen_c99::custom_parser;
use hareparse::grammar_loader::GrammarLoader;
use hareparse::grammar_types::LexSpec;
use hareparse::utils::collapse_blank_lines;

/// 读取并返回测试夹具文本内容。
fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{}", env!("CARGO_MANIFEST_DIR"), name);
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("读取 fixture {} 失败：{}", name, error))
}

const G_SLR_ACTIONS: &str = "\
%mode slr
%token NUM \"123\"
%start s
s := a { $$ = $1; } ;
a := a NUM { $$ = $1 + $2; }
  | NUM { $$ = $1; } ;
";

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

const G_LL_UNION: &str = "\
%mode ll1
%union { int ival; double dval; }
%token <ival> X \"x\"
%token <ival> Y \"y\"
%token <dval> F \"f\"
%type <ival> a
%destructor <ival> { free($$); }
%destructor <dval> { printf(\"%g\", $$); }
%start a
a := a X { $$ = $1; }
  | Y { $$ = $1; }
  | F { $$ = $1; } ;
";

/// g1（SLR、无 %union、无 %tree、无用户代码）的 parser.c 与 C++ 产物逐字一致。
#[test]
fn parser_c_slr_matches_cpp_product() {
    let config = GrammarLoader::load_grammar_text(G_SLR_ACTIONS).expect("文法加载失败");
    let analysis: AnalysisResult = hareparse::analysis::analyze(
        &config.grammar,
        &config.tokens,
        &config.mode,
        Some(&config.priority),
        config.teach,
        config.lookahead,
    )
    .expect("分析失败");

    let lex_spec = lex_spec_of(&config);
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
        "", // %value_type：没写
        if config.has_union { Some(&config.symbol_value_member) } else { None },
        Some(&config.destructors),
        Some(&config.sync_tokens),
        Some(&analysis),
    )
    .expect("parser.c 生成失败");

    let expected = fixture("cpp_c99_g1_parser.c.txt");
    assert_eq!(collapse_blank_lines(&output), expected);
}

/// g2（LL(1)、%union、%destructor、左递归消除）的 parser.c 与 C++ 产物逐字一致。
#[test]
fn parser_c_ll_union_matches_cpp_product() {
    let config = GrammarLoader::load_grammar_text(G_LL_UNION).expect("文法加载失败");
    let analysis: AnalysisResult = hareparse::analysis::analyze(
        &config.grammar,
        &config.tokens,
        &config.mode,
        Some(&config.priority),
        config.teach,
        config.lookahead,
    )
    .expect("分析失败");

    let lex_spec = lex_spec_of(&config);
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

    let expected = fixture("cpp_c99_g2_parser.c.txt");
    assert_eq!(collapse_blank_lines(&output), expected);
}

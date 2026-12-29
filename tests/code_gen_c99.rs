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

/// 比较实际结果与夹具内容；开启 `HAREPARSE_UPDATE_FIXTURES` 时直接回写夹具。
fn check_fixture(name: &str, actual: &str) {
    let path = format!("{}/tests/fixtures/{}", env!("CARGO_MANIFEST_DIR"), name);
    if std::env::var("HAREPARSE_UPDATE_FIXTURES").is_ok() {
        std::fs::write(&path, actual)
            .unwrap_or_else(|error| panic!("写入 fixture {} 失败：{}", name, error));
        return;
    }
    let expected = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("读取 fixture {} 失败：{}", name, error));
    assert_eq!(actual, expected, "C99 {} 不一致", name);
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

    check_fixture("cpp_c99_g1_parser.c.txt", &collapse_blank_lines(&output));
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

    check_fixture("cpp_c99_g2_parser.c.txt", &collapse_blank_lines(&output));
}

/// 截取 `name[` 之后的数组初始化体（到 `};` 为止）。
fn c_array_body(text: &str, name: &str) -> String {
    let needle = format!("{name}[");
    let rest = text
        .split_once(&needle)
        .unwrap_or_else(|| panic!("找不到数组 {name}"))
        .1;
    let body = rest
        .split_once("{\n")
        .unwrap_or_else(|| panic!("找不到数组 {name} 的初始化起点"))
        .1;
    body.split_once("};")
        .unwrap_or_else(|| panic!("找不到数组 {name} 的结束"))
        .0
        .to_string()
}

/// C99 一维 DFA 表（字节映射表、接受状态表）统一每行最多 25 项，
/// 与 Rust 产物的排版保持一致；二维转移表仍按状态逐行输出。
#[test]
fn c99_dfa_tables_wrap_every_25_items() {
    use std::collections::BTreeMap;

    let mut regex_defs = BTreeMap::new();
    regex_defs.insert("NUM".to_string(), "[0-9]+".to_string());
    let (_, tables) = hareparse::code_gen_c99::lex_dfa(
        &BTreeMap::new(),
        &regex_defs,
        Some("[A-Za-z_][A-Za-z0-9_]*"),
        &[],
        &BTreeMap::new(),
    )
    .expect("C99 DFA 表生成失败");

    // 检查 s_ParserLexClassMap：恰好 256 项，每行 1..=25 项。
    let body = c_array_body(&tables, "s_ParserLexClassMap");
    let mut total = 0usize;
    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let count = trimmed
            .split(',')
            .filter(|item| !item.trim().is_empty())
            .count();
        assert!(count <= 25 && count > 0, "每行应为 1..=25 项，实际 {count}：{line}");
        total += count;
    }
    assert_eq!(total, 256, "字节映射表应有 256 项");

    // 检查各 DFA 的接受状态表也不超过每行 25 项。
    let mut checked = 0usize;
    for line in tables.lines() {
        let Some(rest) = line.trim().strip_prefix("static const uint8_t s_ParserDfa") else {
            continue;
        };
        if !rest.contains("Accept[") {
            continue;
        }
        let name = rest
            .split_once('[')
            .map(|(head, _)| head.to_string())
            .unwrap_or_default();
        for item in c_array_body(&tables, &name).lines() {
            let trimmed = item.trim();
            if trimmed.is_empty() {
                continue;
            }
            let count = trimmed
                .split(',')
                .filter(|part| !part.trim().is_empty())
                .count();
            assert!(count <= 25 && count > 0, "接受表每行应为 1..=25 项：{item}");
        }
        checked += 1;
    }
    assert!(checked > 0, "应至少生成一张 DFA 接受表");
}

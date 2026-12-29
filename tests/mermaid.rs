//! Mermaid 状态机图的回归测试。
//!
//! 六个用例覆盖：LALR 自动机 + 正则 Token + 标识符、LL(1)（只有词法图）、
//! SLR（LR(0) 项集 + 转义/控制字符/非 ASCII 字符类）、上下文断言正则被剔除、
//! 字符类里的空格与多字符类、超限占位图。期望文本全部来自 C++ 版
//! （`source/src/mermaid.cpp`）对同一份文法的实际产物。

use std::collections::BTreeMap;

use hareparse::analysis;
use hareparse::grammar_loader::GrammarLoader;
use hareparse::grammar_types::{GrammarConfig, LexSpec};
use hareparse::mermaid::Mermaid;

/// LALR 表达式文法：固定字面量 + 正则 Token + 标识符。
const G_LALR: &str = "\
%mode lalr
%mermaid
%token NUM \"123\"
%token PLUS \"+\"
%token STAR \"*\"
%token LPAREN \"(\"
%token RPAREN \")\"
%token regex IDENT \"[A-Za-z_][A-Za-z0-9_]*\"
%identifier \"[A-Za-z_][A-Za-z0-9_]*\"
%start e
e := e PLUS t { $$ = $1; }
  | t { $$ = $1; } ;
t := t STAR f { $$ = $1; }
  | f { $$ = $1; } ;
f := NUM { $$ = $1; }
  | IDENT { $$ = $1; }
  | LPAREN e RPAREN { $$ = $2; } ;
";

/// LL(1) 文法：没有 LR 状态机，只出词法图。
const G_LL: &str = "\
%mode ll1
%mermaid
%token NUM \"123\"
%token PLUS \"+\"
%token regex WS \"[ \\t\\n]+\"
%start e
e := NUM rest { $$ = $1; } ;
rest := PLUS NUM rest { $$ = $1; }
  | { $$ = 0; } ;
";

/// SLR 文法：LR(0) 项集 + 转义、控制字符与多字节字符类。
const G_SLR: &str = "\
%mode slr
%mermaid
%token NUM \"123\"
%token PLUS \"+\"
%token regex STR \"\\\"[^\\\"]*\\\"\"
%token regex CTRL \"[\\x00-\\x1f\\x7f]\"
%token regex CJK \"[α-ωあ-ん]\"
%start e
e := e PLUS n { $$ = $1; }
  | n { $$ = $1; } ;
n := NUM { $$ = $1; }
  | STR { $$ = $1; }
  | CTRL { $$ = $1; }
  | CJK { $$ = $1; } ;
";

/// 带上下文断言的正则会被剔除（页面里多一段运行时说明）。
const G_CONTEXT: &str = "\
%mode lalr
%mermaid
%token NUM \"123\"
%token regex KW \"(?=kw)kw\"
%token regex WORD \"[A-Za-z]+\"
%identifier \"[A-Za-z_][A-Za-z0-9_]*\"
%start e
e := KW { $$ = $1; }
  | WORD { $$ = $1; }
  | NUM { $$ = $1; } ;
";

/// 字符类里带空格与制表符。
const G_CELLS: &str = "\
%mode slr
%mermaid
%token NUM \"123\"
%token regex MANY \"[acegikmoqsuwy13579BDFHJLNPRTVXZ]\"
%token regex SPACE \"[ \\t]+\"
%start e
e := NUM { $$ = $1; }
  | MANY { $$ = $1; }
  | SPACE { $$ = $1; } ;
";

/// 160 个状态以上的 LR(0) 文法：触发「图太大」的占位图。
fn big_grammar() -> String {
    let mut text = String::from("%mode lr0\n%mermaid\n%token NUM \"123\"\n%start s0\n");
    let count = 160usize;
    for index in 0..count {
        if index + 1 < count {
            text.push_str(&format!("s{index} := s{} {{ $$ = $1; }} ;\n", index + 1));
        } else {
            text.push_str(&format!("s{index} := NUM {{ $$ = $1; }} ;\n"));
        }
    }
    text
}

/// 按 C++ 版的方式构造词法扩展配置。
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

/// 读取 fixture 文本。
fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{}", env!("CARGO_MANIFEST_DIR"), name);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("读取 fixture {name} 失败：{error}"))
}

/// 跑一个用例：生成的每个文件都要与 fixture 逐字一致。
fn check(case: &str, text: &str) {
    let config = GrammarLoader::load_grammar_text(text).expect("文法加载失败");
    let analysis = analysis::analyze(
        &config.grammar,
        &config.tokens,
        &config.mode,
        Some(&config.priority),
        config.teach,
        config.lookahead,
    )
    .expect("分析失败");
    let files = Mermaid::project_files(
        &analysis,
        &lex_spec_of(&config),
        &config.token_defs,
        config.mermaid,
    )
    .expect("生成图示失败");
    let mut produced: BTreeMap<String, String> = BTreeMap::new();
    for (name, content) in files {
        produced.insert(name.replace('/', "_"), content);
    }
    // fixture 目录里的文件集合就是这个用例应有的产物
    let prefix = format!("mm_{case}_");
    let mut expected: BTreeMap<String, String> = BTreeMap::new();
    let directory = format!("{}/tests/fixtures", env!("CARGO_MANIFEST_DIR"));
    let entries = std::fs::read_dir(&directory).expect("读取 fixture 目录失败");
    for entry in entries.flatten() {
        let file_name = entry.file_name().to_string_lossy().to_string();
        let Some(rest) = file_name.strip_prefix(&prefix) else {
            continue;
        };
        let Some(key) = rest.strip_suffix(".txt") else {
            continue;
        };
        expected.insert(key.to_string(), fixture(&file_name));
    }
    assert_eq!(
        produced.keys().collect::<Vec<_>>(),
        expected.keys().collect::<Vec<_>>(),
        "用例 {case} 的产物文件集合不一致"
    );
    for (name, content) in &expected {
        assert_eq!(
            produced.get(name).map(String::as_str).unwrap_or(""),
            content,
            "用例 {case} 的 {name} 与 C++ 产物不一致"
        );
    }
}

/// 测试 lalr grammar and lexer 的行为。
#[test]
fn lalr_grammar_and_lexer() {
    check("lalr", G_LALR);
}

/// 测试 ll1 only lexer 的行为。
#[test]
fn ll1_only_lexer() {
    check("ll", G_LL);
}

/// 测试 slr escapes and unicode cells 的行为。
#[test]
fn slr_escapes_and_unicode_cells() {
    check("slr", G_SLR);
}

/// 测试 context regex is skipped 的行为。
#[test]
fn context_regex_is_skipped() {
    check("context", G_CONTEXT);
}

/// 测试 cell space and many classes 的行为。
#[test]
fn cell_space_and_many_classes() {
    check("cells", G_CELLS);
}

/// 测试 oversize diagram is placeholder 的行为。
#[test]
fn oversize_diagram_is_placeholder() {
    check("big", &big_grammar());
}

/// 开关关闭时一个文件都不生成。
#[test]
fn disabled_produces_nothing() {
    let config = GrammarLoader::load_grammar_text(G_LALR).expect("文法加载失败");
    let analysis = analysis::analyze(
        &config.grammar,
        &config.tokens,
        &config.mode,
        Some(&config.priority),
        config.teach,
        config.lookahead,
    )
    .expect("分析失败");
    let files = Mermaid::project_files(
        &analysis,
        &lex_spec_of(&config),
        &config.token_defs,
        false,
    )
    .expect("生成图示失败");
    assert!(files.is_empty());
}

/// `escapeLabel` 的转义表与 C++ 版逐项一致。
#[test]
fn escape_label_covers_specials() {
    assert_eq!(
        Mermaid::escape_label("#&<[](){}\"|"),
        "#35;#amp;#lt;#91;#93;#40;#41;#123;#125;#quot;#124;"
    );
    assert_eq!(Mermaid::escape_label("a b"), "a b");
}

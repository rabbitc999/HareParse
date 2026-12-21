//! 端到端冒烟测试：直接用 GramParser 解析几份小文法，验证
//! 分词 → 指令 → 产生式 → 交叉校验 → GrammarConfig 的整条管线
//! （不经过预处理 / %token include 展开，那两层在 loader API 接线后单独测）。

use hareparse::grammar_parser::GramParser;

/// 把文本解析为文法配置。
///
/// # 参数
/// - `text`：&str 类型的输入。
///
/// # 返回
/// 返回 `Result<hareparse::grammar_types::GrammarConfig, hareparse::error::Error>` 类型的结果。
fn parse(text: &str) -> Result<hareparse::grammar_types::GrammarConfig, hareparse::error::Error> {
    GramParser::new(text, Vec::new(), "").parse()
}

/// 测试 最小文法解析成功 的场景。
#[test]
fn 最小文法解析成功() {
    let text = "\
%mode lalr
%token NUM \"123\"
%start s
s := a { $$ = $1; } ;
a := NUM { $$ = $1; } ;
";
    let config = parse(text).expect("解析失败");
    assert_eq!(config.mode, "lalr");
    assert!(config.tokens.iter().any(|t| t == "NUM"));
    assert_eq!(config.grammar.start, "s");
    assert!(config.grammar.rules.contains_key("s"));
    assert!(config.grammar.rules.contains_key("a"));
    assert_eq!(config.grammar.rules["a"].len(), 1);
    assert_eq!(config.grammar.rules["a"][0].rhs, vec!["NUM".to_string()]);
}

/// 测试 多分支与优先级 的场景。
#[test]
fn 多分支与优先级() {
    let text = "\
%mode lr1
%token PLUS \"+\"
%token NUM \"123\"
%left PLUS
%start e
e := e PLUS e { $$ = $1; }
   | NUM %prec PLUS { $$ = $1; } ;
";
    let config = parse(text).expect("解析失败");
    assert_eq!(config.grammar.rules["e"].len(), 2);
    assert!(config.priority.precedence.contains_key("PLUS"));
    assert!(config
        .priority
        .production_prec
        .contains_key(&("e".to_string(), 1)));
}

/// 测试 未定义符号报错 的场景。
#[test]
fn 未定义符号报错() {
    let text = "\
%start s
s := a ;
a := NUM ;
";
    let error = parse(text).expect_err("应当报错");
    assert!(error.message.contains("未定义的符号"), "{}", error.message);
}

/// 测试 正则token与空串拒绝 的场景。
#[test]
fn 正则token与空串拒绝() {
    // 正则 Token 能通过加载检查
    let text = "\
%token regex IDENT \"[a-zA-Z_][a-zA-Z0-9_]*\"
%start s
s := IDENT { $$ = $1; } ;
";
    let config = parse(text).expect("解析失败");
    assert_eq!(config.regex_defs.get("IDENT").map(|s| s.as_str()), Some("[a-zA-Z_][a-zA-Z0-9_]*"));
}

/// 测试 零宽正则报错 的场景。
#[test]
fn 零宽正则报错() {
    let text = "\
%token regex EMPTY \"(?:)*\"
";
    let error = parse(text).expect_err("应当报错");
    assert!(
        error.message.contains("零宽") || error.message.contains("空串"),
        "{}",
        error.message
    );
}

/// 测试 重复mode报错 的场景。
#[test]
fn 重复mode报错() {
    let text = "\
%mode ll1
%mode lalr
%start s
s := STRING { $$ = $1; } ;
";
    let error = parse(text).expect_err("应当报错");
    assert!(error.message.contains("只能声明一次"), "{}", error.message);
}

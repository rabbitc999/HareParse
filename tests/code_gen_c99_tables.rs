//! parser_table.c 表体的对拍测试（ACTION/GOTO / 预测表 / FOLLOW / 期望表）。
//!
//! 期望文本 = C++ 产物 parser_table.c（CRLF 归一、#line 占位符反解）。
//! Rust 侧按 project.cpp 写文件的管线复刻：stripStaticConst → 模板包装 →
//! 压空行（stripStaticConst 属于 #28 project 阶段，这里为对拍临时复刻）。

use hareparse::analysis::AnalysisResult;
use hareparse::analysis_mode::{is_lr_mode, mode_label_text};
use hareparse::code_gen_c99::{ll_tables, lr_tables};
use hareparse::grammar_types::GrammarConfig;
use hareparse::template_engine::{render_values, Value};
use hareparse::utils::{collapse_blank_lines, load_template};

const G_SLR_ACTIONS: &str = "\
%mode slr
%token NUM \"123\"
%start s
s := a { $$ = $1; } ;
a := a NUM { $$ = $1 + $2; }
  | NUM { $$ = $1; } ;
";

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

/// 对文法配置执行语法分析并返回结果。
///
/// # 参数
/// - `config`：&GrammarConfig 类型的输入。
///
/// # 返回
/// 返回 `AnalysisResult` 类型的结果。
fn analyze(config: &GrammarConfig) -> AnalysisResult {
    hareparse::analysis::analyze(
        &config.grammar,
        &config.tokens,
        &config.mode,
        Some(&config.priority),
        config.teach,
        config.lookahead,
    )
    .expect("分析失败")
}

/// 从文件或二进制加载数据。
fn load(text: &str) -> GrammarConfig {
    hareparse::grammar_loader::GrammarLoader::load_grammar_text(text).expect("文法加载失败")
}

/// project.cpp 写 parser_table.c 的管线复刻。
fn parser_table_of(config: &GrammarConfig, analysis: &AnalysisResult) -> String {
    let tables_text = if is_lr_mode(&config.mode) {
        lr_tables(analysis)
    } else {
        ll_tables(analysis, analysis.terminals.len(), analysis.nonterms.len())
    };
    let body = strip_static_const(&tables_text);
    let rendered = match render_values(
        load_template("c99_parser_table.c").as_str(),
        vec![
            ("mode_name".to_string(), Value::str(mode_label_text(&config.mode))),
            ("table_text".to_string(), Value::str(body)),
            ("tree_tables".to_string(), Value::str("")),
        ],
    ) {
        Ok(text) => text,
        Err(message) => panic!("parser_table.c 模板渲染失败：{}", message),
    };
    collapse_blank_lines(&rendered)
}

/// 去掉 C 代码中的 static const 前缀以便比较。
///
/// # 参数
/// - `text`：&str 类型的输入。
///
/// # 返回
/// 返回 `String` 类型的结果。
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

/// g1（SLR）的 parser_table.c 与 C++ 产物逐字一致。
#[test]
fn parser_table_slr_matches_cpp_product() {
    let config = load(G_SLR_ACTIONS);
    let analysis = analyze(&config);
    check_fixture("cpp_c99_g1_parser_table.c.txt", &parser_table_of(&config, &analysis));
}

/// g2（LL(1)）的 parser_table.c 与 C++ 产物逐字一致。
#[test]
fn parser_table_ll_matches_cpp_product() {
    let config = load(G_LL_UNION);
    let analysis = analyze(&config);
    check_fixture("cpp_c99_g2_parser_table.c.txt", &parser_table_of(&config, &analysis));
}

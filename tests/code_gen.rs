//! code_gen 共用部分的回归测试。
//!
//! 期望文本来自 C++ 版对同一份文法的实际产物（`build/bin/HareParse.exe
//! --lang c` 生成的 parser.c 里的 `switch (production)` 块，`\r\n` 归一成
//! `\n`、真实路径还原成 `@@SE_GRAMMAR_FILE@@`、回填行号还原成
//! `@@SE_LINE_BACK@@`），逐字对拍，防止移植走样。

use hareparse::analysis::{self, AnalysisResult};
use hareparse::code_gen::{
    action_cases, destructor_symbol_groups, extract_section, resolve_line_directives,
    section_marker, GRAMMAR_FILE_PLACEHOLDER, LINE_BACK_PLACEHOLDER,
};
use hareparse::grammar_loader::GrammarLoader;
use std::collections::BTreeMap;

/// 加载文法 → analyze（模式覆盖）。
fn analyze_text_with_mode(text: &str, mode: &str) -> AnalysisResult {
    let config = GrammarLoader::load_grammar_text(text).expect("文法加载失败");
    analysis::analyze(
        &config.grammar,
        &config.tokens,
        mode,
        Some(&config.priority),
        config.teach,
        config.lookahead,
    )
    .expect("分析失败")
}

/// 去掉每行末尾的 `\r`（仓库强制 LF，C++ 产物是 CRLF）。
fn normalize(text: &str) -> String {
    text.replace("\r\n", "\n")
}

const G_SLR_ACTIONS: &str = "\
%mode slr
%token NUM \"123\"
%start s
s := a { $$ = $1; } ;
a := a NUM { $$ = $1 + $2; }
  | NUM { $$ = $1; } ;
";

/// LR（无 %union）的动作分支：与 C++ 产物逐字一致（占位符还原后）。
#[test]
fn action_cases_slr_matches_cpp_product() {
    let analysis = analyze_text_with_mode(G_SLR_ACTIONS, "slr");
    let output = action_cases(&analysis, "slr", None, false).expect("动作翻译失败");

    let expected = "        case 0u:
        {
            memset(&result.value, 0, sizeof(result.value));
            break;
        }
        case 1u:
        {
#line 5 \"@@SE_GRAMMAR_FILE@@\"
            result.value = stack->values[stack->top - 2u + 0u] + stack->values[stack->top - 2u + 1u];
#line @@SE_LINE_BACK@@ \"parser.c\"

            break;
        }
        case 2u:
        {
#line 6 \"@@SE_GRAMMAR_FILE@@\"
            result.value = stack->values[stack->top - 1u + 0u];
#line @@SE_LINE_BACK@@ \"parser.c\"

            break;
        }
        case 3u:
        {
#line 4 \"@@SE_GRAMMAR_FILE@@\"
            result.value = stack->values[stack->top - 1u + 0u];
#line @@SE_LINE_BACK@@ \"parser.c\"

            break;
        }";

    // 模板里"只有缩进"的续行是 12 个空格：把期望里的空行补回去
    let expected = expected.replace("#line @@SE_LINE_BACK@@ \"parser.c\"\n\n", "#line @@SE_LINE_BACK@@ \"parser.c\"\n            \n");
    assert_eq!(normalize(&output), expected);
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

/// g2 的符号 -> 成员表（与文法里的 `<成员>` 绑定一致）。
fn g2_symbol_member() -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    map.insert("X".to_string(), "ival".to_string());
    map.insert("Y".to_string(), "ival".to_string());
    map.insert("F".to_string(), "dval".to_string());
    map.insert("a".to_string(), "ival".to_string());
    map
}

/// LL（带 %union、左递归消除）的动作分支：与 C++ 产物逐字一致。
///
/// case 2 是 left_continue 产生式：$1 指左部符号 a（累加值），所以翻译成
/// values[1].ival——slotSymbols 前插 owner 的效果。
#[test]
fn action_cases_ll_union_matches_cpp_product() {
    let analysis = analyze_text_with_mode(G_LL_UNION, "ll1");
    let member = g2_symbol_member();
    let output = action_cases(&analysis, "ll1", Some(&member), false).expect("动作翻译失败");

    let expected = "        case 0u:
        {
#line 11 \"@@SE_GRAMMAR_FILE@@\"
            result.value.ival = values[1].ival;
#line @@SE_LINE_BACK@@ \"parser.c\"

            break;
        }
        case 1u:
        {
#line 12 \"@@SE_GRAMMAR_FILE@@\"
            result.value.ival = values[1].dval;
#line @@SE_LINE_BACK@@ \"parser.c\"

            break;
        }
        case 2u:
        {
#line 10 \"@@SE_GRAMMAR_FILE@@\"
            result.value.ival = values[1].ival;
#line @@SE_LINE_BACK@@ \"parser.c\"

            break;
        }";
    let expected = expected.replace("#line @@SE_LINE_BACK@@ \"parser.c\"\n\n", "#line @@SE_LINE_BACK@@ \"parser.c\"\n            \n");
    assert_eq!(normalize(&output), expected);
}

/// 动作非法时报错行回填：error.line = 产生式的 actionLine。
#[test]
fn action_cases_error_fills_action_line() {
    // $3 越界（右部只有 1 个符号）
    let text = "%mode slr\n%token NUM \"123\"\n%start s\ns := NUM { $$ = $3; } ;\n";
    let analysis = analyze_text_with_mode(text, "slr");
    let error = action_cases(&analysis, "slr", None, false).expect_err("动作应当报错");
    assert_eq!(error.line, 4);
    assert!(error.message.contains("$3"), "错误说明应提到越界的 $n：{}", error.message);
}

/// left_empty 产生式不进动作分支表。
#[test]
fn action_cases_skips_left_empty() {
    let analysis = analyze_text_with_mode(G_LL_UNION, "ll1");
    let member = g2_symbol_member();
    let output = action_cases(&analysis, "ll1", Some(&member), false).expect("动作翻译失败");
    assert!(!output.contains("case 3u"), "空尾规则不应出现：{}", output);
}

/// destructorSymbolGroups：按成员分组，终结符在前（统一编号 0..t），
/// 非终结符在后（t..），键是成员名。
#[test]
fn destructor_groups_by_member() {
    let analysis = analyze_text_with_mode(G_LL_UNION, "ll1");
    let member = g2_symbol_member();
    let mut destructors = BTreeMap::new();
    destructors.insert("ival".to_string(), "free($$);".to_string());
    destructors.insert("dval".to_string(), "printf(\"%g\", $$);".to_string());

    let groups = destructor_symbol_groups(&analysis, Some(&member), Some(&destructors));
    assert_eq!(groups.len(), 2);
    let keys: Vec<&String> = groups.keys().collect();
    assert_eq!(keys, [&"dval".to_string(), &"ival".to_string()]);

    let terminal_count = analysis.terminals.len();
    let index_of = |symbol: &str, list: &[String]| {
        list.iter().position(|s| s == symbol).expect("符号应存在")
    };
    let ival_slots = &groups["ival"];
    // 终结符 X / Y 绑 ival；非终结符 a 也绑 ival（编号 = 终结符个数 + 下标）
    assert!(ival_slots.contains(&("X".to_string(), index_of("X", &analysis.terminals))));
    assert!(ival_slots.contains(&("Y".to_string(), index_of("Y", &analysis.terminals))));
    assert!(ival_slots.contains(&(
        "a".to_string(),
        terminal_count + index_of("a", &analysis.nonterms)
    )));
    // F 绑 dval，不应出现在 ival 组里
    assert!(ival_slots.iter().all(|(symbol, _)| symbol != "F"));
    let dval_slots = &groups["dval"];
    assert!(dval_slots.contains(&("F".to_string(), index_of("F", &analysis.terminals))));
}

/// 没写 %destructor / 没写 %union 时返回空表。
#[test]
fn destructor_groups_empty_inputs() {
    let analysis = analyze_text_with_mode(G_LL_UNION, "ll1");
    let member = g2_symbol_member();
    let empty: BTreeMap<String, String> = BTreeMap::new();
    assert!(destructor_symbol_groups(&analysis, Some(&member), None).is_empty());
    assert!(destructor_symbol_groups(&analysis, Some(&member), Some(&empty)).is_empty());
    assert!(destructor_symbol_groups(&analysis, None, Some(&empty)).is_empty());
}

/// 分段标记：__SEC_{name}_{edge}__（渲染后收掉结尾换行）。
#[test]
fn section_marker_text() {
    assert_eq!(section_marker("actions", "BEGIN"), "__SEC_actions_BEGIN__");
    assert_eq!(section_marker("actions", "END"), "__SEC_actions_END__");
}

/// extractSection：抽出一对标记之间的正文；缺标记按内部错误兜底。
#[test]
fn extract_section_roundtrip() {
    let begin = section_marker("demo", "BEGIN");
    let end = section_marker("demo", "END");
    let text = format!("head\n{}BODY\n{}tail", begin, end);
    assert_eq!(extract_section(&text, "demo"), "BODY\n");
}

/// resolveLineDirectives：路径落地（转义）+ 恢复行回填。
#[test]
fn resolve_line_directives_replaces_placeholders() {
    let text = "\
        case 1u:
        {
#line 5 \"@@SE_GRAMMAR_FILE@@\"
            x();
#line @@SE_LINE_BACK@@ \"parser.c\"
            break;
        }";
    let out = resolve_line_directives(text, "dir\\my\"gram.gram", "parser.c");
    let expected = "\
        case 1u:
        {
#line 5 \"dir\\\\my\\\"gram.gram\"
            x();
#line 6 \"parser.c\"
            break;
        }";
    assert_eq!(out, expected);
}

/// 没写文法路径时兜底 <default_grammar.gram>。
#[test]
fn resolve_line_directives_default_path() {
    let text = "#line 1 \"@@SE_GRAMMAR_FILE@@\"\nx\n";
    let out = resolve_line_directives(text, "", "parser.c");
    assert_eq!(out, "#line 1 \"<default_grammar.gram>\"\nx\n");
}

/// 占位符常量与 C++ 一致。
#[test]
fn placeholder_constants() {
    assert_eq!(GRAMMAR_FILE_PLACEHOLDER, "@@SE_GRAMMAR_FILE@@");
    assert_eq!(LINE_BACK_PLACEHOLDER, "@@SE_LINE_BACK@@");
}

/// 恢复行整行被替换：占位符所在行原有内容全部丢弃。
#[test]
fn resolve_line_directives_replaces_whole_line() {
    let text = "junk @@SE_LINE_BACK@@ junk\nnext\n";
    let out = resolve_line_directives(text, "g.gram", "main.c");
    assert_eq!(out, "#line 2 \"main.c\"\nnext\n");
}

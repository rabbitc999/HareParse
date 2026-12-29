//! 语言服务器的单元测试：LSP 帧、文法分析（诊断 / 悬停 / 补全 / 跳转 / 大纲 /
//! 语义高亮 / 格式化 / 快速修复）与一次完整的服务器会话。
//!
//! 每一条都是 C++ 版 `test_lsp.cpp` 的对应用例，回归点在注释里写明——改文法模型
//! 时先看这些断言，别把老毛病改回来。

use super::grammar::GrammarDocument;
use super::server::{frame_message, read_message, Server};
use super::types::{Position, Severity};

const CLEAN_GRAMMAR: &str = r#"/* 计算器（测试用） */
%mode lalr
%value_type double

%define NUMBER "[0-9]+"
%define PLUS "+"
%define STAR "*"
%token SEMI
%left PLUS
%left STAR
%start expr

expr := expr PLUS term { $$ = $1 + $3; }
      | term { $$ = $1; };

term := term STAR NUMBER { $$ = $1 * $3; }
      | NUMBER { $$ = $1; }
      | SEMI { $$ = 0; };
"#;

const BROKEN_GRAMMAR: &str = r#"%mode nope
%frobnicate 1
%sync NOSUCH

expr := expr PLUS term;
expr := term;
term := MISSING;
term := term STAR { $$ = $1;
"#;

/// 段标记与 C99 前缀：`%code` / `%class_body` 的结束标记会被单独扫成一个指令
/// token，所以指令表里必须有它们，否则编辑器会误报 unknown-directive。
const SECTION_GRAMMAR: &str = r#"%mode lalr
%lang c
%prefix Demo
%value_type int

%code
static int demo_helper(void) { return 1; }
%endcode

%class_body
static int class_helper(void) { return 2; }
%endbody

%token NUMBER "[0-9]+"
%start expr

expr := NUMBER { $$ = $1; };
"#;

/// `%token NAME include "表.csv"`：CSV 别名表只追加字面量别名，**不新建 Token**。
/// 回归点：`include` / `alias` 曾被当成 Token 名，于是报出假的 unused-token。
const TOKEN_INCLUDE_GRAMMAR: &str = r#"%mode lalr
%value_type int
%token A include "kw.csv"
%token <ival> NUM include "numbers.csv" alias "数字"
%token X "x" alias "艾克斯"
%start expr
expr := A NUM X { $$ = $1; };
"#;

/// 一条恰好叫 include 的规则：同理不能因为名字撞上关键字就被当成关键字。
const INCLUDE_AS_RULE: &str = r#"%mode lalr
%token A "a"
%start include
include := A { $$ = $1; };
"#;

/// GLR 与递归下降（dd）是后加的模式，`%glr_max_results` 也是后加的指令：
/// 三者都必须进「已知值 / 指令表」，否则编辑器会把 `%mode glr` 报成未知取值。
const GLR_GRAMMAR: &str = "%mode glr\n%glr_max_results 8\n%start expr\n\nexpr := expr PLUS expr;\nexpr := NUMBER;\n";

const DD_GRAMMAR: &str = "%mode dd\n%start expr\n\nexpr := NUMBER PLUS expr;\nexpr := NUMBER;\n";

/// 统计某级别的诊断条数。
fn count_severity(doc: &GrammarDocument, severity: Severity) -> usize {
    doc.diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.severity == severity)
        .count()
}

/// 诊断里是否出现过这个短码。
fn has_code(doc: &GrammarDocument, code: &str) -> bool {
    doc.diagnostics().iter().any(|diagnostic| diagnostic.code == code)
}

/// 在本文里找第 `occurrence` 次出现的子串，返回它的 0 基位置（找不到返回 0,0）。
///
/// 断言里不写死列号，文法里挪个空格测试也不该红。
fn find_text(text: &str, needle: &str, occurrence: usize) -> Position {
    let mut from = 0usize;
    let mut offset = None;
    for _ in 0..occurrence {
        match text[from..].find(needle) {
            Some(index) => {
                offset = Some(from + index);
                from += index + 1;
            }
            None => return Position::new(0, 0),
        }
    }
    let offset = offset.unwrap_or(0);
    let line = text[..offset].matches('\n').count();
    let line_start = text[..offset].rfind('\n').map(|index| index + 1).unwrap_or(0);
    Position::new(line, offset - line_start)
}

/// 某个位置上的语义高亮类型（没有命中返回空串）。
fn semantic_type_at(doc: &GrammarDocument, position: Position) -> String {
    for token in doc.semantic_tokens() {
        if token.range.contains(position) {
            return token.type_name.clone();
        }
    }
    String::new()
}

/// 某条补全候选是否存在。
fn has_label(items: &[super::types::CompletionItem], label: &str) -> bool {
    items.iter().any(|item| item.label == label)
}

/// 造一条 `textDocument/didOpen` 通知，统一处理 JSON 字符串转义。
fn did_open_request(uri: &str, text: &str) -> String {
    let escaped = text
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r");
    format!(
        "{{\"jsonrpc\":\"2.0\",\"method\":\"textDocument/didOpen\",\"params\":\
         {{\"textDocument\":{{\"uri\":\"{uri}\",\"version\":1,\"text\":\"{escaped}\"}}}}}}"
    )
}

#[test]
/// 测试：LSP 报文按 `Content-Length` 成帧与解析，含长度不符的报错。
fn frames_messages_with_content_length() {
    let payload = "{\"jsonrpc\":\"2.0\",\"method\":\"initialized\"}";
    let framed = frame_message(payload);
    assert!(framed.starts_with("Content-Length: "));
    let mut input = std::io::Cursor::new(framed);
    let read = read_message(&mut input).expect("读帧失败").expect("应当是完整的一帧");
    assert_eq!(read, payload);

    // 空流表示「没有更多报文」，不是错误。
    let mut empty = std::io::Cursor::new(String::new());
    assert!(read_message(&mut empty).expect("不该报错").is_none());

    // 长度对不上要报错，否则后面的帧会错位。
    let mut truncated = std::io::Cursor::new("Content-Length: 20\r\n\r\n{}");
    assert!(read_message(&mut truncated).is_err());
}

#[test]
/// 测试：干净文法不产生错误级诊断，token/规则数量符合预期。
fn clean_grammar_has_no_errors() {
    let mut doc = GrammarDocument::new();
    doc.set_text(CLEAN_GRAMMAR);

    for diagnostic in doc.diagnostics() {
        assert_ne!(
            diagnostic.severity,
            Severity::Error,
            "意外诊断：{}",
            diagnostic.message
        );
    }
    assert_eq!(doc.tokens().len(), 4); // NUMBER / PLUS / STAR / SEMI
    assert_eq!(doc.rules().len(), 2); // expr / term
    assert_eq!(doc.rules()[0].alternatives, 2);
    assert_eq!(doc.rules()[1].alternatives, 3);
    assert!(doc.symbols().len() > 6);
    assert!(!doc.semantic_tokens().is_empty());
    assert!(!doc.format().is_empty());
    // 格式化要幂等：编辑器里按一次格式化之后不该再变。
    assert_eq!(doc.format(), doc.format());

    // 悬停：`%mode` 指令与 Token 名
    let directive_hover = doc.hover(Position::new(1, 2));
    assert!(directive_hover.found);
    assert!(directive_hover.markdown.contains("%mode"));
    let token_hover = doc.hover(Position::new(4, 10));
    assert!(token_hover.found);
    assert!(token_hover.markdown.contains("NUMBER"));

    // 补全：行首给指令，规则区给 Token / 非终结符
    let line_start = doc.completion(Position::new(2, 0));
    assert!(has_label(&line_start, "%token"));
    let in_rule = doc.completion(Position::new(13, 9));
    assert!(has_label(&in_rule, "term"));
    assert!(has_label(&in_rule, "%empty"));

    // 跳转：规则右部的 NUMBER → %define 行
    let definition = doc.definition(Position::new(15, 18));
    assert_eq!(definition.len(), 1);
    assert_eq!(definition[0].start.line, 4);
}

#[test]
/// 测试：带 include 尾缀的区块指令不需要结束标记。
fn section_markers_with_include_tail_need_no_terminator() {
    let mut doc = GrammarDocument::new();
    doc.set_text(
        "%mode lalr\n\
         %code include \"user.h\"\n\
         %start expr\n\
         expr := NUMBER { $$ = $1; };\n\
         %epilogue include=\"epi.cpp\"\n\
         %main include 'main.cpp'\n",
    );
    for diagnostic in doc.diagnostics() {
        assert_ne!(
            diagnostic.severity,
            Severity::Error,
            "include 意外诊断：{}",
            diagnostic.message
        );
    }
    // NUMBER / VARIABLE / STRING 是生成器内建的默认 Token：直接用它们**不该有提示**。
    assert!(doc.diagnostics().is_empty());
    assert_eq!(doc.rules().len(), 1);
}

#[test]
/// 测试：已禁用的旧代码块写法被诊断，且不进入补全候选。
fn rejects_disabled_legacy_code_block() {
    let mut doc = GrammarDocument::new();
    doc.set_text("%{{\nint legacy;\n}}%\n");
    assert!(has_code(&doc, "disabled-user-code"));

    // 补全里不该再把已禁用的写法推销出去。
    let mut clean = GrammarDocument::new();
    clean.set_text("");
    let items = clean.completion(Position::new(0, 0));
    assert!(!has_label(&items, "%{{"));
    assert!(has_label(&items, "%code"));
}

#[test]
/// 测试：区块类指令被正确识别（回归 `%endcode`/`%endbody` 误报）。
fn section_directives_are_known() {
    let mut doc = GrammarDocument::new();
    doc.set_text(SECTION_GRAMMAR);

    // 1. 不能有任何错误诊断：这就是 %endcode / %endbody 误报的回归测试。
    for diagnostic in doc.diagnostics() {
        assert_ne!(
            diagnostic.severity,
            Severity::Error,
            "意外诊断：{}",
            diagnostic.message
        );
    }

    // 2. 三个指令都要能悬停到说明（%prefix 之前也漏在指令表外）。
    let prefix_hover = doc.hover(Position::new(2, 2));
    assert!(prefix_hover.found);
    assert!(prefix_hover.markdown.contains("%prefix"));

    let end_code_hover = doc.hover(Position::new(7, 2));
    assert!(end_code_hover.found);
    assert!(end_code_hover.markdown.contains("%endcode"));

    let end_body_hover = doc.hover(Position::new(11, 2));
    assert!(end_body_hover.found);
    assert!(end_body_hover.markdown.contains("%endbody"));

    // 3. 行首补全里应当能补出这三个指令。
    let items = doc.completion(Position::new(4, 0));
    assert!(has_label(&items, "%endcode"));
    assert!(has_label(&items, "%endbody"));
    assert!(has_label(&items, "%prefix"));
}

#[test]
/// 测试：token include 只追加别名，不把 `include` 本身当成 token。
fn token_include_only_appends_aliases() {
    let mut doc = GrammarDocument::new();
    doc.set_text(TOKEN_INCLUDE_GRAMMAR);

    let unexpected: Vec<&str> = doc
        .diagnostics()
        .iter()
        .map(|diagnostic| diagnostic.message.as_str())
        .collect();
    assert!(unexpected.is_empty(), "意外诊断：{unexpected:?}");
    // 声明出来的只有 A / NUM / X 三个。
    assert_eq!(doc.tokens().len(), 3);
    for token in doc.tokens() {
        assert_ne!(token.name, "include");
        assert_ne!(token.name, "alias");
    }

    // CSV 路径记在紧邻的那个 Token 上（%token <ival> NUM include "…" → NUM）。
    assert_eq!(doc.tokens()[0].csv_path, "kw.csv");
    assert_eq!(doc.tokens()[1].csv_path, "numbers.csv");
    assert_eq!(doc.tokens()[1].member, "ival");
    assert!(doc.tokens()[2].csv_path.is_empty());
    assert_eq!(doc.tokens()[1].alias, "数字");
    assert_eq!(doc.tokens()[2].alias, "艾克斯");

    // 语义高亮：include / alias 是关键字，不是函数也不是 Token 名。
    assert_eq!(
        semantic_type_at(&doc, find_text(TOKEN_INCLUDE_GRAMMAR, "include", 1)),
        "keyword"
    );
    assert_eq!(
        semantic_type_at(&doc, find_text(TOKEN_INCLUDE_GRAMMAR, "alias", 1)),
        "keyword"
    );
    assert_eq!(
        semantic_type_at(&doc, find_text(TOKEN_INCLUDE_GRAMMAR, "NUM", 1)),
        "type"
    );
    // CSV 路径仍然是字符串
    assert_eq!(
        semantic_type_at(&doc, find_text(TOKEN_INCLUDE_GRAMMAR, "\"kw.csv\"", 1)),
        "string"
    );

    // 悬停：include 给写法与语义说明；Token 给出别名来源与成员。
    let include_hover = doc.hover(find_text(TOKEN_INCLUDE_GRAMMAR, "include", 1));
    assert!(include_hover.found);
    assert!(include_hover.markdown.contains("CSV"));
    assert!(include_hover.markdown.contains("只追加别名"));

    let alias_hover = doc.hover(find_text(TOKEN_INCLUDE_GRAMMAR, "alias", 1));
    assert!(alias_hover.found);
    assert!(alias_hover.markdown.contains("显示名"));

    let csv_token_hover = doc.hover(find_text(TOKEN_INCLUDE_GRAMMAR, "A include", 1));
    assert!(csv_token_hover.found);
    assert!(csv_token_hover.markdown.contains("kw.csv"));

    let member_hover = doc.hover(find_text(TOKEN_INCLUDE_GRAMMAR, "NUM", 1));
    assert!(member_hover.found);
    assert!(member_hover.markdown.contains("numbers.csv"));
    assert!(member_hover.markdown.contains("ival"));

    // 补全：`%token NAME ` 之后补 include / alias。位置取 include 左边一格
    // （= 名字与 include 之间的空白），模拟刚敲完名字。
    let include_pos = find_text(TOKEN_INCLUDE_GRAMMAR, "include", 1);
    let after_name = Position::new(include_pos.line, include_pos.column - 1);
    let items = doc.completion(after_name);
    assert!(has_label(&items, "include"));
    assert!(has_label(&items, "alias"));
    // 行首仍然补 %指令（include 不该挤掉正常的指令补全）。
    let at_start = doc.completion(Position::new(after_name.line, 0));
    assert!(has_label(&at_start, "%token"));

    // 大纲与跳转：CSV 来源体现在详情里；`A` 仍能跳到声明处。
    let outline = doc.symbols();
    let symbol = outline
        .iter()
        .find(|symbol| symbol.name == "A")
        .expect("大纲里应当有 A");
    assert!(symbol.detail.contains("kw.csv"));
    assert!(symbol.detail.contains("include"));
    let definition = doc.definition(find_text(TOKEN_INCLUDE_GRAMMAR, "A NUM", 1));
    assert_eq!(definition.len(), 1);
    assert_eq!(definition[0].start.line, 2); // 第 3 行的 `%token A include "kw.csv"`

    // 反例：一条叫 include 的规则不该被当成关键字。
    let mut clash = GrammarDocument::new();
    clash.set_text(INCLUDE_AS_RULE);
    assert!(clash.diagnostics().is_empty());
    assert_eq!(clash.tokens().len(), 1);
    let rule_name = find_text(INCLUDE_AS_RULE, "include", 2);
    assert_eq!(semantic_type_at(&clash, rule_name), "function");
    let rule_hover = clash.hover(rule_name);
    assert!(rule_hover.found);
    assert!(rule_hover.markdown.contains("非终结符"));
}

#[test]
/// 测试：残缺文法逐项报出全部问题及可用的快速修复。
fn broken_grammar_reports_every_problem() {
    let mut doc = GrammarDocument::new();
    doc.set_text(BROKEN_GRAMMAR);
    assert!(has_code(&doc, "unknown-directive"));
    assert!(has_code(&doc, "unknown-value"));
    assert!(has_code(&doc, "implicit-token"));
    assert!(has_code(&doc, "unknown-sync"));
    assert!(has_code(&doc, "unterminated-action"));

    // 未声明 Token 的快速修复：插到指令区末尾。
    let actions = doc.code_actions();
    let action = actions
        .iter()
        .find(|action| action.title.contains("MISSING"))
        .expect("应当给 MISSING 一条快速修复");
    assert!(action.edit.new_text.contains("%token"));

    // --check 文本报告
    let report = Server::check_text(BROKEN_GRAMMAR, "broken.gram");
    assert!(report.contains("broken.gram:"));
    assert!(report.contains("[implicit-token]"));
}

#[test]
/// 测试：新分析模式与 `%glr_max_results` 指令被识别。
fn new_modes_and_glr_directive_are_known() {
    // 1. %mode glr + %glr_max_results：一条错误诊断都不该有。
    let mut glr = GrammarDocument::new();
    glr.set_text(GLR_GRAMMAR);
    for diagnostic in glr.diagnostics() {
        assert_ne!(
            diagnostic.severity,
            Severity::Error,
            "意外诊断(glr)：{}",
            diagnostic.message
        );
    }
    // 2. %glr_max_results 要能悬停到说明（漏在指令表外时这里也会失败）。
    let hover = glr.hover(Position::new(1, 2));
    assert!(hover.found);
    assert!(hover.markdown.contains("%glr_max_results"));

    // 3. %mode dd：同样一条错误都不该有。
    let mut dd = GrammarDocument::new();
    dd.set_text(DD_GRAMMAR);
    for diagnostic in dd.diagnostics() {
        assert_ne!(
            diagnostic.severity,
            Severity::Error,
            "意外诊断(dd)：{}",
            diagnostic.message
        );
    }

    // 4. 图表模式也要被接受。
    for mode in ["earley", "cyk"] {
        let mut chart = GrammarDocument::new();
        chart.set_text(format!("%mode {mode}\n%start expr\nexpr := NUMBER;\n"));
        assert!(!has_code(&chart, "unknown-value"), "模式 {mode} 被当成未知取值");
    }
    let items = dd.completion(Position::new(0, 6));
    for mode in ["glr", "earley", "cyk", "dd"] {
        assert!(has_label(&items, mode), "补全里缺模式 {mode}");
    }
}

#[test]
/// 测试：`%example` 指令被识别，可悬停与补全。
fn example_directive_is_known() {
    let mut doc = GrammarDocument::new();
    doc.set_text("%example \"say \\\"hi\\\"\\nnext\"\n%tree\n%start text\ntext := STRING;\n");
    assert!(!has_code(&doc, "unknown-directive"));
    let hover = doc.hover(Position::new(0, 2));
    assert!(hover.found);
    assert!(hover.markdown.contains("%example"));
    assert!(has_label(&doc.completion(Position::new(4, 0)), "%example"));
}

#[test]
/// 测试：`%include`/`%build_files` 等指令被识别并可补全。
fn include_and_build_directives_are_known() {
    let mut doc = GrammarDocument::new();
    doc.set_text(
        "%include \"base.gram\"\n\
         %build_files on\n\
         %lexer dfa\n\
         %naming_style snake_case\n\
         %start text\ntext := A;\n",
    );
    assert!(!has_code(&doc, "unknown-directive"));
    let at_start = doc.completion(Position::new(5, 0));
    for name in ["%include", "%build_files", "%lexer", "%naming_style"] {
        assert!(has_label(&at_start, name), "补全里缺 {name}");
    }
    let hover = doc.hover(Position::new(0, 2));
    assert!(hover.found);
    assert!(hover.markdown.contains("%include"));
    // 行内取值补全：`%lexer` 给 dfa / std / vm，`%build_files` 给 on / off。
    assert!(has_label(&doc.completion(Position::new(2, 11)), "dfa"));
    assert!(has_label(&doc.completion(Position::new(1, 13)), "off"));
    let styles = doc.completion(Position::new(3, 14));
    assert!(has_label(&styles, "legacy"));
    assert!(has_label(&styles, "snake_case"));
}

/// `%include` 链上的声明要被主文档认账：被引文件里声明的 Token 不报「隐式 Token」，
/// `%sync` 认，补全也把它们列出来（detail 标「来自 %include」）。
///
/// 用临时目录真实读写：include 是文件级的，绕开磁盘测不了。
#[test]
fn includes_are_credit_to_the_main_document() {
    let base = std::env::temp_dir().join(format!("HareParse-lsp-include-{}", std::process::id()));
    std::fs::create_dir_all(&base).expect("建临时目录失败");
    std::fs::write(
        base.join("base.gram"),
        "%token MODULE \"module\"\n%token IMPORT \"import\"\n",
    )
    .expect("写被引文法失败");

    let mut doc = GrammarDocument::new();
    doc.set_base_dir(base.to_string_lossy().into_owned());
    doc.set_text(
        "%include \"base.gram\"\n\
         %sync MODULE\n\
         %start top\ntop := MODULE module ;\nmodule := IMPORT ;\n",
    );
    assert!(!has_code(&doc, "implicit-token"));
    assert!(!has_code(&doc, "unknown-sync"));
    assert!(doc.included_tokens().contains("MODULE"));
    assert!(doc.included_tokens().contains("IMPORT"));

    let items = doc.completion(Position::new(3, 0));
    let listed = items
        .iter()
        .find(|item| item.label == "MODULE")
        .expect("补全里应当有 MODULE");
    assert!(listed.detail.contains("%include"));

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
/// 测试：LSP 服务器从初始化到处理请求的端到端流程。
fn server_session_works_end_to_end() {
    let mut server = Server::new();
    let init = server.handle_message(
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}",
    );
    assert!(init.starts_with("Content-Length:"));
    assert!(init.contains("\"capabilities\""));
    assert!(init.contains("semanticTokensProvider"));
    assert!(server
        .handle_message("{\"jsonrpc\":\"2.0\",\"method\":\"initialized\",\"params\":{}}")
        .is_empty());

    let text: String = BROKEN_GRAMMAR.chars().collect();
    let escaped = text.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n");
    let open = format!(
        "{{\"jsonrpc\":\"2.0\",\"method\":\"textDocument/didOpen\",\"params\":\
         {{\"textDocument\":{{\"uri\":\"file:///demo.gram\",\"text\":\"{escaped}\"}}}}}}"
    );
    let opened = server.handle_message(&open);
    assert!(opened.contains("publishDiagnostics"));
    assert!(opened.contains("implicit-token"));

    let hover = server.handle_message(
        "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"textDocument/hover\",\"params\":\
         {\"textDocument\":{\"uri\":\"file:///demo.gram\"},\"position\":{\"line\":1,\"character\":2}}}",
    );
    assert!(hover.contains("contents"));

    let unknown = server.handle_message(
        "{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"textDocument/unknown\",\"params\":\
         {\"textDocument\":{\"uri\":\"file:///demo.gram\"}}}",
    );
    assert!(unknown.contains("-32601"));

    // 没打开的文档：请求要回错误，通知则静默。
    let unopened = server.handle_message(
        "{\"jsonrpc\":\"2.0\",\"id\":9,\"method\":\"textDocument/hover\",\"params\":\
         {\"textDocument\":{\"uri\":\"file:///other.gram\"},\"position\":{\"line\":0,\"character\":0}}}",
    );
    assert!(unopened.contains("-32602"));

    assert!(server
        .handle_message("{\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"shutdown\"}")
        .contains("\"result\""));
    assert!(server
        .handle_message("{\"jsonrpc\":\"2.0\",\"method\":\"exit\"}")
        .is_empty());
    assert!(server.exit_requested());
    assert_eq!(server.exit_code(), 0);
    // 坏报文要回 -32700，而不是把进程弄崩。
    assert!(!server.handle_message("not json").is_empty());
    assert!(server.handle_message("not json").contains("-32700"));
}

#[test]
/// 测试：符号索引给出工作区重命名所需的全部出现位置。
fn symbol_index_feeds_workspace_rename() {
    let mut server = Server::new();
    let text = "%token A \"a\"\n%start top\ntop := A;\n";
    let request = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"hareparse/symbolIndex\",\"params\":{{\"text\":\"{}\"}}}}",
        text.replace('\n', "\\n").replace('"', "\\\"")
    );
    let response = server.handle_message(&request);
    assert!(response.contains("\"occurrences\""));
    assert!(response.contains("\"declaration\":true"));
    assert!(response.contains("\"incomplete\":false"));
    // 出现 4 次：`%token` 里的声明、`%start` 的引用、规则左部、规则右部引用。
    assert_eq!(response.matches("\"priority\":").count(), 4);
}

#[test]
/// 测试：未闭合的区块、语义动作与注释被分别诊断。
fn reports_broken_section_markers() {
    let mut doc = GrammarDocument::new();
    doc.set_text("%code\nint x;\n");
    assert!(has_code(&doc, "unterminated-section"));

    let mut doc = GrammarDocument::new();
    doc.set_text("%token A\n%start top\ntop := A { $$ = $1;\n");
    assert!(has_code(&doc, "unterminated-action"));

    let mut doc = GrammarDocument::new();
    doc.set_text("/* 没闭合\n%token A\n");
    assert!(has_code(&doc, "unterminated-comment"));

    let mut doc = GrammarDocument::new();
    doc.set_text("%token A \"没闭合\n");
    assert!(has_code(&doc, "unterminated-string"));
}

#[test]
/// 测试：lex 模式不提示「未使用的 Token」，解析模式则提示。
fn lex_mode_skips_unused_warnings() {
    // `%mode lex` 只有词法、没有规则，谈不上「没用到的 Token」。
    let mut doc = GrammarDocument::new();
    doc.set_text("%mode lex\n%token A \"a\"\n%token B \"b\"\n");
    assert!(!has_code(&doc, "unused-token"));
    assert_eq!(count_severity(&doc, Severity::Error), 0);

    // 解析模式则要提示。
    let mut doc = GrammarDocument::new();
    doc.set_text("%mode lalr\n%start top\ntop := A;\n%token A \"a\"\n%token B \"b\"\n");
    assert!(has_code(&doc, "unused-token"));
}

/// 大型文法（如 lepus.gram）里到处是多行块注释与跨行语义动作；LSP 语义 token
/// 不允许跨行，拆行时每一行都必须有覆盖，否则编辑器里整块高亮会丢失。
const MULTILINE_HIGHLIGHT_GRAMMAR: &str = r#"/* 第一段块注释
 * 第二行
 * 第三行 */
%mode lalr
%start expr
expr := expr PLUS term { $$ = $1 + $3;
                       $$ = $$ + 1; }
      | term { $$ = $1; };
/* 尾部多行注释
   同样要着色 */
"#;

#[test]
/// 测试：语义 token 不跨行且长度为正。
fn semantic_tokens_never_cross_lines() {
    let mut doc = GrammarDocument::new();
    doc.set_text(MULTILINE_HIGHLIGHT_GRAMMAR);
    for token in doc.semantic_tokens() {
        assert_eq!(
            token.range.start.line, token.range.end.line,
            "语义 token 跨行了：{:?} {:?}",
            token.range, token.type_name
        );
        assert!(
            token.range.end.column > token.range.start.column,
            "语义 token 长度为 0：{:?} {:?}",
            token.range,
            token.type_name
        );
    }
}

#[test]
/// 测试：多行注释与跨行语义动作都被完整高亮。
fn semantic_tokens_cover_multiline_comments_and_actions() {
    let mut doc = GrammarDocument::new();
    doc.set_text(MULTILINE_HIGHLIGHT_GRAMMAR);
    let covered = |line: usize, column: usize| -> bool {
        doc.semantic_tokens()
            .iter()
            .any(|t| t.range.contains(Position::new(line, column)))
    };
    // 块注释的每一行（含中间行）都要有 comment 高亮。
    assert!(covered(0, 3), "块注释首行未着色");
    assert!(covered(1, 3), "块注释中间行未着色");
    assert!(covered(2, 3), "块注释末行未着色");
    // 跨行语义动作的第二行也要有代码高亮。
    assert!(covered(6, 25), "跨行语义动作第二行未着色");
    // 尾部多行注释中间行。
    assert!(covered(9, 4), "尾部块注释中间行未着色");
}

/// 中文按 UTF-16 计 1 列、行末列取真实宽度；拆行后每段都要有正长度且落在本行内。
#[test]
fn semantic_tokens_split_uses_utf16_line_width() {
    let mut doc = GrammarDocument::new();
    // 首行注释里有中文，第二行更长；确定列宽换算不会把行末算短导致丢高亮。
    doc.set_text("/* 中文注释开头\n   第二行 中文 也更长 */\n%mode lalr\n");
    let tokens = doc.semantic_tokens();
    let comment: Vec<_> = tokens.iter().filter(|t| t.type_name == "comment").collect();
    assert_eq!(comment.len(), 2, "两行块注释应拆成两个 token");
    for t in &comment {
        assert_eq!(t.range.start.line, t.range.end.line);
        assert!(t.range.end.column > t.range.start.column);
    }
    // 末行注释结束列要覆盖到 `*/` 末尾（\"也更长 */\" 这段）。
    let last = comment[1];
    assert!(last.range.end.column >= 14, "末行行末列偏小：{:?}", last.range);
}

#[test]
/// 测试：没有基础目录时 include 补全给出占位候选。
fn uri_directory_decodes_file_urls() {
    // 间接覆盖：`%include` 的补全要靠它把 URI 变成目录。
    let mut doc = GrammarDocument::new();
    doc.set_base_dir("");
    doc.set_text("%include \"\"\n");
    // 没有目录时给占位符候选，而不是空列表。
    let items = doc.completion(Position::new(0, 10));
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].label, "\"\"");
}

#[test]
/// 测试：畸形或超大的 `Content-Length` 直接报错，不分配大缓冲区、不 panic。
fn rejects_invalid_and_oversized_content_length() {
    for header in [
        "Content-Length: abc\r\n\r\n{}",
        "Content-Length: -1\r\n\r\n{}",
        "Content-Length: 99999999999999999999999999999999\r\n\r\n{}",
        "Content-Length: 18446744073709551615\r\n\r\n",
        // 超过 64 MiB 上限时立即拒绝，不等待正文、不分配内存。
        "Content-Length: 67108865\r\n\r\n",
        "Content-Length: 20\r\nX-Other: 1\r\n\r\n{}",
    ] {
        let mut input = std::io::Cursor::new(header);
        assert!(read_message(&mut input).is_err(), "应拒绝报文头：{header}");
    }
}

#[test]
/// 测试：畸形 JSON（截断、深层嵌套、坏转义、非对象根）不会让服务器 panic。
fn malformed_json_never_panics() {
    let mut server = Server::new();
    let deep = format!("{}{}", "[".repeat(4096), "]".repeat(4096));
    for payload in [
        "",
        "{",
        "{\"a\":}",
        "{\"a\":\"未闭合",
        "{\"a\":\"\\u12\"}",
        "{\"a\":\"\\uD800\"}",
        "null",
        "[]",
        "123",
        deep.as_str(),
        "{\"id\":1,\"method\":123,\"params\":[]}",
    ] {
        let response = server.handle_message(payload);
        if !response.is_empty() {
            assert!(
                response.starts_with("Content-Length:") && response.contains("-32700"),
                "解析失败应回 -32700：{response}"
            );
        }
    }
    // 坏报文之后服务器仍能正常处理请求。
    assert!(server
        .handle_message("{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}")
        .contains("\"capabilities\""));
}

#[test]
/// 测试：负的、越界的、类型错误的位置在各文档级请求里都不 panic。
fn invalid_positions_never_panic() {
    let mut server = Server::new();
    let uri = "file:///unicode.gram";
    // 首行的 😀 占两个 UTF-16 代码单元，character=4 落在代理对中间。
    let open = did_open_request(uri, "/* 😀 中文 */\n%token A \"a\"\n%start top\ntop := A;\n");
    assert!(server.handle_message(&open).contains("publishDiagnostics"));

    let positions = [
        "{\"line\":-1,\"character\":0}",
        "{\"line\":0,\"character\":-5}",
        "{\"line\":999999999999999999,\"character\":0}",
        "{\"line\":0,\"character\":999999999999999999}",
        "{\"line\":0,\"character\":4}",
        "\"not-an-object\"",
        "null",
        "{}",
    ];
    for method in [
        "textDocument/hover",
        "textDocument/completion",
        "textDocument/definition",
        "textDocument/documentSymbol",
        "textDocument/semanticTokens/full",
        "textDocument/formatting",
        "textDocument/codeAction",
    ] {
        for position in positions {
            let request = format!(
                "{{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"{method}\",\"params\":\
                 {{\"textDocument\":{{\"uri\":\"{uri}\"}},\"position\":{position}}}}}"
            );
            let response = server.handle_message(&request);
            assert!(
                response.starts_with("Content-Length:") && !response.contains("-32700"),
                "{method} {position} 的响应异常：{response}"
            );
            // 同一请求去掉 id 变成通知，同样不该 panic，响应要么是空、要么是合法帧。
            let notification = request.replacen("\"id\":7,", "", 1);
            let notified = server.handle_message(&notification);
            assert!(
                notified.is_empty() || (notified.starts_with("Content-Length:") && !notified.contains("-32700")),
                "{method} {position} 的通知响应异常：{notified}"
            );
        }
    }
}

#[test]
/// 测试：非法 `didChange` 区间（代理对中间、越界、反转、负数、类型错）不 panic。
fn bogus_did_change_ranges_never_panic() {
    let mut server = Server::new();
    let uri = "file:///changes.gram";
    let open = did_open_request(uri, "/* 😀 */\n%token A \"a\"\n%start top\ntop := A;\n");
    assert!(server.handle_message(&open).contains("publishDiagnostics"));

    let changes = [
        "{\"range\":{\"start\":{\"line\":0,\"character\":4},\"end\":{\"line\":0,\"character\":5}},\"text\":\"X\"}",
        "{\"range\":{\"start\":{\"line\":99,\"character\":0},\"end\":{\"line\":99,\"character\":1}},\"text\":\"X\"}",
        "{\"range\":{\"start\":{\"line\":0,\"character\":0},\"end\":{\"line\":0,\"character\":999}},\"text\":\"X\"}",
        "{\"range\":{\"start\":{\"line\":0,\"character\":5},\"end\":{\"line\":0,\"character\":1}},\"text\":\"X\"}",
        "{\"range\":{\"start\":{\"line\":-1,\"character\":0},\"end\":{\"line\":0,\"character\":1}},\"text\":\"X\"}",
        "{\"range\":123,\"text\":\"X\"}",
        "{\"range\":{\"start\":{\"line\":0,\"character\":0},\"end\":{\"line\":0,\"character\":3}},\"text\":\"中文\"}",
    ];
    for change in changes {
        let request = format!(
            "{{\"jsonrpc\":\"2.0\",\"method\":\"textDocument/didChange\",\"params\":\
             {{\"textDocument\":{{\"uri\":\"{uri}\",\"version\":2}},\"contentChanges\":[{change}]}}}}"
        );
        let response = server.handle_message(&request);
        assert!(
            response.is_empty() || response.contains("publishDiagnostics"),
            "变更 {change} 的响应异常：{response}"
        );
    }
    let non_array = format!(
        "{{\"jsonrpc\":\"2.0\",\"method\":\"textDocument/didChange\",\"params\":\
         {{\"textDocument\":{{\"uri\":\"{uri}\",\"version\":3}},\"contentChanges\":\"bad\"}}}}"
    );
    assert!(server.handle_message(&non_array).contains("publishDiagnostics"));

    let follow_up = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":10,\"method\":\"textDocument/semanticTokens/full\",\"params\":\
         {{\"textDocument\":{{\"uri\":\"{uri}\"}}}}}}"
    );
    assert!(server.handle_message(&follow_up).contains("\"data\""));
}

#[test]
/// 测试：反转的区间按空集处理，语义高亮对残缺文档仍返回可编码的结果。
fn reversed_ranges_and_semantic_tokens_never_panic() {
    let reversed = super::types::Range::new(Position::new(3, 5), Position::new(1, 2));
    assert!(!reversed.contains(Position::new(2, 3)));

    let mut server = Server::new();
    let uri = "file:///broken.gram";
    let open = did_open_request(uri, "/* 未闭合\n{ 语义动作\n%token A \"未闭合\n");
    assert!(server.handle_message(&open).contains("publishDiagnostics"));
    let request = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"textDocument/semanticTokens/full\",\"params\":\
         {{\"textDocument\":{{\"uri\":\"{uri}\"}}}}}}"
    );
    assert!(server.handle_message(&request).contains("\"data\""));
}

#[test]
/// 测试：未知方法与空方法按是否带 id 决定回错误还是静默。
fn unknown_methods_respond_by_request_id() {
    let mut server = Server::new();
    assert!(server
        .handle_message("{\"jsonrpc\":\"2.0\",\"id\":41,\"method\":\"textDocument/doesNotExist\"}")
        .contains("-32601"));
    assert!(server
        .handle_message("{\"jsonrpc\":\"2.0\",\"method\":\"textDocument/doesNotExist\"}")
        .is_empty());
    assert!(server
        .handle_message("{\"jsonrpc\":\"2.0\",\"id\":42,\"method\":\"unknown/method\",\"params\":{\"textDocument\":{\"uri\":\"file:///nope.gram\"}}}")
        .contains("-32601"));
    assert!(server
        .handle_message("{\"jsonrpc\":\"2.0\",\"method\":\"unknown/method\"}")
        .is_empty());
    assert!(server.handle_message("{\"jsonrpc\":\"2.0\",\"id\":43}").is_empty());
}

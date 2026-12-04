//! Go 后端端到端对拍测试。
//!
//! 期望文本 = C++ 版 CLI（--lang go）对同一份文法实际生成的 parser.go /
//! token.go / main.go / go.mod（fixtures 原样保存；窄产物不走 collapse
//! 空行压缩管线，逐字对拍）。本测试同时复刻 `project.cpp` 的
//! generateGoProject / generateLexGoProject 组装层：%main 的行号注释包装、
//! %epilogue 追加与「@@SE_GRAMMAR_FILE@@」占位符落地。

use hareparse::analysis::AnalysisResult;
use hareparse::code_gen::GRAMMAR_FILE_PLACEHOLDER;
use hareparse::code_gen_go::{go_mod, lexer_go, lexer_main_go, main_go, parser_go, token_go, with_line_markers};
use hareparse::grammar_loader::GrammarLoader;
use hareparse::grammar_types::{DEFAULT_TOKEN_NAMES, GrammarConfig, LexSpec};
use hareparse::project::{LineInfo, ProjectRequest};

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{}", env!("CARGO_MANIFEST_DIR"), name);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("读取 fixture {} 失败：{}", name, error))
}

const G_RICH: &str = "\
%mode slr
%token NUM \"123\"
%token ID \"x\"
%identifier \"[A-Za-z_][A-Za-z0-9_]*\"
%trivia \"//[^\\n]*\"
%space \" \\t\"
%code
MAGIC = 42

def helper(v):
    return v * 2
%endcode
%start s
s := a { $$ = $1; } ;
a := a NUM { $$ = $1 + $2; }
  | ID { $$ = $1; } ;
%epilogue
print(\"parser loaded:\", MAGIC)
%main
text = input()
engine = Parser()
result = engine.run_text(text)
print(result.value)
";

const G_LEPUS_GLR_TEXT: &str = "\
%mode glr
%token ID \"a\"
%token OP \"+\"
%start s
s := e { $$ = $1; } ;
e := e OP e { $$ = $1; }
  | ID { $$ = $1; } ;
";

const G_EXPECT: &str = "\
%mode ielr
%expect 1
%token ID \"a\"
%token OP \"+\"
%start s
s := e { $$ = $1; } ;
e := e OP e { $$ = $1; }
  | ID { $$ = $1; } ;
";

const G_NARROW_TEXT: &str = "\
%mode dd
%token NUM \"123\"
%token regex NAME \"[A-Za-z_][A-Za-z0-9_]*\"
%trivia \"//[^\\n]*\"
%tree
%start s
s := a ;
a := NAME LIST ;
LIST := NUM LIST
  | NAME LIST
  | ;
";

const G_LEPUS_LL_TEXT: &str = "\
%mode ll1
%token NUM \"123\"
%start s
s := a { $$ = $1; } ;
a := NUM a { $$ = $1 + $2; }
  | { $$ = 0; } ;
";

const G_LEPUS_LEX_TEXT: &str = "\
%mode lex
%token NUM \"123\"
%token regex NAME \"[A-Za-z_][A-Za-z0-9_]*\"
%trivia \"//[^\\n]*\"
%start s
s := NUM ;
";

const G_DD_TEXT: &str = "\
%mode dd
%token NUM \"123\"
%start s
s := a { $$ = $1; } ;
a := NUM a { $$ = $1 + $2; }
  | { $$ = 0; } ;
";

const G_GO_DFA_TEXT: &str = "\
%mode slr
%tree
%go_lexer dfa
%define PLUS \"+\"
%token regex NUM \"[0-9]+\"
%start s
s := s PLUS NUM
  | NUM ;
";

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

/// 按 C++ main.cpp + generateGoProject 的方式构造入参并组装产物。
struct GoCase {
    config: GrammarConfig,
    lex_spec: LexSpec,
    analysis: AnalysisResult,
    source: String,
}

impl GoCase {
    fn new(text: &str, source: &str, mode: &str, lookahead_k: i32) -> Self {
        let config = GrammarLoader::load_grammar_text(text).expect("文法加载失败");
        let analysis = hareparse::analysis::analyze(
            &config.grammar,
            &config.tokens,
            mode,
            Some(&config.priority),
            config.teach,
            lookahead_k,
        )
        .expect("分析失败");
        let lex_spec = lex_spec_of(&config);
        GoCase {
            config,
            lex_spec,
            analysis,
            source: source.to_string(),
        }
    }

    fn request(&self, mode: &str, lookahead_k: i32) -> ProjectRequest<'_> {
        let config = &self.config;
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
        request.source_name = self.source.clone();
        request.teach = config.teach;
        request.mermaid = config.mermaid;
        request.uses_error = config.uses_error;
        request.sync_tokens = Some(&config.sync_tokens);
        request.lex_spec = Some(&self.lex_spec);
        request.user_code = config.user_code.clone();
        request.cpp_namespace = config.cpp_namespace.clone();
        request.go_lexer = config.go_lexer.clone();
        request.value_type = config.value_type.as_deref();
        if config.has_union {
            request.union_body = Some(config.union_body.as_str());
            request.union_members = Some(&config.union_members);
            request.symbol_value_member = Some(&config.symbol_value_member);
        }
        request.analysis = Some(&self.analysis);
        request.copies = Some(&config.copies);
        request.lookahead_k = lookahead_k;
        request.lines = Some(LineInfo {
            grammar_path: self.source.clone(),
            union_line: config.union_line,
            epilogue_line: config.epilogue_line,
            user_block_lines: &config.user_block_lines,
            main_lines: &config.main_block_lines,
            user_blocks: &config.user_blocks,
        });
        request
    }

    /// buildMainBody（lineDirectives=false）：0 段用内建 demo；1 段用用户
    /// 正文，非空且行号非 0 时包一层 go 行号注释。
    fn main_body(&self) -> String {
        let mut body = if self.config.main_blocks.len() == 1 {
            self.config.main_blocks[0].clone()
        } else {
            String::new()
        };
        let marker_line = self
            .config
            .main_block_lines
            .first()
            .copied()
            .unwrap_or(0);
        if !body.is_empty() && marker_line != 0 {
            body = with_line_markers(&body, marker_line + 1, "", "main.go");
        }
        body
    }

    /// %epilogue 追加（Go 不做缩进归一化，原样贴 + go 行号注释包装）。
    fn append_epilogue(&self, parser_text: &mut String) {
        if self.config.has_epilogue && !self.config.epilogue.is_empty() {
            if !parser_text.is_empty() && !parser_text.ends_with('\n') {
                parser_text.push('\n');
            }
            parser_text.push_str("\n// ---------- %epilogue（用户正文）----------\n");
            let line = self.config.epilogue_line;
            let wrapped = with_line_markers(
                &self.config.epilogue,
                if line == 0 { 0 } else { line + 1 },
                "",
                "parser.go",
            );
            parser_text.push_str(&wrapped);
        }
    }

    fn land_placeholders(
        &self,
        parser_text: &mut String,
        token_text: &mut String,
        main_text: &mut String,
    ) {
        *parser_text = parser_text.replace(GRAMMAR_FILE_PLACEHOLDER, &self.source);
        *token_text = token_text.replace(GRAMMAR_FILE_PLACEHOLDER, &self.source);
        *main_text = main_text.replace(GRAMMAR_FILE_PLACEHOLDER, &self.source);
    }

    /// 复刻 generateGoProject：parser.go + token.go + main.go + go.mod。
    /// %copy / mermaid / RESULT.md 不在本阶段范围。
    fn assemble(&self, mode: &str, lookahead_k: i32) -> (String, String, String, String) {
        let request = self.request(mode, lookahead_k);
        let mut parser_text = parser_go(&request, mode, &self.analysis).expect("parser.go 生成失败");
        let mut token_text = token_go(&request, &self.analysis.terminals);
        let main_body = self.main_body();
        let mut main_text = main_go(&request, mode, &main_body);
        self.append_epilogue(&mut parser_text);
        self.land_placeholders(&mut parser_text, &mut token_text, &mut main_text);
        let mod_text = go_mod(&request);
        (parser_text, token_text, main_text, mod_text)
    }

    /// 复刻 generateLexGoProject：词法模式的四个产物。
    fn assemble_lex(&self) -> (String, String, String, String) {
        let mut terminals: Vec<String> = Vec::new();
        let append = |name: &str, terminals: &mut Vec<String>| {
            if !terminals.iter().any(|existing| existing == name) {
                terminals.push(name.to_string());
            }
        };
        for name in DEFAULT_TOKEN_NAMES {
            append(name, &mut terminals);
        }
        for name in &self.config.tokens {
            append(name, &mut terminals);
        }
        append("END", &mut terminals);
        let request = self.request("lex", 1);
        let mut parser_text = lexer_go(&request, &terminals);
        let mut token_text = token_go(&request, &terminals);
        let main_body = self.main_body();
        let mut main_text = lexer_main_go(&request, &main_body);
        self.append_epilogue(&mut parser_text);
        self.land_placeholders(&mut parser_text, &mut token_text, &mut main_text);
        let mod_text = go_mod(&request);
        (parser_text, token_text, main_text, mod_text)
    }
}

/// 十二种配置：parser.go / token.go / main.go / go.mod 与 C++ CLI 产物逐字一致。
#[test]
fn go_products_match_cpp() {
    // (用例名, 模式, lookaheadK, 文法)
    let cases: [(&str, &str, i32, &str, &str); 12] = [
        ("slr", "slr", 1, G_RICH, "g_py_rich.gram"),
        ("ll1", "ll1", 1, G_RICH, "g_py_rich.gram"),
        ("dd", "dd", 1, G_DD_TEXT, "g_py_dd.gram"),
        ("glr", "glr", 1, G_LEPUS_GLR_TEXT, "g_lepus_glr.gram"),
        ("lalr", "lalr", 1, G_EXPECT, "g_py_expect.gram"),
        ("lr1", "lr1", 1, G_LEPUS_GLR_TEXT, "g_lepus_glr.gram"),
        ("lr0", "lr0", 1, G_LEPUS_GLR_TEXT, "g_lepus_glr.gram"),
        ("ielr", "ielr", 1, G_EXPECT, "g_py_expect.gram"),
        ("earley", "earley", 1, G_NARROW_TEXT, "g_narrow.gram"),
        ("cyk", "cyk", 1, G_NARROW_TEXT, "g_narrow.gram"),
        ("llk", "llk", 2, G_LEPUS_LL_TEXT, "g_lepus_ll.gram"),
        ("lex", "lex", 1, G_LEPUS_LEX_TEXT, "g_lepus_lex.gram"),
    ];
    for (name, mode, lookahead_k, text, source) in cases {
        let case = GoCase::new(text, source, mode, lookahead_k);
        let (parser_text, token_text, main_text, mod_text) = if mode == "lex" {
            case.assemble_lex()
        } else {
            case.assemble(mode, lookahead_k)
        };
        assert_eq!(
            parser_text,
            fixture(&format!("go_{}_parser.go.txt", name)),
            "go {} parser.go 不一致",
            name
        );
        assert_eq!(
            token_text,
            fixture(&format!("go_{}_token.go.txt", name)),
            "go {} token.go 不一致",
            name
        );
        assert_eq!(
            main_text,
            fixture(&format!("go_{}_main.go.txt", name)),
            "go {} main.go 不一致",
            name
        );
        assert_eq!(
            mod_text,
            fixture(&format!("go_{}_go.mod.txt", name)),
            "go {} go.mod 不一致",
            name
        );
    }
}

/// `%go_lexer dfa` 生成独立 DFA 表，产物不再 import `regexp`。
#[test]
fn go_dfa_lexer_emits_tables_without_regexp() {
    let case = GoCase::new(G_GO_DFA_TEXT, "g_go_dfa.gram", "slr", 1);
    let (parser_text, _, _, _) = case.assemble("slr", 1);
    assert!(parser_text.contains("var sParserDfaTrans"), "没有生成 DFA 转移表");
    assert!(parser_text.contains("func sParserLexDfaScan"), "没有生成 DFA 扫描器");
    assert!(parser_text.contains("sParserLexDfaScan(0"), "正则 Token 没有走 DFA");
    assert!(!parser_text.contains("\"regexp\""), "DFA 档仍 import 了 regexp");
}

/// 统一 `%lexer dfa` 对 Go 生效；vm 在 Go 下静默忽略，退回到 std。
#[test]
fn unified_lexer_directive_maps_to_go() {
    let dfa = GrammarLoader::load_grammar_text(
        "%lexer dfa\n%token A \"a\"\n%start s\ns := A { $$ = 1; } ;\n",
    )
    .expect("解析 %lexer dfa 失败");
    assert!(dfa.lexer_declared);
    assert_eq!(dfa.go_lexer, "dfa");
    assert_eq!(dfa.cpp_lexer, "dfa");
    assert_eq!(dfa.rust_lexer, "dfa");

    let vm = GrammarLoader::load_grammar_text(
        "%lexer vm\n%token A \"a\"\n%start s\ns := A { $$ = 1; } ;\n",
    )
    .expect("解析 %lexer vm 失败");
    // 解析层原样记下 vm；入口按目标语言把 Rust / Go 的 vm 降级为 std。
    assert_eq!(vm.go_lexer, "vm");
    assert_eq!(vm.cpp_lexer, "vm");
}

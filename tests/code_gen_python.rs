//! Python 后端端到端对拍测试。
//!
//! 期望文本 = C++ 版 CLI（--lang python）对同一份文法实际生成的 parser.py /
//! main.py（fixtures 原样保存；窄产物不走 collapse 空行压缩管线，逐字对拍）。
//! 本测试同时复刻 `project.cpp` 的 generatePythonProject 组装层：
//! %main 的行号注释、%epilogue 追加与「@@SE_GRAMMAR_FILE@@」占位符落地。

use hareparse::analysis::AnalysisResult;
use hareparse::code_gen::GRAMMAR_FILE_PLACEHOLDER;
use hareparse::code_gen_python::{
    grammar_line_marker, lexer_main_py, lexer_py, main_py, normalize_user_code, parser_py,
};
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

/// 按 C++ main.cpp + generatePythonProject 的方式构造入参并组装产物。
struct PythonCase {
    config: GrammarConfig,
    lex_spec: LexSpec,
    analysis: AnalysisResult,
    source: String,
}

impl PythonCase {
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
        PythonCase {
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

    /// 复刻 generatePythonProject：parser.py + main.py（含 %epilogue 收尾与
    /// 占位符落地）。%copy / mermaid / RESULT.md 不在本阶段范围。
    fn assemble(&self, mode: &str, lookahead_k: i32) -> (String, String) {
        let request = self.request(mode, lookahead_k);
        let mut parser_text = parser_py(&request, mode, &self.analysis).expect("parser.py 生成失败");
        // buildMainBody：0 段用内建 demo；1 段用用户内容（Python 没有 #line，
        // 正文前贴一行注释标出来自 .gram 的哪一行）
        let mut main_body = String::new();
        if self.config.main_blocks.len() == 1 {
            let marker_line = self.config.main_block_lines[0] + 1;
            main_body = format!(
                "{}{}",
                grammar_line_marker(marker_line),
                self.config.main_blocks[0]
            );
        }
        let main_text = main_py(&request, mode, &main_body);
        if self.config.has_epilogue {
            let epilogue = normalize_user_code(&self.config.epilogue);
            if !epilogue.is_empty() {
                if !parser_text.ends_with('\n') {
                    parser_text.push('\n');
                }
                parser_text.push_str("\n# ---------- %epilogue（用户正文）----------\n\n");
                if self.config.epilogue_line != 0 {
                    parser_text
                        .push_str(&grammar_line_marker(self.config.epilogue_line + 1));
                }
                parser_text.push_str(&epilogue);
            }
        }
        let parser_text = parser_text.replace(GRAMMAR_FILE_PLACEHOLDER, &self.source);
        let main_text = main_text.replace(GRAMMAR_FILE_PLACEHOLDER, &self.source);
        (parser_text, main_text)
    }

    /// 复刻 generateLexPythonProject：词法模式的 parser.py + main.py。
    fn assemble_lex(&self) -> (String, String) {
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
        let mut parser_text = lexer_py(&request, &terminals).expect("parser.py 生成失败");
        let mut main_body = String::new();
        if self.config.main_blocks.len() == 1 {
            let marker_line = self.config.main_block_lines[0] + 1;
            main_body = format!(
                "{}{}",
                grammar_line_marker(marker_line),
                self.config.main_blocks[0]
            );
        }
        let main_text = lexer_main_py(&request, &main_body);
        if self.config.has_epilogue {
            let epilogue = normalize_user_code(&self.config.epilogue);
            if !epilogue.is_empty() {
                if !parser_text.ends_with('\n') {
                    parser_text.push('\n');
                }
                parser_text.push_str("\n# ---------- %epilogue（用户正文）----------\n\n");
                if self.config.epilogue_line != 0 {
                    parser_text
                        .push_str(&grammar_line_marker(self.config.epilogue_line + 1));
                }
                parser_text.push_str(&epilogue);
            }
        }
        let parser_text = parser_text.replace(GRAMMAR_FILE_PLACEHOLDER, &self.source);
        let main_text = main_text.replace(GRAMMAR_FILE_PLACEHOLDER, &self.source);
        (parser_text, main_text)
    }
}

/// 十二种配置：parser.py / main.py 与 C++ CLI 产物逐字一致。
#[test]
fn python_products_match_cpp() {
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
        let case = PythonCase::new(text, source, mode, lookahead_k);
        let (parser_text, main_text) = if mode == "lex" {
            case.assemble_lex()
        } else {
            case.assemble(mode, lookahead_k)
        };
        assert_eq!(
            parser_text,
            fixture(&format!("py_{}_parser.py.txt", name)),
            "py {} parser.py 不一致",
            name
        );
        assert_eq!(
            main_text,
            fixture(&format!("py_{}_main.py.txt", name)),
            "py {} main.py 不一致",
            name
        );
    }
}

/// Python 产物拒绝 %value_type / %union / %namespace。
#[test]
fn python_rejects_c_value_model() {
    for (text, expected) in [
        (
            "%mode slr\n%value_type int\n%token NUM \"123\"\n%start s\ns := NUM { $$ = $1; } ;\n",
            "Python 产物不支持 %value_type：Python 的语义值是任意对象（词法器直接给出 str / int / float），不需要声明类型",
        ),
        (
            "%mode slr\n%tree\n%union { int ival; }\n%token NUM \"123\"\n%start s\ns := NUM ;\n",
            "Python 产物不支持 %union / %token <成员>：Python 的语义值是任意对象，没有联合体成员这一层",
        ),
        (
            "%mode slr\n%namespace Demo\n%token NUM \"123\"\n%start s\ns := NUM { $$ = $1; } ;\n",
            "Python 产物不支持 %namespace / --namespace：Python 没有命名空间，改解析器类名请用 %class / --class",
        ),
    ] {
        let case = PythonCase::new(text, "g_reject.gram", "slr", 1);
        let request = case.request("slr", 1);
        let error = parser_py(&request, "slr", &case.analysis).expect_err("应当拒绝");
        assert_eq!(error.message, expected);
    }
}

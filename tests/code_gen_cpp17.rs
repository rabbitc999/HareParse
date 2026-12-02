//! C++17 后端端到端对拍测试。
//!
//! 期望文本 = C++ 版 CLI（`--lang cpp17`）对同一份文法实际生成的
//! parser.hpp / parser.cpp / main.cpp（词法模式是 lexer.hpp / lexer.cpp /
//! main.cpp）。fixtures 原样保存 C++ 产物，逐字对拍。
//!
//! 本测试只覆盖 `code_gen_cpp17` 这一段：文法里不写 `%union` / `%code` /
//! `%epilogue` / `%main`，所以没有 `#line` 正文注入与 `%epilogue` 追加——
//! 那属于 `project.cpp` 的组装层（`generateCpp17Project`）。产物里由**语义
//! 动作**产生的那几条 `#line` 仍然照常回填（[`resolve_line_directives`]），
//! 与 C++ CLI 一致。

use hareparse::analysis::AnalysisResult;
use hareparse::code_gen::{resolve_line_directives, GRAMMAR_FILE_PLACEHOLDER, LINE_BACK_PLACEHOLDER};
use hareparse::code_gen_cpp17::{
    hpp_name, lexer_cpp, lexer_hpp, lexer_hpp_name, lexer_main_cpp, lexer_source_name, main_cpp,
    main_source_name, parser_cpp, parser_hpp, parser_source_name,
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
%namespace app
%value_type long
%token NUM \"123\"
%token ID \"x\"
%token regex NAME \"[A-Za-z_][A-Za-z0-9_]*\"
%identifier \"[A-Za-z_][A-Za-z0-9_]*\"
%trivia \"//[^\\n]*\"
%space \" \\t\"
%sync NUM
%start s
s := a { $$ = $1; } ;
a := a NUM { $$ = $1 + $2; }
  | ID { $$ = $1; } ;
";

const G_LL: &str = "\
%mode ll1
%tree
%token NUM \"123\"
%start s
s := a { $$ = $1; } ;
a := NUM a { $$ = $1 + $2; }
  | { $$ = 0; } ;
";

const G_DD: &str = "\
%mode dd
%tree
%token NUM \"123\"
%start s
s := a { $$ = $1; } ;
a := NUM a { $$ = $1 + $2; }
  | { $$ = 0; } ;
";

const G_GLR: &str = "\
%mode glr
%tree
%token ID \"a\"
%token OP \"+\"
%start s
s := e { $$ = $1; } ;
e := e OP e { $$ = $1 + $3; }
  | ID { $$ = $1; } ;
";

const G_EXPECT: &str = "\
%mode ielr
%expect 1
%token ID \"a\"
%token OP \"+\"
%start s
s := e { $$ = $1; } ;
e := e OP e { $$ = $1 + $3; }
  | ID { $$ = $1; } ;
";

const G_NARROW: &str = "\
%mode dd
%tree
%token NUM \"123\"
%start s
s := a { $$ = $1; } ;
a := NUM a { $$ = $1 + $2; }
  | { $$ = 0; } ;
";

const G_LEX: &str = "\
%mode lex
%token NUM \"123\"
%token regex NAME \"[A-Za-z_][A-Za-z0-9_]*\"
%trivia \"//[^\\n]*\"
%start s
s := NUM ;
";

const G_DFA: &str = "\
%mode slr
%cpp_lexer dfa
%token NUM \"1\"
%token regex NAME \"[A-Za-z_][A-Za-z0-9_]*\"
%identifier \"[A-Za-z][A-Za-z0-9]*\"
%commit line \"//[A-Za-z ]*\"
%start s
s := a { $$ = $1; } ;
a := a NUM { $$ = $1 + $2; }
  | NAME { $$ = 0; } ;
";

const G_UNION: &str = "\
%mode slr
%union {
    long ival;
    double dval;
}
%token <ival> NUM \"123\"
%type <ival> a s
%destructor <ival> { (void)($$); }
%start s
s := a { $$ = $1; } ;
a := NUM { $$ = $1; } ;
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

/// 按 C++ main.cpp + generateCpp17Project 的方式构造入参并组装产物。
struct CppCase {
    config: GrammarConfig,
    lex_spec: LexSpec,
    analysis: AnalysisResult,
    source: String,
}

impl CppCase {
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
        CppCase {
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
        request.lang = "cpp17".to_string();
        request.example_input = config.example_input.clone();
        request.source_name = self.source.clone();
        request.teach = config.teach;
        request.mermaid = config.mermaid;
        request.uses_error = config.uses_error;
        request.sync_tokens = Some(&config.sync_tokens);
        request.lex_spec = Some(&self.lex_spec);
        request.user_code = config.user_code.clone();
        request.cpp_namespace = config.cpp_namespace.clone();
        request.cpp_lexer = config.cpp_lexer.clone();
        request.snake_case = config.snake_case;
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

    /// buildMainBody：0 段用内建 demo；1 段用用户正文（本测试的文法都没写
    /// `%main`，所以这里恒为空串，走内建 demo）。
    fn main_body(&self) -> String {
        if self.config.main_blocks.len() == 1 {
            self.config.main_blocks[0].clone()
        } else {
            String::new()
        }
    }
    /// `%union` 正文前后的 `#line`（与 project.cpp 的 unionBodyWithLines 同构）。
    fn union_body_with_lines(&self, request: &ProjectRequest<'_>) -> String {
        let union_body = self.config.union_body.as_str();
        let lines = match &request.lines {
            Some(lines) => lines,
            None => return union_body.to_string(),
        };
        if union_body.is_empty() || lines.union_line == 0 {
            return union_body.to_string();
        }
        let mut text = String::new();
        text.push('\n');
        text.push_str(&format!(
            "#line {} \"{}\"\n",
            lines.union_line, GRAMMAR_FILE_PLACEHOLDER
        ));
        text.push_str(union_body);
        if !union_body.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&format!(
            "#line {} \"{}\"\n",
            LINE_BACK_PLACEHOLDER,
            hareparse::code_gen_cpp17::user_header_name(request)
        ));
        text
    }
}

/// 十三种配置：parser.hpp / parser.cpp / main.cpp（词法模式换成
/// lexer.hpp / lexer.cpp / main.cpp）与 C++ CLI 产物逐字一致。
#[test]
fn cpp17_products_match_cpp() {
    // (用例名, 模式, lookaheadK, 文法, 文法文件名)
    let cases: [(&str, &str, i32, &str, &str); 14] = [
        ("rich", "slr", 1, G_RICH, "g_cpp_rich.gram"),
        ("ll", "ll1", 1, G_LL, "g_cpp_ll.gram"),
        ("dd", "dd", 1, G_DD, "g_cpp_dd.gram"),
        ("glr", "glr", 1, G_GLR, "g_cpp_glr.gram"),
        ("lalr", "lalr", 1, G_EXPECT, "g_cpp_expect.gram"),
        ("lr1", "lr1", 1, G_GLR, "g_cpp_glr.gram"),
        ("lr0", "lr0", 1, G_GLR, "g_cpp_glr.gram"),
        ("ielr", "ielr", 1, G_EXPECT, "g_cpp_expect.gram"),
        ("earley", "earley", 1, G_NARROW, "g_cpp_narrow.gram"),
        ("cyk", "cyk", 1, G_NARROW, "g_cpp_narrow.gram"),
        ("llk", "llk", 2, G_LL, "g_cpp_ll.gram"),
        ("lex", "lex", 1, G_LEX, "g_cpp_lex.gram"),
        ("dfa", "slr", 1, G_DFA, "g_cpp_dfa.gram"),
        ("union", "slr", 1, G_UNION, "g_cpp_union.gram"),
    ];
    for (name, mode, lookahead_k, text, source) in cases {
        let case = CppCase::new(text, source, mode, lookahead_k);
        let request = case.request(mode, lookahead_k);
        let main_body = case.main_body();
        if mode == "lex" {
            let mut terminals: Vec<String> = Vec::new();
            let append = |token: &str, terminals: &mut Vec<String>| {
                if !terminals.iter().any(|existing| existing == token) {
                    terminals.push(token.to_string());
                }
            };
            for token in DEFAULT_TOKEN_NAMES {
                append(token, &mut terminals);
            }
            for token in &case.config.tokens {
                append(token, &mut terminals);
            }
            append("END", &mut terminals);
            let hpp = lexer_hpp(&request, &terminals, "").expect("lexer.hpp 生成失败");
            let source_text = lexer_cpp(&request, &terminals, "").expect("lexer.cpp 生成失败");
            let main_text = lexer_main_cpp(&request, &main_body);
            let hpp = resolve_line_directives(&hpp, &case.source, &lexer_hpp_name(&request));
            let source_text =
                resolve_line_directives(&source_text, &case.source, &lexer_source_name(&request));
            let main_text =
                resolve_line_directives(&main_text, &case.source, &main_source_name(&request));
            assert_eq!(
                hpp,
                fixture(&format!("cpp17_{}_lexer.hpp.txt", name)),
                "cpp17 {} lexer.hpp 不一致",
                name
            );
            assert_eq!(
                source_text,
                fixture(&format!("cpp17_{}_lexer.cpp.txt", name)),
                "cpp17 {} lexer.cpp 不一致",
                name
            );
            assert_eq!(
                main_text,
                fixture(&format!("cpp17_{}_main.cpp.txt", name)),
                "cpp17 {} main.cpp 不一致",
                name
            );
            continue;
        }
        let union_body = case.union_body_with_lines(&request);
        let hpp =
            parser_hpp(&request, mode, &case.analysis, &union_body).expect("parser.hpp 生成失败");
        let source_text = parser_cpp(&request, mode, &case.analysis).expect("parser.cpp 生成失败");
        let main_text = main_cpp(&request, mode, &main_body);
        let hpp = resolve_line_directives(&hpp, &case.source, &hpp_name(&request));
        let source_text =
            resolve_line_directives(&source_text, &case.source, &parser_source_name(&request));
        let main_text =
            resolve_line_directives(&main_text, &case.source, &main_source_name(&request));
        // 产物文件名带 %namespace 前缀（rich 是 app_parser.hpp 等）
        let files = [
            (hpp_name(&request), hpp),
            (parser_source_name(&request), source_text),
            (main_source_name(&request), main_text),
        ];
        for (file_name, text) in files {
            let fixture_name = format!("cpp17_{}_{}.txt", name, file_name);
            assert_eq!(text, fixture(&fixture_name), "cpp17 {} {} 不一致", name, file_name);
        }
    }
}

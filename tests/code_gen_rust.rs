//! Rust 后端端到端对拍测试。
//!
//! 期望文本 = C++ 版 CLI（`--lang rust`）对同一份文法实际生成的
//! `Cargo.toml` / `src/parser.rs` / `src/token.rs` / `src/main.rs`（fixtures
//! 原样保存；窄产物不走 collapse 空行压缩管线，逐字对拍）。本测试同时复刻
//! `project.cpp` 的 generateRustProject / generateLexRustProject 组装层：
//! `%main` 的行号注释包装、`%epilogue` 追加与「@@SE_GRAMMAR_FILE@@」占位符
//! 落地，并按 `parserRs` / `lexerRs` 的实际路径回写 `rust_dfa_active` 后再
//! 取 `cargoToml`。

use hareparse::analysis::AnalysisResult;
use hareparse::code_gen::GRAMMAR_FILE_PLACEHOLDER;
use hareparse::code_gen_rust::{
    cargo_toml, lexer_main_rs, lexer_rs, main_rs, parser_rs, token_rs, with_line_markers,
};
use hareparse::grammar_loader::GrammarLoader;
use hareparse::grammar_types::{DEFAULT_TOKEN_NAMES, GrammarConfig, LexSpec};
use hareparse::project::{LineInfo, ProjectRequest};

/// 把实际生成结果与夹具内容比较。
///
/// # 参数
/// - `name`：&str 类型的输入。
/// - `actual`：&str 类型的输入。
fn check_fixture(name: &str, actual: &str) {
    let path = format!("{}/tests/fixtures/{}", env!("CARGO_MANIFEST_DIR"), name);
    if std::env::var("HAREPARSE_UPDATE_FIXTURES").is_ok() {
        std::fs::write(&path, actual).unwrap_or_else(|error| panic!("写入 fixture {} 失败：{}", name, error));
        return;
    }
    let expected = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("读取 fixture {} 失败：{}", name, error));
    assert_eq!(actual, expected, "rs {} 不一致", name);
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

/// 带 `%package` / `%import` / `%class_body` / `%lexer dfa` 的用例：
/// 覆盖 crate 名、`use` 行、类内正文与生成期 DFA 表四条支路。
const G_RS_DFA: &str = "\
%mode slr
%package RsDfaDemo
%import std.collections
%lexer dfa
%token NUM \"1\"
%token regex NAME \"[A-Za-z_][A-Za-z0-9_]*\"
%start s
s := a { $$ = $1; } ;
a := a NUM { $$ = $1 + $2; }
  | NAME { $$ = 0; } ;
%class_body
/// 附加方法示例。
pub fn extra(&self) -> i64 { 1 }
%endbody
%epilogue
/// 结尾示例。
pub fn epilogue_helper() {}
%main
fn main() {
    println!(\"hello\");
}
";

/// 从文法配置中提取词法规格。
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

/// 按 C++ main.cpp + generateRustProject 的方式构造入参并组装产物。
struct RsCase {
    config: GrammarConfig,
    lex_spec: LexSpec,
    analysis: AnalysisResult,
    source: String,
}

impl RsCase {
    /// 构造一个新实例。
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
        RsCase {
            config,
            lex_spec,
            analysis,
            source: source.to_string(),
        }
    }

    /// 构造代码生成请求。
    ///
    /// # 参数
    /// - `mode`：&str 类型的输入。
    /// - `lookahead_k`：i32 类型的输入。
    ///
    /// # 返回
    /// 返回 `ProjectRequest<'_>` 类型的结果。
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
        request.lexer = config.lexer.clone();
        request.package_name = config.package_name.clone();
        request.imports = Some(&config.imports);
        if config.has_class_body {
            request.class_body = Some(config.class_body.as_str());
            request.class_body_line = config.class_body_line;
        }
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
    /// 正文，非空且行号非 0 时包一层行号注释。
    fn main_body(&self) -> String {
        let mut body = if self.config.main_blocks.len() == 1 {
            self.config.main_blocks[0].clone()
        } else {
            String::new()
        };
        let marker_line = self.config.main_block_lines.first().copied().unwrap_or(0);
        if !body.is_empty() && marker_line != 0 {
            body = with_line_markers(&body, marker_line + 1, "", "main.rs");
        }
        body
    }

    /// %epilogue 追加（原样贴 + 行号注释包装）。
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
                "parser.rs",
            );
            parser_text.push_str(&wrapped);
        }
    }

    /// 填充代码模板中的占位符。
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

    /// 复刻 generateRustProject：Cargo.toml + src/parser.rs / token.rs /
    /// main.rs。%copy / mermaid / RESULT.md 不在本阶段范围。
    fn assemble(&self, mode: &str, lookahead_k: i32) -> (String, String, String, String) {
        let mut request = self.request(mode, lookahead_k);
        let mut parser_text = parser_rs(&mut request, mode, &self.analysis).expect("parser.rs 生成失败");
        let mut token_text = token_rs(&request, &self.analysis.terminals);
        let main_body = self.main_body();
        let mut main_text = main_rs(&request, mode, &main_body);
        self.append_epilogue(&mut parser_text);
        self.land_placeholders(&mut parser_text, &mut token_text, &mut main_text);
        // C++ 的顺序：先 parserRs（回写 rustDfaActive），再 cargoToml
        let cargo_text = cargo_toml(&request);
        (parser_text, token_text, main_text, cargo_text)
    }

    /// 复刻 generateLexRustProject：词法模式的四个产物。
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
        let mut request = self.request("lex", 1);
        let mut parser_text = lexer_rs(&mut request, &terminals).expect("词法 parser.rs 生成失败");
        let mut token_text = token_rs(&request, &terminals);
        let main_body = self.main_body();
        let mut main_text = lexer_main_rs(&request, &main_body);
        self.append_epilogue(&mut parser_text);
        self.land_placeholders(&mut parser_text, &mut token_text, &mut main_text);
        let cargo_text = cargo_toml(&request);
        (parser_text, token_text, main_text, cargo_text)
    }
}

/// 十三种配置：Cargo.toml / parser.rs / token.rs / main.rs 与 C++ CLI 产物
/// 逐字一致。
#[test]
fn rust_products_match_cpp() {
    // (用例名, 模式, lookaheadK, 文法, 文法文件名)
    let cases: [(&str, &str, i32, &str, &str); 13] = [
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
        ("dfa", "slr", 1, G_RS_DFA, "g_rs_dfa.gram"),
    ];
    for (name, mode, lookahead_k, text, source) in cases {
        let case = RsCase::new(text, source, mode, lookahead_k);
        let (parser_text, token_text, main_text, cargo_text) = if mode == "lex" {
            case.assemble_lex()
        } else {
            case.assemble(mode, lookahead_k)
        };
        check_fixture(&format!("rs_{}_parser.rs.txt", name), &parser_text);
        check_fixture(&format!("rs_{}_token.rs.txt", name), &token_text);
        check_fixture(&format!("rs_{}_main.rs.txt", name), &main_text);
        check_fixture(&format!("rs_{}_Cargo.toml.txt", name), &cargo_text);
    }
}

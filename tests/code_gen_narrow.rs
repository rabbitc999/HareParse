//! 窄后端（java / js / lepus）端到端对拍测试。
//!
//! 期望文本 = C++ 版对同一份文法实际生成的产物（tmp_diff/cpp_*）原样存进
//! fixtures（这些目标语言的产物没有 CRLF 与 #line，无需归一）。Rust 侧
//! `collapse_blank_lines` 对拍（与 C++ 写盘管线一致）。

use hareparse::analysis::AnalysisResult;
use hareparse::code_gen_java::generate_java_project;
use hareparse::code_gen_js::generate_js_project;
use hareparse::code_gen_lepus::generate_lepus_project;
use hareparse::grammar_loader::GrammarLoader;
use hareparse::grammar_types::{GrammarConfig, LexSpec};
use hareparse::project::ProjectRequest;

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{}", env!("CARGO_MANIFEST_DIR"), name);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("读取 fixture {} 失败：{}", name, error))
}

/// C++ 的 `Project::generateParserProject` 会给每个语言的 RESULT.md 统一追加
/// 「正则兼容性与执行引擎」附录（regex_compatibility.cpp，随 #28 移植）。
/// 本阶段对拍 RESULT.md 正文，双方都掐掉该附录。
fn strip_compat(text: &str) -> String {
    match text.find("\n## 正则兼容性与执行引擎") {
        Some(index) => text[..index].to_string(),
        None => text.to_string(),
    }
}

const G_NARROW: &str = "\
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

const G_LEPUS_LL: &str = "\
%mode ll1
%token NUM \"123\"
%start s
s := a { $$ = $1; } ;
a := NUM a { $$ = $1 + $2; }
  | { $$ = 0; } ;
";

const G_LEPUS_GLR: &str = "\
%mode glr
%token ID \"a\"
%token OP \"+\"
%start s
s := e { $$ = $1; } ;
e := e OP e { $$ = $1; }
  | ID { $$ = $1; } ;
";

const G_LEPUS_LEX: &str = "\
%mode lex
%token NUM \"123\"
%token regex NAME \"[A-Za-z_][A-Za-z0-9_]*\"
%trivia \"//[^\\n]*\"
%start s
s := NUM ;
";

const G_LEPUS_DD: &str = "\
%mode dd
%token NUM \"123\"
%start s
s := a { $$ = $1; } ;
a := NUM a { $$ = $1 + $2; }
  | { $$ = 0; } ;
";

const G_UNION_TREE: &str = "\
%mode dd
%token NUM \"123\"
%tree
%union { int ival; }
%start s
s := NUM ;
";

const G_SYNC_TREE: &str = "\
%mode dd
%token NUM \"123\"
%tree
%sync NUM
%start s
s := a ;
a := NUM ;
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

/// 按 C++ main.cpp 组装 ProjectRequest 的方式构造入参（缺省字段对齐）。
fn make_request<'a>(
    config: &'a GrammarConfig,
    lex_spec: &'a LexSpec,
    analysis: &'a AnalysisResult,
    mode: &str,
    source_name: &str,
) -> ProjectRequest<'a> {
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
    request.cpp_lexer = config.cpp_lexer.clone();
    request.rust_lexer = config.rust_lexer.clone();
    request.source_name = source_name.to_string();
    request.teach = config.teach;
    request.mermaid = config.mermaid;
    request.uses_error = config.uses_error;
    request.sync_tokens = Some(&config.sync_tokens);
    request.lex_spec = Some(lex_spec);
    request.user_code = config.user_code.clone();
    request.value_type = config.value_type.as_deref();
    if config.has_union {
        request.union_body = Some(config.union_body.as_str());
        request.union_members = Some(&config.union_members);
        request.symbol_value_member = Some(&config.symbol_value_member);
    }
    request.analysis = Some(analysis);
    request.copies = Some(&config.copies);
    request
}

fn analyze(config: &GrammarConfig, mode: &str, lookahead_k: i32) -> AnalysisResult {
    hareparse::analysis::analyze(
        &config.grammar,
        &config.tokens,
        mode,
        Some(&config.priority),
        config.teach,
        lookahead_k,
    )
    .expect("分析失败")
}

/// java 三种模式：Parser.java 与 RESULT.md 与 C++ 产物逐字一致。
#[test]
fn java_products_match_cpp() {
    for mode in ["dd", "earley", "cyk"] {
        let config = GrammarLoader::load_grammar_text(G_NARROW).expect("文法加载失败");
        let analysis = analyze(&config, mode, 1);
        let lex_spec = lex_spec_of(&config);
        let request = make_request(&config, &lex_spec, &analysis, mode, "g_narrow.gram");
        let project = generate_java_project(&request, &analysis)
            .unwrap_or_else(|error| panic!("java {} 生成失败：{}", mode, error));
        assert_eq!(
            project["Parser.java"],
            fixture(&format!("java_{}_parser.java.txt", mode)),
            "java {} Parser.java 不一致",
            mode
        );
        assert_eq!(
            strip_compat(&project["RESULT.md"]),
            strip_compat(&fixture(&format!("java_{}_result.md.txt", mode))),
            "java {} RESULT.md 不一致",
            mode
        );
    }
}

/// js 三种模式：parser.ts / package.json / RESULT.md 与 C++ 产物逐字一致。
#[test]
fn js_products_match_cpp() {
    for mode in ["dd", "earley", "cyk"] {
        let config = GrammarLoader::load_grammar_text(G_NARROW).expect("文法加载失败");
        let analysis = analyze(&config, mode, 1);
        let lex_spec = lex_spec_of(&config);
        let request = make_request(&config, &lex_spec, &analysis, mode, "g_narrow.gram");
        let project = generate_js_project(&request, &analysis)
            .unwrap_or_else(|error| panic!("js {} 生成失败：{}", mode, error));
        assert_eq!(
            project["parser.ts"],
            fixture(&format!("js_{}_parser.ts.txt", mode)),
            "js {} parser.ts 不一致",
            mode
        );
        assert_eq!(
            project["package.json"],
            fixture(&format!("js_{}_package.json.txt", mode)),
            "js {} package.json 不一致",
            mode
        );
        assert_eq!(
            strip_compat(&project["RESULT.md"]),
            strip_compat(&fixture(&format!("js_{}_result.md.txt", mode))),
            "js {} RESULT.md 不一致",
            mode
        );
    }
}

/// lepus 九种配置：parser.lep 与 RESULT.md 与 C++ 产物逐字一致。
#[test]
fn lepus_products_match_cpp() {
    // (用例名, 模式, lookaheadK, 文法)
    let cases: [(&str, &str, i32, &str); 9] = [
        ("ll", "ll1", 1, G_LEPUS_LL),
        ("slr", "slr", 1, G_LEPUS_LL),
        ("dd", "dd", 1, G_LEPUS_DD),
        ("earley", "earley", 1, G_NARROW),
        ("cyk", "cyk", 1, G_NARROW),
        ("glr", "glr", 1, G_LEPUS_GLR),
        ("lex", "lex", 1, G_LEPUS_LEX),
        ("llk", "llk", 2, G_LEPUS_LL),
        ("lrk", "lrk", 2, G_LEPUS_DD),
    ];
    for (name, mode, lookahead_k, text) in cases {
        let config = GrammarLoader::load_grammar_text(text)
            .unwrap_or_else(|error| panic!("{} 文法加载失败：{}", name, error));
        let analysis = analyze(&config, mode, lookahead_k);
        let lex_spec = lex_spec_of(&config);
        let source_name = format!("g_{}.gram", name);
        let mut request =
            make_request(&config, &lex_spec, &analysis, mode, &source_name);
        request.lookahead_k = lookahead_k;
        let project = generate_lepus_project(&request, &analysis)
            .unwrap_or_else(|error| panic!("lepus {} 生成失败：{}", name, error));
        assert_eq!(
            project["parser.lep"],
            fixture(&format!("lepus_{}_parser.lep.txt", name)),
            "lepus {} parser.lep 不一致",
            name
        );
        assert_eq!(
            strip_compat(&project["RESULT.md"]),
            strip_compat(&fixture(&format!("lepus_{}_result.md.txt", name))),
            "lepus {} RESULT.md 不一致",
            name
        );
    }
}

/// java 拒绝非窄模式。
#[test]
fn java_rejects_non_narrow_mode() {
    let config = GrammarLoader::load_grammar_text(G_NARROW).expect("文法加载失败");
    let analysis = analyze(&config, "ll1", 1);
    let lex_spec = lex_spec_of(&config);
    let request = make_request(&config, &lex_spec, &analysis, "ll1", "g_narrow.gram");
    let error = generate_java_project(&request, &analysis).expect_err("应当拒绝");
    assert_eq!(
        error.message,
        "--lang java 当前只支持 --mode dd / earley / cyk，实际模式是 ll1"
    );
}

/// java 拒绝语义动作。
#[test]
fn java_rejects_actions() {
    let text = "\
%mode dd
%token NUM \"123\"
%start s
s := NUM { $$ = $1; } ;
";
    let config = GrammarLoader::load_grammar_text(text).expect("文法加载失败");
    let analysis = analyze(&config, "dd", 1);
    let lex_spec = lex_spec_of(&config);
    let request = make_request(&config, &lex_spec, &analysis, "dd", "g_action.gram");
    let error = generate_java_project(&request, &analysis).expect_err("应当拒绝");
    assert_eq!(
        error.message,
        "--lang java 的 DD / Earley / CYK 后端暂不支持语义动作；请删除产生式动作或改用已有完整后端"
    );
}

/// java 拒绝 %union。
#[test]
fn java_rejects_union() {
    let config = GrammarLoader::load_grammar_text(G_UNION_TREE).expect("文法加载失败");
    let analysis = analyze(&config, "dd", 1);
    let lex_spec = lex_spec_of(&config);
    let request = make_request(&config, &lex_spec, &analysis, "dd", "g_union.gram");
    let error = generate_java_project(&request, &analysis).expect_err("应当拒绝");
    assert_eq!(
        error.message,
        "--lang java 暂不支持 %value_type / %union / %token <成员>"
    );
}

/// js 拒绝 %sync。
#[test]
fn js_rejects_sync() {
    let config = GrammarLoader::load_grammar_text(G_SYNC_TREE).expect("文法加载失败");
    let analysis = analyze(&config, "dd", 1);
    let lex_spec = lex_spec_of(&config);
    let request = make_request(&config, &lex_spec, &analysis, "dd", "g_sync.gram");
    let error = generate_js_project(&request, &analysis).expect_err("应当拒绝");
    assert_eq!(
        error.message,
        "--lang js 的 DD / Earley / CYK 窄后端暂不支持 %sync"
    );
}

/// lepus 拒绝 %union。
#[test]
fn lepus_rejects_union() {
    let config = GrammarLoader::load_grammar_text(G_UNION_TREE).expect("文法加载失败");
    let analysis = analyze(&config, "dd", 1);
    let lex_spec = lex_spec_of(&config);
    let request = make_request(&config, &lex_spec, &analysis, "dd", "g_union.gram");
    let error = generate_lepus_project(&request, &analysis).expect_err("应当拒绝");
    assert_eq!(
        error.message,
        "Lepus 后端暂不支持 %union、成员标注、%destructor、error、%sync、%class_body、%package、%import 或 %copy"
    );
}

/// lepus 拒绝不消耗 Token 的归约环。
#[test]
fn lepus_rejects_zero_width_cycle() {
    let text = "\
%mode glr
%start s
s := a { $$ = 0; } ;
a := a { $$ = $1; } ;
";
    let config = GrammarLoader::load_grammar_text(text).expect("文法加载失败");
    let analysis = analyze(&config, "glr", 1);
    let lex_spec = lex_spec_of(&config);
    let request = make_request(&config, &lex_spec, &analysis, "glr", "g_cycle.gram");
    let error = generate_lepus_project(&request, &analysis).expect_err("应当拒绝");
    assert_eq!(
        error.message,
        "Lepus 多路径结果重建不支持不消耗 Token 的归约环"
    );
}

/// lepus 动作引用的边界检查（$n 范围与 $ 引用形式）。
#[test]
fn lepus_action_translation_bounds() {
    // $n 超出右部范围：右部长度 1 却引用 $2。
    let text = "\
%mode ll1
%token NUM \"123\"
%start s
s := NUM { $$ = $2; } ;
";
    let config = GrammarLoader::load_grammar_text(text).expect("文法加载失败");
    let analysis = analyze(&config, "ll1", 1);
    let lex_spec = lex_spec_of(&config);
    let request = make_request(&config, &lex_spec, &analysis, "ll1", "g_bound.gram");
    let error = generate_lepus_project(&request, &analysis).expect_err("应当拒绝");
    assert_eq!(error.message, "Lepus 动作的 $n 超出产生式右部范围");

    // 非法 $ 引用（$abc）。
    let text2 = "\
%mode ll1
%token NUM \"123\"
%start s
s := NUM { $$ = $abc; } ;
";
    let config2 = GrammarLoader::load_grammar_text(text2).expect("文法加载失败");
    let analysis2 = analyze(&config2, "ll1", 1);
    let lex_spec2 = lex_spec_of(&config2);
    let request2 = make_request(&config2, &lex_spec2, &analysis2, "ll1", "g_bad.gram");
    let error2 = generate_lepus_project(&request2, &analysis2).expect_err("应当拒绝");
    assert_eq!(error2.message, "Lepus 动作只支持 $$ 与 $n 值引用");
}

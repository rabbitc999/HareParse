//! 工程组装层（`project.cpp` 尾部）的端到端对拍测试。
//!
//! 每个用例 = 一份 `tests/gram/<case>.gram` + 一份 `tests/fixtures/pj_<case>/`
//! 目录树（C++ 版 CLI 对同一份文法实际写到磁盘的全部产物，含
//! `.hareparse-manifest`）。Rust 侧走同一条「组装 → 写盘」链路，然后整棵树
//! 逐字节对拍：文件名集合相同、每个文件内容相同。
//!
//! 这里刻意连 `writeParserProject` 一起测——产物清单的登记、过期产物与空
//! 子目录的清理都只有落到磁盘上才看得出来。

use hareparse::analysis::AnalysisResult;
use hareparse::analysis_mode::is_lex_mode;
use hareparse::grammar_loader::GrammarLoader;
use hareparse::grammar_types::LexSpec;
use hareparse::project::{
    clear_parser_project, generate_parser_project, is_build_file_name, write_parser_project,
    LineInfo, ProjectRequest,
};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// 生成一个不会被其他测试复用的临时目录。
fn temp_dir(tag: &str) -> PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.as_nanos())
        .unwrap_or(0);
    let path = std::env::temp_dir().join(format!(
        "hareparse-project-{tag}-{}-{stamp}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&path);
    path
}

/// 用例文法的绝对路径：`tests/gram/<case>.gram`。
fn grammar_path(case: &str) -> String {
    format!("{}/tests/gram/{case}.gram", env!("CARGO_MANIFEST_DIR"))
}

/// 用例文法在命令行上会出现的相对路径（RESULT.md 里印的就是它）。
fn grammar_display(case: &str) -> String {
    format!("tests/gram/{case}.gram")
}

/// 期望产物目录：`tests/fixtures/pj_<case>/`。
fn fixture_dir(case: &str) -> PathBuf {
    PathBuf::from(format!("{}/tests/fixtures/pj_{case}", env!("CARGO_MANIFEST_DIR")))
}

/// 递归读一棵目录树，键是 `/` 分隔的相对路径。
fn read_tree(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut stack: Vec<PathBuf> = vec![root.to_path_buf()];
    while let Some(directory) = stack.pop() {
        let Ok(entries) = fs::read_dir(&directory) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let relative = path
                .strip_prefix(root)
                .map(|tail| tail.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            let bytes = fs::read(&path)
                .unwrap_or_else(|error| panic!("读取 {} 失败：{}", path.display(), error));
            out.insert(relative, bytes);
        }
    }
    out
}

/// 按命令行入口的规则把一份文法接成组装入参，并生成内存工程。
///
/// 返回（产物映射，是否导出构建工程文件）。
fn generate_case(case: &str) -> (BTreeMap<String, String>, bool) {
    generate_from(&grammar_path(case), &grammar_display(case))
}

/// 同上，但文法文件与「印进文档的路径」分开给。
fn generate_from(grammar_file: &str, display: &str) -> (BTreeMap<String, String>, bool) {
    let config = GrammarLoader::load_grammar_file(grammar_file).expect("文法加载失败");
    let mode = config.mode.clone();
    let lang = config.lang.clone();
    let lex_spec = LexSpec {
        regex: config.regex_defs.clone(),
        identifier: config.identifier_pattern.clone(),
        commits: config.commits.clone(),
        token_lex_order: config.token_lex_order.clone(),
        token_aliases: config.token_aliases.clone(),
        post_lex: config.post_lex.clone(),
        post_tokens: config.post_tokens.clone(),
    };
    // LR(k) / LALR(k) 的 k：只有这几个模式用得上，其余一律 k = 1
    let lookahead_mode = matches!(mode.as_str(), "lrk" | "lalrk" | "slrk" | "llk" | "ll0");
    let mut lookahead_k = 1;
    if lookahead_mode {
        lookahead_k = if config.lookahead_declared { config.lookahead } else { 2 };
    }
    if mode == "ll0" {
        lookahead_k = 0;
    }
    let analysis: Option<AnalysisResult> = if is_lex_mode(&mode) {
        None
    } else {
        Some(
            hareparse::analysis::analyze(
                &config.grammar,
                &config.tokens,
                &mode,
                Some(&config.priority),
                config.teach,
                lookahead_k,
            )
            .expect("分析失败"),
        )
    };
    let grammar_text = fs::read_to_string(grammar_file).expect("读取文法原文失败");
    // 分析报告文本（--lang gram 会把它钉进产物文档）
    let mut report = String::new();
    if let Some(analysis) = analysis.as_ref() {
        report = match mode.as_str() {
            "dd" => hareparse::analysis::format_dd_report(analysis),
            "glr" | "earley" | "cyk" => hareparse::analysis::format_glr_report(analysis),
            "ielr" => hareparse::analysis::format_ielr_report(analysis),
            "lalr" => hareparse::analysis::format_lalr_report(analysis),
            "lr0" => hareparse::analysis::format_lr0_report(analysis),
            "lr1" => hareparse::analysis::format_lr1_report(analysis),
            "lrk" => hareparse::analysis::format_lrk_report(analysis),
            "lalrk" => hareparse::analysis::format_lalrk_report(analysis),
            "slrk" => hareparse::analysis::format_slrk_report(analysis),
            "slr" => hareparse::analysis::format_slr_report(analysis),
            "llk" | "ll0" => hareparse::analysis::format_llk_report(analysis),
            _ => hareparse::analysis::format_grammar_report(analysis),
        };
    } else if lang == "gram" {
        report = "词法模式（%mode lex）：只做词法分析（Token 表 / 最长匹配），不生成解析器\n"
            .to_string();
    } else {
        report = "词法模式（%mode lex）：只导出词法器，不生成解析器\n".to_string();
    }
    if !is_lex_mode(&mode) && !config.sync_tokens.is_empty() {
        report.push_str("\n[同步 Token]\n%sync 恢复锚点（运行时按声明顺序查）:");
        for token in &config.sync_tokens {
            report.push(' ');
            report.push_str(token);
        }
        report.push('\n');
    }
    let lines = LineInfo {
        grammar_path: display.to_string(),
        union_line: config.union_line,
        epilogue_line: config.epilogue_line,
        user_block_lines: &config.user_block_lines,
        user_blocks: &config.user_blocks,
        main_lines: &config.main_block_lines,
    };
    let mut request = ProjectRequest::new(&config.grammar, &config.tokens);
    request.token_defs = Some(&config.token_defs);
    request.tree = config.tree;
    request.teach = config.teach;
    request.mermaid = config.mermaid;
    request.uses_error = config.uses_error;
    request.error_context = config.error_context;
    request.destructors = Some(&config.destructors);
    request.sync_tokens = Some(&config.sync_tokens);
    request.has_epilogue = config.has_epilogue;
    request.epilogue = Some(&config.epilogue);
    request.space_chars = if config.space_declared {
        Some(config.space_chars.as_str())
    } else {
        None
    };
    request.lines = Some(lines);
    request.main_blocks = Some(&config.main_blocks);
    request.main_block_lines = Some(&config.main_block_lines);
    request.max_stack_depth = config.max_stack_depth;
    request.max_errors = config.max_errors;
    request.error_recovery_tokens = config.error_recovery_tokens;
    request.mode = mode.clone();
    request.lookahead_k = lookahead_k;
    request.lang = lang;
    request.example_input = config.example_input.clone();
    request.cpp_namespace = config.cpp_namespace.clone();
    request.c_prefix = config.c_prefix.clone();
    request.cpp_lexer = config.cpp_lexer.clone();
    request.rust_lexer = config.rust_lexer.clone();
    request.snake_case = config.snake_case;
    request.python_class = config.python_class.clone();
    request.package_name = config.package_name.clone();
    request.imports = Some(&config.imports);
    request.class_body = Some(&config.class_body);
    request.class_body_line = config.class_body_line;
    request.source_name = display.to_string();
    request.report_text = report;
    request.priority = Some(&config.priority);
    request.lex_spec = Some(&lex_spec);
    request.user_code = config.user_code.clone();
    request.grammar_text = Some(&grammar_text);
    request.value_type = config.value_type.as_deref();
    if config.has_union {
        request.union_body = Some(&config.union_body);
        request.union_members = Some(&config.union_members);
        request.symbol_value_member = Some(&config.symbol_value_member);
    }
    request.analysis = analysis.as_ref();
    request.copies = Some(&config.copies);

    let mut project = BTreeMap::new();
    generate_parser_project(&mut request, &mut project).expect("工程组装失败");
    let build_files = config.build_files;
    if !build_files {
        // `--no-build-files` / `%build_files off`：只写目标语言源码与 RESULT.md
        project.retain(|name, _| !is_build_file_name(name));
    }
    (project, build_files)
}

/// 生成 → 写盘 → 与 fixture 目录树逐字节对拍。
fn check_case(case: &str) {
    let (project, build_files) = generate_case(case);
    let directory = temp_dir(case);
    let out_dir = directory.to_string_lossy().into_owned();
    let mut written: Vec<String> = Vec::new();
    write_parser_project(&out_dir, &project, &mut written, !build_files).expect("写盘失败");
    assert_eq!(written.len(), project.len(), "写出的文件数与产物数不一致");
    for name in project.keys() {
        // 写出的是绝对路径，分隔符可能是混合的，先归一成 `/` 再比结尾
        assert!(
            written
                .iter()
                .any(|path| path.replace('\\', "/").ends_with(name.as_str())),
            "产物 {name} 没有出现在写出列表里"
        );
    }
    let actual = read_tree(&directory);
    let expected = read_tree(&fixture_dir(case));
    let mut actual_names: Vec<&String> = actual.keys().collect();
    let mut expected_names: Vec<&String> = expected.keys().collect();
    actual_names.sort();
    expected_names.sort();
    assert_eq!(actual_names, expected_names, "用例 {case} 的文件集合不一致");
    for (name, bytes) in &expected {
        let got = actual.get(name).unwrap_or_else(|| panic!("缺少产物 {name}"));
        assert_eq!(
            String::from_utf8_lossy(got),
            String::from_utf8_lossy(bytes),
            "用例 {case} 的产物 {name} 与 C++ 版不一致"
        );
    }
    // 再写一次：内容没变的文件保留时间戳，清单也不该变
    let mut again: Vec<String> = Vec::new();
    write_parser_project(&out_dir, &project, &mut again, !build_files).expect("二次写盘失败");
    assert_eq!(again, written);
    assert_eq!(read_tree(&directory), actual);
    let _ = fs::remove_dir_all(&directory);
}

#[test]
fn c99_project_matches_cpp_product() {
    check_case("parse_c");
}

#[test]
fn c99_snake_case_project_matches_cpp_product() {
    check_case("parse_c_snake");
}

#[test]
fn c99_build_files_off_matches_cpp_product() {
    check_case("parse_c_buildoff");
}

#[test]
fn cpp17_project_matches_cpp_product() {
    check_case("parse_cpp17");
}

#[test]
fn cpp17_full_project_matches_cpp_product() {
    check_case("parse_cpp17_full");
}

#[test]
fn python_project_matches_cpp_product() {
    check_case("parse_python");
}

#[test]
fn rust_project_matches_cpp_product() {
    check_case("parse_rust");
}

#[test]
fn csharp_project_matches_cpp_product() {
    check_case("parse_csharp");
}

#[test]
fn go_project_matches_cpp_product() {
    check_case("parse_go");
}

#[test]
fn java_project_matches_cpp_product() {
    check_case("parse_java");
}

#[test]
fn gram_export_matches_cpp_product() {
    check_case("export_gram");
}

#[test]
fn c_lex_project_matches_cpp_product() {
    check_case("lex_c");
}

#[test]
fn rust_lex_project_matches_cpp_product() {
    check_case("lex_rust");
}

/// 清单里的「构建工程文件」判定只看 basename。
#[test]
fn build_file_names_cover_all_backends() {
    for name in [
        "Makefile",
        "sub/Makefile",
        "CMakeLists.txt",
        "Cargo.toml",
        "go.mod",
        "pom.xml",
        "build.gradle.kts",
        "package.json",
        "tsconfig.json",
        "App.csproj",
        "App.sln",
        "Parser.vcxproj",
        "Directory.props",
    ] {
        assert!(is_build_file_name(name), "{name} 应当算构建工程文件");
    }
    for name in ["parser.c", "RESULT.md", "main.py", "src/lib.rs", "app/main.go"] {
        assert!(!is_build_file_name(name), "{name} 不该算构建工程文件");
    }
}

/// 清理只删清单里登记过的产物，用户自己放的文件必须留下。
#[test]
fn clear_removes_only_managed_files() {
    let directory = temp_dir("clear");
    let out_dir = directory.to_string_lossy().into_owned();
    let mut project = BTreeMap::new();
    project.insert("parser.c".to_string(), "int main(void){return 0;}\n".to_string());
    project.insert("mermaid/graph.mmd".to_string(), "graph TD\n".to_string());
    let mut written = Vec::new();
    write_parser_project(&out_dir, &project, &mut written, false).expect("写盘失败");
    fs::write(directory.join("notes.txt"), "用户自己写的\n").expect("写用户文件失败");

    let removed = clear_parser_project(&out_dir).expect("清理失败");
    assert_eq!(removed, 2);
    assert!(!directory.join("parser.c").exists());
    assert!(!directory.join("mermaid").exists(), "空产物目录应当被删掉");
    assert!(!directory.join(".hareparse-manifest").exists());
    assert!(directory.join("notes.txt").exists(), "用户文件必须保留");
    // 没有清单时再清理一次也算成功
    assert_eq!(clear_parser_project(&out_dir).expect("再次清理失败"), 0);
    let _ = fs::remove_dir_all(&directory);
}

/// 过期产物会被清掉，`preserve_build_files` 时构建文件除外。
#[test]
fn stale_files_are_removed_unless_build_files_are_preserved() {
    let directory = temp_dir("stale");
    let out_dir = directory.to_string_lossy().into_owned();
    let mut first = BTreeMap::new();
    first.insert("parser.c".to_string(), "a\n".to_string());
    first.insert("Makefile".to_string(), "all:\n".to_string());
    first.insert("mermaid/graph.mmd".to_string(), "graph TD\n".to_string());
    let mut written = Vec::new();
    write_parser_project(&out_dir, &first, &mut written, false).expect("写盘失败");

    let mut second = BTreeMap::new();
    second.insert("parser.c".to_string(), "b\n".to_string());
    let mut written = Vec::new();
    write_parser_project(&out_dir, &second, &mut written, true).expect("二次写盘失败");
    assert!(!directory.join("mermaid").exists(), "过期产物应当被删掉");
    assert!(directory.join("Makefile").exists(), "构建文件不该被删掉");
    assert_eq!(
        fs::read_to_string(directory.join("parser.c")).expect("读取失败"),
        "b\n"
    );
    let manifest =
        fs::read_to_string(directory.join(".hareparse-manifest")).expect("读取清单失败");
    assert_eq!(manifest, "# HareParse generated files v1\nparser.c\n");
    let _ = fs::remove_dir_all(&directory);
}

/// 产物名的路径穿越与清单名占用都要拒绝。
#[test]
fn rejects_unsafe_product_names() {
    let directory = temp_dir("unsafe");
    let out_dir = directory.to_string_lossy().into_owned();
    for name in ["../escape.c", "/abs.c", ".hareparse-manifest"] {
        let mut project = BTreeMap::new();
        project.insert(name.to_string(), "x\n".to_string());
        let mut written = Vec::new();
        let error = write_parser_project(&out_dir, &project, &mut written, false)
            .expect_err("不安全的产物名应当被拒绝");
        assert!(
            error.message.contains("产物清单") || error.message.contains("内部清单名"),
            "错误说明不对：{}",
            error.message
        );
    }
    // 清单被手改成越界路径时，清理必须拒绝而不是删到目录外
    fs::create_dir_all(&directory).expect("建目录失败");
    fs::write(
        directory.join(".hareparse-manifest"),
        "# HareParse generated files v1\n../escape.c\n",
    )
    .expect("写清单失败");
    let error = clear_parser_project(&out_dir).expect_err("越界清单应当被拒绝");
    assert!(error.message.contains("不能越出输出目录"), "{}", error.message);
    let _ = fs::remove_dir_all(&directory);
}

/// `%copy` 的文件原样进产物，不参与空行压缩。
#[test]
fn copy_entries_are_written_verbatim() {
    let source = temp_dir("copy").with_extension("txt");
    fs::write(&source, "line1\n\n\nline2\n").expect("写源文件失败");
    let directory = temp_dir("copy-out");
    let out_dir = directory.to_string_lossy().into_owned();
    let (mut project, _) = generate_case("parse_c");
    let bytes = fs::read(&source).expect("读源文件失败");
    project.insert("extra.txt".to_string(), String::from_utf8(bytes).expect("非 UTF-8"));
    let mut written = Vec::new();
    write_parser_project(&out_dir, &project, &mut written, false).expect("写盘失败");
    assert_eq!(
        fs::read_to_string(directory.join("extra.txt")).expect("读取失败"),
        "line1\n\n\nline2\n"
    );
    let _ = fs::remove_dir_all(&directory);
    let _ = fs::remove_file(&source);
}

/// 文法里的 `%copy` 会把文件内容原样带进内存产物。
///
/// `%copy` 的相对路径按**文法文件所在目录**解析（与 C++ 版一致），所以源文件
/// 与文法放在同一个临时目录里；文法里的路径不能带反斜线。
#[test]
fn copy_directive_feeds_project() {
    let relative = format!("target/project-copy-{}", std::process::id());
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(&relative);
    let _ = fs::remove_dir_all(&workspace);
    fs::create_dir_all(&workspace).expect("建目录失败");
    fs::write(workspace.join("extra.txt"), "// 用户附录\n\n\n结尾\n").expect("写源文件失败");
    let grammar_file = workspace.join("copy.gram");
    let text = "%mode slr\n%lang c\n%token NUM \"123\"\n%start s\n\
                s := NUM { $$ = $1; } ;\n%copy file extra.txt\n";
    fs::write(&grammar_file, text).expect("写文法失败");
    let display = grammar_file.to_string_lossy().into_owned();
    let (project, _) = generate_from(&display, &display);
    // %copy 的内容不做空行压缩：连续空行原样保留
    assert_eq!(
        project.get("extra.txt").map(String::as_str),
        Some("// 用户附录\n\n\n结尾\n")
    );
    assert!(project.contains_key("parser.c"));
    let _ = fs::remove_dir_all(&workspace);
}

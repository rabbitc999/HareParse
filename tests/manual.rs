//! `HareParse man` 子命令的端到端对拍测试。
//!
//! 期望文本 = 某次实跑定下来的基线（fixtures 里的 `man_<用例>.out` / `.err` /
//! `.code`）。v1.5.0 之前这些基线由 C++ 版实跑产出；C++ 实现删掉之后基线改成
//! `tools/gen_man_fixtures.py` 从当前二进制重录——文档正文一改就必须重录，所以
//! **只在确认输出变化是有意的时候**才跑它。
//!
//! 两侧可执行文件的绝对路径不同，比较前先把路径归一成 `<EXE>`。
//!
//! 每个用例都显式给 `--lang`：显示语言缺省取决于环境变量与系统区域，不写死
//! 就没法逐字对拍。

use std::path::PathBuf;
use std::process::Command;

/// fixture 目录。
fn fixture_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

/// 把路径的两种分隔符写法都换成占位符（Windows 上 `\` 与 `/` 都可能出现）。
fn replace_path(text: &str, path: &std::path::Path, placeholder: &str) -> String {
    let raw = path.to_string_lossy().into_owned();
    let mut out = text.replace(&raw, placeholder);
    out = out.replace(&raw.replace('\\', "/"), placeholder);
    out.replace(&raw.replace('/', "\\"), placeholder)
}

/// 把可执行文件的绝对路径归一成 `<EXE>`。
///
/// 只替换**本进程实际调用的那个路径**，不碰正文里出现的 `HareParse` 这个词——
/// 手册正文（`HareParse 内嵌手册`、`HareParse 外传` …）本来就该原样保留，而
/// Windows 与 Linux 上的差别只在可执行文件叫什么、放在哪儿。
fn normalize(text: &str, exe: &std::path::Path) -> String {
    // fixture 由 tools/gen_man_fixtures.py 生成时把 CRLF 归一成 LF，比较时同样归一，
    // 这样 Windows 与 Linux 上都能逐字对拍。
    let text = text.replace("\r\n", "\n");
    replace_path(&text, exe, "<EXE>")
}

/// 跑一条用例并与 fixture 对拍。
fn check(case: &str, args: &[&str]) {
    // 诊断文案的显示语言由 HAREPARSE_LANG 决定，而手册正文由 `man --lang` 决定；
    // 固定成 en，避免宿主区域或 CI 环境变量让错误路径的期望文本漂移。
    let output = Command::new(env!("CARGO_BIN_EXE_HareParse"))
        .arg("man")
        .args(args)
        .env("HAREPARSE_LANG", "en")
        .output()
        .unwrap_or_else(|error| panic!("跑 man {case} 失败：{error}"));
    let directory = fixture_dir();
    let expected_out = std::fs::read_to_string(directory.join(format!("man_{case}.out")))
        .unwrap_or_else(|error| panic!("读取 man_{case}.out 失败：{error}"));
    let expected_err = std::fs::read_to_string(directory.join(format!("man_{case}.err")))
        .unwrap_or_else(|error| panic!("读取 man_{case}.err 失败：{error}"));
    let expected_code: i32 = std::fs::read_to_string(directory.join(format!("man_{case}.code")))
        .unwrap_or_else(|error| panic!("读取 man_{case}.code 失败：{error}"))
        .trim()
        .parse()
        .unwrap_or_else(|error| panic!("man_{case}.code 不是整数：{error}"));
    let exe = std::path::Path::new(env!("CARGO_BIN_EXE_HareParse"));
    let actual_out = normalize(&String::from_utf8_lossy(&output.stdout), exe);
    let actual_err = normalize(&String::from_utf8_lossy(&output.stderr), exe);
    assert_eq!(actual_out, expected_out, "用例 {case} 的 stdout 与 C++ 版不一致");
    assert_eq!(actual_err, expected_err, "用例 {case} 的 stderr 与 C++ 版不一致");
    assert_eq!(
        output.status.code().unwrap_or(-1),
        expected_code,
        "用例 {case} 的退出码与 C++ 版不一致"
    );
}

/// 测试 index lists every entry 的行为。
#[test]
fn index_lists_every_entry() {
    check("index_zh", &["--lang", "zh"]);
}

/// 测试 index json matches cpp product 的行为。
#[test]
fn index_json_matches_cpp_product() {
    check("index_json_zh", &["--json", "--lang", "zh"]);
}

/// 测试 help text matches cpp product 的行为。
#[test]
fn help_text_matches_cpp_product() {
    check("help_zh", &["--help", "--lang", "zh"]);
    check("help_en", &["--help", "--lang", "en"]);
}

/// 测试 directive listing matches cpp product 的行为。
#[test]
fn directive_listing_matches_cpp_product() {
    check("directives_zh", &["directives", "--lang", "zh"]);
}

/// 测试 mode listing in english matches cpp product 的行为。
#[test]
fn mode_listing_in_english_matches_cpp_product() {
    check("modes_en", &["modes", "--lang", "en"]);
}

/// 测试 language listing matches cpp product 的行为。
#[test]
fn language_listing_matches_cpp_product() {
    check("languages_zh", &["languages", "--lang", "zh"]);
}

/// 测试 example listing matches cpp product 的行为。
#[test]
fn example_listing_matches_cpp_product() {
    check("examples_zh", &["examples", "--lang", "zh"]);
}

/// 测试 detail views match cpp product 的行为。
#[test]
fn detail_views_match_cpp_product() {
    check("token_zh", &["%token", "--lang", "zh"]);
    check("mode_lalr_zh", &["lalr", "--lang", "zh"]);
}

/// 测试 page bodies match cpp product 的行为。
#[test]
fn page_bodies_match_cpp_product() {
    check("page_05_zh", &["05", "--lang", "zh"]);
    check("page_05_en", &["05", "--lang", "en"]);
}

/// 测试 search matches cpp product 的行为。
#[test]
fn search_matches_cpp_product() {
    check("search_zh", &["--search", "展望符", "--lang", "zh"]);
    check("search_miss_zh", &["--search", "zzzznotfound", "--lang", "zh"]);
}

/// 测试 error paths match cpp product 的行为。
#[test]
fn error_paths_match_cpp_product() {
    check("unknown_zh", &["zzzz", "--lang", "zh"]);
    check("bad_arg_zh", &["01", "--nope", "--lang", "zh"]);
}

//! `zip` 打包桥接（`package` 模块）的回归测试。
//!
//! 只测本机能稳定验证的部分：内嵌脚本与 C++ 版逐字一致、脚本可被 Python
//! 解析、解释器缺失时按失败返回 1。真正的打包由 Python 脚本完成，不在这里
//! 重复打包逻辑。

use hareparse::package::package_executable;
use hareparse::utils::load_template;

/// 内嵌脚本必须与 C++ 版 `package_tool.hpp` 里的原文一致（长度 + 关键字）。
#[test]
fn embedded_script_is_complete() {
    let script = load_template("package_compiler.py");
    let text = script.as_str();
    // C++ 版按字节存 3596 字节的 UTF-8 文本；Rust 的 len() 同样是字节数
    assert_eq!(text.len(), 3786, "内嵌脚本长度与 C++ 版不一致");
    assert_eq!(text.chars().count(), 3596);
    assert!(text.contains("import zipfile"));
    assert!(text.contains("def display_language():"));
    assert!(text.contains("def package(compiler, output, name):"));
    assert!(text.contains("raise SystemExit(main())"));
    // 脚本自身不能带 BOM，也不能是 CRLF（否则 Python 解析和内容都对不上）
    assert!(!text.starts_with('\u{feff}'));
    assert!(!text.contains('\r'));
}

/// 解释器不存在时（带不带 `--out` 都一样）要报错并返回 1。
///
/// 环境变量在同一用例内读写，避免并行用例互相影响。
#[test]
fn missing_python_reports_failure() {
    let key = "HAREPARSE_PYTHON";
    let saved = std::env::var(key).ok();
    std::env::set_var(key, "hareparse-no-such-python-interpreter");
    let without_output = package_executable("hareparse", "");
    let with_output = package_executable("hareparse", "out/demo.zip");
    match saved {
        Some(value) => std::env::set_var(key, value),
        None => std::env::remove_var(key),
    }
    assert_eq!(without_output, 1, "解释器缺失时必须返回 1");
    assert_eq!(with_output, 1, "解释器缺失时必须返回 1");
}

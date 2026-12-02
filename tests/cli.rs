//! `HareParse` 命令行的端到端对拍测试。
//!
//! 用例表与期望文本都由 `tools/gen_cli_fixtures.py` 跑 C++ 版生成：
//! `tests/fixtures/cli_<用例>.{out,err,code}` 是 C++ 版的 stdout / stderr /
//! 退出码，`tests/support/cli_cases.rs` 是用例表。这里把同一串参数交给 Rust
//! 版，比较前先把两侧的绝对路径归一成 `<EXE>` / `<OUT>`。
//!
//! 之所以逐字比 stdout：这份 CLI 的输出就是给人看的诊断，措辞、空行、换行
//! 位置都是接口的一部分。

#[path = "support/cli_cases.rs"]
mod cli_cases;

use std::path::{Path, PathBuf};
use std::process::Command;

/// fixture 目录。
fn fixture_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

/// 仓库根目录（命令行里的文法路径都相对它写）。
fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// 建一个本次运行专用的临时目录。
fn make_temp_dir(name: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU32, Ordering};
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "hareparse_cli_{}_{}_{}",
        std::process::id(),
        serial,
        name
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("临时目录创建失败");
    dir
}

/// 把路径的两种分隔符写法都换成占位符。
fn replace_path(text: &str, path: &Path, placeholder: &str) -> String {
    let raw = path.to_string_lossy().into_owned();
    let mut out = text.replace(&raw, placeholder);
    let forward = raw.replace('\\', "/");
    out = out.replace(&forward, placeholder);
    let backward = raw.replace('/', "\\");
    out.replace(&backward, placeholder)
}

/// 把可执行文件绝对路径归一成 `<EXE>`（fixture 侧也是这么处理的）。
fn normalize(text: &str, exe: &Path, out_dir: &Path) -> String {
    let mut out = replace_path(text, out_dir, "<OUT>");
    out = replace_path(&out, exe, "<EXE>");
    // 兜底：任何以 HareParse(.exe) 结尾的路径
    let mut lines = String::with_capacity(out.len());
    for line in out.split_inclusive('\n') {
        let at = match (line.find("HareParse.exe"), line.find("HareParse")) {
            (Some(index), _) => Some((index, "HareParse.exe".len())),
            (None, Some(index)) => Some((index, "HareParse".len())),
            (None, None) => None,
        };
        let Some((index, length)) = at else {
            lines.push_str(line);
            continue;
        };
        let head = &line[..index];
        let cut = head.rfind([' ', '"']).map(|spot| spot + 1).unwrap_or(0);
        lines.push_str(&line[..cut]);
        lines.push_str("<EXE>");
        lines.push_str(&line[index + length..]);
    }
    // 耗时是环境相关的，fixture 里也已归一
    strip_milliseconds(&lines)
}

/// 把 `12 ms` 这类耗时换成 `<MS>`（fixture 侧同样处理）。
fn strip_milliseconds(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let bytes = text.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index].is_ascii_digit() {
            let start = index;
            while index < bytes.len() && bytes[index].is_ascii_digit() {
                index += 1;
            }
            if text[index..].starts_with(" ms") {
                out.push_str("<MS>");
                index += 3;
                continue;
            }
            out.push_str(&text[start..index]);
            continue;
        }
        let ch = text[index..].chars().next().unwrap_or(' ');
        out.push(ch);
        index += ch.len_utf8();
    }
    out
}

/// 读一份 fixture 文本（统一成 LF 再比）。
fn read_fixture(name: &str) -> String {
    let path = fixture_dir().join(name);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("读取 {} 失败：{error}", path.to_string_lossy()))
        .replace("\r\n", "\n")
}

/// 跑一条用例，返回（stdout, stderr, 退出码）。
fn run_case(case: &cli_cases::Case, out_dir: &Path) -> (String, String, i32) {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_HareParse"));
    let mut command = Command::new(&exe);
    let out_text = out_dir.to_string_lossy().into_owned();
    let mut progress = false;
    for item in case.args {
        if *item == "--progress" {
            // 进度协议是环境变量开关，不是命令行选项
            progress = true;
            continue;
        }
        command.arg(item.replace("@OUT@", &out_text));
    }
    if progress {
        command.env("HAREPARSE_PROGRESS", "1");
    }
    command.env("HAREPARSE_LANG", case.lang);
    command.current_dir(repo_root());
    let done = command
        .output()
        .unwrap_or_else(|error| panic!("跑用例 {} 失败：{error}", case.name));
    let code = done.status.code().unwrap_or(-1);
    (
        normalize(&String::from_utf8_lossy(&done.stdout), &exe, out_dir),
        normalize(&String::from_utf8_lossy(&done.stderr), &exe, out_dir),
        code,
    )
}

#[test]
fn 命令行行为与_cpp_版逐字一致() {
    let mut failures: Vec<String> = Vec::new();
    for case in cli_cases::CASES {
        let out_dir = make_temp_dir(case.name);
        let (actual_out, actual_err, actual_code) = run_case(case, &out_dir);
        let expected_out = read_fixture(&format!("cli_{}.out", case.name));
        let expected_err = read_fixture(&format!("cli_{}.err", case.name));
        let expected_code: i32 = read_fixture(&format!("cli_{}.code", case.name))
            .trim()
            .parse()
            .unwrap_or_else(|error| panic!("cli_{}.code 不是整数：{error}", case.name));
        if actual_code != expected_code {
            failures.push(format!(
                "{}：退出码 {} != {}",
                case.name, actual_code, expected_code
            ));
        }
        if actual_out != expected_out {
            failures.push(format!(
                "{}：stdout 不同\n--- 期望 ---\n{}\n--- 实际 ---\n{}",
                case.name, expected_out, actual_out
            ));
        }
        if actual_err != expected_err {
            failures.push(format!(
                "{}：stderr 不同\n--- 期望 ---\n{}\n--- 实际 ---\n{}",
                case.name, expected_err, actual_err
            ));
        }
        let _ = std::fs::remove_dir_all(&out_dir);
    }
    assert!(
        failures.is_empty(),
        "与 C++ 版不一致（{} 条）：\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn 生成产物落在输出目录里() {
    let out_dir = make_temp_dir("product_tree");
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_HareParse"));
    let done = Command::new(&exe)
        .args([
            "tests/gram/parse_c.gram",
            "--out-dir",
            &out_dir.to_string_lossy(),
            "--lang",
            "c",
        ])
        .current_dir(repo_root())
        .env("HAREPARSE_LANG", "zh")
        .output()
        .expect("跑生成失败");
    assert!(done.status.success(), "生成失败：{done:?}");
    // 与 tests/project.rs 用的 C++ 产物树对齐：同一份文法、同一套模板
    let expected = fixture_dir().join("pj_parse_c");
    for name in ["RESULT.md", "parser.c", "parser.h", ".hareparse-manifest"] {
        let want = std::fs::read_to_string(expected.join(name))
            .unwrap_or_else(|error| panic!("读取 {name} 期望内容失败：{error}"));
        let got = std::fs::read_to_string(out_dir.join(name))
            .unwrap_or_else(|error| panic!("读取 {name} 产物失败：{error}"));
        assert_eq!(got, want, "{name} 内容与 C++ 版不一致");
    }
    let _ = std::fs::remove_dir_all(&out_dir);
}

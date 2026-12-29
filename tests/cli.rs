//! `HareParse` 命令行的端到端对拍测试。
//!
//! 用例表与期望文本都由 `tools/gen_cli_fixtures.py` 生成：
//! `tests/fixtures/cli_<用例>.{out,err,code}` 是基线的 stdout / stderr /
//! 退出码，`tests/support/cli_cases.rs` 是用例表。这里把同一串参数交给生成器，
//! 比较前先把两侧的绝对路径归一成 `<EXE>` / `<OUT>`，并把 `<OUT>` 之后的分隔符
//! 收敛成 `/`，这样一份基线在 Windows 与 Linux 上通用。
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

/// 把 `<OUT>` 后面紧跟的分隔符统一成 `/`。
///
/// 产物路径是生成器自己拼的，同一份代码在 Windows 上拼出 `\`、在 Linux 上拼出
/// `/`；而 `<OUT>` 只吃掉了目录那一段，末尾的分隔符留在原地。若不收敛，Windows
/// 上录的基线拿到 Linux 上必然对不上（`<OUT>\RESULT.md` vs `<OUT>/RESULT.md`）。
fn canonical_separator(text: &str) -> String {
    const PLACEHOLDER: &str = "<OUT>";
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(index) = rest.find(PLACEHOLDER) {
        let (head, tail) = rest.split_at(index + PLACEHOLDER.len());
        out.push_str(head);
        if tail.starts_with(['\\', '/']) {
            out.push('/');
            rest = &tail[1..];
        } else {
            rest = tail;
        }
    }
    out.push_str(rest);
    out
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
    strip_milliseconds(&canonical_separator(&lines))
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
///
/// 顺手把 `<OUT>` 后面的分隔符也收敛一次：fixture 里存的是 `/`，万一有人拿
/// 别的平台重录成 `\`，这里两侧仍然等价。
fn read_fixture(name: &str) -> String {
    let path = fixture_dir().join(name);
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("读取 {} 失败：{error}", path.to_string_lossy()))
        .replace("\r\n", "\n");
    canonical_separator(&text)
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

/// 测试 命令行行为与 cpp 版逐字一致 的场景。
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

/// 测试 占位符后的分隔符按斜杠归一 的场景。
#[test]
fn 占位符后的分隔符按斜杠归一() {
    let windows = "解析完成，解析详情参考 <OUT>\\RESULT.md\n";
    let linux = "解析完成，解析详情参考 <OUT>/RESULT.md\n";
    assert_eq!(canonical_separator(windows), canonical_separator(linux));
    assert_eq!(canonical_separator(windows), linux);
    // 占位符以外的反斜杠是内容的一部分，不能动
    assert_eq!(
        canonical_separator("路径 a\\b 与 <OUT> 占位符"),
        "路径 a\\b 与 <OUT> 占位符"
    );
    // 走一遍完整归一：Linux 形态的临时目录 + 正斜杠输出，要落成基线里的样子
    let actual = normalize(
        "解析完成，解析详情参考 /tmp/hareparse_cli_1_gen_c_zh/out/RESULT.md\n",
        Path::new("/opt/hareparse/HareParse"),
        Path::new("/tmp/hareparse_cli_1_gen_c_zh/out"),
    );
    assert_eq!(actual, "解析完成，解析详情参考 <OUT>/RESULT.md\n");
}

/// 测试 生成产物落在输出目录里 的场景。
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

/// 验证 `--no-report` 只跳过 RESULT.md，不影响其他产物与报告导出。
#[test]
fn no_report_跳过_result_md() {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_HareParse"));
    let grammar = "tests/gram/parse_c.gram";

    // 默认行为不变：RESULT.md 仍生成
    let default_dir = make_temp_dir("no_report_default");
    let done = Command::new(&exe)
        .args([
            grammar,
            "--out-dir",
            &default_dir.to_string_lossy(),
            "--lang",
            "c",
        ])
        .current_dir(repo_root())
        .env("HAREPARSE_LANG", "zh")
        .output()
        .expect("跑生成失败");
    assert!(done.status.success(), "默认生成失败：{done:?}");
    assert!(default_dir.join("RESULT.md").is_file(), "默认应生成 RESULT.md");
    assert!(default_dir.join("parser.c").is_file(), "默认应生成 parser.c");
    let _ = std::fs::remove_dir_all(&default_dir);

    // --no-report：跳过 RESULT.md，其余产物与产物清单正常
    let skip_dir = make_temp_dir("no_report_skip");
    let done = Command::new(&exe)
        .args([
            grammar,
            "--out-dir",
            &skip_dir.to_string_lossy(),
            "--lang",
            "c",
            "--no-report",
        ])
        .current_dir(repo_root())
        .env("HAREPARSE_LANG", "zh")
        .output()
        .expect("跑生成失败");
    assert!(done.status.success(), "--no-report 生成失败：{done:?}");
    assert!(
        !skip_dir.join("RESULT.md").exists(),
        "--no-report 不应生成 RESULT.md"
    );
    assert!(skip_dir.join("parser.c").is_file(), "其他产物应照常生成");
    let manifest = std::fs::read_to_string(skip_dir.join(".hareparse-manifest")).unwrap_or_default();
    assert!(
        !manifest.lines().any(|line| line == "RESULT.md"),
        "产物清单不应登记 RESULT.md"
    );
    let _ = std::fs::remove_dir_all(&skip_dir);

    // --no-report 与 --report FILE 共存：独立报告仍照常导出
    let report_dir = make_temp_dir("no_report_with_file");
    let report_file = report_dir.join("report.txt");
    let done = Command::new(&exe)
        .args([
            grammar,
            "--out-dir",
            &report_dir.to_string_lossy(),
            "--lang",
            "c",
            "--no-report",
            "--report",
            &report_file.to_string_lossy(),
        ])
        .current_dir(repo_root())
        .env("HAREPARSE_LANG", "zh")
        .output()
        .expect("跑生成失败");
    assert!(done.status.success(), "单独导出报告失败：{done:?}");
    assert!(
        !report_dir.join("RESULT.md").exists(),
        "--no-report 不应生成 RESULT.md"
    );
    assert!(
        std::fs::read_to_string(&report_file)
            .map(|text| !text.is_empty())
            .unwrap_or(false),
        "--report FILE 应正常写出报告"
    );
    let _ = std::fs::remove_dir_all(&report_dir);

    // --lang report 档以 RESULT.md 为主产物，忽略 --no-report
    let report_target_dir = make_temp_dir("no_report_lang_report");
    let done = Command::new(&exe)
        .args([
            grammar,
            "--out-dir",
            &report_target_dir.to_string_lossy(),
            "--lang",
            "report",
            "--no-report",
        ])
        .current_dir(repo_root())
        .env("HAREPARSE_LANG", "zh")
        .output()
        .expect("跑生成失败");
    assert!(done.status.success(), "report 档生成失败：{done:?}");
    assert!(
        report_target_dir.join("RESULT.md").is_file(),
        "--lang report 档应保留 RESULT.md"
    );
    let _ = std::fs::remove_dir_all(&report_target_dir);
}

//! protocol-dsl 端到端校验程序（零外部依赖 Rust 实现）。
//!
//! 由 `make check` 用 `rustc --edition=2021 tests/check.rs` 编译并在工程根目录运行，
//! 覆盖多目标产物存在性、C99 / C++17 / Rust 编解码往返、非法协议诊断与原生 Rust
//! 编译器的生成结果。

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

/// 一条命令的标准输出与标准错误。
struct CmdResult {
    /// 标准输出。
    stdout: String,
    /// 标准错误。
    stderr: String,
}

/// 执行外部命令并核对退出码，返回捕获的输出。
fn run(args: &[String], expect: i32) -> Result<CmdResult, String> {
    let program = args
        .first()
        .ok_or_else(|| "空命令".to_string())?;
    let output = Command::new(program)
        .args(args.iter().skip(1))
        .output()
        .map_err(|error| format!("无法启动 {}: {}", program, error))?;
    let code = output.status.code().unwrap_or(-1);
    if code != expect {
        return Err(format!(
            "命令失败（期望 {}，实际 {}）：{}\nstdout:\n{}\nstderr:\n{}",
            expect,
            code,
            args.join(" "),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    Ok(CmdResult {
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}

/// 以字符串切片形式执行命令。
fn run_strs(args: &[&str], expect: i32) -> Result<CmdResult, String> {
    let owned: Vec<String> = args.iter().map(|value| (*value).to_string()).collect();
    run(&owned, expect)
}

/// 在 PATH 中查找可执行文件。
fn find_tool(name: &str) -> Option<PathBuf> {
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
        #[cfg(windows)]
        {
            let exe_candidate = dir.join(format!("{}.exe", name));
            if exe_candidate.is_file() {
                return Some(exe_candidate);
            }
        }
    }
    None
}

/// 把路径转成适合命令参数使用的字符串。
fn arg(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// 校验 telemetry 的全部多目标产物已经生成。
fn check_required() -> Result<(), String> {
    let required = [
        "telemetry_protocol.py",
        "telemetry_protocol.hpp",
        "telemetry_protocol.h",
        "telemetry_protocol.rs",
        "PROTOCOL.md",
        "protocol.mmd",
    ];
    let dir = Path::new("build/generated");
    for name in required {
        if !dir.join(name).is_file() {
            return Err(format!("缺少生成文件: {}", dir.join(name).display()));
        }
    }
    Ok(())
}

/// 生成 control.pdl 的全部目标产物。
fn check_control(cli: &str) -> Result<(), String> {
    run_strs(
        &[
            cli,
            "examples/control.pdl",
            "--out-dir",
            "build/control-generated",
            "--target",
            "all",
        ],
        0,
    )?;
    Ok(())
}

/// 编译并运行 C++17 编解码往返测试。
fn check_cpp(gpp: &Path) -> Result<(), String> {
    let compiler = arg(gpp);
    let exe = Path::new("build/cpp-roundtrip.exe");
    run_strs(
        &[
            &compiler,
            "-std=c++17",
            "-Wall",
            "-Wextra",
            "-Werror",
            "-I",
            "build/generated",
            "tests/cpp_roundtrip.cpp",
            "-o",
            &arg(exe),
        ],
        0,
    )?;
    let result = run_strs(&[&arg(exe)], 0)?;
    let expected = "010202a5040302010300102030efbe";
    if result.stdout.trim() != expected {
        return Err(format!(
            "C++17 编码结果不符：期望 {}，实际 {}",
            expected,
            result.stdout.trim()
        ));
    }
    let control_exe = Path::new("build/cpp-big-endian.exe");
    run_strs(
        &[
            &compiler,
            "-std=c++17",
            "-Wall",
            "-Wextra",
            "-Werror",
            "-I",
            "build/control-generated",
            "tests/cpp_big_endian.cpp",
            "-o",
            &arg(control_exe),
        ],
        0,
    )?;
    run_strs(&[&arg(control_exe)], 0)?;
    Ok(())
}

/// 编译并运行 C99 零堆分配编解码往返测试。
fn check_c(gcc: &Path) -> Result<(), String> {
    let compiler = arg(gcc);
    let exe = Path::new("build/c-roundtrip.exe");
    run_strs(
        &[
            &compiler,
            "-std=c99",
            "-Wall",
            "-Wextra",
            "-Werror",
            "-I",
            "build/generated",
            "tests/c_roundtrip.c",
            "-o",
            &arg(exe),
        ],
        0,
    )?;
    run_strs(&[&arg(exe)], 0)?;
    let control_exe = Path::new("build/c-big-endian.exe");
    run_strs(
        &[
            &compiler,
            "-std=c99",
            "-Wall",
            "-Wextra",
            "-Werror",
            "-I",
            "build/control-generated",
            "tests/c_big_endian.c",
            "-o",
            &arg(control_exe),
        ],
        0,
    )?;
    run_strs(&[&arg(control_exe)], 0)?;
    Ok(())
}

/// 编译并运行 Rust `no_std` 库与编解码往返测试。
fn check_rust(rustc: &Path) -> Result<(), String> {
    let compiler = arg(rustc);
    let library = Path::new("build/protocol_no_std.rlib");
    run_strs(
        &[
            &compiler,
            "--edition=2021",
            "--crate-type=lib",
            "tests/rust_no_std.rs",
            "-o",
            &arg(library),
        ],
        0,
    )?;
    let exe = Path::new("build/rust-roundtrip.exe");
    run_strs(
        &[
            &compiler,
            "--edition=2021",
            "tests/rust_roundtrip.rs",
            "-o",
            &arg(exe),
        ],
        0,
    )?;
    run_strs(&[&arg(exe)], 0)?;
    Ok(())
}

/// 校验主编译器对非法协议的定义诊断。
fn check_diagnostics(cli: &str) -> Result<(), String> {
    let bad = run_strs(
        &[
            cli,
            "examples/invalid-forward-length.pdl",
            "--out-dir",
            "build/invalid",
        ],
        1,
    )?;
    if !bad.stderr.contains("必须在字节数组之前声明") {
        return Err(format!("缺少前向长度诊断：{}", bad.stderr));
    }
    let reserved = run_strs(
        &[
            cli,
            "examples/invalid-reserved.pdl",
            "--out-dir",
            "build/invalid-reserved",
        ],
        1,
    )?;
    if !reserved.stderr.contains("与生成方法重名") {
        return Err(format!("缺少保留名诊断：{}", reserved.stderr));
    }
    Ok(())
}

/// 校验原生 Rust 编译器生成的 `no_std` 代码及其语义诊断。
fn check_native_rust(rustc: &Path, native: &str) -> Result<(), String> {
    run_strs(
        &[
            native,
            "examples/telemetry.pdl",
            "--out-dir",
            "build/native-rust-out",
        ],
        0,
    )?;
    run_strs(
        &[
            native,
            "examples/control.pdl",
            "--out-dir",
            "build/native-rust-control",
        ],
        0,
    )?;
    let compiler = arg(rustc);
    let library = Path::new("build/native-rust-no-std.rlib");
    run_strs(
        &[
            &compiler,
            "--edition=2021",
            "--crate-type=lib",
            "tests/rust_native_no_std.rs",
            "-o",
            &arg(library),
        ],
        0,
    )?;
    let exe = Path::new("build/native-rust-roundtrip.exe");
    run_strs(
        &[
            &compiler,
            "--edition=2021",
            "tests/rust_native_roundtrip.rs",
            "-o",
            &arg(exe),
        ],
        0,
    )?;
    run_strs(&[&arg(exe)], 0)?;
    let bad = run_strs(
        &[
            native,
            "examples/invalid-forward-length.pdl",
            "--out-dir",
            "build/native-rust-invalid",
        ],
        1,
    )?;
    if !bad.stderr.contains("earlier unsigned integer") {
        return Err(format!("原生编译器缺少前向长度诊断：{}", bad.stderr));
    }
    let reserved = run_strs(
        &[
            native,
            "examples/invalid-reserved.pdl",
            "--out-dir",
            "build/native-rust-reserved",
        ],
        1,
    )?;
    if !reserved.stderr.contains("reserved") {
        return Err(format!("原生编译器缺少保留名诊断：{}", reserved.stderr));
    }
    Ok(())
}

/// 运行全部校验项。
fn run_all() -> Result<(), String> {
    let exe_suffix = if cfg!(windows) { ".exe" } else { "" };
    let cli = arg(&Path::new("build").join(format!("protocol-dsl{}", exe_suffix)));
    let native = arg(&Path::new("build").join(format!("protocol-dsl-rust{}", exe_suffix)));

    check_required()?;
    check_control(&cli)?;
    println!("[ok] 全部多目标产物生成");

    if let Some(gpp) = find_tool("g++") {
        check_cpp(&gpp)?;
        println!("[ok] C++17 codec round-trip");
    } else {
        println!("[skip] C++17 round-trip: g++ not found");
    }
    if let Some(gcc) = find_tool("gcc") {
        check_c(&gcc)?;
        println!("[ok] C99 allocation-free codec round-trip");
    } else {
        println!("[skip] C99 round-trip: gcc not found");
    }
    if let Some(rustc) = find_tool("rustc") {
        check_rust(&rustc)?;
        println!("[ok] Rust no_std codec compile and round-trip");
    } else {
        println!("[skip] Rust round-trip: rustc not found");
    }
    check_diagnostics(&cli)?;
    println!("[ok] semantic diagnostic");
    if let Some(rustc) = find_tool("rustc") {
        check_native_rust(&rustc, &native)?;
        println!("[ok] native Rust generator and no_std generated codec");
    } else {
        println!("[skip] native Rust generator: rustc not found");
    }
    Ok(())
}

/// 程序入口：校验全部通过时打印汇总，否则打印首个失败原因并返回 1。
fn main() {
    match run_all() {
        Ok(()) => println!("all protocol-dsl checks passed"),
        Err(error) => {
            eprintln!("{}", error);
            std::process::exit(1);
        }
    }
}

//! 南京大学编译原理实验：用纯 Rust 复现实验报告中的六步证据流程。
//!
//! 依次生成严格 C-- 的 Rust 前端、编译并执行边界校验、显示 `valid_loop.quad`、
//! 运行 Rust 后端单测与自检、跑完整流水线，最后生成并模拟优化前后的 MIPS。
//! 生成物统一写入 `tmp/nju_lab/`，不覆盖报告或源码。

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// 证据工具的入口：任一步失败即打印原因并返回非零退出码。
fn main()
{
    match run_all()
    {
        Ok(()) => {}
        Err(message) =>
        {
            eprintln!("证据流程失败：{}", message);
            std::process::exit(1);
        }
    }
}

/// 执行完整六步流程。
///
/// # Errors
/// 任意一步的生成、编译、运行或文件读写失败时返回中文错误说明。
fn run_all() -> Result<(), String>
{
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let lab = manifest.join("../..");
    let root = manifest.join("../../../..");
    let tmp = root.join("tmp");
    let nju_tmp = tmp.join("nju_lab");
    let generated = nju_tmp.join("cminus-generated");
    let checks = nju_tmp.join("cminus-checks");
    let frontend = lab.join("source/frontend");
    let backend = lab.join("source/backend");

    for dir in [&tmp, &nju_tmp, &generated, &checks]
    {
        fs::create_dir_all(dir).map_err(|error| format!("无法创建 {}：{}", dir.display(), error))?;
    }

    println!("[1/6] 用 HareParse 生成严格 C-- 的 Rust LALR 前端");
    // 仓库根的 HareParse.exe 带低完整性标签，先复制到生成目录再调用。
    let engine_name = if cfg!(windows) { "HareParse.exe" } else { "HareParse" };
    let engine_src = root.join("build/bin").join(engine_name);
    let engine_dst = generated.join(engine_name);
    let _ = fs::remove_file(&engine_dst);
    fs::copy(&engine_src, &engine_dst)
        .map_err(|error| format!("无法复制生成器 {}：{}", engine_src.display(), error))?;
    run_command(
        engine_dst.to_str().unwrap_or("HareParse.exe"),
        &[
            "--grammar-file",
            frontend.join("cminus.gram").to_str().unwrap_or("cminus.gram"),
            "--out-dir",
            generated.to_str().unwrap_or("."),
            "--lang",
            "rust",
        ],
        &tmp,
    )?;

    println!("[2/6] 编译生成的 Rust 前端并执行 C-- 边界检查");
    let generated_manifest = generated.join("Cargo.toml");
    run_command(
        "cargo",
        &[
            "build",
            "--manifest-path",
            generated_manifest.to_str().unwrap_or("Cargo.toml"),
        ],
        &tmp,
    )?;
    let bin_name = if cfg!(windows) { "parser_demo.exe" } else { "parser_demo" };
    let compiler = generated.join("target/debug").join(bin_name);
    run_command(
        compiler.to_str().unwrap_or("parser_demo"),
        &[
            "check",
            "--samples",
            frontend.join("samples").to_str().unwrap_or("samples"),
            "--out-dir",
            checks.to_str().unwrap_or("cminus-checks"),
        ],
        &tmp,
    )?;

    println!("[3/6] 显示生成的 valid_loop.quad");
    let loop_quad = checks.join("valid_loop.quad");
    let loop_text = fs::read_to_string(&loop_quad)
        .map_err(|error| format!("无法读取 {}：{}", loop_quad.display(), error))?;
    print!("{}", loop_text);

    let backend_manifest = backend.join("Cargo.toml");
    let backend_manifest = backend_manifest.to_str().unwrap_or("Cargo.toml");

    println!("[4/6] 运行 Rust 后端单测与流水线自检");
    run_command("cargo", &["test", "--manifest-path", backend_manifest], &tmp)?;
    run_command("cargo", &["run", "--quiet", "--manifest-path", backend_manifest, "--", "check"], &tmp)?;

    println!("[5/6] 把 C-- 循环四元式送入完整流水线");
    run_command(
        "cargo",
        &[
            "run", "--quiet", "--manifest-path", backend_manifest, "--",
            "pipeline", loop_quad.to_str().unwrap_or("valid_loop.quad"),
        ],
        &tmp,
    )?;

    println!("[6/6] 生成并模拟优化前后的 MIPS");
    let optimize_quad = checks.join("valid_optimize.quad");
    let optimize_quad = optimize_quad.to_str().unwrap_or("valid_optimize.quad");
    run_command(
        "cargo",
        &[
            "run", "--quiet", "--manifest-path", backend_manifest, "--",
            "transfer", optimize_quad, "--asm", "--no-opt",
        ],
        &tmp,
    )?;
    run_command(
        "cargo",
        &[
            "run", "--quiet", "--manifest-path", backend_manifest, "--",
            "transfer", optimize_quad, "--asm",
        ],
        &tmp,
    )?;
    Ok(())
}

/// 运行一条外部命令，并把系统临时目录指向工作区 `tmp`。
///
/// # Errors
/// 命令无法启动或退出码非零时返回错误说明。
fn run_command(program: &str, args: &[&str], tmp: &Path) -> Result<(), String>
{
    let status = Command::new(program)
        .args(args)
        .env("TMP", tmp)
        .env("TEMP", tmp)
        .status()
        .map_err(|error| format!("无法启动 {}：{}", program, error))?;
    if status.success()
    {
        Ok(())
    }
    else
    {
        Err(format!("{} 执行失败（退出码 {}）", program, status.code().unwrap_or(-1)))
    }
}

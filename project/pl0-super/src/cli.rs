//! 命令行入口：源码 → 简化 → 目标机汇编 → 目标机执行。
//!
//! 对应原先 `main.cpp`。接收一个编译函数，于是手写 LL(1) 前端与生成器 CST 前端
//! 可以共用同一套选项解析、输出与错误呈现逻辑。

use std::io::Read;

use crate::ast::{CompileResult, SimplifyStats};
use crate::vm::run_asm;

/// 把输出按空白切成记号序列（用于 `--expect` 比对）。
fn split_tokens(text: &str) -> Vec<String> {
    text.split_whitespace().map(|s| s.to_string()).collect()
}

/// 执行命令行。
///
/// 支持 `--asm`（只打印汇编）、`--stats`（打印各趟简化计数）、
/// `--expect=记号 记号 ...`（跑完对照期望），以及一个源文件路径；
/// 不给路径时从标准输入读源码。
///
/// `compiler` 负责把源码编译成 `CompileResult`，失败时返回中文错误说明。
/// 返回进程退出码：0 成功，1 编译 / 运行 / 期望不符，2 用法或读文件错误。
pub fn run_cli<F>(compiler: F) -> i32
where
    F: Fn(&str) -> Result<CompileResult, String>,
{
    let args: Vec<String> = std::env::args().collect();
    let mut path = String::new();
    let mut expect = String::new();
    let mut show_asm = false;
    let mut show_stats = false;
    for arg in args.iter().skip(1) {
        if arg == "--asm" {
            show_asm = true;
        } else if arg == "--stats" {
            show_stats = true;
        } else if let Some(value) = arg.strip_prefix("--expect=") {
            expect = value.to_string();
        } else if arg.starts_with('-') {
            eprintln!("不认的选项：{}", arg);
            return 2;
        } else {
            path = arg.clone();
        }
    }
    let source = if path.is_empty() {
        let mut buffer = String::new();
        if let Err(err) = std::io::stdin().read_to_string(&mut buffer) {
            eprintln!("读标准输入失败：{}", err);
            return 2;
        }
        buffer
    } else {
        match std::fs::read_to_string(&path) {
            Ok(content) => content,
            Err(_) => {
                eprintln!("打不开文件：{}", path);
                return 2;
            }
        }
    };
    let result = match compiler(&source) {
        Ok(result) => result,
        Err(err) => {
            eprintln!("{}", err);
            return 1;
        }
    };
    print_stats(&result.stats, show_stats);
    if show_asm {
        print!("{}", result.code.asm_text);
        return 0;
    }
    let mut run = crate::ast::VmResult::default();
    if let Err(err) = run_asm(&result.code.asm_text, &mut run) {
        eprintln!("运行时错误：{}", err);
        return 1;
    }
    print!("{}", run.output);
    if !expect.is_empty() {
        let wanted = split_tokens(&expect);
        if wanted != run.tokens {
            eprintln!(
                "输出与期望不符：期望 {}，实际{}",
                expect,
                run.tokens
                    .iter()
                    .map(|token| format!(" {}", token))
                    .collect::<String>()
            );
            return 1;
        }
    }
    0
}

/// 打印四趟简化计数。
pub fn print_stats(stats: &SimplifyStats, enabled: bool) {
    if enabled {
        println!(
            "简化：折叠 {}，代数 {}，死分支 {}，窥孔 {}",
            stats.folded, stats.algebra, stats.dead_branch, stats.peephole
        );
    }
}

//! `t1t` 的最小命令行：只保留复现实验报告证据需要的 `pipeline` / `transfer` / `check`。

use std::env;
use std::fs;
use std::path::Path;
use std::process;

use t1t::core;
use t1t::pipeline::{self, PipelineOptions};

fn usage() {
    println!(
        "用法：t1t <子命令> [参数…]\n\n\
         子命令：\n\
           pipeline <file>      跑四元式 → 数据流 → SSA → 寄存器分配 → 语义对照\n\
           transfer  <file>     四元式 → MIPS → 模拟执行（--asm 打印汇编）\n\
           check [目录]         跑端到端流水线示例自检，默认 examples/\n\n\
         公共选项：--from=quads|triples|3addr、--target=mips|8086|arm、\n\
                   --input=1,2、--regs=N、--no-opt、--config=file.ini\n\
         `t1t --version` 打印版本。"
    );
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let code = match args.first().map(String::as_str) {
        None | Some("--help") | Some("-h") | Some("help") => {
            usage();
            0
        }
        Some("--version") | Some("-v") => {
            println!("t1t {}", t1t::VERSION);
            0
        }
        Some("pipeline") => run_pipeline(&args[1..]),
        Some("transfer") => run_transfer(&args[1..]),
        Some("check") => run_check(&args[1..]),
        Some(other) => {
            eprintln!("t1t: 不认识的子命令 {other}");
            usage();
            2
        }
    };
    if code != 0 {
        process::exit(code);
    }
}

fn split_commas(text: &str) -> Vec<String> {
    text.split(',')
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .collect()
}

fn run_pipeline(args: &[String]) -> i32 {
    let mut options = PipelineOptions::default();
    for arg in args {
        if arg == "--help" || arg == "-h" {
            usage();
            return 0;
        }
        if let Some(value) = arg.strip_prefix("--from=") {
            options.from = value.to_string();
        } else if let Some(value) = arg.strip_prefix("--target=") {
            options.target = value.to_string();
        } else if let Some(value) = arg.strip_prefix("--config=") {
            options.config_path = value.to_string();
        } else if let Some(value) = arg.strip_prefix("--data=") {
            options.data_path = value.to_string();
        } else if let Some(value) = arg.strip_prefix("--layout=") {
            options.layout_path = value.to_string();
        } else if let Some(value) = arg.strip_prefix("--input=") {
            options.input = split_commas(value);
        } else if let Some(value) = arg.strip_prefix("--regs=") {
            match value.parse::<usize>() {
                Ok(count) => options.registers = count,
                Err(_) => {
                    eprintln!("t1t pipeline: --regs 需要正整数");
                    return 2;
                }
            }
        } else if arg == "--no-opt" {
            options.no_opt = true;
        } else if arg.starts_with("--") {
            eprintln!("t1t pipeline: 不认识的选项 {arg}");
            return 2;
        } else {
            options.file = arg.clone();
        }
    }
    if options.file.is_empty() {
        eprintln!("t1t pipeline: 需要给一个输入文件（-h 看用法）");
        return 2;
    }

    let report = pipeline::run_pipeline(&options);
    if !report.ok {
        eprintln!("t1t pipeline: {}", report.error);
        return 1;
    }
    println!("=== ① transfer：读入与优化 ===");
    println!(
        "四元式 {} 条（基本块 {}）→ 优化后 {} 条（{} 轮）",
        report.quads_before, report.blocks, report.quads_after, report.rounds
    );
    println!("=== ② transfer：目标代码与模拟 ===");
    let simulated = if report.simulated.is_empty() {
        "（无）".to_string()
    } else {
        report.simulated.join(" ")
    };
    println!("模拟步数 {}，输出：{}", report.steps, simulated);
    println!("=== ③ 桥：四元式 → 三地址 ===");
    println!(
        "翻译 {} 条；跳过 {} 条；三地址指令 {} 条",
        report.mapped, report.skipped, report.instructions_lowered
    );
    println!("=== ④ dataflow：四种分析 ===");
    println!("活跃变量 / 到达定值 / 可用表达式 / 常量传播：两种求解器一致");
    println!("=== ⑤ ssa：φ / SCCP / GVN / φ 消除 ===");
    println!(
        "φ {} 条；SCCP 折叠 {} 条；GVN 消 {} 处；指令 {} → {}",
        report.phis,
        report.sccp_folded,
        report.gvn_folded,
        report.instructions_lowered,
        report.instructions_after_ssa
    );
    println!("SSA 语义对照：{}", if report.ssa_equivalent { "一致" } else { "不一致" });
    println!("=== ⑥ regalloc ===");
    println!("用色 {}，溢出 {}", report.colors_used, report.spilled);
    println!("=== ⑦ 跨模块语义对照 ===");
    if !report.executable {
        println!("有 {} 条四元式未翻译，跳过对照", report.skipped);
        return 0;
    }
    println!("transfer：{}", pipeline::join_numbers(&report.simulated_numbers));
    println!("三地址：{}", pipeline::join_numbers(&report.interpreted));
    println!("一致：{}", if report.consistent { "是" } else { "否" });
    if report.consistent {
        0
    } else {
        1
    }
}

fn run_transfer(args: &[String]) -> i32 {
    let mut file = String::new();
    let mut show_assembly = false;
    let mut no_opt = false;
    let mut input = Vec::new();
    for arg in args {
        if arg == "--asm" {
            show_assembly = true;
        } else if arg == "--no-opt" {
            no_opt = true;
        } else if let Some(value) = arg.strip_prefix("--input=") {
            input = split_commas(value);
        } else if arg.starts_with("--") {
            eprintln!("t1t transfer: 不认识的选项 {arg}");
            return 2;
        } else {
            file = arg.clone();
        }
    }
    if file.is_empty() {
        eprintln!("t1t transfer: 需要给一个 .quad 文件");
        return 2;
    }
    let text = match fs::read_to_string(&file) {
        Ok(text) => text,
        Err(error) => {
            eprintln!("t1t transfer: 无法读取 {file}：{error}");
            return 2;
        }
    };
    let outcome = (|| -> Result<(), String> {
        let program = core::read_quads(&text)?;
        core::validate(&program)?;
        let optimized = if no_opt { program.clone() } else { core::optimize(&program)? };
        let config = core::default_config(core::Target::Mips);
        let assembly = core::generate(&optimized, &config)?;
        println!("四元式：{} → {} 条", program.len(), optimized.len());
        if show_assembly {
            println!("{assembly}");
        }
        let execution = core::simulate(&assembly, &input, 1_000_000)?;
        println!("输出：{}", core::render_output(&execution));
        Ok(())
    })();
    match outcome {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("t1t transfer: {error}");
            1
        }
    }
}

fn run_check(args: &[String]) -> i32 {
    let directory = match args.first() {
        Some(path) => Path::new(path).to_path_buf(),
        None => Path::new(env!("CARGO_MANIFEST_DIR")).join("examples"),
    };
    let suite = match pipeline::run_suite(&directory) {
        Ok(suite) => suite,
        Err(error) => {
            eprintln!("t1t check: {error}");
            return 2;
        }
    };
    for case in &suite.cases {
        let label = if case.skipped {
            "[跳过]"
        } else if case.passed {
            "[通过]"
        } else {
            "[失败]"
        };
        println!(
            "{label} {} —— {}",
            case.path.file_name().map(|name| name.to_string_lossy()).unwrap_or_default(),
            if case.reason.is_empty() { &case.actual } else { &case.reason }
        );
    }
    println!(
        "共 {} 个示例：{} 通过，{} 失败，{} 跳过。",
        suite.total, suite.passed, suite.failed, suite.skipped
    );
    if suite.failed == 0 {
        0
    } else {
        1
    }
}

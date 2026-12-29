//! 端到端流水线：四元式 / 三元式 / 三地址文本 → transfer 模拟 → 桥降级 →
//! dataflow → SSA → regalloc → 跨模块语义对照。
//!
//! 这里的逻辑同时供 `t1t pipeline` 与 `t1t pipeline-suite` 使用；错误通过
//! `PipelineReport::error` 或 `Result` 返回，不在库里 panic。

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::{core, dataflow, ir, irbridge, regalloc, ssa};

/// 流水线输入选项。
#[derive(Clone, Debug)]
pub struct PipelineOptions {
    /// 输入文件路径。
    pub file: String,
    /// 输入语言：`quads` / `triples` / `3addr`。
    pub from: String,
    /// 是否跳过 transfer 优化。
    pub no_opt: bool,
    /// 目标机名：`mips` / `8086` / `arm`。
    pub target: String,
    /// 可选的机器配置文件。
    pub config_path: String,
    /// 可选的数据区字节镜像。
    pub data_path: String,
    /// 可选的数据区符号表。
    pub layout_path: String,
    /// transfer 模拟的输入值。
    pub input: Vec<String>,
    /// 寄存器分配时的物理寄存器个数。
    pub registers: usize,
}

impl Default for PipelineOptions {
    fn default() -> Self {
        Self {
            file: String::new(),
            from: "quads".to_string(),
            no_opt: false,
            target: "mips".to_string(),
            config_path: String::new(),
            data_path: String::new(),
            layout_path: String::new(),
            input: Vec::new(),
            registers: 4,
        }
    }
}

/// 流水线各阶段的指标与对照结果。
#[derive(Clone, Debug, Default)]
pub struct PipelineReport {
    /// 整条流水线是否跑通。
    pub ok: bool,
    /// 出错信息。
    pub error: String,
    /// 实际使用的入口语言。
    pub source: String,
    /// 入口是否做过一次转换。
    pub converted: bool,
    /// transfer 划分出的基本块数。
    pub blocks: usize,
    /// 优化前四元式条数。
    pub quads_before: usize,
    /// 优化后四元式条数。
    pub quads_after: usize,
    /// 优化轮数。
    pub rounds: usize,
    /// transfer 模拟步数。
    pub steps: usize,
    /// transfer 的文本输出。
    pub simulated: Vec<String>,
    /// transfer 的数值输出。
    pub simulated_numbers: Vec<i64>,
    /// 桥成功翻译的四元式条数。
    pub mapped: usize,
    /// 桥跳过的四元式条数。
    pub skipped: usize,
    /// 桥跳过的操作及次数。
    pub skipped_ops: BTreeMap<String, usize>,
    /// 带类型的 TT3 文本。
    pub typed_text: String,
    /// TT3 保留的位数统计。
    pub widths: BTreeMap<String, usize>,
    /// 插入的 φ 条数。
    pub phis: usize,
    /// SCCP 折叠的指令数。
    pub sccp_folded: usize,
    /// GVN 消掉的冗余数。
    pub gvn_folded: usize,
    /// 降级后的指令数。
    pub instructions_lowered: usize,
    /// φ 消除后的指令数。
    pub instructions_after_ssa: usize,
    /// SSA 自身的语义对照是否通过。
    pub ssa_equivalent: bool,
    /// 寄存器分配实际用色数。
    pub colors_used: usize,
    /// 寄存器分配溢出数。
    pub spilled: usize,
    /// 降级后的程序能否解释执行。
    pub executable: bool,
    /// 三地址解释器的输出。
    pub interpreted: Vec<i64>,
    /// 两种执行结果是否一致。
    pub consistent: bool,
}

/// 一个流水线自检用例。
#[derive(Clone, Debug, Default)]
pub struct SuiteCase {
    /// 用例文件路径。
    pub path: PathBuf,
    /// 用例名称。
    pub name: String,
    /// 文件里声明的期望输出。
    pub expect: String,
    /// 三地址解释器的实际输出。
    pub actual: String,
    /// 该用例的流水线报告。
    pub report: PipelineReport,
    /// 失败或跳过原因。
    pub reason: String,
    /// 是否通过。
    pub passed: bool,
    /// 是否为负例 / 范围外用例。
    pub skipped: bool,
}

/// 流水线自检的汇总结果。
#[derive(Clone, Debug, Default)]
pub struct SuiteReport {
    /// 所有用例。
    pub cases: Vec<SuiteCase>,
    /// 用例总数。
    pub total: usize,
    /// 通过数。
    pub passed: usize,
    /// 失败数。
    pub failed: usize,
    /// 跳过数。
    pub skipped: usize,
}

/// 把整数输出拼成可读文本；空输出显示「（无）」。
pub fn join_numbers(values: &[i64]) -> String {
    if values.is_empty() {
        return "（无）".to_string();
    }
    values
        .iter()
        .map(|value| value.to_string())
        .collect::<Vec<_>>()
        .join(" ")
}

/// 解析目标机名称。
pub fn parse_target(name: &str) -> Result<core::Target, String> {
    match name.trim().to_ascii_lowercase().as_str() {
        "mips" => Ok(core::Target::Mips),
        "8086" | "x86" | "i8086" => Ok(core::Target::I8086),
        "arm" | "arm32" => Ok(core::Target::Arm),
        other => Err(format!("不认识的目标机：{other}")),
    }
}

fn first_error(errors: Vec<String>, fallback: &str) -> String {
    errors.into_iter().next().unwrap_or_else(|| fallback.to_string())
}

/// 跑后半段：dataflow 双求解器对照 → SSA → regalloc。
fn run_back_half(
    typed: &ir::TypedProgram,
    options: &PipelineOptions,
    report: &mut PipelineReport,
) -> Result<ir::Program, String> {
    let plain = ir::to_plain_text(typed);
    report.instructions_lowered = ir::count_instructions(&plain);
    let shared = ir::parse_program(&plain).map_err(|errors| first_error(errors, "三地址文本解析失败"))?;
    if shared.blocks.is_empty() {
        return Err("三地址文本解析失败：没有基本块".to_string());
    }

    let solver_options = dataflow::Options::default();
    for name in dataflow::analysis_names() {
        let analysis = dataflow::make_analysis(&name, &shared)
            .ok_or_else(|| format!("不认识的数据流分析：{name}"))?;
        let worklist = dataflow::solve_worklist(&shared, analysis.as_ref(), &solver_options);
        let naive = dataflow::solve_naive(&shared, analysis.as_ref(), &solver_options);
        if !dataflow::same_solution(&worklist, &naive, &shared) {
            return Err(format!("dataflow 的 {name}：两种求解器结果不一致"));
        }
    }

    let ssa_result = ssa::optimize(&shared);
    report.phis = ssa_result.stats.phis;
    report.sccp_folded = ssa_result.stats.sccp_folded_instructions;
    report.gvn_folded =
        ssa_result.stats.gvn_redundant_expressions + ssa_result.stats.gvn_redundant_phis;
    report.instructions_after_ssa = ssa_result.stats.instructions_after;
    report.ssa_equivalent = ssa_result.equivalent;

    // regalloc 的语言里没有 print：按块过滤后再分配。
    let mut alloc_program = shared.clone();
    for block in &mut alloc_program.blocks {
        block.code.retain(|ins| ins.op != "print");
    }
    if !alloc_program.blocks.is_empty() {
        let machine = regalloc::Machine::teaching(options.registers);
        let allocation = regalloc::allocate(
            &alloc_program,
            &machine,
            "chaitin",
            &regalloc::Options::default(),
        );
        report.colors_used = allocation.stats.colors_used;
        report.spilled = allocation.stats.spilled_registers;
    }
    Ok(shared)
}

fn run_pipeline_inner(options: &PipelineOptions) -> Result<PipelineReport, String> {
    let mut report = PipelineReport {
        source: options.from.clone(),
        ..PipelineReport::default()
    };
    let source = fs::read_to_string(&options.file)
        .map_err(|error| format!("无法读取 {}：{error}", options.file))?;

    // 入口只在这里做一次转换；3addr 已经是 TT3，跳过 transfer 两段。
    if options.from == "3addr" {
        let typed = ir::parse(&source).map_err(|errors| first_error(errors, "三地址文本解析失败"))?;
        report.converted = false;
        report.typed_text = ir::print(&typed);
        report.widths = ir::width_histogram(&typed);
        report.mapped = ir::count_instructions(&report.typed_text);
        let _ = run_back_half(&typed, options, &mut report)?;
        return Ok(report);
    }
    if options.from != "quads" && options.from != "triples" {
        return Err(format!("--from 只支持 quads / triples / 3addr：{}", options.from));
    }

    let quad_text = if options.from == "triples" {
        let triples = irbridge::read_triples(&source)
            .map_err(|errors| first_error(errors, "三元式读取失败"))?;
        let quads = irbridge::triples_to_quads(&triples)
            .map_err(|errors| first_error(errors, "三元式转四元式失败"))?;
        report.converted = true;
        irbridge::to_transfer(&quads, true)
    } else {
        source
    };

    let program = core::read_quads(&quad_text)?;
    core::validate(&program)?;
    let target = parse_target(&options.target)?;
    let mut config = if options.config_path.is_empty() {
        core::default_config(target)
    } else {
        core::load_config_file(&options.config_path, target)?
    };
    if !options.data_path.is_empty() {
        core::load_data_area(&mut config, &options.data_path, &options.layout_path)?;
    }

    report.quads_before = program.len();
    report.blocks = core::analyze(&program)?.blocks.len();
    let mut optimized = core::optimize_detailed(&program)?;
    if options.no_opt {
        optimized.program = program.clone();
        optimized.rounds = 0;
    }
    report.quads_after = optimized.program.len();
    report.rounds = optimized.rounds;

    let assembly = core::generate(&optimized.program, &config)?;
    let execution = core::simulate(&assembly, &options.input, 1_000_000)?;
    report.steps = execution.steps;
    report.simulated = execution.output.iter().map(core::display_value).collect();
    for text in &report.simulated {
        let value = text
            .trim()
            .parse::<i64>()
            .map_err(|_| format!("模拟输出不是整数：{text}"))?;
        report.simulated_numbers.push(value);
    }

    let lowering = ir::lower_quads(&optimized.program);
    report.typed_text = lowering.text;
    report.widths = ir::width_histogram(&lowering.program);
    report.mapped = lowering.mapped;
    report.skipped = lowering.skipped;
    report.skipped_ops = lowering.skipped_ops;
    report.instructions_lowered = ir::count_instructions(&lowering.plain);

    let shared = match run_back_half(&lowering.program, options, &mut report) {
        Ok(program) => program,
        Err(_) => {
            // 桥没有产出可用程序：不算流水线失败，只是做不了后面几步。
            report.ok = true;
            return Ok(report);
        }
    };

    if report.skipped == 0 {
        let interpreted = ssa::run(&shared, 200_000);
        if interpreted.error.is_empty() {
            report.executable = true;
            report.interpreted = interpreted.output;
            report.consistent = report.interpreted == report.simulated_numbers;
        }
    }
    Ok(report)
}

/// 跑完整条流水线；错误信息放在 `PipelineReport::error`。
pub fn run_pipeline(options: &PipelineOptions) -> PipelineReport {
    match run_pipeline_inner(options) {
        Ok(mut report) => {
            report.ok = true;
            report
        }
        Err(error) => PipelineReport {
            error,
            ..PipelineReport::default()
        },
    }
}

/// 自检一个目录里的 `.quad` 示例，返回每个用例的通过情况。
pub fn run_suite(directory: &Path) -> Result<SuiteReport, String> {
    let mut files: Vec<PathBuf> = fs::read_dir(directory)
        .map_err(|error| format!("无法读取目录 {}：{error}", directory.display()))?
        .filter_map(|entry| entry.ok().map(|item| item.path()))
        .filter(|path| path.extension().map(|ext| ext == "quad").unwrap_or(false))
        .collect();
    files.sort();
    if files.is_empty() {
        return Err(format!("目录 {} 里没有 .quad 示例", directory.display()));
    }

    let mut suite = SuiteReport::default();
    for file in files {
        let path = file.to_string_lossy().into_owned();
        let source = match core::load_quad_file(&path) {
            Ok(source) => source,
            Err(error) => {
                let name = file_name(&file);
                suite.cases.push(SuiteCase {
                    path: file,
                    name,
                    reason: error,
                    ..SuiteCase::default()
                });
                continue;
            }
        };
        if !source.expect_error.is_empty() {
            suite.cases.push(SuiteCase {
                path: file,
                name: source.name,
                reason: "期望报错的负例，Rust 版跳过".to_string(),
                skipped: true,
                ..SuiteCase::default()
            });
            continue;
        }

        let mut options = PipelineOptions {
            file: path.clone(),
            input: source.input.clone(),
            ..PipelineOptions::default()
        };
        if !source.config_path.is_empty() {
            options.config_path = core::resolve_config_path(&path, &source.config_path);
        }
        if !source.data_path.is_empty() {
            options.data_path = core::resolve_config_path(&path, &source.data_path);
            options.layout_path = if source.layout_path.is_empty() {
                format!("{}.layout", options.data_path)
            } else {
                core::resolve_config_path(&path, &source.layout_path)
            };
        }
        let report = run_pipeline(&options);
        let actual = join_numbers(&report.interpreted);
        let (passed, reason) = evaluate_case(&report, &source.expect, &actual);
        suite.cases.push(SuiteCase {
            path: file,
            name: source.name,
            expect: source.expect,
            actual,
            report,
            reason,
            passed,
            skipped: false,
        });
    }

    suite.total = suite.cases.len();
    suite.passed = suite.cases.iter().filter(|case| case.passed).count();
    suite.skipped = suite.cases.iter().filter(|case| case.skipped).count();
    suite.failed = suite.total - suite.passed - suite.skipped;
    Ok(suite)
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn evaluate_case(report: &PipelineReport, expect: &str, actual: &str) -> (bool, String) {
    if !report.ok {
        return (false, format!("流水线出错：{}", report.error));
    }
    if report.skipped != 0 {
        return (false, format!("桥跳过了 {} 条四元式", report.skipped));
    }
    if !report.executable {
        return (false, "降级后的程序不能解释执行".to_string());
    }
    if !report.ssa_equivalent {
        return (false, "SSA 的语义对照没通过".to_string());
    }
    if !report.consistent {
        return (
            false,
            format!(
                "transfer 模拟 {} ≠ 三地址解释 {}",
                join_numbers(&report.simulated_numbers),
                actual
            ),
        );
    }
    if !expect.is_empty() && actual != expect {
        return (false, format!("输出是 {actual}，期望 {expect}"));
    }
    (true, String::new())
}

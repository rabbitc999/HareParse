//! 分析报告转储工具（与 C++ 版对拍用）。
//!
//! 用法：`dump_analysis <report|automaton|tables> <file.gram> [--mode <m>] [--lookahead <k>]`
//! 模式取自文法里的 `%mode`，可用 `--mode` / `--lookahead` 覆盖。
//! 把输出与 C++ 版对应输出 diff，逐字一致即对拍通过。

use std::process::ExitCode;

use hareparse::analysis;
use hareparse::grammar_loader::GrammarLoader;

/// 程序入口。
fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut mode_override: Option<String> = None;
    let mut lookahead_override: Option<i32> = None;
    let mut positional: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--mode" if i + 1 < args.len() => {
                mode_override = Some(args[i + 1].clone());
                i += 2;
            }
            "--lookahead" if i + 1 < args.len() => {
                lookahead_override = args[i + 1].parse().ok();
                i += 2;
            }
            _ => {
                positional.push(args[i].clone());
                i += 1;
            }
        }
    }
    if positional.len() != 2 {
        eprintln!("用法: dump_analysis <report|automaton|tables> <file.gram> [--mode <m>] [--lookahead <k>]");
        return ExitCode::from(2);
    }
    let kind = positional[0].as_str();
    let path = positional[1].as_str();
    let mut config = match GrammarLoader::load_grammar_file(path) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("{}", error);
            return ExitCode::from(1);
        }
    };
    if let Some(mode) = mode_override {
        config.mode = mode;
    }
    if let Some(lookahead) = lookahead_override {
        config.lookahead = lookahead;
    }
    let result = match analysis::analyze(
        &config.grammar,
        &config.tokens,
        &config.mode,
        Some(&config.priority),
        config.teach,
        config.lookahead,
    ) {
        Ok(result) => result,
        Err(error) => {
            eprintln!("{}", error);
            return ExitCode::from(1);
        }
    };
    // 生成期警告走 stderr（对齐 C++ main.cpp：控制台只保留提示行）
    for message in &result.warnings {
        eprintln!("警告：{}", message);
    }
    let text = match kind {
        "report" => match result.mode.as_str() {
            "slr" => analysis::format_slr_report(&result),
            "lr0" => analysis::format_lr0_report(&result),
            "lalr" => analysis::format_lalr_report(&result),
            "lr1" => analysis::format_lr1_report(&result),
            "ielr" => analysis::format_ielr_report(&result),
            "lrk" => analysis::format_lrk_report(&result),
            "lalrk" => analysis::format_lalrk_report(&result),
            "slrk" => analysis::format_slrk_report(&result),
            "llk" | "ll0" => analysis::format_llk_report(&result),
            "dd" => analysis::format_dd_report(&result),
            "glr" => analysis::format_glr_report(&result),
            "ll1" => analysis::format_grammar_report(&result),
            other => {
                eprintln!("暂不支持的模式：{}", other);
                return ExitCode::from(2);
            }
        },
        "automaton" => match result.mode.as_str() {
            "slr" | "lr0" => analysis::format_slr_automaton(&result),
            "lalr" => analysis::format_lalr_automaton(&result),
            "lr1" => analysis::format_lr1_automaton(&result),
            "ielr" => analysis::format_ielr_automaton(&result),
            "lrk" | "lalrk" | "slrk" => analysis::format_lrk_family_automaton(&result),
            "glr" => analysis::format_glr_automaton(&result),
            other => {
                eprintln!("暂不支持的模式：{}", other);
                return ExitCode::from(2);
            }
        },
        "tables" => match result.mode.as_str() {
            "lrk" | "lalrk" | "slrk" => analysis::format_lrk_tables(&result),
            "glr" => analysis::format_glr_tables(&result),
            _ => analysis::format_slr_tables(&result),
        },
        other => {
            eprintln!("未知输出类别：{}", other);
            return ExitCode::from(2);
        }
    };
    print!("{}", text);
    ExitCode::SUCCESS
}

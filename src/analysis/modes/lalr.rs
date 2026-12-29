//! LALR(1)：LR(1) 项集 + 同心合并 lookahead、ACTION/GOTO 表与报告。
//!
//! 对应 C++ `analysis_lalr.cpp` 的 `Analysis::lalrAnalyze` 与报告函数；
//! `lr1_detail` 共享件见 [`crate::analysis::lr1_detail`]。

use std::collections::BTreeSet;

use super::{
    append_action_goto_sections, append_conflict_section, append_first_section,
    append_productions_section, join_lines, push_productions,
};
use crate::analysis::detail::{
    check_unresolved_conflicts_for_mode, prepare_lr_analysis,
};
use crate::analysis::lr_fast::build_lalr;
use crate::analysis::lr1_detail::build_lalr_style_tables;
use crate::analysis::AnalysisResult;
use crate::error::Result;
use crate::grammar_types::{Grammar, PriorityConfig};

/// LALR(1) 分析：直接构造 LR(0) 项集 + lookahead 传播（不先建规范 LR(1)）。
pub fn lalr_analyze(
    grammar: &Grammar,
    tokens: &[String],
    priority: Option<&PriorityConfig>,
    teach: bool,
    out: &mut AnalysisResult,
) -> Result<()> {
    let normalized = priority.cloned().unwrap_or_default();
    out.teach = teach;
    out.priority = normalized.clone();
    let mut nonterm_set = BTreeSet::new();
    prepare_lr_analysis(
        grammar,
        tokens,
        crate::analysis::LALR_START_SYMBOL,
        "lalr",
        out,
        &mut nonterm_set,
    );
    let start = out.grammar.start.clone();
    // P3：直接构造 LR(0) 项集 + lookahead 传播，不再先构造规范 LR(1) 自动机。
    {
        let rules = out.grammar.rules.clone();
        let first = out.first.clone();
        let terminals = out.terminals.clone();
        build_lalr(
            &rules,
            &nonterm_set,
            &start,
            &first,
            &terminals,
            &mut out.lalr_states,
            &mut out.transitions,
        );
    }
    // P3 起不再单独构造规范 LR(1) 自动机：「LR(1) 状态数」与合并后的状态数相同，
    // 这个字段保留只是为了兼容报告格式，别把它理解成真的规范 LR(1) 规模。
    out.lr1_state_count = out.lalr_states.len() as i32;
    // LALR 用 lookahead 传播决定归约，根本不查 FOLLOW；显式关掉以免报告误列 FOLLOW 集。
    out.has_follow = false;
    {
        let rules = out.grammar.rules.clone();
        let terminals = out.terminals.clone();
        let nonterms = out.nonterms.clone();
        let states = out.lalr_states.clone();
        let transitions = out.transitions.clone();
        build_lalr_style_tables(
            &states,
            &transitions,
            &rules,
            &terminals,
            &nonterms,
            &start,
            &normalized,
            "LALR",
            out,
            true,
        );
    }
    check_unresolved_conflicts_for_mode("LALR", out, out.teach)?;
    push_productions(out);
    Ok(())
}

/// 渲染 LALR(1) 报告。
pub fn format_lalr_report(analysis: &AnalysisResult) -> String {
    let mut lines: Vec<String> = Vec::new();
    lines.push(
        "[生成模式] LALR(1)：LR(1) 项集 + 同心项集合并 lookahead".to_string(),
    );
    lines.push(String::new());
    append_productions_section(analysis, &mut lines);
    append_first_section(analysis, &mut lines);
    lines.push(String::new());
    lines.push("[LALR 自动机]".to_string());
    lines.push(format!(
        "LR(1) 状态数 = {}，合并后 LALR 状态数 = {}，GOTO 转移数 = {}",
        analysis.lr1_state_count,
        analysis.lalr_states.len(),
        analysis.transitions.len()
    ));
    lines.push(String::new());
    append_action_goto_sections(analysis, analysis.lalr_states.len(), &mut lines);
    lines.push(String::new());
    append_conflict_section(analysis, &mut lines);
    join_lines(&lines)
}

/// 渲染 LALR 状态、项集（带 lookahead）与 GOTO 转移。
pub fn format_lalr_automaton(analysis: &AnalysisResult) -> String {
    let mut lines: Vec<String> = Vec::new();
    lines.push("[LALR 项集族]".to_string());
    for (state_id, state) in analysis.lalr_states.iter().enumerate() {
        lines.push(format!("I{}:", state_id));
        for (item, lookaheads) in &state.items {
            let mut rhs = crate::analysis::detail::rhs_of(
                &analysis.grammar.rules,
                &item.lhs,
                item.prod,
            )
            .to_vec();
            let position = std::cmp::min(item.dot as usize, rhs.len());
            rhs.insert(position, ".".to_string());
            let mut joined_rhs = String::new();
            for (index, symbol) in rhs.iter().enumerate() {
                if index != 0 {
                    joined_rhs.push(' ');
                }
                joined_rhs.push_str(symbol);
            }
            let mut lookaheads_text = String::new();
            for token in lookaheads {
                if !lookaheads_text.is_empty() {
                    lookaheads_text.push_str(", ");
                }
                lookaheads_text.push_str(token);
            }
            lines.push(format!(
                "    ({} -> {}, {{{}}})",
                item.lhs, joined_rhs, lookaheads_text
            ));
        }
    }
    lines.push(String::new());
    lines.push("[GOTO 转移]".to_string());
    for ((state_id, symbol), target) in &analysis.transitions {
        lines.push(format!("GOTO(I{}, {}) = I{}", state_id, symbol, target));
    }
    join_lines(&lines)
}

/// 渲染 LALR 的 ACTION / GOTO 矩阵（同 SLR 的表格实现）。
pub fn format_lalr_tables(analysis: &AnalysisResult) -> String {
    super::slr::format_slr_tables(analysis)
}

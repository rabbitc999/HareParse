//! LR(1)：规范 LR(1) 项集族 + 按展望符归约的分析表（教学用，不做同心合并）。
//!
//! 与 LALR(1)（[`super::lalr`]）的唯一区别是不合并同心状态。对应 C++
//! `analysis_lr1.cpp`。

use std::collections::BTreeSet;

use super::{
    append_action_goto_sections, append_conflict_section, append_first_section,
    append_productions_section, join_lines, push_productions,
};
use crate::analysis::detail::{check_unresolved_conflicts_for_mode, prepare_lr_analysis};
use crate::analysis::lr_fast::{
    build_canonical_lr1, canonical_merged_state_count, canonical_to_lalr_states, CanonState,
};
use crate::analysis::lr1_detail::build_lalr_style_tables;
use crate::analysis::AnalysisResult;
use crate::error::Result;
use crate::grammar_types::{Grammar, PriorityConfig};

/// LR(1) 分析：规范 LR(1) 项集族（不合并同心状态）+ 建表与冲突检查。
pub fn lr1_analyze(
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
        crate::analysis::LR1_START_SYMBOL,
        "lr1",
        out,
        &mut nonterm_set,
    );
    let start = out.grammar.start.clone();
    // 规范 LR(1) 项集族：整数项编号 + 位集实现，不合并同心状态。
    let rules = out.grammar.rules.clone();
    let first = out.first.clone();
    let terminals = out.terminals.clone();
    let mut fast_states: Vec<CanonState> = Vec::new();
    let mut lr1_transitions = std::collections::BTreeMap::new();
    build_canonical_lr1(
        &rules,
        &nonterm_set,
        &start,
        &first,
        &terminals,
        &mut fast_states,
        &mut lr1_transitions,
    );
    out.lr1_state_count = fast_states.len() as i32;
    canonical_to_lalr_states(
        &fast_states,
        &rules,
        &terminals,
        false,
        &mut out.lalr_states,
        None,
    );
    out.transitions = lr1_transitions;
    // 教学对照：同一份 LR(1) 项集族按 core 合并后还剩多少状态。
    out.lr1_merged_state_count = canonical_merged_state_count(&fast_states);
    out.has_follow = false;
    {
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
            "LR(1)",
            out,
            true,
        );
    }
    // LR(1) 与 LR(0) 一样：只报不中止，不开教学模式也照常生成
    check_unresolved_conflicts_for_mode("LR(1)", out, true)?;
    push_productions(out);
    Ok(())
}

/// 渲染 LR(1) 报告（含规范 LR(1) 与 LALR 合并后的状态数对照）。
pub fn format_lr1_report(analysis: &AnalysisResult) -> String {
    let mut lines: Vec<String> = Vec::new();
    lines.push(
        "[生成模式] LR(1)：规范 LR(1) 项集 + 按项自带展望符归约（不合并同心状态）"
            .to_string(),
    );
    lines.push(String::new());
    append_productions_section(analysis, &mut lines);
    append_first_section(analysis, &mut lines);
    lines.push(String::new());
    lines.push("[LR(1) 自动机]".to_string());
    lines.push(format!(
        "状态数 = {}（未合并），GOTO 转移数 = {}",
        analysis.lalr_states.len(),
        analysis.transitions.len()
    ));
    lines.push(String::new());
    append_action_goto_sections(analysis, analysis.lalr_states.len(), &mut lines);
    lines.push(String::new());
    append_conflict_section(analysis, &mut lines);
    join_lines(&lines)
}

/// 渲染 LR(1) 的状态、项集（每项一个展望符）与 GOTO 转移。
pub fn format_lr1_automaton(analysis: &AnalysisResult) -> String {
    let mut lines: Vec<String> = Vec::new();
    lines.push("[LR(1) 项集族]".to_string());
    for (state_id, state) in analysis.lalr_states.iter().enumerate() {
        lines.push(format!("I{}:", state_id));
        for (core, lookaheads) in &state.items {
            let mut rhs = crate::analysis::detail::rhs_of(
                &analysis.grammar.rules,
                &core.lhs,
                core.prod,
            )
            .to_vec();
            let position = std::cmp::min(core.dot as usize, rhs.len());
            rhs.insert(position, ".".to_string());
            let mut joined_rhs = String::new();
            for (index, symbol) in rhs.iter().enumerate() {
                if index != 0 {
                    joined_rhs.push(' ');
                }
                joined_rhs.push_str(symbol);
            }
            // 规范 LR(1) 的项带单个展望符：一个展望符一行，就是教材写法
            for token in lookaheads {
                lines.push(format!(
                    "    [{} -> {}, {}]",
                    core.lhs, joined_rhs, token
                ));
            }
        }
    }
    lines.push(String::new());
    lines.push("[GOTO 转移]".to_string());
    for ((state_id, symbol), target) in &analysis.transitions {
        lines.push(format!("GOTO(I{}, {}) = I{}", state_id, symbol, target));
    }
    join_lines(&lines)
}

/// 渲染 LR(1) 的 ACTION / GOTO 矩阵（同 SLR 的表格实现）。
pub fn format_lr1_tables(analysis: &AnalysisResult) -> String {
    super::slr::format_slr_tables(analysis)
}

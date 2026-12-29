//! SLR(1)：LR(0) 项集族 + FOLLOW、ACTION/GOTO 表与报告。
//!
//! 对应 C++ `analysis_slr.cpp`。

use std::collections::{BTreeMap, BTreeSet};

use super::{
    append_action_goto_sections, append_conflict_section, append_first_section,
    append_follow_section, append_productions_section, join_lines, push_productions,
};
use crate::analysis::detail::{
    append_reduce_reduce_warning, check_unresolved_conflicts_for_mode, compute_follow,
    lr0_build_automaton, lr0_item_text, lr0_state_text, make_lr_recorder, prepare_lr_analysis,
    rhs_of, slr_production_ids,
};
use crate::analysis::{AnalysisResult, LrAction, LrActionKind, SlrState};
use crate::error::{expect_internal, fatal_internal, Result};
use crate::grammar_types::{Grammar, PriorityConfig};

// 建表阶段：移进项写 Shift，增广起始项写 Accept，其余完整项按 FOLLOW(lhs)
// 填 Reduce；非终结符转移写入 GOTO 表，冲突交给 LrRecorder 消解。
/// 构造 ACTION / GOTO 表（SLR：归约看 FOLLOW）。
#[allow(clippy::too_many_arguments)]
pub fn slr_build_tables(
    states: &[SlrState],
    transitions: &BTreeMap<(i32, String), i32>,
    rules: &crate::analysis::detail::Rules,
    terminals: &[String],
    nonterms: &[String],
    follow: &BTreeMap<String, BTreeSet<String>>,
    start: &str,
    priority: &PriorityConfig,
    out: &mut AnalysisResult,
    resolve_reduce_reduce: bool,
) {
    let terminal_set: BTreeSet<&String> = terminals.iter().collect();
    let mut nonterm_ids: BTreeMap<String, i32> = BTreeMap::new();
    for (index, name) in nonterms.iter().enumerate() {
        nonterm_ids.insert(name.clone(), index as i32);
    }
    let production_ids = slr_production_ids(rules);
    let resolutions_before = out.resolutions.len();
    let state_text = |state_id: i32| -> String {
        match states.get(state_id as usize) {
            Some(state) => lr0_state_text(&state.items, rules),
            None => fatal_internal("状态编号越界（内部一致性错误）"),
        }
    };
    {
        let action = &mut out.action;
        let resolutions = &mut out.resolutions;
        let unresolved = &mut out.unresolved;
        let warnings = &mut out.warnings;
        let mut recorder = make_lr_recorder(
            "SLR",
            &state_text,
            rules,
            &production_ids,
            action,
            priority,
            resolutions,
            unresolved,
            Some(warnings),
            resolve_reduce_reduce,
        );
        for state_id in 0..states.len() {
            for item in &states[state_id].items {
                let rhs = rhs_of(rules, &item.lhs, item.prod);
                if (item.dot as usize) < rhs.len() {
                    let symbol = &rhs[item.dot as usize];
                    if terminal_set.contains(symbol) {
                        if let Some(target) =
                            transitions.get(&(state_id as i32, symbol.clone()))
                        {
                            recorder.record(
                                state_id as i32,
                                symbol,
                                LrAction {
                                    kind: LrActionKind::Shift,
                                    value: *target,
                                },
                                symbol,
                                "",
                            );
                        }
                    }
                    continue;
                }
                // 增广起始产生式的圆点到达末尾就是接受：只在 END 上接受，不再触发归约。
                if item.lhs == start {
                    recorder.record(
                        state_id as i32,
                        "END",
                        LrAction {
                            kind: LrActionKind::Accept,
                            value: 0,
                        },
                        "END",
                        "",
                    );
                    continue;
                }
                let empty = BTreeSet::new();
                // SLR 的归约展望一律取 FOLLOW(lhs)，不区分具体状态——这正是它
                // 比 LALR 粗糙、更容易出现归约/归约冲突的原因。
                let lookahead_set = follow.get(&item.lhs).unwrap_or(&empty);
                for token in lookahead_set {
                    let prod_id = expect_internal(
                        production_ids.get(&(item.lhs.clone(), item.prod)),
                        "产生式编号缺失（内部一致性错误）",
                    );
                    recorder.record(
                        state_id as i32,
                        token,
                        LrAction {
                            kind: LrActionKind::Reduce,
                            value: *prod_id,
                        },
                        token,
                        "",
                    );
                }
            }
        }
    }
    for ((state_id, symbol), target) in transitions {
        if !terminal_set.contains(symbol) {
            let nonterm_id = expect_internal(
                nonterm_ids.get(symbol),
                "GOTO 符号不在非终结符表（内部一致性错误）",
            );
            out.goto_table.insert((*state_id, *nonterm_id), *target);
        }
    }
    if resolve_reduce_reduce {
        append_reduce_reduce_warning("SLR", &out.resolutions, resolutions_before, &mut out.warnings);
    }
}

/// SLR(1) 分析：增广文法、FIRST / FOLLOW、LR(0) 自动机、建表与冲突检查。
///
/// 先计算 FIRST / FOLLOW 不动点，再构造 LR(0) 项集族，归约列统一取
/// FOLLOW(lhs)，最后按模式校验冲突。
///
/// # Errors
/// 存在未消解冲突且未通过 `%expect` 或教学模式放行时返回错误。
pub fn slr_analyze(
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
        crate::analysis::SLR_START_SYMBOL,
        "slr",
        out,
        &mut nonterm_set,
    );
    let start = out.grammar.start.clone();
    out.follow = compute_follow(
        &start,
        &out.grammar.rules,
        &out.terminals,
        &out.nonterms,
        &out.first,
    );
    // hasFollow 维持默认 true：SLR 的归约列就是 FOLLOW
    lr0_build_automaton(
        &out.grammar.rules,
        &nonterm_set,
        &start,
        &mut out.slr_states,
        &mut out.transitions,
    );
    let follow = out.follow.clone();
    let rules = out.grammar.rules.clone();
    let terminals = out.terminals.clone();
    let nonterms = out.nonterms.clone();
    let states = out.slr_states.clone();
    let transitions = out.transitions.clone();
    slr_build_tables(
        &states,
        &transitions,
        &rules,
        &terminals,
        &nonterms,
        &follow,
        &start,
        &normalized,
        out,
        true,
    );
    check_unresolved_conflicts_for_mode("SLR(1)", out, out.teach)?;
    push_productions(out);
    Ok(())
}

/// 渲染 SLR(1) 报告。
pub fn format_slr_report(analysis: &AnalysisResult) -> String {
    let mut lines: Vec<String> = Vec::new();
    lines.push("[生成模式] SLR(1)：LR(0) 项集 + FOLLOW 集合".to_string());
    lines.push(String::new());
    append_productions_section(analysis, &mut lines);
    append_first_section(analysis, &mut lines);
    append_follow_section(analysis, &analysis.follow, &mut lines);
    lines.push(String::new());
    lines.push("[LR(0) 自动机]".to_string());
    lines.push(format!(
        "状态数 = {}，GOTO 转移数 = {}",
        analysis.slr_states.len(),
        analysis.transitions.len()
    ));
    lines.push(String::new());
    append_action_goto_sections(analysis, analysis.slr_states.len(), &mut lines);
    lines.push(String::new());
    append_conflict_section(analysis, &mut lines);
    join_lines(&lines)
}

/// 渲染 SLR 的 LR(0) 状态、项集与 GOTO 转移。
pub fn format_slr_automaton(analysis: &AnalysisResult) -> String {
    let mut lines: Vec<String> = Vec::new();
    lines.push("[LR(0) 项集族]".to_string());
    for (state_id, state) in analysis.slr_states.iter().enumerate() {
        lines.push(format!("I{}:", state_id));
        for item in &state.items {
            lines.push(format!(
                "    {}",
                lr0_item_text(item, &analysis.grammar.rules)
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

/// 渲染 SLR 的 ACTION / GOTO 矩阵（lr0 / lalr / lr1 的 tables 共用）。
pub fn format_slr_tables(analysis: &AnalysisResult) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut header = String::from("状态  ");
    for (index, token) in analysis.terminals.iter().enumerate() {
        if index != 0 {
            header.push_str("  ");
        }
        header.push_str(token);
    }
    lines.push("[ACTION 表]".to_string());
    lines.push(header);
    let state_count = analysis.state_count();
    for state_id in 0..state_count {
        let mut row = String::new();
        for (index, token) in analysis.terminals.iter().enumerate() {
            if index != 0 {
                row.push_str("  ");
            }
            match analysis.action.get(&(state_id as i32, token.clone())) {
                None => row.push('.'),
                Some(entry) => match entry.kind {
                    LrActionKind::Shift => row.push_str(&format!("s{}", entry.value)),
                    LrActionKind::Reduce => row.push_str(&format!("r{}", entry.value)),
                    LrActionKind::Accept => row.push_str("acc"),
                },
            }
        }
        // C++ 用 %-4d：左对齐、宽 4
        let prefix = format!("{:<4}", state_id);
        lines.push(format!("{}  {}", prefix, row));
    }
    let mut goto_cells = String::new();
    for (index, name) in analysis.nonterms.iter().enumerate() {
        if index != 0 {
            goto_cells.push_str("  ");
        }
        goto_cells.push_str(name);
    }
    lines.push(String::new());
    lines.push("[GOTO 表]".to_string());
    lines.push(format!("状态  {}", goto_cells));
    for state_id in 0..state_count {
        let mut row = String::new();
        for (index, _name) in analysis.nonterms.iter().enumerate() {
            if index != 0 {
                row.push_str("  ");
            }
            match analysis.goto_table.get(&(state_id as i32, index as i32)) {
                None => row.push('.'),
                Some(target) => row.push_str(&target.to_string()),
            }
        }
        let prefix = format!("{:<4}", state_id);
        lines.push(format!("{}  {}", prefix, row));
    }
    join_lines(&lines)
}

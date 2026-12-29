//! LR(0)：规范 LR(0) 项集族 + 「完整项在所有终结符上归约」的分析表。
//!
//! 与 SLR(1)（[`super::slr`]）的差别只有一处：LR(0) 归约时不看 FOLLOW，
//! 只要某个状态出现完整项 `A -> α .`，就在**所有**终结符上填归约动作。
//! 对应 C++ `analysis_lr0.cpp`。

use std::collections::{BTreeMap, BTreeSet};

use super::{
    append_action_goto_sections, append_conflict_section, append_productions_section,
    join_lines, push_productions,
};
use crate::analysis::detail::{
    append_reduce_reduce_warning, check_unresolved_conflicts_for_mode,
    lr0_build_automaton, lr0_state_text, make_lr_recorder, prepare_lr_analysis, rhs_of,
    slr_production_ids, Rules,
};
use crate::analysis::{AnalysisResult, LrAction, LrActionKind, SlrState};
use crate::error::{expect_internal, fatal_internal, Result};
use crate::grammar_types::{Grammar, PriorityConfig};

// 建表阶段：移进项写 Shift，增广起始项写 Accept，其余完整项对全部终结符
// 填 Reduce；非终结符转移写入 GOTO 表，冲突交给 LrRecorder 处理。
/// 构造 ACTION / GOTO 表（LR(0)：完整项在所有终结符上归约）。
#[allow(clippy::too_many_arguments)]
pub fn lr0_build_tables(
    states: &[SlrState],
    transitions: &BTreeMap<(i32, String), i32>,
    rules: &Rules,
    terminals: &[String],
    nonterms: &[String],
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
            "LR(0)",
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
                // 增广起始产生式完整即为接受态，优先于下面的「全终结符归约」。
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
                // LR(0) 的关键一步：不查 FOLLOW，完整项在整行填归约
                let prod_id = expect_internal(
                    production_ids.get(&(item.lhs.clone(), item.prod)),
                    "产生式编号缺失（内部一致性错误）",
                );
                for token in terminals {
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
        append_reduce_reduce_warning(
            "LR(0)",
            &out.resolutions,
            resolutions_before,
            &mut out.warnings,
        );
    }
}

/// LR(0) 分析：增广文法、LR(0) 自动机、建表与冲突检查（冲突只报不中止）。
///
/// 依次做增广、终结符/非终结符汇总与 FIRST 计算、LR(0) 项集族广度优先
/// 构造、全终结符归约建表，最后按模式校验冲突。
///
/// # Errors
/// 冲突检查未通过时返回错误（本模式平时只报不中止，除非 `%expect` 不匹配）。
pub fn lr0_analyze(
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
        crate::analysis::LR0_START_SYMBOL,
        "lr0",
        out,
        &mut nonterm_set,
    );
    let start = out.grammar.start.clone();
    // LR(0) 不看展望符：FOLLOW 在这里没有用武之地
    out.has_follow = false;
    lr0_build_automaton(
        &out.grammar.rules,
        &nonterm_set,
        &start,
        &mut out.slr_states,
        &mut out.transitions,
    );
    let rules = out.grammar.rules.clone();
    let terminals = out.terminals.clone();
    let nonterms = out.nonterms.clone();
    let states = out.slr_states.clone();
    let transitions = out.transitions.clone();
    lr0_build_tables(
        &states,
        &transitions,
        &rules,
        &terminals,
        &nonterms,
        &start,
        &normalized,
        out,
        true,
    );
    // LR(0) 无条件是「只报不中止」：不开教学模式也照常生成
    check_unresolved_conflicts_for_mode("LR(0)", out, true)?;
    push_productions(out);
    Ok(())
}

/// 渲染 LR(0) 报告。
pub fn format_lr0_report(analysis: &AnalysisResult) -> String {
    let mut lines: Vec<String> = Vec::new();
    lines.push(
        "[生成模式] LR(0)：规范 LR(0) 项集族 + 完整项在所有终结符上归约".to_string(),
    );
    lines.push(String::new());
    lines.push(
        "（LR(0) 不看展望符：既不用 FIRST，也不用 FOLLOW，所以下面没有这两个小节）"
            .to_string(),
    );
    lines.push(String::new());
    append_productions_section(analysis, &mut lines);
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

/// 渲染 LR(0) 的规范项集族与 GOTO 转移（同 SLR 的 LR(0) 项集）。
pub fn format_lr0_automaton(analysis: &AnalysisResult) -> String {
    super::slr::format_slr_automaton(analysis)
}

/// 渲染 LR(0) 的 ACTION / GOTO 矩阵（同 SLR 的表格实现）。
pub fn format_lr0_tables(analysis: &AnalysisResult) -> String {
    super::slr::format_slr_tables(analysis)
}

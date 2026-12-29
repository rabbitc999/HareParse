//! GLR：LALR 项集 + 多动作 ACTION 表，冲突保留给 GSS 运行时。
//!
//! 对应 C++ `analysis_glr.cpp`。GLR 与 LALR 使用同一套 LR(1) 项集与同心合并
//! lookahead，唯一的区别是**不主动消除冲突**：
//!
//! - 能用 %left / %right / %nonassoc / %prec 消解的移进/归约冲突，仍在生成期
//!   消解（与非 GLR 模式一致，写进 [冲突消解]）；
//! - 消解不了的移进/归约冲突与全部归约/归约冲突，全部保留进
//!   `glr_alternatives`：同一个 ACTION 单元挂多个候选动作，由生成的 GSS
//!   运行时并行探索；
//! - `action` 仍写一个「主动作」（有移进就移进，否则第一个归约），因此
//!   无冲突文法的 ACTION/GOTO 表与 LALR 逐项一致。

use std::collections::{BTreeMap, BTreeSet};

use crate::analysis::detail::{
    compute_production_priority, prepare_lr_analysis, slr_action_text, slr_conflict_text,
    slr_production_ids, try_resolve_shift_reduce, ProductionIds,
};
use crate::analysis::lr1_detail::lalr_state_text;
use crate::analysis::lr_fast::build_lalr;
use crate::analysis::modes::join_lines;
use crate::analysis::{resolution_line, AnalysisResult, LrAction, LrActionKind, LrConflict};
use crate::grammar_types::{EPSILON, Grammar, PriorityConfig};
use crate::error::Result;

/// 候选动作排成「接受 / 移进 / 归约」的稳定顺序（同类按值升序）。
fn order_actions(list: &mut [LrAction]) {
    list.sort_by(|left, right| {
        let rank = |action: &LrAction| match action.kind {
            LrActionKind::Accept => 0,
            LrActionKind::Shift => 1,
            LrActionKind::Reduce => 2,
        };
        let (left_rank, right_rank) = (rank(left), rank(right));
        if left_rank != right_rank {
            left_rank.cmp(&right_rank)
        } else {
            left.value.cmp(&right.value)
        }
    });
}

/// 把候选动作列表渲染成「移进 3、按产生式 7 归约」这样的文本。
fn action_list_text(
    list: &[LrAction],
    rules: &crate::analysis::detail::Rules,
    production_ids: &ProductionIds,
) -> String {
    let mut text = String::new();
    for (index, action) in list.iter().enumerate() {
        if index != 0 {
            text.push_str("、");
        }
        text.push_str(&slr_action_text(action, rules, production_ids));
    }
    text
}

/// GLR 分析：LALR 自动机 + 多候选 ACTION 单元。
///
/// 对应 C++ `Analysis::glrAnalyze`。`earley` / `cyk` 模式也先走这一步
/// （调用方随后改写 mode 并用图表文法另出报告）。
pub fn glr_analyze(
    grammar: &Grammar,
    tokens: &[String],
    priority: Option<&PriorityConfig>,
    out: &mut AnalysisResult,
) -> Result<()> {
    let normalized = priority.cloned().unwrap_or_default();
    out.priority = normalized.clone();
    let mut nonterm_set = BTreeSet::new();
    prepare_lr_analysis(
        grammar,
        tokens,
        crate::analysis::GLR_START_SYMBOL,
        "glr",
        out,
        &mut nonterm_set,
    );
    let start = out.grammar.start.clone();

    // 1. LALR 项集族（LR(0) + lookahead 传播，快速路径）。
    let mut states: Vec<crate::analysis::LalrState> = Vec::new();
    let mut transitions: BTreeMap<(i32, String), i32> = BTreeMap::new();
    build_lalr(
        &out.grammar.rules,
        &nonterm_set,
        &start,
        &out.first,
        &out.terminals,
        &mut states,
        &mut transitions,
    );
    out.lr1_state_count = states.len() as i32;
    out.has_follow = false;
    out.lalr_states = states;
    let transitions = transitions;

    // 2. 收集每个 ACTION 单元的全部候选动作（此时还不消解冲突）。
    let rules = out.grammar.rules.clone();
    let production_ids = slr_production_ids(&rules);
    let terminal_set: BTreeSet<&String> = out.terminals.iter().collect();
    let mut nonterm_ids: BTreeMap<String, i32> = BTreeMap::new();
    for (index, name) in out.nonterms.iter().enumerate() {
        nonterm_ids.insert(name.clone(), index as i32);
    }
    // 单元按「状态 × 项」首触顺序收集（与 C++ 的 cellCoords 顺序一致，
    // 冲突消解记录的顺序依赖它）
    let mut cell_index: BTreeMap<(i32, String), usize> = BTreeMap::new();
    let mut cell_actions: Vec<Vec<LrAction>> = Vec::new();
    let mut cell_coords: Vec<(i32, String)> = Vec::new();
    let add_unique = |state: i32,
                          token: &str,
                          action: LrAction,
                          cell_index: &mut BTreeMap<(i32, String), usize>,
                          cell_actions: &mut Vec<Vec<LrAction>>,
                          cell_coords: &mut Vec<(i32, String)>| {
        let key = (state, token.to_string());
        let id = match cell_index.get(&key) {
            Some(&id) => id,
            None => {
                let id = cell_actions.len();
                cell_index.insert(key.clone(), id);
                cell_coords.push(key);
                cell_actions.push(Vec::new());
                id
            }
        };
        let list = &mut cell_actions[id];
        if !list.contains(&action) {
            list.push(action);
        }
    };
    for state_id in 0..out.lalr_states.len() {
        for (item, lookaheads) in &out.lalr_states[state_id].items {
            let rhs = crate::analysis::detail::rhs_of(&rules, &item.lhs, item.prod);
            if (item.dot as usize) < rhs.len() {
                let symbol = &rhs[item.dot as usize];
                if terminal_set.contains(symbol) {
                    if let Some(target) = transitions.get(&(state_id as i32, symbol.clone())) {
                        add_unique(
                            state_id as i32,
                            symbol,
                            LrAction {
                                kind: LrActionKind::Shift,
                                value: *target,
                            },
                            &mut cell_index,
                            &mut cell_actions,
                            &mut cell_coords,
                        );
                    }
                }
                continue;
            }
            if item.lhs == start {
                add_unique(
                    state_id as i32,
                    "END",
                    LrAction {
                        kind: LrActionKind::Accept,
                        value: 0,
                    },
                    &mut cell_index,
                    &mut cell_actions,
                    &mut cell_coords,
                );
                continue;
            }
            if let Some(&prod_id) = production_ids.get(&(item.lhs.clone(), item.prod)) {
                for token in lookaheads {
                    if terminal_set.contains(token) {
                        add_unique(
                            state_id as i32,
                            token,
                            LrAction {
                                kind: LrActionKind::Reduce,
                                value: prod_id,
                            },
                            &mut cell_index,
                            &mut cell_actions,
                            &mut cell_coords,
                        );
                    }
                }
            }
        }
    }

    // 3. 优先级消解：只处理「一个移进 × 各归约」的成对冲突。
    let mut production_priority = BTreeMap::new();
    for (key, value) in compute_production_priority(&rules, &normalized) {
        if let Some(&id) = production_ids.get(&key) {
            production_priority.insert(id, value);
        }
    }
    for cell in 0..cell_actions.len() {
        let (state_id, token) = cell_coords[cell].clone();
        let list = &mut cell_actions[cell];
        let mut shift_index: Option<usize> = None;
        for (index, action) in list.iter().enumerate() {
            if action.kind == LrActionKind::Shift {
                shift_index = Some(index);
            }
        }
        let shift_index = match shift_index {
            Some(value) => value,
            None => continue,
        };
        let mut drop = vec![false; list.len()];
        let mut nonassoc_error = false;
        let mut new_resolutions: Vec<crate::analysis::LrResolution> = Vec::new();
        for index in 0..list.len() {
            if list[index].kind != LrActionKind::Reduce {
                continue;
            }
            let mut reason = String::new();
            let shift_action = list[shift_index];
            let reduce_action = list[index];
            let resolved = try_resolve_shift_reduce(
                &shift_action,
                &reduce_action,
                &token,
                &normalized.precedence,
                &normalized.associativity,
                &production_priority,
                &mut reason,
            );
            let kind = slr_conflict_text(&shift_action, &reduce_action);
            match resolved.as_str() {
                "shift" => {
                    drop[index] = true;
                    new_resolutions.push(crate::analysis::LrResolution {
                        state: state_id,
                        token: token.clone(),
                        kind,
                        reason,
                        chosen: "移进".to_string(),
                        discarded: String::new(),
                    });
                }
                "reduce" => {
                    drop[shift_index] = true;
                    new_resolutions.push(crate::analysis::LrResolution {
                        state: state_id,
                        token: token.clone(),
                        kind,
                        reason,
                        chosen: "归约".to_string(),
                        discarded: String::new(),
                    });
                }
                "none" => {
                    drop[index] = true;
                    drop[shift_index] = true;
                    nonassoc_error = true;
                    new_resolutions.push(crate::analysis::LrResolution {
                        state: state_id,
                        token: token.clone(),
                        kind,
                        reason,
                        chosen: "错误".to_string(),
                        discarded: String::new(),
                    });
                }
                _ => {}
            }
        }
        out.resolutions.extend(new_resolutions);
        if nonassoc_error {
            list.clear();
            continue;
        }
        let kept: Vec<LrAction> = list
            .iter()
            .enumerate()
            .filter(|(index, _)| !drop[*index])
            .map(|(_, action)| *action)
            .collect();
        *list = kept;
    }

    // 4. 写表：单动作单元直接写 action，多动作单元额外记候选列表。
    for cell in 0..cell_actions.len() {
        if cell_actions[cell].is_empty() {
            continue;
        }
        let mut list = cell_actions[cell].clone();
        order_actions(&mut list);
        let cell_key = cell_coords[cell].clone();
        out.action.insert(cell_key.clone(), list[0]);
        if list.len() <= 1 {
            continue;
        }
        let kind = slr_conflict_text(&list[0], &list[1]);
        let state_id = cell_key.0;
        let state_text = match out.lalr_states.get(state_id as usize) {
            Some(state) => lalr_state_text(state, &rules),
            None => String::new(),
        };
        let text = format!(
            "GLR 冲突（状态 {}，Token {}）：{}；候选动作 [{}]；涉及项集 {}；已保留到 GSS 运行时",
            state_id,
            cell_key.1,
            kind,
            action_list_text(&list, &rules, &production_ids),
            state_text
        );
        out.glr_alternatives.insert(cell_key.clone(), list.clone());
        out.unresolved.push(LrConflict {
            kind,
            state: state_id,
            token: cell_key.1.clone(),
            text,
        });
    }

    // 5. GOTO 表。
    for ((state_id, symbol), target) in &transitions {
        if !terminal_set.contains(symbol) {
            let nonterm_id = match nonterm_ids.get(symbol) {
                Some(&id) => id,
                None => 0,
            };
            out.goto_table.insert((*state_id, nonterm_id), *target);
        }
    }
    out.transitions = transitions;

    // 6. 摊平产生式（ACTION 的归约项指向它）。
    for (lhs, productions) in &out.grammar.rules {
        for production in productions {
            let mut item = production.clone();
            item.id = out.productions.len() as i32;
            item.lhs = lhs.clone();
            out.productions.push(item);
        }
    }
    Ok(())
}

/// 渲染 GLR 报告（对应 C++ `formatGlrReport`）。
pub fn format_glr_report(analysis: &AnalysisResult) -> String {
    let mut lines: Vec<String> = Vec::new();
    lines.push(
        "[生成模式] GLR：LALR 项集 + 多动作 ACTION 表，冲突保留到 GSS 运行时"
            .to_string(),
    );
    lines.push(String::new());
    lines.push("[最终产生式]".to_string());
    for production in &analysis.productions {
        lines.push(format!(
            "P{}: {} -> {}",
            production.id,
            production.lhs,
            crate::analysis::detail::join_rhs(&production.rhs)
        ));
    }
    lines.push(String::new());
    lines.push("[FIRST]".to_string());
    let order = token_order(analysis);
    for name in &analysis.nonterms {
        let empty = BTreeSet::new();
        let set = analysis.first.get(name).unwrap_or(&empty);
        let mut joined = String::new();
        for item in crate::analysis::detail::ordered_tokens(set, &order) {
            if !joined.is_empty() {
                joined.push_str(", ");
            }
            joined.push_str(if item == EPSILON { "%empty" } else { &item });
        }
        lines.push(format!("FIRST({}) = {{ {} }}", name, joined));
    }
    lines.push(String::new());
    lines.push("[GLR 自动机]".to_string());
    lines.push(format!(
        "LR(1) 状态数 = {}，合并后 LALR 状态数 = {}，GOTO 转移数 = {}，冲突单元数 = {}",
        analysis.lr1_state_count,
        analysis.lalr_states.len(),
        analysis.transitions.len(),
        analysis.glr_alternatives.len()
    ));
    lines.push(String::new());
    lines.push("[GLR 冲突]".to_string());
    if analysis.unresolved.is_empty() {
        lines.push(
            "（无：该文法无未消解冲突，GLR 表与 LALR 等价，运行时退化为\
             确定性解析）"
                .to_string(),
        );
    } else {
        for item in &analysis.unresolved {
            lines.push(item.text.clone());
        }
    }
    lines.push(String::new());
    lines.push("[ACTION 表]".to_string());
    append_glr_action_section(analysis, &mut lines);
    lines.push(String::new());
    lines.push("[GOTO 表]".to_string());
    for ((state_id, nonterm_id), target) in &analysis.goto_table {
        lines.push(format!(
            "GOTO[{}, {}] = {}",
            state_id,
            analysis
                .nonterms
                .get(*nonterm_id as usize)
                .cloned()
                .unwrap_or_default(),
            target
        ));
    }
    lines.push(String::new());
    lines.push("[冲突消解]".to_string());
    if !analysis.resolutions.is_empty() {
        for entry in &analysis.resolutions {
            lines.push(resolution_line(entry));
        }
    } else {
        lines.push("（无）".to_string());
    }
    join_lines(&lines)
}

/// 渲染 GLR 项集族（对应 C++ `formatGlrAutomaton`）。
pub fn format_glr_automaton(analysis: &AnalysisResult) -> String {
    let mut lines: Vec<String> = Vec::new();
    lines.push("[GLR 项集族]".to_string());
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
            let lookaheads_text = lookaheads
                .iter()
                .cloned()
                .collect::<Vec<String>>()
                .join(", ");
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
    lines.push(String::new());
    lines.push("[GLR 保留冲突]".to_string());
    if analysis.unresolved.is_empty() {
        lines.push("（无）".to_string());
    } else {
        for item in &analysis.unresolved {
            lines.push(item.text.clone());
        }
    }
    join_lines(&lines)
}

/// 渲染 GLR 的 ACTION / GOTO 表（对应 C++ `formatGlrTables`）。
pub fn format_glr_tables(analysis: &AnalysisResult) -> String {
    let mut lines: Vec<String> = Vec::new();
    lines.push("[ACTION 表]（冲突单元用 | 列出全部候选动作）".to_string());
    append_glr_action_section(analysis, &mut lines);
    lines.push(String::new());
    lines.push("[GOTO 表]".to_string());
    for ((state_id, nonterm_id), target) in &analysis.goto_table {
        lines.push(format!(
            "GOTO[{}, {}] = {}",
            state_id,
            analysis
                .nonterms
                .get(*nonterm_id as usize)
                .cloned()
                .unwrap_or_default(),
            target
        ));
    }
    lines.push(String::new());
    lines.push("[冲突消解]".to_string());
    if !analysis.resolutions.is_empty() {
        for entry in &analysis.resolutions {
            lines.push(resolution_line(entry));
        }
    } else {
        lines.push("（无）".to_string());
    }
    lines.push(String::new());
    lines.push("[GLR 冲突]".to_string());
    if !analysis.unresolved.is_empty() {
        for item in &analysis.unresolved {
            lines.push(item.text.clone());
        }
    } else {
        lines.push("（无）".to_string());
    }
    join_lines(&lines)
}

/// [ACTION 表] 小节：冲突单元用 ` | ` 列出全部候选动作。
fn append_glr_action_section(analysis: &AnalysisResult, lines: &mut Vec<String>) {
    for state_id in 0..analysis.lalr_states.len() {
        for token in &analysis.terminals {
            let key = (state_id as i32, token.clone());
            let entry = match analysis.action.get(&key) {
                Some(value) => value,
                None => continue,
            };
            let text = match analysis.glr_alternatives.get(&key) {
                Some(alternatives) => {
                    let mut joined = String::new();
                    for (index, action) in alternatives.iter().enumerate() {
                        if index != 0 {
                            joined.push_str(" | ");
                        }
                        joined.push_str(&crate::analysis::detail::slr_entry_text(action));
                    }
                    joined
                }
                None => crate::analysis::detail::slr_entry_text(entry),
            };
            lines.push(format!("ACTION[{}, {}] = {}", state_id, token, text));
        }
    }
}

/// 构造 [FIRST] 小节用的 Token 排序表（ε 排在最后）。
fn token_order(analysis: &AnalysisResult) -> BTreeMap<String, i32> {
    let mut order = BTreeMap::new();
    for (index, token) in analysis.terminals.iter().enumerate() {
        order.insert(token.clone(), index as i32);
    }
    order.insert(EPSILON.to_string(), order.len() as i32);
    order
}

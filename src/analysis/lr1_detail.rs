//! `lr1_detail`：LR(1) 项集闭包 / GOTO / 同心合并与「LALR 风格」建表。
//!
//! 对应 C++ `analysis_lalr.cpp` 的 `lr1_detail` 命名空间；被
//! lalr / lr1 / ielr / lrk / lalrk / glr 等模式共用。

use std::collections::{BTreeMap, BTreeSet};

use crate::analysis::detail::{
    append_reduce_reduce_warning, make_lr_recorder, productions_of, rhs_of,
    slr_production_ids, Rules,
};
use crate::analysis::lr_fast::{
    build_canonical_lr1, canonical_to_lr1_items, collect_terminals_for_lr1, CanonState,
};
use crate::analysis::{
    AnalysisResult, LalrState, Lr1Item, LrAction, LrActionKind, LrItem,
};
use crate::error::{expect_internal, fatal_internal};
use crate::grammar_types::PriorityConfig;

/// 计算 FIRST(sequence)，返回 (终结符集合, 是否可空)。
pub fn lr1_first_of_sequence(
    sequence: &[String],
    nonterm_set: &BTreeSet<String>,
    first: &BTreeMap<String, BTreeSet<String>>,
) -> (BTreeSet<String>, bool) {
    let mut result = BTreeSet::new();
    for symbol in sequence {
        if !nonterm_set.contains(symbol) {
            result.insert(symbol.clone());
            return (result, false);
        }
        if let Some(set) = first.get(symbol) {
            for value in set {
                if value != crate::grammar_types::EPSILON {
                    result.insert(value.clone());
                }
            }
            if !set.contains(crate::grammar_types::EPSILON) {
                return (result, false);
            }
        } else {
            return (result, false);
        }
    }
    (result, true)
}

// LR(1) 闭包阶段：按 core 分组共享 lookahead，圆点后是非终结符时把
// FIRST(β)（β 可空时再并上本组 lookahead）传给其所有产生式的起始项。
/// LR(1) 项集闭包。
pub fn lr1_closure(
    items: BTreeSet<Lr1Item>,
    rules: &Rules,
    nonterm_set: &BTreeSet<String>,
    first: &BTreeMap<String, BTreeSet<String>>,
) -> BTreeSet<Lr1Item> {
    // 同一个 core 的不同 lookahead 合并成一组：闭包传播时按组处理，
    // 每条产生式只做一次集合插入，而不是「lookahead 数 × 产生式数」次。
    let mut groups: BTreeMap<LrItem, BTreeSet<String>> = BTreeMap::new();
    for item in &items {
        let core = LrItem {
            lhs: item.lhs.clone(),
            prod: item.prod,
            dot: item.dot,
        };
        groups.entry(core).or_default().insert(item.lookahead.clone());
    }
    // 与 C++ 一致：pending 当栈用（按集合升序压入，pop 取降序）
    let mut pending: Vec<LrItem> = groups.keys().cloned().collect();
    while let Some(core) = pending.pop() {
        let rhs = rhs_of(rules, &core.lhs, core.prod);
        if core.dot as usize >= rhs.len() {
            continue;
        }
        let symbol = &rhs[core.dot as usize];
        if !nonterm_set.contains(symbol) {
            continue;
        }
        let core_lookaheads = groups.get(&core).cloned().unwrap_or_default();
        // 该 core 的所有 lookahead 一起传播：
        // FIRST(β a) = FIRST(β)，β 可空时再并上整组 lookahead
        let suffix: Vec<String> = rhs[(core.dot as usize + 1)..].to_vec();
        let (beta_first, beta_nullable) =
            lr1_first_of_sequence(&suffix, nonterm_set, first);
        let mut new_lookaheads = beta_first;
        if beta_nullable {
            new_lookaheads.extend(core_lookaheads);
        }
        let target_count = productions_of(rules, symbol).len();
        for index in 0..target_count {
            let next = LrItem {
                lhs: symbol.clone(),
                prod: index as i32,
                dot: 0,
            };
            let target = groups.entry(next.clone()).or_default();
            let before = target.len();
            target.extend(new_lookaheads.iter().cloned());
            // lookahead 集合变大才需要重新入队传播
            if target.len() != before {
                pending.push(next);
            }
        }
    }
    let mut result = BTreeSet::new();
    for (core, tokens) in &groups {
        for token in tokens {
            result.insert(Lr1Item {
                lhs: core.lhs.clone(),
                prod: core.prod,
                dot: core.dot,
                lookahead: token.clone(),
            });
        }
    }
    result
}

/// LR(1) GOTO 转移（空集表示无转移）。
pub fn lr1_goto(
    items: &BTreeSet<Lr1Item>,
    symbol: &str,
    rules: &Rules,
    nonterm_set: &BTreeSet<String>,
    first: &BTreeMap<String, BTreeSet<String>>,
) -> BTreeSet<Lr1Item> {
    let mut moved = BTreeSet::new();
    for item in items {
        let rhs = rhs_of(rules, &item.lhs, item.prod);
        if (item.dot as usize) < rhs.len() && rhs[item.dot as usize] == symbol {
            moved.insert(Lr1Item {
                lhs: item.lhs.clone(),
                prod: item.prod,
                dot: item.dot + 1,
                lookahead: item.lookahead.clone(),
            });
        }
    }
    if moved.is_empty() {
        return BTreeSet::new();
    }
    lr1_closure(moved, rules, nonterm_set, first)
}

/// 把「规范 LR(1) 项集」原样转成 core -> lookahead 形式（不合并）。
pub fn lr1_to_canonical_states(lr1_states: &[BTreeSet<Lr1Item>]) -> Vec<LalrState> {
    lr1_states
        .iter()
        .map(|lr1_state| {
            let mut state = LalrState::default();
            for item in lr1_state {
                state
                    .items
                    .entry(LrItem {
                        lhs: item.lhs.clone(),
                        prod: item.prod,
                        dot: item.dot,
                    })
                    .or_default()
                    .insert(item.lookahead.clone());
            }
            state
        })
        .collect()
}

// 同心合并阶段：以 LR(0) core 集合为键复用状态，同键状态的 lookahead 取并集。
/// 合并同心项集，返回（合并后的 LALR 状态列表, LR(1) -> LALR 状态映射）。
pub fn lalr_merge_states(
    lr1_states: &[BTreeSet<Lr1Item>],
) -> (Vec<LalrState>, Vec<i32>) {
    let mut core_ids: BTreeMap<BTreeSet<LrItem>, i32> = BTreeMap::new();
    let mut out_states: Vec<LalrState> = Vec::new();
    let mut out_state_map: Vec<i32> = Vec::new();
    for lr1_state in lr1_states {
        // 计算该状态的 core，用于查表合并
        let mut core: BTreeSet<LrItem> = BTreeSet::new();
        let mut merged: BTreeMap<LrItem, BTreeSet<String>> = BTreeMap::new();
        for item in lr1_state {
            let key = LrItem {
                lhs: item.lhs.clone(),
                prod: item.prod,
                dot: item.dot,
            };
            core.insert(key.clone());
            merged.entry(key).or_default().insert(item.lookahead.clone());
        }
        let mapped = match core_ids.get(&core) {
            Some(existing) => {
                // 已存在同 core 的状态：合并 lookahead
                let target = &mut out_states[*existing as usize];
                for (item, tokens) in &merged {
                    target
                        .items
                        .entry(item.clone())
                        .or_default()
                        .extend(tokens.iter().cloned());
                }
                *existing
            }
            None => {
                // 新 core：分配新状态编号
                let new_id = out_states.len() as i32;
                core_ids.insert(core, new_id);
                let mut state = LalrState::default();
                state.items = merged;
                out_states.push(state);
                new_id
            }
        };
        out_state_map.push(mapped);
    }
    (out_states, out_state_map)
}

/// 把 LALR 项集渲染成一行文本（每个 core 带 lookahead 集合）。
pub fn lalr_state_text(state: &LalrState, rules: &Rules) -> String {
    let mut joined = String::new();
    for (item, lookaheads) in &state.items {
        let mut rhs = rhs_of(rules, &item.lhs, item.prod).to_vec();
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
        if !joined.is_empty() {
            joined.push_str(", ");
        }
        joined.push_str(&format!(
            "({} -> {}, {{{}}})",
            item.lhs, joined_rhs, lookaheads_text
        ));
    }
    format!("[{}]", joined)
}

// 建表阶段：移进项按转移表写 Shift，增广起始项写 Accept，其余完整项按
// lookahead 写 Reduce，非终结符转移写入 GOTO 表；冲突交给 LrRecorder 消解。
/// 基于合并后的 LALR 项集构造 ACTION / GOTO 表。
#[allow(clippy::too_many_arguments)]
pub fn build_lalr_style_tables(
    states: &[LalrState],
    transitions: &BTreeMap<(i32, String), i32>,
    rules: &Rules,
    terminals: &[String],
    nonterms: &[String],
    start: &str,
    priority: &PriorityConfig,
    label: &str,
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
            Some(state) => lalr_state_text(state, rules),
            None => fatal_internal("状态编号越界（内部一致性错误）"),
        }
    };
    {
        let action = &mut out.action;
        let resolutions = &mut out.resolutions;
        let unresolved = &mut out.unresolved;
        let warnings = &mut out.warnings;
        let mut recorder = make_lr_recorder(
            label,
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
            for (item, lookaheads) in &states[state_id].items {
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
                for token in lookaheads {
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
        append_reduce_reduce_warning(
            label,
            &out.resolutions,
            resolutions_before,
            &mut out.warnings,
        );
    }
}

/// 构造 LR(1) 项集族（整数项编号 + 位集的快速构造，输出旧 [`Lr1Item`] 集合）。
pub fn lr1_build_automaton(
    rules: &Rules,
    nonterm_set: &BTreeSet<String>,
    start: &str,
    first: &BTreeMap<String, BTreeSet<String>>,
    out_states: &mut Vec<BTreeSet<Lr1Item>>,
    out_transitions: &mut BTreeMap<(i32, String), i32>,
) {
    // 整数项编号 + 位集的快速构造；状态编号可能与旧实现不同，但项集语义一致。
    let terminals = collect_terminals_for_lr1(rules, nonterm_set, first);
    let mut fast_states: Vec<CanonState> = Vec::new();
    build_canonical_lr1(
        rules,
        nonterm_set,
        start,
        first,
        &terminals,
        &mut fast_states,
        out_transitions,
    );
    canonical_to_lr1_items(&fast_states, rules, &terminals, out_states);
}

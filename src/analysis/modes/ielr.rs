//! IELR(1)：LALR 项集 + 冲突驱动的状态拆分、ACTION/GOTO 表与报告。
//!
//! 实现思路（与 Denny & Malloy 的 IELR(1) 同源，按本仓库的规模做了裁剪）：
//!
//! 1. 构造规范 LR(1) 自动机（[`crate::analysis::lr1_detail`]），按 LR(0)
//!    core 合并得到 LALR 状态；
//! 2. 用合并后的 lookahead 建表。若没有未消解的归约/归约冲突，说明该文法
//!    就是 LALR(1)，直接输出与 LALR 完全一致的表；
//! 3. 否则做冲突驱动的状态拆分：把触发冲突的 LALR 状态按「各 LR(1) 子状态
//!    在该 Token 上启用的归约项」分组，再对分组做 goto 一致性细化
//!    （partition refinement），得到一个新的、更细的等价类划分；
//! 4. 用细分后的划分重建 lookahead 与 ACTION/GOTO 表，重复 3–4 直到没有
//!    未消解冲突（或划分已细到规范 LR(1)，此时仍冲突说明文法不是 LR(1)）。
//!
//! 对应 C++ `analysis_ielr.cpp`。

use std::collections::{BTreeMap, BTreeSet};

use super::{
    append_action_goto_sections, append_conflict_section, append_first_section,
    append_productions_section, join_lines, push_productions,
};
use crate::analysis::detail::{check_unresolved_conflicts_for_mode, prepare_lr_analysis};
use crate::analysis::lr_fast::build_lalr;
use crate::analysis::lr1_detail::{
    build_lalr_style_tables, lalr_merge_states, lr1_build_automaton,
};
use crate::analysis::{AnalysisResult, IelrSplit, LalrState, Lr1Item, LrConflict, LrItem};
use crate::error::Result;
use crate::grammar_types::{Grammar, PriorityConfig};

/// 规则表简写。
type RuleMap = crate::analysis::detail::Rules;

/// 按规则表顺序给 LR(0) 项编号（与快速 LR 自动机的 core 编号一致）。
fn build_core_ids(rules: &RuleMap) -> BTreeMap<LrItem, i32> {
    let mut ids = BTreeMap::new();
    for (lhs, productions) in rules {
        for prod in 0..productions.len() {
            let length = productions[prod].rhs.len();
            for dot in 0..=length {
                let id = ids.len() as i32;
                ids.insert(
                    LrItem {
                        lhs: lhs.clone(),
                        prod: prod as i32,
                        dot: dot as i32,
                    },
                    id,
                );
            }
        }
    }
    ids
}

/// 判断项是否已完成（圆点在末尾）。
fn is_complete_item(item: &LrItem, rules: &RuleMap) -> bool {
    let rhs = crate::analysis::detail::rhs_of(rules, &item.lhs, item.prod);
    item.dot as usize >= rhs.len()
}

/// 预计算所有「圆点在末尾」的 core 编号。
fn build_complete_cores(rules: &RuleMap, core_ids: &BTreeMap<LrItem, i32>) -> BTreeSet<i32> {
    let mut result = BTreeSet::new();
    for (item, id) in core_ids {
        if is_complete_item(item, rules) {
            result.insert(*id);
        }
    }
    result
}

/// 给所有文法符号按字典序编号（终结符与非终结符共用一套编号）。
fn build_symbol_ids(
    terminals: &[String],
    nonterms: &[String],
) -> BTreeMap<String, i32> {
    let mut names: BTreeSet<String> = terminals.iter().cloned().collect();
    names.extend(nonterms.iter().cloned());
    let mut ids = BTreeMap::new();
    for name in names {
        ids.insert(name.clone(), ids.len() as i32);
    }
    ids
}

/// 把单个项渲染成 "(lhs -> a . b)"。
fn item_text(item: &LrItem, rules: &RuleMap) -> String {
    let mut rhs = crate::analysis::detail::rhs_of(rules, &item.lhs, item.prod).to_vec();
    let position = std::cmp::min(item.dot as usize, rhs.len());
    rhs.insert(position, ".".to_string());
    let mut joined = format!("{} ->", item.lhs);
    for symbol in &rhs {
        joined.push(' ');
        joined.push_str(symbol);
    }
    format!("({})", joined)
}

/// 单个 LR(1) 子状态在某个 Token 上启用的归约项。
fn enabled_reductions(
    items: &BTreeSet<Lr1Item>,
    token: &str,
    core_ids: &BTreeMap<LrItem, i32>,
    complete_cores: &BTreeSet<i32>,
) -> Vec<i32> {
    let mut enabled = Vec::new();
    for item in items {
        if item.lookahead != token {
            continue;
        }
        if let Some(core) = core_ids.get(&LrItem {
            lhs: item.lhs.clone(),
            prod: item.prod,
            dot: item.dot,
        }) {
            if complete_cores.contains(core) {
                enabled.push(*core);
            }
        }
    }
    enabled
}

/// 合并状态里在该 Token 上可归约的完成项（用于说明冲突）。
fn reduced_items_in_block(
    state: &LalrState,
    token: &str,
    rules: &RuleMap,
) -> Vec<LrItem> {
    let mut result = Vec::new();
    for (item, lookaheads) in &state.items {
        if is_complete_item(item, rules) && lookaheads.contains(token) {
            result.push(item.clone());
        }
    }
    result
}

/// 由「规范 LR(1) 状态 -> 块编号」的划分重建 quotient 状态与转移。
fn build_quotient(
    lr1_states: &[BTreeSet<Lr1Item>],
    lr1_transitions: &BTreeMap<(i32, String), i32>,
    block_of: &[i32],
    block_count: i32,
    out_states: &mut Vec<LalrState>,
    out_transitions: &mut BTreeMap<(i32, String), i32>,
) {
    out_states.clear();
    out_states.resize(block_count as usize, LalrState::default());
    for (state_id, lr1_state) in lr1_states.iter().enumerate() {
        let Some(&block) = block_of.get(state_id) else {
            continue;
        };
        let Some(target) = out_states.get_mut(block as usize) else {
            continue;
        };
        for item in lr1_state {
            target
                .items
                .entry(LrItem {
                    lhs: item.lhs.clone(),
                    prod: item.prod,
                    dot: item.dot,
                })
                .or_default()
                .insert(item.lookahead.clone());
        }
    }
    out_transitions.clear();
    for ((from_state, symbol), to_state) in lr1_transitions {
        let (Some(&from), Some(&to)) = (
            block_of.get(*from_state as usize),
            block_of.get(*to_state as usize),
        ) else {
            continue;
        };
        out_transitions.insert((from, symbol.clone()), to);
    }
}

/// 把划分细化到对 goto 稳定（同块状态的每个符号后继必须在同一块）。
///
/// 这是 Moore 式的 partition refinement：只有保证「同块状态的后继也同块」，
/// 块级 goto 才是良定义的，合并出来的 lookahead 才等于该块内 LR(1) 子状态
/// lookahead 的并集。
fn stabilize_partition(
    _lr1_states: &[BTreeSet<Lr1Item>],
    lr1_transitions: &BTreeMap<(i32, String), i32>,
    block_of: &mut Vec<i32>,
    block_count: &mut i32,
    symbol_ids: &BTreeMap<String, i32>,
) {
    let mut successors: Vec<Vec<(i32, i32)>> = vec![Vec::new(); block_of.len()];
    for ((from_state, symbol), to_state) in lr1_transitions {
        if let (Some(symbol_id), Some(slot)) = (
            symbol_ids.get(symbol),
            successors.get_mut(*from_state as usize),
        ) {
            slot.push((*symbol_id, *to_state));
        }
    }
    let mut changed = true;
    while changed {
        changed = false;
        let mut members: BTreeMap<i32, Vec<i32>> = BTreeMap::new();
        for (state_id, block) in block_of.iter().enumerate() {
            members.entry(*block).or_default().push(state_id as i32);
        }
        for (block, states_in_block) in &members {
            if states_in_block.len() <= 1 {
                continue;
            }
            let mut groups: BTreeMap<Vec<(i32, i32)>, Vec<i32>> = BTreeMap::new();
            for state_id in states_in_block {
                let mut key: Vec<(i32, i32)> = Vec::new();
                if let Some(edges) = successors.get(*state_id as usize) {
                    for (symbol_id, successor) in edges {
                        if let Some(&block) = block_of.get(*successor as usize) {
                            key.push((*symbol_id, block));
                        }
                    }
                }
                groups.entry(key).or_default().push(*state_id);
            }
            if groups.len() <= 1 {
                continue;
            }
            changed = true;
            let mut first = true;
            for (_, group) in &groups {
                let id = if first { *block } else { *block_count };
                if !first {
                    *block_count += 1;
                }
                first = false;
                for state_id in group {
                    if let Some(slot) = block_of.get_mut(*state_id as usize) {
                        *slot = id;
                    }
                }
            }
        }
    }
}

/// 按「该 Token 上启用的归约项集合」拆分一个块。
///
/// 返回是否发生了拆分；无法再拆返回 false。
fn split_block_on_token(
    block_of: &mut Vec<i32>,
    block_count: &mut i32,
    lr1_states: &[BTreeSet<Lr1Item>],
    block: i32,
    token: &str,
    core_ids: &BTreeMap<LrItem, i32>,
    complete_cores: &BTreeSet<i32>,
) -> bool {
    let mut members: Vec<i32> = Vec::new();
    for (state_id, owner) in block_of.iter().enumerate() {
        if *owner == block {
            members.push(state_id as i32);
        }
    }
    let mut groups: BTreeMap<Vec<i32>, Vec<i32>> = BTreeMap::new();
    for state_id in &members {
        let enabled = match lr1_states.get(*state_id as usize) {
            Some(state) => enabled_reductions(state, token, core_ids, complete_cores),
            None => Vec::new(),
        };
        groups.entry(enabled).or_default().push(*state_id);
    }
    if groups.len() <= 1 {
        return false;
    }
    let mut first = true;
    for (_, group) in &groups {
        let id = if first { block } else { *block_count };
        if !first {
            *block_count += 1;
        }
        first = false;
        for state_id in group {
            if let Some(slot) = block_of.get_mut(*state_id as usize) {
                *slot = id;
            }
        }
    }
    true
}

/// 是否还存在未消解的归约/归约冲突。
fn has_reduce_reduce_conflict(conflicts: &[LrConflict]) -> bool {
    conflicts.iter().any(|entry| entry.kind == "归约/归约冲突")
}

/// 取第一个未消解的归约/归约冲突。
fn first_reduce_reduce_conflict(conflicts: &[LrConflict]) -> Option<&LrConflict> {
    conflicts
        .iter()
        .find(|entry| entry.kind == "归约/归约冲突")
}

/// IELR(1) 分析：LALR 快速路径 + 冲突驱动的状态拆分。
///
/// 先用 LALR 建表；若没有未消解归约/归约冲突就直接返回。否则构造规范 LR(1)
/// 自动机，按「该 Token 上启用的归约项」拆分冲突状态，再做 goto 一致的划分
/// 细化并重建表，直至冲突消失或达到规范 LR(1)。
///
/// # Errors
/// 拆分到规范 LR(1) 后仍有未消解冲突且未用 `%expect` 放行时返回错误。
pub fn ielr_analyze(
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
        crate::analysis::IELR_START_SYMBOL,
        "ielr",
        out,
        &mut nonterm_set,
    );
    let start = out.grammar.start.clone();

    // P3 快速路径：先用 LR(0) + lookahead 传播构造 LALR 表。只有真的出现
    // 未消解归约/归约冲突时才退回自动机拆分流程。
    let mut lalr_states: Vec<LalrState> = Vec::new();
    let mut lalr_transitions: BTreeMap<(i32, String), i32> = BTreeMap::new();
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
            &mut lalr_states,
            &mut lalr_transitions,
        );
    }
    out.ielr_lalr_state_count = lalr_states.len() as i32;
    out.lr1_state_count = lalr_states.len() as i32;
    out.has_follow = false;

    // 建表只读写 action / goto_table / resolutions / unresolved / warnings，
    // 其余字段（文法、FIRST、状态族等）在整轮拆分里不变。复用同一个
    // candidate，每轮只重置这些字段，避免反复深拷贝整个 AnalysisResult。
    let mut candidate = out.clone();
    let warnings_base = out.warnings.clone();
    let reset_probe = |candidate: &mut AnalysisResult| {
        candidate.action.clear();
        candidate.goto_table.clear();
        candidate.resolutions.clear();
        candidate.unresolved.clear();
        candidate.warnings = warnings_base.clone();
    };
    reset_probe(&mut candidate);
    {
        let rules = candidate.grammar.rules.clone();
        let terminals = candidate.terminals.clone();
        let nonterms = candidate.nonterms.clone();
        let start = candidate.grammar.start.clone();
        build_lalr_style_tables(
            &lalr_states,
            &lalr_transitions,
            &rules,
            &terminals,
            &nonterms,
            &start,
            &normalized,
            "IELR",
            &mut candidate,
            false,
        );
    }
    let needs_split = has_reduce_reduce_conflict(&candidate.unresolved);

    if !needs_split {
        out.lalr_states = lalr_states;
        out.transitions = lalr_transitions;
        out.action = candidate.action;
        out.goto_table = candidate.goto_table;
        out.resolutions = candidate.resolutions;
        out.unresolved = candidate.unresolved;
        out.warnings = candidate.warnings;
    } else {
        let core_ids = build_core_ids(&out.grammar.rules);
        let complete_cores = build_complete_cores(&out.grammar.rules, &core_ids);
        let symbol_ids = build_symbol_ids(&out.terminals, &out.nonterms);
        let mut lr1_states: Vec<BTreeSet<Lr1Item>> = Vec::new();
        let mut lr1_transitions: BTreeMap<(i32, String), i32> = BTreeMap::new();
        {
            let rules = out.grammar.rules.clone();
            let first = out.first.clone();
            lr1_build_automaton(
                &rules,
                &nonterm_set,
                &start,
                &first,
                &mut lr1_states,
                &mut lr1_transitions,
            );
        }
        out.lr1_state_count = lr1_states.len() as i32;

        let (merged_states, state_map) = lalr_merge_states(&lr1_states);
        out.ielr_lalr_state_count = merged_states.len() as i32;

        // 冲突驱动拆分阶段：划分表示「LR(1) 状态 -> 块编号」，初始为 LALR
        // （按 core 合并），随后按冲突 Token 细分并稳定化到 goto 一致。
        let mut block_of = state_map.clone();
        let mut block_count = merged_states.len() as i32;
        let mut states: Vec<LalrState> = Vec::new();
        let mut transitions: BTreeMap<(i32, String), i32> = BTreeMap::new();
        build_quotient(
            &lr1_states,
            &lr1_transitions,
            &block_of,
            block_count,
            &mut states,
            &mut transitions,
        );
        // 块 -> 原始 LALR 状态：拆分后增量刷新，避免每个冲突都全量扫 blockOf。
        let mut ancestor_of_block: Vec<i32> = vec![-1; block_count as usize];
        let refresh_ancestors = |ancestor_of_block: &mut Vec<i32>,
                                 block_of: &[i32],
                                 block_count: i32,
                                 state_map: &[i32]| {
            // 块数会在每次拆分后增长，必须按当前 blockCount 重新分配而不是只 fill。
            ancestor_of_block.clear();
            ancestor_of_block.resize(block_count as usize, -1);
            for (state_id, block) in block_of.iter().enumerate() {
                let Some(slot) = ancestor_of_block.get_mut(*block as usize) else {
                    continue;
                };
                if *slot < 0 {
                    if let Some(&ancestor) = state_map.get(state_id) {
                        *slot = ancestor;
                    }
                }
            }
        };
        refresh_ancestors(&mut ancestor_of_block, &block_of, block_count, &state_map);

        // 用当前划分建一次表；有未消解的归约/归约冲突就拆分再试。
        let rebuild = |candidate: &mut AnalysisResult,
                           states: &[LalrState],
                           transitions: &BTreeMap<(i32, String), i32>| {
            reset_probe(candidate);
            let rules = candidate.grammar.rules.clone();
            let terminals = candidate.terminals.clone();
            let nonterms = candidate.nonterms.clone();
            let start = candidate.grammar.start.clone();
            build_lalr_style_tables(
                states,
                transitions,
                &rules,
                &terminals,
                &nonterms,
                &start,
                &normalized,
                "IELR",
                candidate,
                // 探测阶段不就地决策归约/归约冲突：要看见它们
                // 才知道哪些状态该拆分
                false,
            );
        };
        rebuild(&mut candidate, &states, &transitions);

        // 拆分触发原因（按拆分前的 LALR 状态编号记录，供报告使用）。
        let mut split_reasons: Vec<String> = vec![String::new(); merged_states.len()];
        let mut split_tokens: Vec<String> = vec![String::new(); merged_states.len()];
        let mut split_kinds: Vec<String> = vec![String::new(); merged_states.len()];
        let rules = candidate.grammar.rules.clone();
        // 取出冲突数据（克隆）再处理：candidate 在循环体内要被 rebuild 可变借用
        let mut conflict_opt = first_reduce_reduce_conflict(&candidate.unresolved)
            .map(|conflict| (conflict.state, conflict.token.clone(), conflict.kind.clone()));
        while let Some((block, token, kind)) = conflict_opt {
            let ancestor = ancestor_of_block.get(block as usize).copied().unwrap_or(-1);
            if ancestor >= 0 {
                if let (Some(reason), Some(split_token), Some(split_kind)) = (
                    split_reasons.get_mut(ancestor as usize),
                    split_tokens.get_mut(ancestor as usize),
                    split_kinds.get_mut(ancestor as usize),
                ) {
                    if reason.is_empty() {
                        let items = match states.get(block as usize) {
                            Some(state) => reduced_items_in_block(state, &token, &rules),
                            None => Vec::new(),
                        };
                        let mut detail = String::new();
                        for (index, item) in items.iter().enumerate() {
                            if index != 0 {
                                detail.push_str(" 与 ");
                            }
                            detail.push_str(&item_text(item, &rules));
                        }
                        *reason = format!(
                            "合并自不同 LR(1) 上下文的项在该 Token 上同时可归约（{}），拆分后各子状态只保留自己的 lookahead",
                            detail
                        );
                        *split_token = token.clone();
                        *split_kind = kind.clone();
                    }
                }
            }
            if !split_block_on_token(
                &mut block_of,
                &mut block_count,
                &lr1_states,
                block,
                &token,
                &core_ids,
                &complete_cores,
            ) {
                // 划分已细到规范 LR(1) 仍冲突：文法不是 LR(1)，交给最终校验报错。
                break;
            }
            stabilize_partition(
                &lr1_states,
                &lr1_transitions,
                &mut block_of,
                &mut block_count,
                &symbol_ids,
            );
            build_quotient(
                &lr1_states,
                &lr1_transitions,
                &block_of,
                block_count,
                &mut states,
                &mut transitions,
            );
            rebuild(&mut candidate, &states, &transitions);
            refresh_ancestors(&mut ancestor_of_block, &block_of, block_count, &state_map);
            conflict_opt = first_reduce_reduce_conflict(&candidate.unresolved)
                .map(|conflict| (conflict.state, conflict.token.clone(), conflict.kind.clone()));
        }

        out.lalr_states = states;
        out.transitions = transitions;
        // 拆分到头还剩下的归约/归约冲突（也就是「规范 LR(1) 都解不掉」的二义）：
        // 最后一遍按 yacc 惯例就地选一条产生式并给大警告，而不是直接报错。
        if has_reduce_reduce_conflict(&candidate.unresolved) {
            reset_probe(&mut candidate);
            let rules = candidate.grammar.rules.clone();
            let terminals = candidate.terminals.clone();
            let nonterms = candidate.nonterms.clone();
            let start = candidate.grammar.start.clone();
            build_lalr_style_tables(
                &out.lalr_states,
                &out.transitions,
                &rules,
                &terminals,
                &nonterms,
                &start,
                &normalized,
                "IELR",
                &mut candidate,
                true,
            );
        }
        out.action = candidate.action;
        out.goto_table = candidate.goto_table;
        out.resolutions = candidate.resolutions;
        out.unresolved = candidate.unresolved;
        out.warnings = candidate.warnings;

        // 汇总拆分记录：每个被拆开的 LALR 状态一行。
        let mut parts_by_lalr: BTreeMap<i32, Vec<i32>> = BTreeMap::new();
        for block in 0..block_count {
            parts_by_lalr
                .entry(ancestor_of_block[block as usize])
                .or_default()
                .push(block);
        }
        for (lalr_state, parts) in &parts_by_lalr {
            if parts.len() <= 1 {
                continue;
            }
            let index = *lalr_state as usize;
            let split_token = split_tokens.get(index).cloned().unwrap_or_default();
            let split_kind = split_kinds.get(index).cloned().unwrap_or_default();
            let split_reason = split_reasons.get(index).cloned().unwrap_or_default();
            let split = IelrSplit {
                lalr_state: *lalr_state,
                parts: parts.clone(),
                token: split_token,
                kind: if split_kind.is_empty() {
                    "归约/归约冲突".to_string()
                } else {
                    split_kind
                },
                reason: if split_reason.is_empty() {
                    "为保持 goto 转移一致，随相关状态一起细分".to_string()
                } else {
                    split_reason
                },
            };
            out.ielr_splits.push(split);
        }
    }

    check_unresolved_conflicts_for_mode("IELR(1)", out, out.teach)?;
    push_productions(out);
    Ok(())
}

/// 渲染 IELR(1) 报告（含状态拆分记录）。
pub fn format_ielr_report(analysis: &AnalysisResult) -> String {
    let mut lines: Vec<String> = Vec::new();
    lines.push(
        "[生成模式] IELR(1)：LALR 项集 + 冲突驱动的状态拆分（按需拆分，表规模接近 LALR）"
            .to_string(),
    );
    lines.push(String::new());
    append_productions_section(analysis, &mut lines);
    append_first_section(analysis, &mut lines);
    lines.push(String::new());
    lines.push("[IELR 自动机]".to_string());
    lines.push(format!(
        "LALR 状态数 = {}，拆分后 IELR 状态数 = {}，规范 LR(1) 状态数 = {}，ACTION 表项数 = {}，GOTO 转移数 = {}",
        analysis.ielr_lalr_state_count,
        analysis.lalr_states.len(),
        analysis.lr1_state_count,
        analysis.action.len(),
        analysis.transitions.len()
    ));
    lines.push(String::new());
    lines.push("[IELR 状态拆分]".to_string());
    if analysis.ielr_splits.is_empty() {
        lines.push(
            "（未发生拆分：该文法的 LALR 表已无未消解冲突，IELR 表与 LALR 等价）".to_string(),
        );
    } else {
        for split in &analysis.ielr_splits {
            let mut parts = String::new();
            for part in &split.parts {
                if !parts.is_empty() {
                    parts.push_str(", ");
                }
                parts.push_str(&format!("I{}", part));
            }
            lines.push(format!(
                "LALR 状态 I{} -> {}：Token {} 上的{}；{}",
                split.lalr_state, parts, split.token, split.kind, split.reason
            ));
        }
    }
    lines.push(String::new());
    append_action_goto_sections(analysis, analysis.lalr_states.len(), &mut lines);
    lines.push(String::new());
    append_conflict_section(analysis, &mut lines);
    join_lines(&lines)
}

/// 渲染 IELR 状态、项集（带 lookahead）、GOTO 转移与状态拆分记录。
pub fn format_ielr_automaton(analysis: &AnalysisResult) -> String {
    let mut lines: Vec<String> = Vec::new();
    lines.push("[IELR 项集族]".to_string());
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
    lines.push(String::new());
    lines.push("[IELR 状态拆分]".to_string());
    if analysis.ielr_splits.is_empty() {
        lines.push("（未发生拆分）".to_string());
    } else {
        for split in &analysis.ielr_splits {
            let mut parts = String::new();
            for part in &split.parts {
                if !parts.is_empty() {
                    parts.push_str(", ");
                }
                parts.push_str(&format!("I{}", part));
            }
            lines.push(format!(
                "LALR 状态 I{} -> {}：Token {} 上的{}；{}",
                split.lalr_state, parts, split.token, split.kind, split.reason
            ));
        }
    }
    join_lines(&lines)
}

/// 渲染 IELR 的 ACTION / GOTO 矩阵（同 SLR 的表格实现）。
pub fn format_ielr_tables(analysis: &AnalysisResult) -> String {
    super::slr::format_slr_tables(analysis)
}

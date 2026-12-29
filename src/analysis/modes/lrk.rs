//! LR(k) / LALR(k) / SLR(k)：k 元组展望符的模式入口与报告。
//!
//! 对应 C++ `analysis_lrk.cpp` 的 `Analysis::lrkAnalyze` / `lalrkAnalyze` /
//! `Analysis::slrkAnalyze`（analysis_slrk.cpp）与报告函数。三种模式共用
//! 家族报告：LR(k) 不合并、LALR(k) 同心合并、SLR(k) 用 FOLLOW_k 展望符。

use std::collections::BTreeSet;

use super::{
    append_conflict_section, append_first_section, append_productions_section, join_lines,
    push_productions,
};
use crate::analysis::detail::{
    check_unresolved_conflicts_for_mode, compute_follow, prepare_lr_analysis,
};
use crate::analysis::lr1_detail::{lalr_merge_states, lr1_to_canonical_states};
use crate::analysis::lrk_detail::{
    build_lrk_style_tables, compute_first_k, compute_follow_k, lrk_build_automaton,
};
use crate::analysis::detail::lr0_build_automaton;
use crate::analysis::{AnalysisResult, LalrState};
use crate::error::Result;
use crate::grammar_types::{Grammar, PriorityConfig};

/// 模式标签：LR(2) / LALR(2)。
fn lookahead_label(name: &str, k: i32) -> String {
    format!("{}({})", name, k)
}

/// LR(k) 分析：规范 LR(k) 项集族（不合并同心状态）。
///
/// 先计算 FIRST_k，再构造规范 LR(k) 自动机，并按 k 元组展望符建立两层
/// ACTION / GOTO 表。
///
/// # Errors
/// 建表后出现未消解冲突且 `%expect` 与冲突数不一致时返回错误。
pub fn lrk_analyze(
    grammar: &Grammar,
    tokens: &[String],
    lookahead_k: i32,
    priority: Option<&PriorityConfig>,
    teach: bool,
    out: &mut AnalysisResult,
) -> Result<()> {
    let normalized = priority.cloned().unwrap_or_default();
    out.teach = teach;
    out.priority = normalized.clone();
    let k = lookahead_k.max(1);
    out.lookahead_k = k;
    let mut nonterm_set = BTreeSet::new();
    prepare_lr_analysis(
        grammar,
        tokens,
        crate::analysis::LRK_START_SYMBOL,
        "lrk",
        out,
        &mut nonterm_set,
    );
    let start = out.grammar.start.clone();
    // FIRST_k 不动点阶段：为 k 元组展望符提供前缀集合
    let first_k = {
        let rules = out.grammar.rules.clone();
        let terminals = out.terminals.clone();
        let nonterms = out.nonterms.clone();
        compute_first_k(&rules, &terminals, &nonterms, k)
    };
    // 规范 LR(k) 自动机阶段：符号按字典序、状态广度优先编号
    let (states, transitions) = {
        let rules = out.grammar.rules.clone();
        compute_automaton(&rules, &nonterm_set, &start, k, &first_k)
    };
    out.lr1_state_count = states.len() as i32;
    out.lalr_states = lr1_to_canonical_states(&states);
    out.transitions = transitions;
    out.has_follow = false;
    out.first_k = first_k;
    let label = lookahead_label("LR", k);
    build_tables(out, &start, k, &normalized, &label);
    // 与 LR(1) / LR(0) 一样：只报不中止，冲突留给报告的 [未消解冲突]
    check_unresolved_conflicts_for_mode(&label, out, true)?;
    push_productions(out);
    Ok(())
}

/// LALR(k) 分析：规范 LR(k) 项集 + 同心合并。
///
/// 在规范 LR(k) 自动机上按 LR(0) core 合并同心状态，同步改写转移表后再建表。
///
/// # Errors
/// 建表后出现未消解冲突且 `%expect` 与冲突数不一致时返回错误。
pub fn lalrk_analyze(
    grammar: &Grammar,
    tokens: &[String],
    lookahead_k: i32,
    priority: Option<&PriorityConfig>,
    teach: bool,
    out: &mut AnalysisResult,
) -> Result<()> {
    let normalized = priority.cloned().unwrap_or_default();
    out.teach = teach;
    out.priority = normalized.clone();
    let k = lookahead_k.max(1);
    out.lookahead_k = k;
    let mut nonterm_set = BTreeSet::new();
    prepare_lr_analysis(
        grammar,
        tokens,
        crate::analysis::LALRK_START_SYMBOL,
        "lalrk",
        out,
        &mut nonterm_set,
    );
    let start = out.grammar.start.clone();
    // FIRST_k 不动点阶段：为 k 元组展望符提供前缀集合
    let first_k = {
        let rules = out.grammar.rules.clone();
        let terminals = out.terminals.clone();
        let nonterms = out.nonterms.clone();
        compute_first_k(&rules, &terminals, &nonterms, k)
    };
    // 规范 LR(k) 自动机阶段：符号按字典序、状态广度优先编号
    let (states, transitions) = {
        let rules = out.grammar.rules.clone();
        compute_automaton(&rules, &nonterm_set, &start, k, &first_k)
    };
    out.lr1_state_count = states.len() as i32;
    let (merged_states, state_map) = lalr_merge_states(&states);
    out.lalr_states = merged_states;
    let mut merged_transitions = std::collections::BTreeMap::new();
    for ((from_state, symbol), to_state) in &transitions {
        let (Some(&from), Some(&to)) = (
            state_map.get(*from_state as usize),
            state_map.get(*to_state as usize),
        ) else {
            continue;
        };
        merged_transitions.insert((from, symbol.clone()), to);
    }
    out.transitions = merged_transitions;
    out.has_follow = false;
    out.first_k = first_k;
    let label = lookahead_label("LALR", k);
    build_tables(out, &start, k, &normalized, &label);
    check_unresolved_conflicts_for_mode(&label, out, out.teach)?;
    push_productions(out);
    Ok(())
}

/// SLR(k) 分析：LR(0) 项集 + FOLLOW_k 展望符。
///
/// 先计算 FIRST_k / FOLLOW_k 与 LR(0) 自动机，再把完整项的展望符填成
/// FOLLOW_k(左部)。k = 1 时与 SLR(1) 等价；表的形状跟 LR(k) 一样是两层，
/// 产物层与 lrk 完全共用一份运行时。
///
/// # Errors
/// 建表后出现未消解冲突且 `%expect` 与冲突数不一致时返回错误。
pub fn slrk_analyze(
    grammar: &Grammar,
    tokens: &[String],
    lookahead_k: i32,
    priority: Option<&PriorityConfig>,
    teach: bool,
    out: &mut AnalysisResult,
) -> Result<()> {
    let normalized = priority.cloned().unwrap_or_default();
    out.teach = teach;
    out.priority = normalized.clone();
    let k = lookahead_k.max(1);
    out.lookahead_k = k;
    let mut nonterm_set = BTreeSet::new();
    prepare_lr_analysis(
        grammar,
        tokens,
        crate::analysis::SLRK_START_SYMBOL,
        "slrk",
        out,
        &mut nonterm_set,
    );
    let start = out.grammar.start.clone();
    let rules = out.grammar.rules.clone();
    let first_k = compute_first_k(
        &rules,
        &out.terminals,
        &out.nonterms,
        k,
    );
    let follow_k = compute_follow_k(&start, &rules, &out.nonterms, k, &first_k);
    // 1 Token 的 FOLLOW 也留着：报告与 %sync 同步都用得到
    out.follow = compute_follow(
        &start,
        &rules,
        &out.terminals,
        &out.nonterms,
        &out.first,
    );
    out.has_follow = true;
    let mut lr0_states = Vec::new();
    let mut transitions = std::collections::BTreeMap::new();
    lr0_build_automaton(
        &rules,
        &nonterm_set,
        &start,
        &mut lr0_states,
        &mut transitions,
    );
    // LR(0) 状态 -> 「core -> 展望符集合」：完整项的展望符就是 FOLLOW_k(左部)
    // （这正是 SLR 相对 LR 的简化），移进项不需要展望符；
    // 接受项由 buildLrkStyleTables 自己按 END^k 建列。
    // 与 C++ 一致：所有项都保留在映射里（移进项 / 接受项展望符为空集），
    // 这样项集族渲染时它们以 `, {}` 形式出现
    let mut states: Vec<LalrState> = Vec::new();
    for state in &lr0_states {
        let mut converted = LalrState::default();
        for item in &state.items {
            let rhs = crate::analysis::detail::rhs_of(&rules, &item.lhs, item.prod);
            if (item.dot as usize) < rhs.len() {
                converted.items.insert(item.clone(), BTreeSet::new());
                continue; // 移进项：展望符用不上
            }
            if item.lhs == start {
                converted.items.insert(item.clone(), BTreeSet::new());
                continue; // 接受项：buildLrkStyleTables 自己按 END^k 建列
            }
            let values = follow_k.get(&item.lhs).cloned().unwrap_or_default();
            converted.items.insert(item.clone(), values);
        }
        states.push(converted);
    }
    out.lalr_states = states;
    out.transitions = transitions;
    out.slr_states = lr0_states;
    out.first_k = first_k;
    out.follow_k = follow_k;
    let label = lookahead_label("SLR", k);
    build_tables(out, &start, k, &normalized, &label);
    check_unresolved_conflicts_for_mode(&label, out, out.teach)?;
    push_productions(out);
    Ok(())
}

/// 构造 LR(k) 自动机（抽出公共调用，避免借用冲突）。
fn compute_automaton(
    rules: &crate::analysis::detail::Rules,
    nonterm_set: &BTreeSet<String>,
    start: &str,
    k: i32,
    first_k: &std::collections::BTreeMap<String, BTreeSet<String>>,
) -> (
    Vec<BTreeSet<crate::analysis::Lr1Item>>,
    std::collections::BTreeMap<(i32, String), i32>,
) {
    let mut states = Vec::new();
    let mut transitions = std::collections::BTreeMap::new();
    lrk_build_automaton(rules, nonterm_set, start, k, first_k, &mut states, &mut transitions);
    (states, transitions)
}

/// 建表（抽出公共调用，避免借用冲突）。
fn build_tables(
    out: &mut AnalysisResult,
    start: &str,
    k: i32,
    normalized: &PriorityConfig,
    label: &str,
) {
    let states = out.lalr_states.clone();
    let transitions = out.transitions.clone();
    let rules = out.grammar.rules.clone();
    let terminals = out.terminals.clone();
    let nonterms = out.nonterms.clone();
    build_lrk_style_tables(
        &states,
        &transitions,
        &rules,
        &terminals,
        &nonterms,
        start,
        k,
        normalized,
        label,
        out,
        true,
    );
}

/// 渲染 LR(k) 家族报告（只差标题与「合并前后状态数」）。
pub fn format_lrk_family_report(
    analysis: &AnalysisResult,
    family: &str,
) -> String {
    let merged = family == "LALR";
    let k = analysis.lookahead_k.max(1);
    let mut lines: Vec<String> = Vec::new();
    if family == "SLR" {
        lines.push(format!(
            "[生成模式] SLR({})：LR(0) 项集 + FOLLOW_{} 集合",
            k, k
        ));
    } else if merged {
        lines.push(format!(
            "[生成模式] LALR({})：LR({}) 项集 + 同心项集合并 lookahead",
            k, k
        ));
    } else {
        lines.push(format!(
            "[生成模式] LR({})：规范 LR({}) 项集 + 按 {} 元组展望符归约（不合并同心状态）",
            k, k, k
        ));
    }
    lines.push(String::new());
    append_productions_section(analysis, &mut lines);
    append_first_section(analysis, &mut lines);
    lines.push(String::new());
    lines.push(format!(
        "[FIRST_{}]（长度 ≤ {} 的终结符串）",
        k, k
    ));
    for name in &analysis.nonterms {
        let mut joined = String::new();
        if let Some(values) = analysis.first_k.get(name) {
            for item in values {
                if !joined.is_empty() {
                    joined.push_str(", ");
                }
                let shown = if item.is_empty() {
                    "%empty".to_string()
                } else {
                    crate::analysis::lookahead_key_text(item)
                };
                joined.push_str(&shown);
            }
        }
        lines.push(format!("FIRST_{}({}) = {{ {} }}", k, name, joined));
    }
    lines.push(String::new());
    if !analysis.follow_k.is_empty() {
        lines.push(format!("[FOLLOW_{}]", k));
        for name in &analysis.nonterms {
            let mut joined = String::new();
            if let Some(values) = analysis.follow_k.get(name) {
                for item in values {
                    if !joined.is_empty() {
                        joined.push_str(", ");
                    }
                    joined.push_str(&crate::analysis::lookahead_key_text(item));
                }
            }
            lines.push(format!("FOLLOW_{}({}) = {{ {} }}", k, name, joined));
        }
        lines.push(String::new());
    }
    lines.push(format!(
        "[{}({}) 自动机]",
        family, k
    ));
    if merged {
        lines.push(format!(
            "LR({}) 状态数 = {}，合并后 LALR({}) 状态数 = {}，GOTO 转移数 = {}",
            k,
            analysis.lr1_state_count,
            k,
            analysis.lalr_states.len(),
            analysis.transitions.len()
        ));
    } else {
        lines.push(format!(
            "状态数 = {}（未合并），GOTO 转移数 = {}",
            analysis.lalr_states.len(),
            analysis.transitions.len()
        ));
    }
    lines.push(String::new());
    lines.push("[ACTION 表]".to_string());
    lines.push("（移进 / 接受：列是单个 Token）".to_string());
    append_action_single_token(analysis, &mut lines);
    if k > 1 {
        lines.push(String::new());
        lines.push(format!(
            "（归约：列是 {} 元组展望符；运行时先查这一层，查不到再查上面的移进）",
            k
        ));
        for (column, symbols) in analysis.lookahead_columns.iter().enumerate() {
            let joined = symbols.join(" ");
            let is_end_column =
                *symbols == vec!["END".to_string(); k as usize];
            lines.push(format!(
                "列 {} = {}{}",
                column,
                joined,
                if is_end_column { "（接受列）" } else { "" }
            ));
        }
        for state_id in 0..analysis.lalr_states.len() {
            for (key, column) in &analysis.lookahead_column_index {
                if let Some(entry) = analysis.action.get(&(state_id as i32, key.clone())) {
                    lines.push(format!(
                        "ACTION[{}, 列 {}] = {}",
                        state_id,
                        column,
                        crate::analysis::detail::slr_entry_text(entry)
                    ));
                }
            }
        }
    }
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
    append_conflict_section(analysis, &mut lines);
    join_lines(&lines)
}

/// 渲染移进 / 接受层的 ACTION 表（列 = 单个 Token）。
fn append_action_single_token(analysis: &AnalysisResult, lines: &mut Vec<String>) {
    for state_id in 0..analysis.lalr_states.len() {
        for token in &analysis.terminals {
            if let Some(entry) = analysis.action.get(&(state_id as i32, token.clone())) {
                lines.push(format!(
                    "ACTION[{}, {}] = {}",
                    state_id,
                    token,
                    crate::analysis::detail::slr_entry_text(entry)
                ));
            }
        }
    }
}

/// 渲染 LR(k) / LALR(k) / SLR(k) 的项集族（每个 core 带 k 元组展望符）。
pub fn format_lrk_family_automaton(analysis: &AnalysisResult) -> String {
    let family = match analysis.mode.as_str() {
        "lalrk" => "LALR",
        "slrk" => "SLR",
        _ => "LR",
    };
    let k = analysis.lookahead_k.max(1);
    let mut lines: Vec<String> = Vec::new();
    lines.push(format!("[{}({}) 项集族]", family, k));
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
                lookaheads_text
                    .push_str(&crate::analysis::lookahead_key_text(token));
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

/// 渲染 LR(k) 报告。
pub fn format_lrk_report(analysis: &AnalysisResult) -> String {
    format_lrk_family_report(analysis, "LR")
}

/// 渲染 LALR(k) 报告。
pub fn format_lalrk_report(analysis: &AnalysisResult) -> String {
    format_lrk_family_report(analysis, "LALR")
}

/// 渲染 SLR(k) 报告。
pub fn format_slrk_report(analysis: &AnalysisResult) -> String {
    format_lrk_family_report(analysis, "SLR")
}

/// 渲染 LR(k) 家族的两层 ACTION / GOTO 矩阵。
pub fn format_lrk_tables(analysis: &AnalysisResult) -> String {
    let k = analysis.lookahead_k.max(1);
    let family = if analysis.mode == "lalrk" {
        "LALR"
    } else if analysis.mode == "slrk" {
        "SLR"
    } else {
        "LR"
    };
    let mut lines: Vec<String> = Vec::new();
    lines.push(format!("[{}({}) ACTION / GOTO]", family, k));
    lines.push(String::new());
    lines.push("ACTION（移进 / 接受；行 = 状态，列 = 单个 Token）：".to_string());
    for state_id in 0..analysis.lalr_states.len() {
        let mut cells = String::new();
        for token in &analysis.terminals {
            let Some(entry) = analysis.action.get(&(state_id as i32, token.clone())) else {
                continue;
            };
            if !cells.is_empty() {
                cells.push_str("  ");
            }
            cells.push_str(&format!(
                "{}={}",
                token,
                crate::analysis::detail::slr_entry_text(entry)
            ));
        }
        lines.push(format!(
            "状态 {}：{}",
            state_id,
            if cells.is_empty() { "（无）" } else { &cells }
        ));
    }
    if k > 1 {
        lines.push(String::new());
        lines.push(format!(
            "ACTION（归约；列 = {} 元组展望符，先查这一层）：",
            k
        ));
        for state_id in 0..analysis.lalr_states.len() {
            let mut cells = String::new();
            for (column, symbols) in analysis.lookahead_columns.iter().enumerate() {
                let key = crate::analysis::lookahead_key_of(symbols);
                let Some(entry) = analysis.action.get(&(state_id as i32, key)) else {
                    continue;
                };
                if !cells.is_empty() {
                    cells.push_str("  ");
                }
                cells.push_str(&format!(
                    "列{}={}",
                    column,
                    crate::analysis::detail::slr_entry_text(entry)
                ));
            }
            if !cells.is_empty() {
                lines.push(format!("状态 {}：{}", state_id, cells));
            }
        }
    }
    lines.push(String::new());
    lines.push("GOTO：".to_string());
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
    join_lines(&lines)
}

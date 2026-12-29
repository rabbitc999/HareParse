//! LR 系各模式（LR(0) / SLR / LALR / LR(1)）的分析入口与报告渲染。
//!
//! 对应 C++ `analysis_lr0.cpp` / `analysis_slr.cpp` / `analysis_lalr.cpp` /
//! `analysis_lr1.cpp`。四个模式的 analyze 序列与报告结构高度相似，共享
//! 辅助放在这里；各模式文件只写自己特有的建表与报告差异。

/// DD：带回溯的递归下降分析与左递归检测。
pub mod dd;
/// GLR：图结构栈支持二义文法的多路径归约。
pub mod glr;
/// IELR：消除 LALR 不必要归约/归约冲突的 LR(1) 变体。
pub mod ielr;
/// LALR：向前看合并后的 LR(1) 分析表构造。
pub mod lalr;
/// LL(1) / LL(k) 分析与文法预处理。
pub mod ll;
/// LR(0) 项集与分析表构造。
pub mod lr0;
/// 规范 LR(1) 项集与分析表构造。
pub mod lr1;
/// LR(k) / SLR(k) / LALR(k) 家族分析与报告。
pub mod lrk;
/// SLR：基于 FOLLOW 的简单 LR(1) 分析表构造。
pub mod slr;

use std::collections::{BTreeMap, BTreeSet};

use crate::analysis::detail::{append_teaching_section, join_rhs, ordered_tokens};
use crate::analysis::{resolution_line, AnalysisResult};
use crate::grammar_types::EPSILON;

/// 把行列表拼成报告文本（末尾带换行）。
pub fn join_lines(lines: &[String]) -> String {
    let mut result = String::new();
    for (index, line) in lines.iter().enumerate() {
        if index != 0 {
            result.push('\n');
        }
        result.push_str(line);
    }
    result.push('\n');
    result
}

/// 渲染冲突小节（[冲突消解] / [未消解冲突] + 教学模式小节）。
pub fn append_conflict_section(analysis: &AnalysisResult, lines: &mut Vec<String>) {
    lines.push("[冲突消解]".to_string());
    if !analysis.resolutions.is_empty() {
        for entry in &analysis.resolutions {
            lines.push(resolution_line(entry));
        }
    } else {
        lines.push("（无）".to_string());
    }
    lines.push(String::new());
    lines.push("[未消解冲突]".to_string());
    if !analysis.unresolved.is_empty() {
        for item in &analysis.unresolved {
            lines.push(item.text.clone());
        }
    } else {
        lines.push("（无）".to_string());
    }
    // 教学模式的 [教学提示] / [教学对照] 只在 %teach / --teach 下输出
    append_teaching_section(analysis, lines);
}

/// 摊平最终产生式（编号按规则表升序遍历序连续分配）。
pub fn push_productions(result: &mut AnalysisResult) {
    for (lhs, productions) in &result.grammar.rules {
        for production in productions {
            let mut entry = production.clone();
            entry.id = result.productions.len() as i32;
            entry.lhs = lhs.clone();
            result.productions.push(entry);
        }
    }
}

/// 渲染 [最终产生式] 小节。
pub fn append_productions_section(analysis: &AnalysisResult, lines: &mut Vec<String>) {
    lines.push("[最终产生式]".to_string());
    for production in &analysis.productions {
        lines.push(format!(
            "P{}: {} -> {}",
            production.id,
            production.lhs,
            join_rhs(&production.rhs)
        ));
    }
}

/// 构造 [FIRST] / [FOLLOW] 小节用的 Token 排序表。
fn token_order(analysis: &AnalysisResult) -> BTreeMap<String, i32> {
    let mut order = BTreeMap::new();
    for (index, token) in analysis.terminals.iter().enumerate() {
        order.insert(token.clone(), index as i32);
    }
    order.insert(EPSILON.to_string(), order.len() as i32);
    order
}

/// 渲染 [FIRST] 小节。
pub fn append_first_section(analysis: &AnalysisResult, lines: &mut Vec<String>) {
    let order = token_order(analysis);
    lines.push(String::new());
    lines.push("[FIRST]".to_string());
    for name in &analysis.nonterms {
        let empty = BTreeSet::new();
        let set = analysis.first.get(name).unwrap_or(&empty);
        let mut joined = String::new();
        for item in ordered_tokens(set, &order) {
            if !joined.is_empty() {
                joined.push_str(", ");
            }
            joined.push_str(if item == EPSILON { "%empty" } else { &item });
        }
        lines.push(format!("FIRST({}) = {{ {} }}", name, joined));
    }
}

/// 渲染 [FOLLOW] 小节。
pub fn append_follow_section(
    analysis: &AnalysisResult,
    follow: &BTreeMap<String, BTreeSet<String>>,
    lines: &mut Vec<String>,
) {
    let order = token_order(analysis);
    lines.push(String::new());
    lines.push("[FOLLOW]".to_string());
    for name in &analysis.nonterms {
        let empty = BTreeSet::new();
        let set = follow.get(name).unwrap_or(&empty);
        let mut joined = String::new();
        for item in ordered_tokens(set, &order) {
            if !joined.is_empty() {
                joined.push_str(", ");
            }
            joined.push_str(&item);
        }
        lines.push(format!("FOLLOW({}) = {{ {} }}", name, joined));
    }
}

/// 渲染 [ACTION 表] / [GOTO 表] 两个公共小节（逐项列表形式）。
///
/// `state_count` 是要遍历的状态数；`table` 是 ACTION 表。
pub fn append_action_goto_sections(
    analysis: &AnalysisResult,
    state_count: usize,
    lines: &mut Vec<String>,
) {
    lines.push("[ACTION 表]".to_string());
    for state_id in 0..state_count {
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
}

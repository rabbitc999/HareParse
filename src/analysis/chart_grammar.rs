//! 图表解析的文法变换（Earley 用原规则；CYK 用等价的 CNF 形式）。
//!
//! 对应 C++ `chart_grammar.cpp` / `chart_grammar.hpp`。glr / earley / cyk
//! 三种模式共用 GLR 的分析流程；earley / cyk 在分析完成后调用
//! [`build_chart_grammar`] 把项集族换成图表运行时要用的整数编号规则。

use std::collections::{BTreeMap, BTreeSet};

use crate::analysis::{AnalysisResult, GLR_START_SYMBOL};

/// 一条 CNF 规则（左部，右部两个非终结符；下标是「非终结符空间」编号）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct BinaryRule {
    pub lhs: i32,
    pub left: i32,
    pub right: i32,
}

/// 一条「非终结符 -> 终结符」规则。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct TerminalRule {
    pub lhs: i32,
    pub token: i32,
}

/// 图表文法：原始规则（Earley 用）与 CNF 等价形式（CYK 用）。
#[derive(Debug, Clone, Default)]
pub struct ChartGrammar {
    /// 终结符数量（终结符编号 0..terminal_count）
    pub terminal_count: i32,
    /// 非终结符数量（含合成符号；非终结符编号 = terminal_count + 0..）
    pub nonterm_count: i32,
    /// 起始非终结符（= GLR 增广的虚拟起始符号在 nonterms 里的下标）
    pub start_nonterm: i32,
    /// 原始规则：第 i 条产生式的左部
    pub lhs: Vec<i32>,
    /// 原始规则：第 i 条产生式右部在 rhs_symbols 里的起点
    pub rhs_start: Vec<i32>,
    /// 原始规则：第 i 条产生式右部长度
    pub rhs_length: Vec<i32>,
    /// 原始规则：右部符号（拼接存储；终结符编号 < terminal_count）
    pub rhs_symbols: Vec<i32>,
    /// CNF：非终结符 -> 终结符
    pub terminal_rules: Vec<TerminalRule>,
    /// CNF：非终结符 -> 非终结符 非终结符
    pub binary_rules: Vec<BinaryRule>,
    /// 起始符号能否推出空串
    pub accepts_empty: bool,
}

/// 原始规则（整数编号形式）。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Rule {
    lhs: i32,
    rhs: Vec<i32>,
}

/// 由分析结果构造图表文法。
///
/// Earley 消费原始规则；CYK 消费它们的 CNF 等价形式。
pub fn build_chart_grammar(analysis: &AnalysisResult) -> ChartGrammar {
    let mut out = ChartGrammar::default();
    out.terminal_count = analysis.terminals.len() as i32;
    out.nonterm_count = analysis.nonterms.len() as i32;
    let terminals = out.terminal_count;
    out.start_nonterm = analysis
        .nonterms
        .iter()
        .position(|name| name == GLR_START_SYMBOL)
        .unwrap_or(0) as i32;
    let mut token_ids: BTreeMap<&str, i32> = BTreeMap::new();
    let mut nonterm_ids: BTreeMap<&str, i32> = BTreeMap::new();
    for (index, token) in analysis.terminals.iter().enumerate() {
        token_ids.insert(token.as_str(), index as i32);
    }
    for (index, name) in analysis.nonterms.iter().enumerate() {
        nonterm_ids.insert(name.as_str(), index as i32);
    }
    let mut original: Vec<Rule> = Vec::new();
    for production in &analysis.productions {
        let lhs = nonterm_ids[production.lhs.as_str()];
        out.lhs.push(lhs);
        out.rhs_start.push(out.rhs_symbols.len() as i32);
        out.rhs_length.push(production.rhs.len() as i32);
        let mut rhs: Vec<i32> = Vec::new();
        for symbol in &production.rhs {
            let id = match token_ids.get(symbol.as_str()) {
                Some(&token) => token,
                None => terminals + nonterm_ids[symbol.as_str()],
            };
            rhs.push(id);
            out.rhs_symbols.push(id);
        }
        original.push(Rule { lhs, rhs });
    }

    if analysis.mode == "earley" {
        return out;
    }

    // 可空非终结符不动点（只看全为非终结符且可空的右部）
    let mut nullable: BTreeSet<i32> = BTreeSet::new();
    let mut changed = true;
    while changed {
        changed = false;
        for rule in &original {
            if rule.rhs.iter().all(|symbol| {
                *symbol >= terminals && nullable.contains(&(symbol - terminals))
            }) {
                changed |= nullable.insert(rule.lhs);
            }
        }
    }
    out.accepts_empty = nullable.contains(&out.start_nonterm);

    // 丢弃可空出现，然后把长规则里的终结符换成前置终结符非终结符并二分。
    // 合成符号没有语义动作：GLR 稍后重建原派生树并执行其动作。
    let mut expanded: BTreeSet<Rule> = BTreeSet::new();
    for rule in &original {
        let mut rhs: Vec<i32> = Vec::new();
        visit_expand(rule, 0, &mut rhs, &nullable, terminals, &mut expanded);
    }

    let mut preterminal: BTreeMap<i32, i32> = BTreeMap::new();
    let mut cnf: BTreeSet<Rule> = BTreeSet::new();
    for rule in &expanded {
        let mut rhs = rule.rhs.clone();
        if rhs.len() >= 2 {
            for symbol in rhs.iter_mut() {
                if *symbol < terminals {
                    let alias = match preterminal.get(symbol) {
                        Some(&alias) => alias,
                        None => {
                            let alias = out.nonterm_count;
                            out.nonterm_count += 1;
                            preterminal.insert(*symbol, alias);
                            cnf.insert(Rule {
                                lhs: alias,
                                rhs: vec![*symbol],
                            });
                            alias
                        }
                    };
                    *symbol = terminals + alias;
                }
            }
        }
        let mut lhs = rule.lhs;
        for index in 0..rhs.len().saturating_sub(2) {
            let tail = out.nonterm_count;
            out.nonterm_count += 1;
            cnf.insert(Rule {
                lhs,
                rhs: vec![rhs[index], terminals + tail],
            });
            lhs = tail;
        }
        if rhs.len() >= 3 {
            cnf.insert(Rule {
                lhs,
                rhs: vec![rhs[rhs.len() - 2], rhs[rhs.len() - 1]],
            });
        } else {
            cnf.insert(Rule { lhs, rhs });
        }
    }

    // 用传递闭包消去单元产生式。得到的规则只有 A -> token 或 A -> B C。
    for lhs in 0..out.nonterm_count {
        let mut closure: BTreeSet<i32> = BTreeSet::from([lhs]);
        let mut grew = true;
        while grew {
            grew = false;
            for rule in &cnf {
                if closure.contains(&rule.lhs)
                    && rule.rhs.len() == 1
                    && rule.rhs[0] >= terminals
                {
                    grew |= closure.insert(rule.rhs[0] - terminals);
                }
            }
        }
        for rule in &cnf {
            if !closure.contains(&rule.lhs)
                || (rule.rhs.len() == 1 && rule.rhs[0] >= terminals)
            {
                continue;
            }
            if rule.rhs.len() == 1 {
                out.terminal_rules.push(TerminalRule {
                    lhs,
                    token: rule.rhs[0],
                });
            } else if rule.rhs.len() == 2 {
                out.binary_rules.push(BinaryRule {
                    lhs,
                    left: rule.rhs[0] - terminals,
                    right: rule.rhs[1] - terminals,
                });
            }
        }
    }
    out
}

/// 展开一条规则：枚举每个可空符号「保留 / 丢弃」的所有组合（丢弃全部得到
/// 空右部的组合不计入）。
fn visit_expand(
    rule: &Rule,
    index: usize,
    rhs: &mut Vec<i32>,
    nullable: &BTreeSet<i32>,
    terminals: i32,
    expanded: &mut BTreeSet<Rule>,
) {
    if index == rule.rhs.len() {
        if !rhs.is_empty() {
            expanded.insert(Rule {
                lhs: rule.lhs,
                rhs: rhs.clone(),
            });
        }
        return;
    }
    let symbol = rule.rhs[index];
    rhs.push(symbol);
    visit_expand(rule, index + 1, rhs, nullable, terminals, expanded);
    rhs.pop();
    if symbol >= terminals && nullable.contains(&(symbol - terminals)) {
        visit_expand(rule, index + 1, rhs, nullable, terminals, expanded);
    }
}

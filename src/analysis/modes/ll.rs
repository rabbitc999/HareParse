//! LL(1) 与 LL(k) / LL(0)：消除左递归 + FIRST / FOLLOW / SELECT 预测分析表。
//!
//! 对应 C++ `analysis_ll1.cpp`（LL(1)）与 `analysis_llk.cpp`（LL(k) / LL(0)）。
//! LL(1) 与 LL(k) 的关系就是 LR(1) 与 LR(k) 的关系：项集、栈机、语义帧、
//! `%tree` 全都照旧，只有「按几个 Token 选产生式」从 1 个放宽到 k 个。

use std::collections::{BTreeMap, BTreeSet};

use crate::analysis::detail::{compute_first, compute_follow, join_rhs, unique_in_order};
use crate::analysis::lrk_detail::{
    compute_first_k, compute_follow_k, extend_lookahead, first_k_of_sequence,
};
use crate::analysis::{lookahead_key_symbols, lookahead_key_text, AnalysisResult};
use crate::error::{Error, Result};
use crate::grammar_types::{DEFAULT_TOKEN_NAMES, EPSILON, Grammar, Production};

/// LL(1) 选择集：FIRST(α)（α 可空时并上 FOLLOW(lhs)）。
fn select_set(
    production: &Production,
    lhs: &str,
    terminals: &[String],
    first: &BTreeMap<String, BTreeSet<String>>,
    follow: &BTreeMap<String, BTreeSet<String>>,
) -> BTreeSet<String> {
    let terminal_set: BTreeSet<&String> = terminals.iter().collect();
    let mut result: BTreeSet<String> = BTreeSet::new();
    let mut nullable = true;
    for symbol in &production.rhs {
        if terminal_set.contains(symbol) {
            result.insert(symbol.clone());
            nullable = false;
            break;
        }
        if let Some(values) = first.get(symbol) {
            for value in values {
                if value != EPSILON {
                    result.insert(value.clone());
                }
            }
            if !values.contains(EPSILON) {
                nullable = false;
                break;
            }
        } else {
            nullable = false;
            break;
        }
    }
    if nullable {
        if let Some(values) = follow.get(lhs) {
            result.extend(values.iter().cloned());
        }
    }
    result
}

/// Select_k(A -> α)：α 的 k 前缀接上 FOLLOW_k(A) 得到的 k 元组集合。
fn select_set_k(
    production: &Production,
    lhs: &str,
    k: i32,
    nonterm_set: &BTreeSet<String>,
    first_k: &BTreeMap<String, BTreeSet<String>>,
    follow_k: &BTreeMap<String, BTreeSet<String>>,
) -> BTreeSet<String> {
    let alpha_first = first_k_of_sequence(&production.rhs, k, nonterm_set, first_k);
    let mut result = BTreeSet::new();
    let trailers = match follow_k.get(lhs) {
        Some(values) => values,
        None => return result,
    };
    for tail in trailers {
        let extended = extend_lookahead(&alpha_first, tail, k);
        result.extend(extended);
    }
    result
}

/// 判断产生式内容是否相同（用于 Python 的 dict 相等语义）。
fn same_production(left: &Production, right: &Production) -> bool {
    left.rhs == right.rhs && left.action == right.action
}

/// 消除直接左递归，并保留语义折叠所需的元数据（transform / base_rhs_length / owner）。
///
/// 把 `A -> A α | β` 改写成 `A -> β A__tail` 与 `A__tail -> α A__tail | %empty`；
/// 合成的非终结符名会避开已有符号。
///
/// # Errors
/// 某非终结符只有递归产生式、没有基础产生式时返回错误。
pub fn eliminate_direct_left_recursion(grammar: &Grammar) -> Result<Grammar> {
    let mut result = Grammar::default();
    result.start = grammar.start.clone();
    for (lhs, productions) in &grammar.rules {
        let mut recursive: Vec<Production> = Vec::new();
        let mut base: Vec<Production> = Vec::new();
        for production in productions {
            let is_recursive = !production.rhs.is_empty() && production.rhs[0] == *lhs;
            if is_recursive {
                recursive.push(production.clone());
            } else {
                // 与某条递归产生式内容完全相同的基础产生式会被递归分支吞掉，
                // 保留会产生重复，所以跳过（对应 C++ 的 sameProduction 检查）
                let mut equal_to_recursive = false;
                for candidate in productions {
                    if !candidate.rhs.is_empty()
                        && candidate.rhs[0] == *lhs
                        && same_production(candidate, production)
                    {
                        equal_to_recursive = true;
                        break;
                    }
                }
                if !equal_to_recursive {
                    base.push(production.clone());
                }
            }
        }
        if recursive.is_empty() {
            result.rules.insert(lhs.clone(), productions.clone());
            continue;
        }
        if base.is_empty() {
            return Err(Error::new(
                format!("文法错误：{} 只有直接左递归产生式，缺少基础产生式", lhs),
                0,
            ));
        }
        // 合成的非终结符不能撞上用户已声明的符号（含本次刚合成出来的），
        // 冲突就在尾部继续补下划线，保证名字全局唯一。
        let mut tail = format!("{}__tail", lhs);
        while grammar.rules.contains_key(&tail) || result.rules.contains_key(&tail) {
            tail.push('_');
        }
        let mut lhs_productions: Vec<Production> = Vec::new();
        for production in &base {
            let mut transformed = production.clone();
            transformed.rhs.push(tail.clone());
            transformed.transform = "left_base".to_string();
            transformed.base_rhs_length = production.rhs.len() as i32;
            lhs_productions.push(transformed);
        }
        result.rules.insert(lhs.clone(), lhs_productions);
        let mut tail_productions: Vec<Production> = Vec::new();
        for production in &recursive {
            let mut transformed = production.clone();
            transformed.rhs.remove(0);
            transformed.rhs.push(tail.clone());
            transformed.transform = "left_continue".to_string();
            transformed.owner = lhs.clone();
            tail_productions.push(transformed);
        }
        // 尾递归必须有一条空产生式收尾，否则串的最后一个词没有归约路径；
        // 生成器看到 left_empty 会跳过它的语义动作分支。
        let mut empty = Production::default();
        empty.action = String::new();
        empty.transform = "left_empty".to_string();
        empty.owner = lhs.clone();
        tail_productions.push(empty);
        result.rules.insert(tail, tail_productions);
    }
    Ok(result)
}

/// 检查含可空前缀的左角图，拒绝间接左递归。
///
/// 先求可空非终结符不动点，再建「跳过可空前缀后的左角」关系图，最后深度优先
/// 搜索回到当前访问路径的边。
///
/// # Errors
/// 图中存在环路（间接左递归）时返回带完整环路文本的错误。
pub fn check_indirect_left_recursion(rules: &BTreeMap<String, Vec<Production>>) -> Result<()> {
    let mut nonterms: BTreeSet<String> = BTreeSet::new();
    for name in rules.keys() {
        nonterms.insert(name.clone());
    }
    // 可空非终结符不动点
    let mut nullable: BTreeSet<String> = BTreeSet::new();
    let mut changed = true;
    while changed {
        changed = false;
        for (name, productions) in rules {
            for production in productions {
                let all_nullable = production
                    .rhs
                    .iter()
                    .all(|symbol| nullable.contains(symbol));
                if all_nullable {
                    if nullable.insert(name.clone()) {
                        changed = true;
                    }
                    break;
                }
            }
        }
    }
    // 左角图：A -> B 表示 A 能跳过可空前缀后以 B 开头；用 entry 惰性建表，
    // 避免先插入再 get_mut 解包带来的崩溃风险
    let mut graph: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (name, productions) in rules {
        let targets = graph.entry(name.clone()).or_default();
        for production in productions {
            for symbol in &production.rhs {
                if !nonterms.contains(symbol) {
                    break;
                }
                targets.push(symbol.clone());
                if !nullable.contains(symbol) {
                    break;
                }
            }
        }
    }
    // 深度优先检查是否存在回到当前访问路径的边；检出环之后就不用再扫了，
    // 失败一路返回（错误只报最先发现的那处）
    for name in rules.keys() {
        visit(name, &graph, &mut Vec::new())?;
    }
    Ok(())
}

/// 递归访问左角图；发现环路时返回携带完整环路文本的错误。
fn visit(
    name: &str,
    graph: &BTreeMap<String, Vec<String>>,
    path: &mut Vec<String>,
) -> Result<()> {
    if let Some(found) = path.iter().position(|item| item == name) {
        let mut cycle: Vec<String> = path[found..].to_vec();
        cycle.push(name.to_string());
        return Err(Error::new(
            format!("文法包含间接左递归：{}", cycle.join(" -> ")),
            0,
        ));
    }
    if let Some(targets) = graph.get(name) {
        for target in targets.clone() {
            path.push(name.to_string());
            visit(&target, graph, path)?;
            path.pop();
        }
    }
    Ok(())
}

/// LL(1) 分析：消除左递归 + FIRST / FOLLOW + 预测分析表。
///
/// 阶段依次为：消除直接左递归、拒绝间接左递归、计算 FIRST / FOLLOW 不动点、
/// 按 SELECT 集逐项填入 `M[A, a]`。同一格出现两条不同产生式即报冲突。
///
/// # Errors
/// 消除左递归失败、检出间接左递归或预测分析表出现多重定义时返回错误。
///
/// 对应 C++ `Analysis::prepareGrammar`。
pub fn prepare_grammar(
    grammar: &Grammar,
    tokens: &[String],
    out: &mut AnalysisResult,
) -> Result<()> {
    out.mode = "ll1".to_string();
    out.grammar = eliminate_direct_left_recursion(grammar)?;
    check_indirect_left_recursion(&out.grammar.rules)?;
    let mut all: Vec<String> = DEFAULT_TOKEN_NAMES
        .iter()
        .map(|name| name.to_string())
        .collect();
    all.extend(tokens.iter().cloned());
    all.push("END".to_string());
    out.terminals = unique_in_order(&all);
    out.nonterms.clear();
    for name in out.grammar.rules.keys() {
        out.nonterms.push(name.clone());
    }
    // FIRST / FOLLOW 阶段：为 SELECT 集与报告提供终结符集合
    out.first = compute_first(&out.grammar.rules, &out.terminals, &out.nonterms);
    out.follow = compute_follow(
        &out.grammar.start,
        &out.grammar.rules,
        &out.terminals,
        &out.nonterms,
        &out.first,
    );
    out.has_follow = true;
    let mut table: BTreeMap<(String, String), i32> = BTreeMap::new();
    for (lhs, productions) in out.grammar.rules.clone() {
        for production in &productions {
            let mut entry = production.clone();
            entry.id = out.productions.len() as i32;
            entry.lhs = lhs.clone();
            let prod_id = entry.id;
            out.productions.push(entry.clone());
            let selected = select_set(&entry, &lhs, &out.terminals, &out.first, &out.follow);
            for token in selected {
                let key = (lhs.clone(), token.clone());
                if let Some(&previous_id) = table.get(&key) {
                    let previous_text = match out.productions.get(previous_id as usize) {
                        Some(previous) => format!(
                            "{} -> {}",
                            previous.lhs,
                            rhs_or_empty(&previous.rhs)
                        ),
                        None => format!("P{}", previous_id),
                    };
                    return Err(Error::new(
                        format!(
                            "文法不是 LL(1)：M[{}, {}] 同时对应 {} 和 {} -> {}",
                            lhs,
                            token,
                            previous_text,
                            lhs,
                            rhs_or_empty(&entry.rhs)
                        ),
                        0,
                    ));
                }
                table.insert(key.clone(), prod_id);
                out.table.insert(key, prod_id);
            }
        }
    }
    Ok(())
}

/// 右部文本（空右部写 %empty）。
fn rhs_or_empty(rhs: &[String]) -> String {
    if rhs.is_empty() {
        "%empty".to_string()
    } else {
        join_rhs(rhs)
    }
}

/// LL(k) / LL(0) 分析：k = 0 就是不看 lookahead 的 LL(0)。
///
/// 在消除左递归后计算 FIRST_k / FOLLOW_k，用 `SELECT_k(A -> α)` 的 k 元组
/// 键填充预测分析表；k >= 2 时按字典序为表列分配编号。
///
/// # Errors
/// 消除左递归失败、检出间接左递归或预测分析表出现多重定义时返回错误。
///
/// 对应 C++ `Analysis::llkAnalyze`。
pub fn llk_analyze(
    grammar: &Grammar,
    tokens: &[String],
    lookahead_k: i32,
    teach: bool,
    out: &mut AnalysisResult,
) -> Result<()> {
    out.teach = teach;
    let k = lookahead_k.max(0);
    out.lookahead_k = k;
    out.mode = if k == 0 { "ll0" } else { "llk" }.to_string();
    out.grammar = eliminate_direct_left_recursion(grammar)?;
    check_indirect_left_recursion(&out.grammar.rules)?;
    let mut all: Vec<String> = DEFAULT_TOKEN_NAMES
        .iter()
        .map(|name| name.to_string())
        .collect();
    all.extend(tokens.iter().cloned());
    all.push("END".to_string());
    out.terminals = unique_in_order(&all);
    let mut nonterm_set: BTreeSet<String> = BTreeSet::new();
    out.nonterms.clear();
    for name in out.grammar.rules.keys() {
        out.nonterms.push(name.clone());
        nonterm_set.insert(name.clone());
    }
    // FIRST / FOLLOW 阶段：为 SELECT 集与报告提供终结符集合
    out.first = compute_first(&out.grammar.rules, &out.terminals, &out.nonterms);
    out.follow = compute_follow(
        &out.grammar.start,
        &out.grammar.rules,
        &out.terminals,
        &out.nonterms,
        &out.first,
    );
    out.has_follow = true;
    // FIRST_k / FOLLOW_k 阶段：k 元组展望符的不动点集合
    out.first_k = compute_first_k(&out.grammar.rules, &out.terminals, &out.nonterms, k);
    out.follow_k = compute_follow_k(
        &out.grammar.start,
        &out.grammar.rules,
        &out.nonterms,
        k,
        &out.first_k,
    );
    let mut table: BTreeMap<(String, String), i32> = BTreeMap::new();
    let mut columns: BTreeSet<String> = BTreeSet::new();
    for (lhs, productions) in out.grammar.rules.clone() {
        for production in &productions {
            let mut entry = production.clone();
            entry.id = out.productions.len() as i32;
            entry.lhs = lhs.clone();
            let prod_id = entry.id;
            out.productions.push(entry.clone());
            let selected = select_set_k(
                &entry,
                &lhs,
                k,
                &nonterm_set,
                &out.first_k,
                &out.follow_k,
            );
            for token in selected {
                let key = (lhs.clone(), token.clone());
                if let Some(&previous_id) = table.get(&key) {
                    let previous_text = match out.productions.get(previous_id as usize) {
                        Some(previous) => format!(
                            "{} -> {}",
                            previous.lhs,
                            rhs_or_empty(&previous.rhs)
                        ),
                        None => format!("P{}", previous_id),
                    };
                    return Err(Error::new(
                        format!(
                            "文法不是 LL({})：M[{}, {}] 同时对应 {} 和 {} -> {}",
                            k,
                            lhs,
                            if token.is_empty() {
                                "ε".to_string()
                            } else {
                                lookahead_key_text(&token)
                            },
                            previous_text,
                            lhs,
                            rhs_or_empty(&entry.rhs)
                        ),
                        0,
                    ));
                }
                table.insert(key.clone(), prod_id);
                out.table.insert(key, prod_id);
                if k >= 2 {
                    columns.insert(token);
                }
            }
        }
    }
    // k >= 2 时预测分析表的列是 k 元组：按字典序定列号，产物按同一顺序发表
    out.lookahead_columns.clear();
    out.lookahead_column_index.clear();
    for key in columns {
        out.lookahead_column_index
            .insert(key.clone(), out.lookahead_columns.len() as i32);
        out.lookahead_columns.push(lookahead_key_symbols(&key));
    }
    Ok(())
}

/// 渲染 LL(1) 报告（对应 C++ `formatGrammarReport`）。
pub fn format_grammar_report(analysis: &AnalysisResult) -> String {
    let mut lines: Vec<String> = Vec::new();
    crate::analysis::modes::append_productions_section(analysis, &mut lines);
    crate::analysis::modes::append_first_section(analysis, &mut lines);
    crate::analysis::modes::append_follow_section(analysis, &analysis.follow, &mut lines);
    lines.push(String::new());
    lines.push("[预测分析表]".to_string());
    for name in &analysis.nonterms {
        for token in &analysis.terminals {
            if let Some(id) = analysis.table.get(&(name.clone(), token.clone())) {
                lines.push(format!("M[{}, {}] = P{}", name, token, id));
            }
        }
    }
    crate::analysis::modes::join_lines(&lines)
}

/// 渲染 LL(k) / LL(0) 报告（对应 C++ `formatLlkReport`）。
pub fn format_llk_report(analysis: &AnalysisResult) -> String {
    let k = analysis.lookahead_k.max(0);
    let zero = k == 0;
    let mut lines: Vec<String> = Vec::new();
    if zero {
        lines.push(
            "[生成模式] LL(0)：消除直接左递归 + 不看 lookahead 的预测分析表\
             （每个非终结符只能有一条产生式——这是 LL(0) 的定义：零个展望符\
             推不出任何选择信息）"
                .to_string(),
        );
    } else {
        lines.push(format!(
            "[生成模式] LL({})：消除直接左递归 + FIRST_{} / FOLLOW_{} + SELECT_{} 预测分析表",
            k, k, k, k
        ));
    }
    lines.push(String::new());
    lines.push("[最终产生式]".to_string());
    for production in &analysis.productions {
        let transform = if production.transform.is_empty() {
            String::new()
        } else {
            format!("   [{}]", production.transform)
        };
        lines.push(format!(
            "P{}: {} -> {}{}",
            production.id,
            production.lhs,
            rhs_or_empty(&production.rhs),
            transform
        ));
    }
    lines.push(String::new());
    lines.push("[FIRST]".to_string());
    for name in &analysis.nonterms {
        let empty = BTreeSet::new();
        let values = analysis.first.get(name).unwrap_or(&empty);
        let mut joined = String::new();
        for item in crate::analysis::detail::ordered_tokens(values, &token_order(analysis)) {
            if !joined.is_empty() {
                joined.push_str(", ");
            }
            joined.push_str(if item == EPSILON { "%empty" } else { &item });
        }
        lines.push(format!("FIRST({}) = {{ {} }}", name, joined));
    }
    lines.push(String::new());
    lines.push(format!("[FIRST_{}]", k));
    for name in &analysis.nonterms {
        let text = match analysis.first_k.get(name) {
            Some(values) => crate::analysis::lrk_detail::lookahead_set_text(values),
            None => String::new(),
        };
        lines.push(format!("FIRST_{}({}) = {{ {} }}", k, name, text));
    }
    lines.push(String::new());
    lines.push(format!("[FOLLOW_{}]", k));
    for name in &analysis.nonterms {
        let text = match analysis.follow_k.get(name) {
            Some(values) => crate::analysis::lrk_detail::lookahead_set_text(values),
            None => String::new(),
        };
        lines.push(format!("FOLLOW_{}({}) = {{ {} }}", k, name, text));
    }
    lines.push(String::new());
    lines.push(format!("[SELECT_{} 预测分析表]", k));
    // 表按 (非终结符, 列) 有序；一次建倒排索引，避免 N × |table| 次全表扫描
    let mut entries_by_nonterm: BTreeMap<String, Vec<&(String, String)>> = BTreeMap::new();
    for key in analysis.table.keys() {
        entries_by_nonterm.entry(key.0.clone()).or_default().push(key);
    }
    for name in &analysis.nonterms {
        let entries = match entries_by_nonterm.get(name) {
            Some(values) => values,
            None => continue,
        };
        for key in entries {
            let Some(&id) = analysis.table.get(key) else {
                continue;
            };
            let Some(production) = analysis.productions.get(id as usize) else {
                continue;
            };
            lines.push(format!(
                "M[{}, {}] = P{}（{} -> {}）",
                name,
                if key.1.is_empty() {
                    "ε".to_string()
                } else {
                    lookahead_key_text(&key.1)
                },
                id,
                name,
                rhs_or_empty(&production.rhs)
            ));
        }
    }
    if analysis.table.is_empty() {
        lines.push("（空）".to_string());
    }
    crate::analysis::modes::join_lines(&lines)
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

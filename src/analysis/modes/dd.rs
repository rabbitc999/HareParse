//! DD：带回溯的递归下降（每个非终结符一个函数，按产生式声明顺序逐条试）。
//!
//! 对应 C++ `analysis_dd.cpp`。DD 与其它模式最大的不同是**生成期几乎没有表**：
//! 递归下降把文法直接写成代码，运行时按「非终结符 → 它的产生式列表」逐条试，
//! 失败就回退输入位置再试下一条。唯一的硬性文法限制是左递归检测。
//!
//! 与 LR 家族的区别还有一处：DD **不用增广文法**（不需要虚拟起始符号）。

use std::collections::{BTreeMap, BTreeSet};

use crate::analysis::detail::{compute_first, compute_follow, join_rhs, unique_in_order};
use crate::analysis::AnalysisResult;
use crate::error::{Error, Result};
use crate::grammar_types::{
    DEFAULT_TOKEN_NAMES, EPSILON, ERROR_TOKEN_NAME, Grammar, PriorityConfig, Production,
};

// 可空性不动点：从空集出发反复扫描产生式，凡右部全部可空的非终结符即加入集合。
/// 计算可空非终结符集合（能推出空串的那些）。
fn compute_nullable(
    rules: &BTreeMap<String, Vec<Production>>,
    nonterm_set: &BTreeSet<String>,
) -> BTreeSet<String> {
    let mut nullable: BTreeSet<String> = BTreeSet::new();
    let mut changed = true;
    while changed {
        changed = false;
        for (name, productions) in rules {
            if nullable.contains(name) {
                continue;
            }
            for production in productions {
                let all_nullable = production.rhs.iter().all(|symbol| {
                    nonterm_set.contains(symbol) && nullable.contains(symbol)
                });
                if all_nullable {
                    nullable.insert(name.clone());
                    changed = true;
                    break;
                }
            }
        }
    }
    nullable
}

/// 建「左角」关系图：A → B 表示 A 能跳过可空前缀后以 B 开头。
///
/// `A -> B C` 里 C 是不是可空与 A 能不能以 B 开头无关，所以碰到第一个
/// 「不可空的符号」就停——那个符号是终结符，或者不可空的非终结符。
fn build_left_corner(
    rules: &BTreeMap<String, Vec<Production>>,
    nonterm_set: &BTreeSet<String>,
    nullable: &BTreeSet<String>,
) -> BTreeMap<String, Vec<String>> {
    let mut graph: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (name, productions) in rules {
        let target = graph.entry(name.clone()).or_default();
        for production in productions {
            for symbol in &production.rhs {
                let is_nonterm = nonterm_set.contains(symbol);
                if is_nonterm && !target.contains(symbol) {
                    target.push(symbol.clone());
                }
                // 只跳过可空的前缀；第一个不可空的符号（不管是终结符还是
                // 非终结符）就是「左角」，后面不再看
                if !(is_nonterm && nullable.contains(symbol)) {
                    break;
                }
            }
        }
    }
    graph
}

/// 在左角图上找一条环路（递归下降不能有左递归）。
///
/// 用「路径栈 + 已完成标记」做深度优先：碰到还在栈上的后继就是一条环路，
/// 把栈里从那个后继到栈顶的一段截出来返回（`A ⇒ B ⇒ … ⇒ A`）。
fn find_left_recursion_cycle(
    graph: &BTreeMap<String, Vec<String>>,
    order: &[String],
) -> Option<Vec<String>> {
    let mut finished: BTreeSet<String> = BTreeSet::new();
    let mut on_path: BTreeSet<String> = BTreeSet::new();
    let mut path: Vec<String> = Vec::new();

    for name in order {
        if !finished.contains(name) {
            if let Some(cycle) = visit(name, graph, &mut finished, &mut on_path, &mut path) {
                return Some(cycle);
            }
        }
    }
    None
}

/// 深度优先访问；发现环路时返回 `A ⇒ B ⇒ …` 节点序列。
fn visit(
    node: &str,
    graph: &BTreeMap<String, Vec<String>>,
    finished: &mut BTreeSet<String>,
    on_path: &mut BTreeSet<String>,
    path: &mut Vec<String>,
) -> Option<Vec<String>> {
    path.push(node.to_string());
    on_path.insert(node.to_string());
    if let Some(successors) = graph.get(node) {
        for next in successors {
            if on_path.contains(next) {
                let begin = path.iter().position(|item| item == next).unwrap_or(0);
                return Some(path.get(begin..).map(|slice| slice.to_vec()).unwrap_or_default());
            }
            if !finished.contains(next) {
                if let Some(cycle) = visit(next, graph, finished, on_path, path) {
                    return Some(cycle);
                }
            }
        }
    }
    on_path.remove(node);
    finished.insert(node.to_string());
    path.pop();
    None
}

/// 把环路渲染成 `A ⇒ B ⇒ A` 这样的文本。
fn cycle_text(cycle: &[String]) -> String {
    let mut text = String::new();
    for name in cycle {
        text.push_str(name);
        text.push_str(" ⇒ ");
    }
    if let Some(first) = cycle.first() {
        text.push_str(first);
    }
    text
}

/// DD 分析：文法底料 + FIRST / FOLLOW + 左递归检测（无表）。
///
/// 先汇总终结符、非终结符并计算 FIRST / FOLLOW 供报告使用，再摊平产生式编号；
/// 随后按可空前缀构造左角图，在图上做深度优先搜索检测直接与间接左递归。
///
/// # Errors
/// 文法存在直接左递归或「跳过可空前缀后的间接左递归」时返回错误，并在
/// 错误消息里给出完整环路与改写建议。
///
/// 对应 C++ `Analysis::ddAnalyze`。
pub fn dd_analyze(
    grammar: &Grammar,
    tokens: &[String],
    priority: Option<&PriorityConfig>,
    out: &mut AnalysisResult,
) -> Result<()> {
    out.mode = "dd".to_string();
    out.priority = priority.cloned().unwrap_or_default();
    // 不增广：递归下降从用户写的起始符号开始，产物里没有虚拟起始符号
    out.grammar = grammar.clone();

    let mut all_tokens: Vec<String> = DEFAULT_TOKEN_NAMES
        .iter()
        .map(|name| name.to_string())
        .collect();
    all_tokens.extend(tokens.iter().cloned());
    all_tokens.push("END".to_string());
    // error 是恢复用的伪终结符；DD 用不了它（生成期就被拒），这里只是为了
    // 与其它模式保持同一份终结符编号口径——真写了 error 的文法在进门之前
    // 已经报错了
    let mut uses_error = false;
    for productions in out.grammar.rules.values() {
        for production in productions {
            for symbol in &production.rhs {
                uses_error = uses_error || symbol == ERROR_TOKEN_NAME;
            }
        }
    }
    if uses_error {
        all_tokens.push(ERROR_TOKEN_NAME.to_string());
    }
    out.terminals = unique_in_order(&all_tokens);

    let mut nonterm_set: BTreeSet<String> = BTreeSet::new();
    out.nonterms.clear();
    for name in out.grammar.rules.keys() {
        out.nonterms.push(name.clone());
        nonterm_set.insert(name.clone());
    }
    // FIRST / FOLLOW 不动点计算：DD 运行时不查表，这里只供报告展示
    out.first = compute_first(&out.grammar.rules, &out.terminals, &out.nonterms);
    out.follow = compute_follow(
        &out.grammar.start,
        &out.grammar.rules,
        &out.terminals,
        &out.nonterms,
        &out.first,
    );
    out.has_follow = true;

    // 摊平产生式：编号按「非终结符名有序 + 规则内声明序」，与其余模式一致
    // （各档产物的动作分派按这个编号走）
    for (lhs, productions) in &out.grammar.rules {
        for production in productions {
            let mut item = production.clone();
            item.id = out.productions.len() as i32;
            item.lhs = lhs.clone();
            out.productions.push(item);
        }
    }

    // 左递归检测阶段：先求可空集，再建左角图（跳过可空前缀到达第一个不可空符号），
    // 最后在图上做深度优先搜索找环路。直接（A -> A α）与「跳过可空前缀后的
    // 间接」形式都会无限递归，在生成期就拦住并给出环路
    let nullable = compute_nullable(&out.grammar.rules, &nonterm_set);
    let left_corner = build_left_corner(&out.grammar.rules, &nonterm_set, &nullable);
    let cycle = find_left_recursion_cycle(&left_corner, &out.nonterms);
    // 报告的底料：环路要么为空，要么就是那条环（渲染时用）
    out.dd_left_recursion_cycle = cycle.clone().unwrap_or_default();
    if let Some(cycle) = cycle {
        let mut message = format!(
            "%mode dd 不支持左递归：递归下降是「直接照产生式右部往下调用」，\
             左递归会让解析函数无限递归（栈溢出），必须先改写文法。\n      \
             检测到的环路（跳过可空前缀后）：{}\n",
            cycle_text(&cycle)
        );
        // 环路至少含一个节点；用切片模式与 first/last 安全取节点，避免直接下标与 unwrap
        if let [name] = cycle.as_slice() {
            message += &format!(
                "      这是直接左递归（{} -> {} …）：请改写成右递归，例如 {} -> β {}′（β 是非空的结尾部分），或改用 --mode lalr / ielr。\n",
                name, name, name, name
            );
        } else {
            let mut chain = String::new();
            for pair in cycle.windows(2) {
                if let [from, to] = pair {
                    chain += &format!("{} -> {} …，", from, to);
                }
            }
            if let (Some(last), Some(first)) = (cycle.last(), cycle.first()) {
                chain += &format!("{} -> {} …", last, first);
            }
            message += &format!(
                "      这是间接左递归（{}）：把其中一条产生式改写掉即可打断环路，或改用 --mode lalr / ielr。\n",
                chain
            );
        }
        return Err(Error::new(message, 0));
    }
    Ok(())
}

/// 渲染 DD 报告（对应 C++ `formatDdReport`）。
pub fn format_dd_report(analysis: &AnalysisResult) -> String {
    // 终结符的打印顺序：按终结符表编号（第一组），ε 排在最后
    let mut order = BTreeMap::new();
    for (index, token) in analysis.terminals.iter().enumerate() {
        order.insert(token.clone(), index as i32);
    }
    order.insert(EPSILON.to_string(), order.len() as i32);

    let set_text = |values: &BTreeSet<String>| -> String {
        let mut joined = String::new();
        for item in crate::analysis::detail::ordered_tokens(values, &order) {
            if !joined.is_empty() {
                joined.push_str(", ");
            }
            joined.push_str(if item == EPSILON { "%empty" } else { &item });
        }
        format!("{{ {} }}", joined)
    };

    let mut lines: Vec<String> = Vec::new();
    lines.push(
        "[生成模式] DD：带回溯的递归下降（每个非终结符一个函数，按产生式声明\
         顺序逐条试，失败回退输入位置再试下一条）"
            .to_string(),
    );
    lines.push(String::new());
    lines.push("[最终产生式]".to_string());
    for production in &analysis.productions {
        lines.push(format!(
            "P{}: {} -> {}",
            production.id,
            production.lhs,
            join_rhs(&production.rhs)
        ));
    }
    lines.push(String::new());
    lines.push("[FIRST]".to_string());
    for name in &analysis.nonterms {
        let empty = BTreeSet::new();
        let values = analysis.first.get(name).unwrap_or(&empty);
        lines.push(format!("FIRST({}) = {}", name, set_text(values)));
    }
    lines.push(String::new());
    lines.push("[FOLLOW]".to_string());
    for name in &analysis.nonterms {
        let empty = BTreeSet::new();
        let values = analysis.follow.get(name).unwrap_or(&empty);
        lines.push(format!("FOLLOW({}) = {}", name, set_text(values)));
    }
    lines.push(String::new());
    lines.push("[递归下降]".to_string());
    lines.push(format!(
        "起始符号：{}（产物从它的解析函数开始，读完后要求下一个 Token 是 END）",
        analysis.grammar.start
    ));
    lines.push("每个非终结符一个解析函数，函数体就是「依次试它的产生式」：".to_string());
    for name in &analysis.nonterms {
        let mut texts: Vec<String> = Vec::new();
        for production in &analysis.productions {
            if production.lhs != *name {
                continue;
            }
            texts.push(format!(
                "P{} {}",
                production.id,
                join_rhs(&production.rhs)
            ));
        }
        lines.push(format!("  {}：{} 条产生式", name, texts.len()));
        for text in &texts {
            lines.push(format!("      {}", text));
        }
    }
    lines.push(String::new());
    lines.push("[左递归检查]".to_string());
    lines.push(
        "（递归下降唯一的硬性文法限制：A 能跳过可空前缀后以自己开头时，解析\
         函数会无限递归）"
            .to_string(),
    );
    if analysis.dd_left_recursion_cycle.is_empty() {
        lines.push("通过：没有左递归（直接或间接），可以生成递归下降产物".to_string());
    } else {
        lines.push(format!(
            "发现环路：{}",
            cycle_text(&analysis.dd_left_recursion_cycle)
        ));
    }
    lines.push(String::new());
    lines.push("[回溯代价]".to_string());
    lines.push(
        "回溯式递归下降按「产生式声明顺序」逐条试，匹配失败就把词法器位置与 Token 下标\
         一起回退；最坏情况下（每条产生式都在末尾才失败）会退化成指数级试探。"
            .to_string(),
    );
    lines.push(
        "把「最可能需要的那条产生式写在前面」能显著减少回退次数；真正有歧义\
         的文法只会保留**第 1 条匹配路径**的结果（不像 GLR 那样枚举全部解释）。"
            .to_string(),
    );
    lines.push(
        "%max_stack_depth 可限制递归深度（C 缺省 64 层，其余后端缺省不限）。"
            .to_string(),
    );
    crate::analysis::modes::join_lines(&lines)
}

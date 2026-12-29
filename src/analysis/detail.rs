//! 各模式分析实现共用的辅助函数（对应 C++ `analysis.cpp` 的
//! `analysis_detail` 与 `analysis_internal.hpp`）。

use std::collections::{BTreeMap, BTreeSet};

use crate::analysis::{
    AnalysisResult, LrAction, LrActionKind, LrConflict, LrItem, LrResolution,
};
use crate::analysis_mode::mode_label_text;
use crate::error::{expect_internal, Error, Result};
use crate::grammar_types::{
    EPSILON, ERROR_TOKEN_NAME, DEFAULT_TOKEN_NAMES, Grammar, PriorityConfig, Production,
};

/// 规则表类型（非终结符 -> 产生式列表，升序遍历）。
pub type Rules = BTreeMap<String, Vec<Production>>;

/// 产生式编号映射：(左部, 规则内下标) -> 全局编号。
pub type ProductionIds = BTreeMap<(String, i32), i32>;

/// 取某非终结符的产生式列表（缺失即内部不变量被破坏，走兜底而非裸 panic）。
pub fn productions_of<'a>(rules: &'a Rules, lhs: &str) -> &'a Vec<Production> {
    expect_internal(rules.get(lhs), "规则表缺少非终结符（内部一致性错误）")
}

/// 取某条产生式的右部（下标越界即内部不变量被破坏，走兜底而非裸 panic）。
pub fn rhs_of<'a>(rules: &'a Rules, lhs: &str, prod: i32) -> &'a [String] {
    let productions = productions_of(rules, lhs);
    expect_internal(productions.get(prod as usize), "产生式下标越界（内部一致性错误）")
        .rhs
        .as_slice()
}

// ---------------------------------------------------------------------
// LR(0) 项集
// ---------------------------------------------------------------------

/// LR(0) 项集闭包。
pub fn lr0_closure(items: BTreeSet<LrItem>, rules: &Rules, nonterm_set: &BTreeSet<String>) -> BTreeSet<LrItem> {
    let mut result = items;
    // 与 C++ 一致：pending 当栈用（pop_back），初始项按集合升序压入
    let mut pending: Vec<LrItem> = result.iter().cloned().collect();
    while let Some(item) = pending.pop() {
        let rhs = rhs_of(rules, &item.lhs, item.prod);
        if item.dot as usize >= rhs.len() {
            continue;
        }
        let symbol = &rhs[item.dot as usize];
        if !nonterm_set.contains(symbol) {
            continue;
        }
        for index in 0..productions_of(rules, symbol).len() {
            let next = LrItem {
                lhs: symbol.clone(),
                prod: index as i32,
                dot: 0,
            };
            if !result.contains(&next) {
                result.insert(next.clone());
                pending.push(next);
            }
        }
    }
    result
}

/// LR(0) 的 GOTO 转移（空集表示无转移）。
pub fn lr0_goto(
    items: &BTreeSet<LrItem>,
    symbol: &str,
    rules: &Rules,
    nonterm_set: &BTreeSet<String>,
) -> BTreeSet<LrItem> {
    let mut moved = BTreeSet::new();
    for item in items {
        let rhs = rhs_of(rules, &item.lhs, item.prod);
        if (item.dot as usize) < rhs.len() && rhs[item.dot as usize] == symbol {
            moved.insert(LrItem {
                lhs: item.lhs.clone(),
                prod: item.prod,
                dot: item.dot + 1,
            });
        }
    }
    if moved.is_empty() {
        return BTreeSet::new();
    }
    lr0_closure(moved, rules, nonterm_set)
}

/// 构造 LR(0) 项集族（广度优先，状态编号稳定）。
pub fn lr0_build_automaton(
    rules: &Rules,
    nonterm_set: &BTreeSet<String>,
    start: &str,
    out_states: &mut Vec<SlrStateValue>,
    out_transitions: &mut BTreeMap<(i32, String), i32>,
) {
    let start_state = lr0_closure(
        BTreeSet::from([LrItem { lhs: start.to_string(), prod: 0, dot: 0 }]),
        rules,
        nonterm_set,
    );
    out_states.clear();
    out_states.push(SlrStateValue { items: start_state.clone() });
    let mut state_ids: BTreeMap<BTreeSet<LrItem>, i32> = BTreeMap::new();
    state_ids.insert(start_state, 0);
    let mut pending: Vec<i32> = vec![0];
    let mut head = 0usize; // 队列头（广度优先）
    while head < pending.len() {
        let state_id = pending[head];
        head += 1;
        let mut symbols: Vec<String> = Vec::new();
        for item in &out_states[state_id as usize].items {
            let rhs = rhs_of(rules, &item.lhs, item.prod);
            if item.dot as usize >= rhs.len() {
                continue;
            }
            let symbol = &rhs[item.dot as usize];
            if !symbols.contains(symbol) {
                symbols.push(symbol.clone());
            }
        }
        for symbol in symbols {
            let target = lr0_goto(&out_states[state_id as usize].items, &symbol, rules, nonterm_set);
            if target.is_empty() {
                continue;
            }
            if !state_ids.contains_key(&target) {
                let new_id = out_states.len() as i32;
                state_ids.insert(target.clone(), new_id);
                out_states.push(SlrStateValue { items: target });
                pending.push(new_id);
                out_transitions.insert((state_id, symbol), new_id);
            } else {
                let existing = expect_internal(state_ids.get(&target), "状态表缺失（内部一致性错误）");
                out_transitions.insert((state_id, symbol), *existing);
            }
        }
    }
}

/// LR(0) 状态值（[`crate::analysis::SlrState`] 的内部别名）。
pub type SlrStateValue = crate::analysis::SlrState;

/// 把 LR(0) 项渲染成 `lhs -> a . b` 的可读文本。
pub fn lr0_item_text(item: &LrItem, rules: &Rules) -> String {
    let mut rhs: Vec<String> = rhs_of(rules, &item.lhs, item.prod).to_vec();
    let position = std::cmp::min(item.dot.max(0) as usize, rhs.len());
    rhs.insert(position, ".".to_string());
    format!("({} -> {})", item.lhs, rhs.join(" "))
}

/// 把整个 LR(0) 项集渲染成一行文本，用于冲突诊断。
pub fn lr0_state_text(state_items: &BTreeSet<LrItem>, rules: &Rules) -> String {
    let joined: Vec<String> = state_items.iter().map(|item| lr0_item_text(item, rules)).collect();
    format!("[{}]", joined.join(", "))
}

// ---------------------------------------------------------------------
// 通用小工具
// ---------------------------------------------------------------------

/// 按列表顺序去重（对应 Python 的 list(dict.fromkeys(...))）。
pub fn unique_in_order(values: &[String]) -> Vec<String> {
    let mut result = Vec::new();
    let mut seen = BTreeSet::new();
    for value in values {
        if seen.insert(value.clone()) {
            result.push(value.clone());
        }
    }
    result
}

// FIRST 阶段：全表重扫的不动点迭代。遇到终结符即并入并停止；遇到非终结符
// 先并入其 FIRST 去掉 EPSILON 的部分，仅当它可空才继续向右扫描。
/// 计算所有非终结符的 FIRST 集合（含 EPSILON 表示可空）。
pub fn compute_first(
    rules: &Rules,
    terminals: &[String],
    nonterms: &[String],
) -> BTreeMap<String, BTreeSet<String>> {
    let terminal_set: BTreeSet<&String> = terminals.iter().collect();
    let mut first: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for name in nonterms {
        first.insert(name.clone(), BTreeSet::new());
    }
    let mut changed = true;
    while changed {
        changed = false;
        for (lhs, productions) in rules {
            for production in productions {
                let rhs = &production.rhs;
                let mut index = 0usize;
                let mut fell_through = true;
                while index < rhs.len() {
                    let symbol = &rhs[index];
                    if terminal_set.contains(symbol) {
                        if !first.get(lhs).map(|set| set.contains(symbol)).unwrap_or(false) {
                            first.get_mut(lhs).map(|set| set.insert(symbol.clone()));
                            changed = true;
                        }
                        fell_through = false;
                        break;
                    }
                    let before = first.get(lhs).map(|set| set.len()).unwrap_or(0);
                    let source = first.get(symbol).cloned().unwrap_or_default();
                    for value in source {
                        if value != EPSILON {
                            first.get_mut(lhs).map(|set| set.insert(value));
                        }
                    }
                    if first.get(lhs).map(|set| set.len()).unwrap_or(0) != before {
                        changed = true;
                    }
                    if !first.get(symbol).map(|set| set.contains(EPSILON)).unwrap_or(false) {
                        fell_through = false;
                        break;
                    }
                    index += 1;
                }
                if fell_through && !first.get(lhs).map(|set| set.contains(EPSILON)).unwrap_or(false) {
                    first.get_mut(lhs).map(|set| set.insert(EPSILON.to_string()));
                    changed = true;
                }
            }
        }
    }
    first
}

// FOLLOW 阶段：起始符号先放入 END，再反复扫描每个右部非终结符，把其右侧
// 后缀的 FIRST（去掉 EPSILON）并入；后缀整体可空时再传播左部的 FOLLOW。
/// 计算所有非终结符的 FOLLOW 集合。
pub fn compute_follow(
    start: &str,
    rules: &Rules,
    terminals: &[String],
    nonterms: &[String],
    first: &BTreeMap<String, BTreeSet<String>>,
) -> BTreeMap<String, BTreeSet<String>> {
    let terminal_set: BTreeSet<&String> = terminals.iter().collect();
    let nonterm_set: BTreeSet<&String> = nonterms.iter().collect();
    let mut follow: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for name in nonterms {
        follow.insert(name.clone(), BTreeSet::new());
    }
    follow.entry(start.to_string()).or_default().insert("END".to_string());
    let mut changed = true;
    while changed {
        changed = false;
        for (lhs, productions) in rules {
            for production in productions {
                let rhs = &production.rhs;
                for index in 0..rhs.len() {
                    let symbol = &rhs[index];
                    if !nonterm_set.contains(symbol) {
                        continue;
                    }
                    let mut suffix_first = BTreeSet::new();
                    let mut nullable = true;
                    for after in index + 1..rhs.len() {
                        let next = &rhs[after];
                        if next == ERROR_TOKEN_NAME {
                            // FOLLOW 里不含 error：error 是恢复用的伪终结符，
                            // 只当它是「后面还有东西、但不可空」的边界来截断传播
                            nullable = false;
                            break;
                        }
                        if terminal_set.contains(next) {
                            suffix_first.insert(next.clone());
                            nullable = false;
                            break;
                        }
                        if let Some(set) = first.get(next) {
                            for value in set {
                                if value != EPSILON {
                                    suffix_first.insert(value.clone());
                                }
                            }
                            if !set.contains(EPSILON) {
                                nullable = false;
                                break;
                            }
                        } else {
                            nullable = false;
                            break;
                        }
                    }
                    let before = follow.get(symbol).map(|set| set.len()).unwrap_or(0);
                    if let Some(target) = follow.get_mut(symbol) {
                        target.extend(suffix_first);
                    }
                    if nullable {
                        let lhs_follow = follow.get(lhs).cloned().unwrap_or_default();
                        if let Some(target) = follow.get_mut(symbol) {
                            target.extend(lhs_follow);
                        }
                    }
                    if follow.get(symbol).map(|set| set.len()).unwrap_or(0) != before {
                        changed = true;
                    }
                }
            }
        }
    }
    follow
}

/// 给规则表里的产生式编号：(左部, 规则内下标) -> 全局编号。
pub fn slr_production_ids(rules: &Rules) -> ProductionIds {
    let mut ids = ProductionIds::new();
    for (lhs, productions) in rules {
        for index in 0..productions.len() {
            ids.insert((lhs.clone(), index as i32), ids.len() as i32);
        }
    }
    ids
}

/// 增加虚拟起始符号，构造增广文法。
pub fn augment_grammar(grammar: &Grammar, start_symbol: &str) -> Grammar {
    let mut result = Grammar::default();
    result.start = start_symbol.to_string();
    let mut start_production = Production::default();
    start_production.rhs.push(grammar.start.clone());
    start_production.action = String::new();
    result
        .rules
        .insert(start_symbol.to_string(), vec![start_production]);
    for (name, productions) in &grammar.rules {
        result.rules.insert(name.clone(), productions.clone());
    }
    result
}

/// 把一条 ACTION 表项渲染成可读文本。
pub fn slr_action_text(action: &LrAction, rules: &Rules, production_ids: &ProductionIds) -> String {
    if action.kind == LrActionKind::Shift {
        return format!("移进到状态 {}", action.value);
    }
    if action.kind == LrActionKind::Accept {
        return "接受".to_string();
    }
    for ((lhs, index), id) in production_ids {
        if *id == action.value {
            let mut rhs = String::new();
            for symbol in rhs_of(rules, lhs, *index) {
                if !rhs.is_empty() {
                    rhs.push(' ');
                }
                rhs.push_str(symbol);
            }
            if rhs.is_empty() {
                rhs = "%empty".to_string();
            }
            return format!("按产生式 {}（{} -> {}）归约", action.value, lhs, rhs);
        }
    }
    format!("按产生式 {} 归约", action.value)
}

/// 按新旧动作类型给出冲突种类文本。
pub fn slr_conflict_text(previous: &LrAction, value: &LrAction) -> String {
    let has_shift =
        previous.kind == LrActionKind::Shift || value.kind == LrActionKind::Shift;
    let has_reduce =
        previous.kind == LrActionKind::Reduce || value.kind == LrActionKind::Reduce;
    if has_shift && has_reduce {
        return "移进/归约冲突".to_string();
    }
    if has_reduce {
        return "归约/归约冲突".to_string();
    }
    if has_shift {
        return "移进/移进冲突".to_string();
    }
    "接受动作冲突".to_string()
}

/// 产生式优先级映射：全局产生式编号 -> (结合性, 优先级)。
pub type ProductionPriority = BTreeMap<i32, (String, i32)>;

/// 算出每条产生式的 (结合性, 优先级)（键是 (左部, 规则内下标)）。
pub fn compute_production_priority(
    rules: &Rules,
    priority: &PriorityConfig,
) -> BTreeMap<(String, i32), (String, i32)> {
    let mut result = BTreeMap::new();
    for (lhs, productions) in rules {
        for index in 0..productions.len() {
            let production = &productions[index];
            let token = match priority.production_prec.get(&(lhs.clone(), index as i32)) {
                Some(token) => token.clone(),
                None => {
                    // %prec 没写：取右部最右边的非终结符（终结符）
                    let mut token_value = String::new();
                    for symbol in production.rhs.iter().rev() {
                        if !rules.contains_key(symbol) {
                            token_value = symbol.clone();
                            break;
                        }
                    }
                    token_value
                }
            };
            if token.is_empty() {
                continue;
            }
            let level = match priority.precedence.get(&token) {
                Some(level) => *level,
                None => continue,
            };
            let assoc = priority
                .associativity
                .get(&token)
                .cloned()
                .unwrap_or_else(|| "left".to_string());
            result.insert((lhs.clone(), index as i32), (assoc, level));
        }
    }
    result
}

/// 按优先级 / 结合性消解一个移进/归约冲突。
///
/// 返回 "shift" / "reduce" / "none"（%nonassoc 链式使用）；无法消解返回空串。
pub fn try_resolve_shift_reduce(
    previous: &LrAction,
    value: &LrAction,
    token: &str,
    precedence: &BTreeMap<String, i32>,
    associativity: &BTreeMap<String, String>,
    production_priority: &ProductionPriority,
    out_reason: &mut String,
) -> String {
    let has_shift =
        previous.kind == LrActionKind::Shift || value.kind == LrActionKind::Shift;
    let has_reduce =
        previous.kind == LrActionKind::Reduce || value.kind == LrActionKind::Reduce;
    if !(has_shift && has_reduce) {
        return String::new();
    }
    let reduce_action = if previous.kind == LrActionKind::Reduce { previous } else { value };
    let reduce_id = reduce_action.value;
    let shift_level = precedence.get(token).copied();
    let reduce_conf = production_priority.get(&reduce_id).cloned();
    let (reduce_assoc, reduce_level) = match (shift_level, reduce_conf) {
        (Some(_), Some(conf)) => conf,
        _ => return String::new(),
    };
    let shift_level = expect_internal(shift_level, "上面已确认存在（内部一致性错误）");
    let assoc = associativity
        .get(token)
        .cloned()
        .unwrap_or(reduce_assoc);
    if shift_level > reduce_level {
        *out_reason = format!(
            "优先级（移进 {} 优先级 {} 高于产生式 P{} 的 {}）",
            token, shift_level, reduce_id, reduce_level
        );
        return "shift".to_string();
    }
    if shift_level < reduce_level {
        *out_reason = format!(
            "优先级（产生式 P{} 优先级 {} 高于移进 {} 的 {}）",
            reduce_id, reduce_level, token, shift_level
        );
        return "reduce".to_string();
    }
    if assoc == "left" {
        *out_reason = format!("%left 结合性（{}）", token);
        return "reduce".to_string();
    }
    if assoc == "right" {
        *out_reason = format!("%right 结合性（{}）", token);
        return "shift".to_string();
    }
    if assoc == "nonassoc" {
        *out_reason = format!("%nonassoc 不允许链式使用（{}）", token);
        return "none".to_string();
    }
    String::new()
}

// ---------------------------------------------------------------------
// ACTION 表记录器与冲突消解
// ---------------------------------------------------------------------

// 冲突消解顺序：先按 %prec / 结合性尝试移进/归约；无法消解时按 yacc 惯例
// 移进优先；归约/归约冲突按确定性模式就地决策或留给调用方拆分状态。
/// 写 ACTION 表的记录器：能消解就消解，不能就记成未消解冲突。
pub struct LrRecorder<'a> {
    /// 模式标签（"SLR" / "LALR" / …）
    pub label: &'a str,
    /// 规则表
    pub rules: &'a Rules,
    /// 产生式编号映射
    pub production_ids: &'a ProductionIds,
    /// 输出 ACTION 表
    pub action: &'a mut BTreeMap<(i32, String), LrAction>,
    /// Token 优先级
    pub precedence: BTreeMap<String, i32>,
    /// Token 结合性
    pub associativity: BTreeMap<String, String>,
    /// 产生式优先级（全局编号 -> (结合性, 优先级)）
    pub production_priority: ProductionPriority,
    /// 状态渲染函数（冲突说明用）
    pub state_text: &'a dyn Fn(i32) -> String,
    /// 已消解冲突
    pub resolutions: &'a mut Vec<LrResolution>,
    /// 未消解冲突
    pub unresolved: &'a mut Vec<LrConflict>,
    /// 生成期警告（可为 None）
    pub warnings: Option<&'a mut Vec<String>>,
    /// 归约/归约冲突是否就地决策（确定性 LR 为 true，IELR 探测阶段为 false）
    pub resolve_reduce_reduce: bool,
}

impl<'a> LrRecorder<'a> {
    /// 写一条 ACTION 表项并处理冲突。
    ///
    /// * `token`：触发冲突的 Token 名（查 %prec / 结合性用）。
    /// * `token_text`：冲突说明里显示的 Token 文本；空表示与 `token` 相同。
    ///   LR(k) / LALR(k) 的归约按 k 元组展望符建列，此时 `token` 传元组首个
    ///   Token，`token_text` 传整个元组的可读文本。
    pub fn record(
        &mut self,
        state_id: i32,
        symbol: &str,
        value: LrAction,
        token: &str,
        token_text: &str,
    ) {
        let shown = if token_text.is_empty() { token.to_string() } else { token_text.to_string() };
        let key = (state_id, symbol.to_string());
        let previous = match self.action.get(&key) {
            None => {
                self.action.insert(key.clone(), value);
                return;
            }
            Some(found) => *found,
        };
        if previous == value {
            // 同一个符号由多个项产生相同动作（GOTO 是确定性的），不是冲突
            return;
        }
        let kind = slr_conflict_text(&previous, &value);
        let mut reason = String::new();
        let resolved = try_resolve_shift_reduce(
            &previous,
            &value,
            token,
            &self.precedence,
            &self.associativity,
            &self.production_priority,
            &mut reason,
        );
        if resolved == "shift" {
            let winner = if previous.kind == LrActionKind::Shift { previous } else { value };
            self.action.insert(key, winner);
            self.resolutions.push(LrResolution {
                state: state_id,
                token: token.to_string(),
                kind,
                reason,
                chosen: "移进".to_string(),
                discarded: String::new(),
            });
            return;
        }
        if resolved == "reduce" {
            let winner = if previous.kind == LrActionKind::Reduce { previous } else { value };
            self.action.insert(key, winner);
            self.resolutions.push(LrResolution {
                state: state_id,
                token: token.to_string(),
                kind,
                reason,
                chosen: "归约".to_string(),
                discarded: String::new(),
            });
            return;
        }
        let mut text = format!(
            "{} 冲突（状态 {}，Token {}）：{}；已有 {}，新增 {}；涉及项集 {}",
            self.label,
            state_id,
            shown,
            kind,
            slr_action_text(&previous, self.rules, self.production_ids),
            slr_action_text(&value, self.rules, self.production_ids),
            (self.state_text)(state_id),
        );
        if !reason.is_empty() {
            text.push_str(&format!("；{}", reason));
        } else if kind == "移进/归约冲突" {
            let winner = if previous.kind == LrActionKind::Shift { previous } else { value };
            // 这里不返回（后面可能还有归约/归约冲突处理），key 只能克隆
            self.action.insert(key.clone(), winner);
            text.push_str("；没有可用的优先级，默认移进优先（可用 %expect 放行）");
        }
        if self.resolve_reduce_reduce && kind == "归约/归约冲突" {
            // 确定性 LR 模式的归约/归约冲突：按 yacc 惯例就地选一条产生式，
            // 让生成继续下去，同时给一条醒目的大警告（不让它静默发生）。
            let previous_level = self
                .production_priority
                .get(&previous.value)
                .map(|conf| conf.1)
                .unwrap_or(-1);
            let value_level = self
                .production_priority
                .get(&value.value)
                .map(|conf| conf.1)
                .unwrap_or(-1);
            let use_precedence = previous_level != value_level;
            // 优先级相同时取产生式编号更小的那个 —— 也就是文法里更早出现的
            let keep_previous = if use_precedence {
                previous_level > value_level
            } else {
                previous.value <= value.value
            };
            let winner = if keep_previous { previous } else { value };
            let loser = if keep_previous { value } else { previous };
            self.action.insert(key, winner);
            let rr_reason = if use_precedence {
                format!(
                    "优先级高的胜出（优先级 {} > {}，来自 %prec 或终结符优先级）",
                    std::cmp::max(previous_level, value_level),
                    std::cmp::min(previous_level, value_level)
                )
            } else {
                "yacc 惯例：取文法里更早出现的产生式".to_string()
            };
            let winner_text = slr_action_text(&winner, self.rules, self.production_ids);
            let loser_text = slr_action_text(&loser, self.rules, self.production_ids);
            self.resolutions.push(LrResolution {
                state: state_id,
                token: shown,
                kind,
                reason: rr_reason,
                chosen: winner_text,
                discarded: loser_text,
            });
            return;
        }
        if symbol == ERROR_TOKEN_NAME {
            if let Some(warnings) = self.warnings.as_deref_mut() {
                // error 列按 yacc 惯例移进优先。error 不在任何 FOLLOW 里，正常
                // 文法几乎不会走到这里；真出现时只记一条警告，不让生成失败。
                let winner = if previous.kind == LrActionKind::Shift {
                    previous
                } else if value.kind == LrActionKind::Shift {
                    value
                } else {
                    previous
                };
                self.action.insert(key, winner);
                warnings.push(format!("{}；error 列按 yacc 惯例取移进优先", text));
                return;
            }
        }
        self.unresolved.push(LrConflict {
            kind,
            state: state_id,
            token: token.to_string(),
            text,
        });
    }
}

/// 构造写 ACTION 表的记录器（见 [`LrRecorder`]）。
pub fn make_lr_recorder<'a>(
    label: &'a str,
    state_text: &'a dyn Fn(i32) -> String,
    rules: &'a Rules,
    production_ids: &'a ProductionIds,
    action: &'a mut BTreeMap<(i32, String), LrAction>,
    priority: &PriorityConfig,
    resolutions: &'a mut Vec<LrResolution>,
    unresolved: &'a mut Vec<LrConflict>,
    warnings: Option<&'a mut Vec<String>>,
    resolve_reduce_reduce: bool,
) -> LrRecorder<'a> {
    let mut production_priority = ProductionPriority::new();
    for (key, conf) in compute_production_priority(rules, priority) {
        if let Some(id) = production_ids.get(&key) {
            production_priority.insert(*id, conf);
        }
    }
    LrRecorder {
        label,
        rules,
        production_ids,
        action,
        precedence: priority.precedence.clone(),
        associativity: priority.associativity.clone(),
        production_priority,
        state_text,
        resolutions,
        unresolved,
        warnings,
        resolve_reduce_reduce,
    }
}

/// 把归约/归约冲突的自动决策汇总成一条醒目的大警告。
///
/// 只看 `resolutions[from..]` 里的归约/归约条目（这一次建表新产生的），
/// 最多列 8 条、其余汇总成一行。
pub fn append_reduce_reduce_warning(
    label: &str,
    resolutions: &[LrResolution],
    from: usize,
    out_warnings: &mut Vec<String>,
) {
    let entries: Vec<&LrResolution> = resolutions
        .get(from..)
        .unwrap_or_default()
        .iter()
        .filter(|entry| entry.kind == "归约/归约冲突")
        .collect();
    if entries.is_empty() {
        return;
    }
    let shown = std::cmp::min(8usize, entries.len());
    let mut banner = String::new();
    banner.push_str("================================================================\n");
    banner.push_str(&format!(
        "归约/归约冲突！{} 分析表里有 {} 处归约/归约冲突，已自动选择一条产生式继续生成：\n",
        label,
        entries.len()
    ));
    for entry in entries.iter().take(shown) {
        banner.push_str(&format!(
            "  · 状态 {}，Token {}：选 {}",
            entry.state, entry.token, entry.chosen
        ));
        if !entry.discarded.is_empty() {
            banner.push_str(&format!("，弃 {}", entry.discarded));
        }
        if !entry.reason.is_empty() {
            banner.push_str(&format!("（{}）", entry.reason));
        }
        banner.push('\n');
    }
    if entries.len() > shown {
        banner.push_str(&format!(
            "  · 还有 {} 处同类冲突，详见产物 RESULT.md 的「冲突消解」一节\n",
            entries.len() - shown
        ));
    }
    banner.push_str(&format!(
        "  这说明文法在这里是二义的（或对 {} 二义），解析结果取决于这些选择；换 k 或换模式可能换一条产生式。\n",
        label
    ));
    banner.push_str(
        "  想自己拍板就给产生式加 %prec（优先级高的胜出），或者改写文法把两种情况分开。\n",
    );
    banner.push_str("================================================================");
    out_warnings.push(banner);
}

/// 数出按 yacc 惯例就地消解掉的归约/归约冲突条数。
pub fn auto_resolved_reduce_reduce_count(resolutions: &[LrResolution]) -> i32 {
    resolutions
        .iter()
        .filter(|item| item.kind == "归约/归约冲突")
        .count() as i32
}

/// %expect 语义：允许保留预期数量的冲突，其余一律报错。
///
/// 优先检查归约/归约冲突；未写 `%expect` 时，若只有自动消解的归约/归约
/// 冲突则以警告放行，其余未消解冲突一律报错。
///
/// # Errors
/// 存在归约/归约冲突、未消解冲突或实际冲突数与 `%expect` 不一致时返回错误。
pub fn check_unresolved_conflicts(
    label: &str,
    unresolved: &[LrConflict],
    auto_resolved_rr: i32,
    expect_conflicts: Option<i32>,
) -> Result<()> {
    let total = unresolved.len() as i32 + auto_resolved_rr;
    if total == 0 {
        return Ok(());
    }
    for item in unresolved {
        if item.kind == "归约/归约冲突" {
            return Err(Error::new(item.text.clone(), 0));
        }
    }
    match expect_conflicts {
        None => {
            // 只有自动消解的归约/归约冲突时维持原样：已有大警告，不因没写
            // %expect 就中止生成；有未消解冲突则照旧报错。
            if unresolved.is_empty() {
                return Ok(());
            }
            let first_text = unresolved
                .first()
                .map(|item| item.text.clone())
                .unwrap_or_default();
            Err(Error::new(first_text, 0))
        }
        Some(expect) => {
            if total != expect {
                let first = unresolved
                    .first()
                    .map(|item| item.text.clone())
                    .unwrap_or_default();
                return Err(Error::new(
                    format!(
                        "{}：%expect {} 与实际冲突数 {}（未消解 {} + 自动消解归约/归约 {}）不一致；{}",
                        label,
                        expect,
                        total,
                        unresolved.len(),
                        auto_resolved_rr,
                        first
                    ),
                    0,
                ));
            }
            let joined = unresolved
                .iter()
                .map(|item| item.text.clone())
                .collect::<Vec<_>>()
                .join("；");
            eprintln!(
                "{}：{} 个冲突与 %expect {} 一致（未消解 {} + 自动消解归约/归约 {}），移进/归约冲突按移进优先继续生成；{}",
                label,
                total,
                expect,
                unresolved.len(),
                auto_resolved_rr,
                joined
            );
            Ok(())
        }
    }
}

/// 教学模式的冲突提示语（LR(0) / LR(1) 报告用）。
pub fn teaching_conflict_note(label: &str, unresolved: &[LrConflict]) -> String {
    if unresolved.is_empty() {
        return String::new();
    }
    let mut shift_reduce = 0i32;
    let mut reduce_reduce = 0i32;
    for item in unresolved {
        if item.kind == "归约/归约冲突" {
            reduce_reduce += 1;
        } else {
            shift_reduce += 1;
        }
    }
    format!(
        "该文法不是 {} 文法：表里有 {} 处未消解冲突（移进/归约 {} 处，归约/归约 {} 处）。教学模式不中止生成：移进/归约取移进（yacc 默认），归约/归约取先到的归约；生成的解析器在这几处不再是唯一的 LR 分析。",
        label,
        unresolved.len(),
        shift_reduce,
        reduce_reduce
    )
}

/// 按模式处理未消解冲突（各模式严宽差别都收在这里）。
///
/// `allow_conflicts` 为真且未写 `%expect` 时直接放行（冲突写进报告）；
/// 其余情况交给 [`check_unresolved_conflicts`] 统一判定。
///
/// # Errors
/// 当前模式不放行冲突且冲突校验失败时返回错误。
pub fn check_unresolved_conflicts_for_mode(
    label: &str,
    result: &AnalysisResult,
    allow_conflicts: bool,
) -> Result<()> {
    if allow_conflicts && result.priority.expect_conflicts.is_none() {
        // 放行：冲突不中止生成，写进报告交给读者判断
        return Ok(());
    }
    check_unresolved_conflicts(
        label,
        &result.unresolved,
        auto_resolved_reduce_reduce_count(&result.resolutions),
        result.priority.expect_conflicts,
    )
}

/// 追加教学模式的 `[教学提示]` 与 `[教学对照]` 小节。
pub fn append_teaching_section(analysis: &AnalysisResult, lines: &mut Vec<String>) {
    if !analysis.teach {
        return;
    }
    let label = mode_label_text(&analysis.mode);
    lines.push(String::new());
    lines.push("[教学提示]".to_string());
    if analysis.unresolved.is_empty() {
        lines.push(format!(
            "该文法是 {} 文法：表里没有未消解冲突，解析动作唯一确定。",
            label
        ));
    } else {
        lines.push(teaching_conflict_note(&label, &analysis.unresolved));
    }
    lines.push(String::new());
    lines.push("[教学对照]".to_string());
    let mut count = |name: &str, value: usize| {
        lines.push(format!("{} = {}", name, value));
    };
    if analysis.mode == "lr0" {
        count("LR(0) 状态数", analysis.slr_states.len());
        count("LR(0) 表未消解冲突数", analysis.unresolved.len());
    } else if analysis.mode == "slr" {
        count("LR(0) 状态数", analysis.slr_states.len());
        count("SLR(1) 表未消解冲突数", analysis.unresolved.len());
    } else if analysis.mode == "lalr" {
        count("规范 LR(1) 状态数", analysis.lr1_state_count as usize);
        count("LALR 状态数", analysis.lalr_states.len());
        count("LALR 表未消解冲突数", analysis.unresolved.len());
    } else if analysis.mode == "lr1" {
        count("规范 LR(1) 状态数", analysis.lalr_states.len());
        count("LALR 同心合并后状态数", analysis.lr1_merged_state_count as usize);
        count("LR(1) 表未消解冲突数", analysis.unresolved.len());
    } else if analysis.mode == "ielr" {
        count("LALR 状态数（拆分前）", analysis.ielr_lalr_state_count as usize);
        count("IELR 状态数（拆分后）", analysis.lalr_states.len());
        count("规范 LR(1) 状态数", analysis.lr1_state_count as usize);
        count("状态拆分数", analysis.ielr_splits.len());
        count("IELR 表未消解冲突数", analysis.unresolved.len());
    }
}

/// 按固定顺序排列 Token 集合（EPS 与未知 Token 排最后，再按字典序）。
pub fn ordered_tokens(values: &BTreeSet<String>, order: &BTreeMap<String, i32>) -> Vec<String> {
    let mut result: Vec<String> = values.iter().cloned().collect();
    result.sort_by(|left, right| {
        let left_order = order.get(left).copied().unwrap_or(999999);
        let right_order = order.get(right).copied().unwrap_or(999999);
        if left_order != right_order {
            left_order.cmp(&right_order)
        } else {
            left.cmp(right)
        }
    });
    result
}

/// 把产生式右部拼接成文本（空右部显示 %empty）。
pub fn join_rhs(rhs: &[String]) -> String {
    if rhs.is_empty() {
        return "%empty".to_string();
    }
    rhs.join(" ")
}

/// 把一条 ACTION 表项渲染成可读文本（与 Python 一致）。
pub fn slr_entry_text(entry: &LrAction) -> String {
    match entry.kind {
        LrActionKind::Shift => format!("移进 {}", entry.value),
        LrActionKind::Accept => "接受".to_string(),
        LrActionKind::Reduce => format!("归约 P{}", entry.value),
    }
}

/// LR 分析的公共准备：增广文法、终结符/非终结符列表、FIRST 集合。
pub fn prepare_lr_analysis(
    grammar: &Grammar,
    tokens: &[String],
    start_symbol: &str,
    mode: &str,
    out: &mut AnalysisResult,
    out_nonterm_set: &mut BTreeSet<String>,
) {
    out.mode = mode.to_string();
    out.grammar = augment_grammar(grammar, start_symbol);
    let mut all_tokens: Vec<String> =
        DEFAULT_TOKEN_NAMES.iter().map(|name| name.to_string()).collect();
    all_tokens.extend(tokens.iter().cloned());
    all_tokens.push("END".to_string());
    // error 是恢复用的伪终结符：只有文法真的写了 error 才把它加进终结符集合
    // （加在末尾，所以没用 error 的文法索引完全不变），且必须在算 FIRST 之前。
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
    out_nonterm_set.clear();
    out.nonterms.clear();
    for name in out.grammar.rules.keys() {
        out.nonterms.push(name.clone());
        out_nonterm_set.insert(name.clone());
    }
    out.first = compute_first(&out.grammar.rules, &out.terminals, &out.nonterms);
}

/// k 元组列编码在 64 位里放得下的最大 k。
pub fn lookahead_encoding_max_k(terminal_count: usize) -> i32 {
    if terminal_count <= 1 {
        return i32::MAX;
    }
    let limit = i64::MAX as u64;
    let mut value: u64 = 1;
    let mut k = 0i32;
    while value <= limit / terminal_count as u64 {
        value *= terminal_count as u64;
        k += 1;
    }
    k
}

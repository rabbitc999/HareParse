//! `lrk_detail`：LR(k) / LALR(k) / SLR(k) 的 k 元组展望符机器。
//!
//! 对应 C++ `analysis_lrk.cpp` 的 `lrk_detail` 命名空间：
//!
//! - 项仍然是 [`Lr1Item`]，`lookahead` 存 k 元组键（k = 1 时就是 Token 名）；
//! - ACTION 表分两层：移进只依赖下一个 Token（单 Token 列），归约按 k 元组
//!   展望符建列；
//! - FIRST_k / FOLLOW_k 的不动点集合与键的内部表示无关（集合只做并集），
//!   这里统一用字符串键；自动机构造沿用 C++ 快速路径的遍历顺序
//!   （符号按字典序、状态广度优先编号），保证状态编号与 C++ 一致。

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::analysis::detail::{productions_of, rhs_of, Rules};
use crate::analysis::{
    lookahead_key_of, lookahead_key_text, AnalysisResult, LalrState, Lr1Item, LrAction,
    LrActionKind, LrItem,
};
use crate::error::fatal_internal;
use crate::grammar_types::{ERROR_TOKEN_NAME, PriorityConfig};

/// k 元组键的分隔符：终结符名里不会出现控制字符，不会跟 Token 名撞。
const LOOKAHEAD_SEPARATOR: char = '\u{1}';

/// 紧凑键支持的最大 k；超过时回退到「按首现顺序遍历符号」的慢速自动机。
const COMPACT_MAX_K: i32 = 8;

/// 键里符号个数（空串为 0）。
pub fn key_length(key: &str) -> usize {
    if key.is_empty() {
        return 0;
    }
    key.matches(LOOKAHEAD_SEPARATOR).count() + 1
}

/// 拼接两个键并截断到 k 个符号。
pub fn join_truncated(prefix: &str, tail: &str, k: i32) -> String {
    let mut symbols = crate::analysis::lookahead_key_symbols(prefix);
    for symbol in crate::analysis::lookahead_key_symbols(tail) {
        if symbols.len() as i32 >= k {
            break;
        }
        symbols.push(symbol);
    }
    lookahead_key_of(&symbols)
}

/// 取键的第一个符号（归约列的 %prec 按元组首 Token 判定）。
pub fn first_symbol_of_key(key: &str) -> String {
    crate::analysis::lookahead_key_symbols(key)
        .into_iter()
        .next()
        .unwrap_or_default()
}

/// k 个 END 的键（接受动作所在的列）。
pub fn end_lookahead_key(k: i32) -> String {
    lookahead_key_of(&vec!["END".to_string(); k.max(0) as usize])
}

/// 把展望符集合渲染成文本（空键显示 %empty，其余按 k 元组展开）。
pub fn lookahead_set_text(keys: &BTreeSet<String>) -> String {
    let mut text = String::new();
    for key in keys {
        if !text.is_empty() {
            text.push_str(", ");
        }
        let shown = if key.is_empty() {
            "%empty".to_string()
        } else {
            lookahead_key_text(key)
        };
        text.push_str(&shown);
    }
    text
}

/// 计算 FIRST_k(符号序列)（k 元组键集合；序列可空时含空键）。
pub fn first_k_of_sequence(
    sequence: &[String],
    k: i32,
    nonterm_set: &BTreeSet<String>,
    first_k: &BTreeMap<String, BTreeSet<String>>,
) -> BTreeSet<String> {
    let mut current: BTreeSet<String> = BTreeSet::new();
    current.insert(String::new());
    for symbol in sequence {
        let pieces: BTreeSet<String> = if nonterm_set.contains(symbol) {
            match first_k.get(symbol) {
                Some(values) => values.clone(),
                None => return BTreeSet::new(),
            }
        } else {
            BTreeSet::from([symbol.clone()])
        };
        let mut next = BTreeSet::new();
        for prefix in &current {
            for piece in &pieces {
                next.insert(join_truncated(prefix, piece, k));
            }
        }
        current = next;
        let all_full = current.iter().all(|value| key_length(value) >= k as usize);
        if all_full {
            break;
        }
    }
    current
}

/// 把尾串接到前缀集合上（逐个截断到 k）。
pub fn extend_lookahead(
    prefixes: &BTreeSet<String>,
    tail: &str,
    k: i32,
) -> BTreeSet<String> {
    let mut result = BTreeSet::new();
    for prefix in prefixes {
        result.insert(join_truncated(prefix, tail, k));
    }
    result
}

// FIRST_k / FOLLOW_k 阶段：用长度不超过 k 的终结符串键做不动点迭代，
// 键的内部分隔符避免与 Token 名冲突，集合传播只做并集与截断。
/// 计算 FIRST_k（不动点：左到右卷积 + 全表重扫）。
pub fn compute_first_k(
    rules: &Rules,
    _terminals: &[String],
    nonterms: &[String],
    k: i32,
) -> BTreeMap<String, BTreeSet<String>> {
    let nonterm_set: BTreeSet<String> = nonterms.iter().cloned().collect();
    let mut first_k: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for name in nonterms {
        first_k.insert(name.clone(), BTreeSet::new());
    }
    let mut changed = true;
    while changed {
        changed = false;
        for (lhs, productions) in rules {
            // 先取再放回：避免 entry 借用与 FIRST_k 查询冲突
            let mut target = first_k.get(lhs).cloned().unwrap_or_default();
            for production in productions {
                // 左到右卷积：current 是「前缀集合」，每碰到一个符号就接上
                let mut current: BTreeSet<String> = BTreeSet::new();
                current.insert(String::new()); // 空串 = 什么都不产生
                for symbol in &production.rhs {
                    let pieces: BTreeSet<String> = if nonterm_set.contains(symbol) {
                        first_k.get(symbol).cloned().unwrap_or_default()
                    } else {
                        BTreeSet::from([symbol.clone()])
                    };
                    let mut next = BTreeSet::new();
                    for prefix in &current {
                        for piece in &pieces {
                            next.insert(join_truncated(prefix, piece, k));
                        }
                    }
                    current = next;
                    let all_full =
                        current.iter().all(|value| key_length(value) >= k as usize);
                    if all_full {
                        // 已经全部截断到 k 个符号，再接符号也不会变
                        break;
                    }
                }
                for value in &current {
                    if target.insert(value.clone()) {
                        changed = true;
                    }
                }
            }
            first_k.insert(lhs.clone(), target);
        }
    }
    first_k
}

/// 计算 FOLLOW_k（不动点：FIRST_k(β) 接 FOLLOW_k(左部) 传给右部非终结符）。
pub fn compute_follow_k(
    start: &str,
    rules: &Rules,
    nonterms: &[String],
    k: i32,
    first_k: &BTreeMap<String, BTreeSet<String>>,
) -> BTreeMap<String, BTreeSet<String>> {
    let nonterm_set: BTreeSet<String> = nonterms.iter().cloned().collect();
    let mut follow_k: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for name in nonterms {
        follow_k.insert(name.clone(), BTreeSet::new());
    }
    follow_k
        .entry(start.to_string())
        .or_default()
        .insert(end_lookahead_key(k));
    let mut changed = true;
    while changed {
        changed = false;
        for (lhs, productions) in rules {
            let empty = BTreeSet::new();
            let lhs_follow = follow_k.get(lhs).unwrap_or(&empty).clone();
            if lhs_follow.is_empty() {
                continue;
            }
            for production in productions {
                let rhs = &production.rhs;
                for index in 0..rhs.len() {
                    let symbol = &rhs[index];
                    if !nonterm_set.contains(symbol) {
                        continue;
                    }
                    let suffix = &rhs[(index + 1)..];
                    let beta_first =
                        first_k_of_sequence(suffix, k, &nonterm_set, first_k);
                    let target = follow_k.entry(symbol.clone()).or_default();
                    for tail in &lhs_follow {
                        let extended = extend_lookahead(&beta_first, tail, k);
                        for value in extended {
                            // 与 FOLLOW 排除 error 的规则一致：error 是恢复用的
                            // 伪终结符，不进 FOLLOW_k、不往外传播
                            if first_symbol_of_key(&value) == ERROR_TOKEN_NAME {
                                continue;
                            }
                            if target.insert(value) {
                                changed = true;
                            }
                        }
                    }
                }
            }
        }
    }
    follow_k
}

/// 单个 LR(0) core 的紧凑闭包/转移元数据。
struct LrkCoreMeta {
    /// 圆点后的符号（圆点在末尾时为空）。
    symbol: String,
    /// 移进该符号后的 core 编号。
    shift_core: i32,
    /// 圆点后是非终结符时，其各产生式的起始 core 编号。
    closure_targets: Vec<i32>,
    /// FIRST_k(圆点后剩余符号串) 的紧凑集合（可空时含空键）。
    beta_first: BTreeSet<String>,
}

/// 紧凑 LR(k) 状态：按 core 编号升序的 (core, 展望符 k 元组集合)。
type CompactKState = Vec<(i32, BTreeSet<String>)>;

/// LR(k) 项集族的整数编号上下文。
struct LrkContext {
    cores: Vec<LrItem>,
    meta: Vec<LrkCoreMeta>,
    start_core: i32,
    end_key: String,
    k: i32,
}

impl LrkContext {
    /// 用产生式、非终结符集、开始符、k 长 FIRST 集构造 LR(k) 明细分析器。
    fn new<'a>(
        rules: &'a Rules,
        nonterm_set: &BTreeSet<String>,
        start: &str,
        first_k: &BTreeMap<String, BTreeSet<String>>,
        k: i32,
    ) -> Self {
        let mut cores: Vec<LrItem> = Vec::new();
        let mut core_ids: BTreeMap<LrItem, i32> = BTreeMap::new();
        for (lhs, productions) in rules {
            for prod in 0..productions.len() {
                let length = productions[prod].rhs.len();
                for dot in 0..=length {
                    let item = LrItem {
                        lhs: lhs.clone(),
                        prod: prod as i32,
                        dot: dot as i32,
                    };
                    core_ids.insert(item.clone(), cores.len() as i32);
                    cores.push(item);
                }
            }
        }
        // FIRST_k 只含非终结符（compute_first_k 的键域就是非终结符表），
        // 这里直接复用整张表做查询
        let mut meta: Vec<LrkCoreMeta> = cores
            .iter()
            .map(|_| LrkCoreMeta {
                symbol: String::new(),
                shift_core: -1,
                closure_targets: Vec::new(),
                beta_first: BTreeSet::new(),
            })
            .collect();
        for core_id in 0..cores.len() {
            init_core(
                core_id,
                rules,
                &cores,
                &core_ids,
                nonterm_set,
                first_k,
                k,
                &mut meta,
            );
        }
        let start_core = core_ids
            .get(&LrItem {
                lhs: start.to_string(),
                prod: 0,
                dot: 0,
            })
            .copied()
            .unwrap_or(-1);
        LrkContext {
            cores,
            meta,
            start_core,
            end_key: end_lookahead_key(k),
            k,
        }
    }

    /// 用种子 core 与展望符集合求闭包。
    fn closure(&self, seed: &[(i32, BTreeSet<String>)]) -> CompactKState {
        let count = self.cores.len();
        let mut la: Vec<BTreeSet<String>> = vec![BTreeSet::new(); count];
        let mut present = vec![0u8; count];
        let mut queued = vec![0u8; count];
        let mut work: VecDeque<i32> = VecDeque::new();
        let mark = |core: i32, queued: &mut [u8], work: &mut VecDeque<i32>| {
            if queued[core as usize] == 0 {
                queued[core as usize] = 1;
                work.push_back(core);
            }
        };
        let add = |core: i32,
                       key: String,
                       la: &mut Vec<BTreeSet<String>>,
                       present: &mut [u8],
                       queued: &mut [u8],
                       work: &mut VecDeque<i32>| {
            present[core as usize] = 1;
            if la[core as usize].insert(key) {
                mark(core, queued, work);
            }
        };
        for (core, keys) in seed {
            for key in keys {
                add(
                    *core,
                    key.clone(),
                    &mut la,
                    &mut present,
                    &mut queued,
                    &mut work,
                );
            }
        }
        while let Some(core) = work.pop_front() {
            queued[core as usize] = 0;
            let info = &self.meta[core as usize];
            if info.closure_targets.is_empty() {
                continue;
            }
            // 快照：传播目标可能就是自身，避免遍历时改集合导致迭代器失效
            let tails: Vec<String> = la[core as usize].iter().cloned().collect();
            for beta in &info.beta_first {
                for tail in &tails {
                    let value = join_truncated(beta, tail, self.k);
                    for target in &info.closure_targets {
                        add(
                            *target,
                            value.clone(),
                            &mut la,
                            &mut present,
                            &mut queued,
                            &mut work,
                        );
                    }
                }
            }
        }
        let mut result: CompactKState = Vec::new();
        for core in 0..count {
            if present[core] == 1 && !la[core].is_empty() {
                result.push((core as i32, std::mem::take(&mut la[core])));
            }
        }
        result
    }

    /// GOTO 转移后再求闭包（空状态表示无转移）。
    fn go_to(&self, state: &CompactKState, symbol: &str) -> CompactKState {
        let count = self.cores.len();
        let mut seeds: Vec<BTreeSet<String>> = vec![BTreeSet::new(); count];
        let mut used = vec![0u8; count];
        for (core_id, keys) in state {
            let info = &self.meta[*core_id as usize];
            if info.shift_core >= 0 && info.symbol == symbol {
                for key in keys {
                    seeds[info.shift_core as usize].insert(key.clone());
                }
                used[info.shift_core as usize] = 1;
            }
        }
        let mut seed_list: Vec<(i32, BTreeSet<String>)> = Vec::new();
        for core in 0..count {
            if used[core] == 1 && !seeds[core].is_empty() {
                seed_list.push((core as i32, std::mem::take(&mut seeds[core])));
            }
        }
        if seed_list.is_empty() {
            return Vec::new();
        }
        self.closure(&seed_list)
    }

    /// 把紧凑状态转回 [`Lr1Item`] 集合（报告/建表仍用字符串键）。
    fn to_lr1_items(&self, state: &CompactKState) -> BTreeSet<Lr1Item> {
        let mut result = BTreeSet::new();
        for (core_id, keys) in state {
            let core = &self.cores[*core_id as usize];
            for key in keys {
                result.insert(Lr1Item {
                    lhs: core.lhs.clone(),
                    prod: core.prod,
                    dot: core.dot,
                    lookahead: key.clone(),
                });
            }
        }
        result
    }

    /// 返回开始项目对应的核心编号。
    fn start_core(&self) -> i32 {
        self.start_core
    }
}

/// 初始化单个 core 的元数据。
#[allow(clippy::too_many_arguments)]
fn init_core(
    core_id: usize,
    rules: &Rules,
    cores: &[LrItem],
    core_ids: &BTreeMap<LrItem, i32>,
    nonterm_set: &BTreeSet<String>,
    first_k: &BTreeMap<String, BTreeSet<String>>,
    k: i32,
    meta: &mut [LrkCoreMeta],
) {
    let item = cores[core_id].clone();
    let rhs = rhs_of(rules, &item.lhs, item.prod);
    let dot = item.dot as usize;
    if dot >= rhs.len() {
        return;
    }
    let symbol = rhs[dot].clone();
    let shift_core = core_ids
        .get(&LrItem {
            lhs: item.lhs.clone(),
            prod: item.prod,
            dot: item.dot + 1,
        })
        .copied()
        .unwrap_or(-1);
    let (closure_targets, beta_first) = if nonterm_set.contains(&symbol) {
        let mut targets = Vec::new();
        let target_count = productions_of(rules, &symbol).len();
        for index in 0..target_count {
            if let Some(target) = core_ids.get(&LrItem {
                lhs: symbol.clone(),
                prod: index as i32,
                dot: 0,
            }) {
                targets.push(*target);
            }
        }
        let suffix = &rhs[(dot + 1)..];
        let beta = first_k_of_sequence(suffix, k, nonterm_set, first_k);
        (targets, beta)
    } else {
        (Vec::new(), BTreeSet::from([symbol.clone()]))
    };
    meta[core_id] = LrkCoreMeta {
        symbol,
        shift_core,
        closure_targets,
        beta_first,
    };
}

// 状态图构造阶段：k ≤ 8 时按整数 core 编号 + 排序符号广度优先展开，
// 保证状态编号与 C++ 一致；k > 8 时回退到字符串键的首现符号顺序展开。
/// 构造 LR(k) 项集族（k ≤ 8 走排序符号 + 广度优先编号的快速路径，
/// 与 C++ 的状态编号一致；k > 8 走首现符号顺序的慢速路径）。
pub fn lrk_build_automaton(
    rules: &Rules,
    nonterm_set: &BTreeSet<String>,
    start: &str,
    k: i32,
    first_k: &BTreeMap<String, BTreeSet<String>>,
    out_states: &mut Vec<BTreeSet<Lr1Item>>,
    out_transitions: &mut BTreeMap<(i32, String), i32>,
) {
    if k > 0 && k <= COMPACT_MAX_K {
        lrk_build_automaton_fast(rules, nonterm_set, start, k, first_k, out_states, out_transitions);
    } else {
        lrk_build_automaton_slow(rules, nonterm_set, start, k, first_k, out_states, out_transitions);
    }
}

/// 紧凑（整数 core 编号）LR(k) 自动机构造。
fn lrk_build_automaton_fast(
    rules: &Rules,
    nonterm_set: &BTreeSet<String>,
    start: &str,
    k: i32,
    first_k: &BTreeMap<String, BTreeSet<String>>,
    out_states: &mut Vec<BTreeSet<Lr1Item>>,
    out_transitions: &mut BTreeMap<(i32, String), i32>,
) {
    let ctx = LrkContext::new(rules, nonterm_set, start, first_k, k);
    out_states.clear();
    out_transitions.clear();
    if ctx.start_core() < 0 {
        return;
    }
    let end_set = BTreeSet::from([ctx.end_key.clone()]);
    let initial = ctx.closure(&[(ctx.start_core(), end_set)]);
    let mut compact_states: Vec<CompactKState> = vec![initial.clone()];
    let mut state_ids: BTreeMap<CompactKState, i32> = BTreeMap::new();
    state_ids.insert(initial, 0);
    let mut cursor = 0usize;
    while cursor < compact_states.len() {
        let state_id = cursor;
        cursor += 1;
        // 出边符号按字典序（与 C++ 快速路径的 std::set 一致）
        let mut symbols: BTreeSet<String> = BTreeSet::new();
        for (core_id, _keys) in &compact_states[state_id] {
            let core = &ctx.cores[*core_id as usize];
            let rhs = rhs_of(rules, &core.lhs, core.prod);
            if (core.dot as usize) < rhs.len() {
                symbols.insert(rhs[core.dot as usize].clone());
            }
        }
        for symbol in symbols {
            let target = ctx.go_to(&compact_states[state_id], &symbol);
            if target.is_empty() {
                continue;
            }
            let target_id = match state_ids.get(&target) {
                Some(existing) => *existing,
                None => {
                    let new_id = compact_states.len() as i32;
                    compact_states.push(target.clone());
                    state_ids.insert(target, new_id);
                    new_id
                }
            };
            out_transitions.insert((state_id as i32, symbol), target_id);
        }
    }
    out_states.reserve(compact_states.len());
    for state in &compact_states {
        out_states.push(ctx.to_lr1_items(state));
    }
}

/// 字符串键版的 LR(k) 自动机（k > 8 时的回退；符号按首现顺序）。
fn lrk_build_automaton_slow(
    rules: &Rules,
    nonterm_set: &BTreeSet<String>,
    start: &str,
    k: i32,
    first_k: &BTreeMap<String, BTreeSet<String>>,
    out_states: &mut Vec<BTreeSet<Lr1Item>>,
    out_transitions: &mut BTreeMap<(i32, String), i32>,
) {
    let start_state = lrk_closure(
        BTreeSet::from([Lr1Item {
            lhs: start.to_string(),
            prod: 0,
            dot: 0,
            lookahead: end_lookahead_key(k),
        }]),
        rules,
        nonterm_set,
        k,
        first_k,
    );
    out_states.clear();
    out_states.push(start_state.clone());
    let mut state_ids: BTreeMap<BTreeSet<Lr1Item>, i32> = BTreeMap::new();
    state_ids.insert(start_state, 0);
    let mut pending: Vec<i32> = vec![0];
    let mut head = 0usize;
    while head < pending.len() {
        let state_id = pending[head];
        head += 1;
        // 符号按首现顺序（与 C++ 慢速路径的 vector 一致）
        let mut symbols: Vec<String> = Vec::new();
        for item in &out_states[state_id as usize] {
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
            let target = lrk_goto(
                &out_states[state_id as usize],
                &symbol,
                rules,
                nonterm_set,
                k,
                first_k,
            );
            if target.is_empty() {
                continue;
            }
            let target_id = match state_ids.get(&target) {
                Some(existing) => *existing,
                None => {
                    let new_id = out_states.len() as i32;
                    state_ids.insert(target.clone(), new_id);
                    out_states.push(target);
                    pending.push(new_id);
                    new_id
                }
            };
            out_transitions.insert((state_id, symbol), target_id);
        }
    }
}

/// LR(k) 项集闭包（按 core 分组，展望符集合整体传播）。
pub fn lrk_closure(
    items: BTreeSet<Lr1Item>,
    rules: &Rules,
    nonterm_set: &BTreeSet<String>,
    k: i32,
    first_k: &BTreeMap<String, BTreeSet<String>>,
) -> BTreeSet<Lr1Item> {
    let mut groups: BTreeMap<LrItem, BTreeSet<String>> = BTreeMap::new();
    for item in &items {
        let core = LrItem {
            lhs: item.lhs.clone(),
            prod: item.prod,
            dot: item.dot,
        };
        groups.entry(core).or_default().insert(item.lookahead.clone());
    }
    let mut pending: Vec<LrItem> = groups.keys().cloned().collect();
    while let Some(core) = pending.pop() {
        if !rules.contains_key(&core.lhs) {
            continue;
        }
        let rhs = rhs_of(rules, &core.lhs, core.prod);
        if core.dot as usize >= rhs.len() {
            continue;
        }
        let symbol = &rhs[core.dot as usize];
        if !nonterm_set.contains(symbol) {
            continue;
        }
        let core_lookaheads = groups.get(&core).cloned().unwrap_or_default();
        // FIRST_k(β)：只跟 core 有关，算一次即可；再逐个接到本组的展望符上
        let suffix = &rhs[(core.dot as usize + 1)..];
        let beta_first = first_k_of_sequence(suffix, k, nonterm_set, first_k);
        let mut new_lookaheads = BTreeSet::new();
        for tail in &core_lookaheads {
            let extended = extend_lookahead(&beta_first, tail, k);
            new_lookaheads.extend(extended);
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

/// LR(k) GOTO 转移（空集表示无转移）。
pub fn lrk_goto(
    items: &BTreeSet<Lr1Item>,
    symbol: &str,
    rules: &Rules,
    nonterm_set: &BTreeSet<String>,
    k: i32,
    first_k: &BTreeMap<String, BTreeSet<String>>,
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
    lrk_closure(moved, rules, nonterm_set, k, first_k)
}

/// 把 LR(k) 项集渲染成一行文本（每个 core 带 k 元组展望符）。
pub fn lrk_state_text(state: &LalrState, rules: &Rules) -> String {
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
            lookaheads_text.push_str(&lookahead_key_text(token));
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

// 两层建表阶段：移进/接受按单 Token 列填写；归约按 k 元组列填写，
// 与移进同列时按 %prec / 结合性消解，最后按字典序分配归约列号。
/// 基于合并后的项集构造两层 ACTION / GOTO 表。
///
/// k = 1 时与 [`build_lalr_style_tables`](crate::analysis::lr1_detail::build_lalr_style_tables)
/// 完全一致；k > 1 时移进/接受占单 Token 列，归约按 k 元组展望符建列，
/// 跨层冲突（归约列首 Token 上有移进）按 yacc 惯例消解。
#[allow(clippy::too_many_arguments)]
pub fn build_lrk_style_tables(
    states: &[LalrState],
    transitions: &BTreeMap<(i32, String), i32>,
    rules: &Rules,
    terminals: &[String],
    nonterms: &[String],
    start: &str,
    k: i32,
    priority: &PriorityConfig,
    label: &str,
    out: &mut AnalysisResult,
    resolve_reduce_reduce: bool,
) {
    if k <= 1 {
        // k = 1 时就是 LR(1) / LALR(1)：直接走同一条建表路径，行为完全一致
        crate::analysis::lr1_detail::build_lalr_style_tables(
            states,
            transitions,
            rules,
            terminals,
            nonterms,
            start,
            priority,
            label,
            out,
            resolve_reduce_reduce,
        );
        return;
    }
    let terminal_set: BTreeSet<&String> = terminals.iter().collect();
    let mut nonterm_ids: BTreeMap<String, i32> = BTreeMap::new();
    for (index, name) in nonterms.iter().enumerate() {
        nonterm_ids.insert(name.clone(), index as i32);
    }
    let production_ids = crate::analysis::detail::slr_production_ids(rules);
    let resolutions_before = out.resolutions.len();
    let state_text = |state_id: i32| -> String {
        match states.get(state_id as usize) {
            Some(state) => lrk_state_text(state, rules),
            None => fatal_internal("状态编号越界（内部一致性错误）"),
        }
    };
    let end_key = end_lookahead_key(k);
    let mut reduces: BTreeMap<i32, Vec<(String, LrAction)>> = BTreeMap::new();
    let action = &mut out.action;
    let resolutions = &mut out.resolutions;
    let unresolved = &mut out.unresolved;
    let warnings = &mut out.warnings;
    let mut recorder = crate::analysis::detail::make_lr_recorder(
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
    // 第一趟：移进 / 接受。移进只看下一个 Token，所以还是单 Token 的列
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
                    &end_key,
                    LrAction {
                        kind: LrActionKind::Accept,
                        value: 0,
                    },
                    "END",
                    &lookahead_key_text(&end_key),
                );
                continue;
            }
            for token in lookaheads {
                let prod_id = crate::error::expect_internal(
                    production_ids.get(&(item.lhs.clone(), item.prod)),
                    "产生式编号缺失（内部一致性错误）",
                );
                reduces
                    .entry(state_id as i32)
                    .or_default()
                    .push((
                        token.clone(),
                        LrAction {
                            kind: LrActionKind::Reduce,
                            value: *prod_id,
                        },
                    ));
            }
        }
    }
    // 第二趟：归约。跨层冲突（归约列的首 Token 上正好有移进）按 yacc 惯例
    // 用 %prec / 结合性消解；消解不掉时移进优先，归约列不写（运行时按
    // 「先归约列、后移进」查，等价于这个元组上选择了移进）。
    for (state_id, state_reduces) in &reduces {
        for (key, value) in state_reduces {
            let first = first_symbol_of_key(key);
            let shift_found = recorder.action.get(&(*state_id, first.clone())).copied();
            if let Some(shift_action) = shift_found {
                let mut reason = String::new();
                let resolved = crate::analysis::detail::try_resolve_shift_reduce(
                    &shift_action,
                    value,
                    &first,
                    &recorder.precedence,
                    &recorder.associativity,
                    &recorder.production_priority,
                    &mut reason,
                );
                if resolved == "reduce" {
                    recorder.resolutions.push(crate::analysis::LrResolution {
                        state: *state_id,
                        token: lookahead_key_text(key),
                        kind: "移进/归约冲突".to_string(),
                        reason,
                        chosen: "归约".to_string(),
                        discarded: String::new(),
                    });
                    // 落到 record：归约写进 k 元组列
                } else if resolved == "shift" {
                    recorder.resolutions.push(crate::analysis::LrResolution {
                        state: *state_id,
                        token: lookahead_key_text(key),
                        kind: "移进/归约冲突".to_string(),
                        reason,
                        chosen: "移进".to_string(),
                        discarded: String::new(),
                    });
                    continue;
                } else {
                    let text = format!(
                        "{} 冲突（状态 {}，Token {}）：移进/归约冲突；已有 {}，新增 {}；涉及项集 {}；没有可用的优先级，默认移进优先（可用 %expect 放行）",
                        label,
                        state_id,
                        lookahead_key_text(key),
                        crate::analysis::detail::slr_action_text(
                            &shift_action,
                            rules,
                            &production_ids
                        ),
                        crate::analysis::detail::slr_action_text(
                            value, rules, &production_ids
                        ),
                        lrk_state_text(
                            expect_state(states, *state_id),
                            rules
                        ),
                    );
                    if first == ERROR_TOKEN_NAME {
                        // error 列按 yacc 惯例移进优先，只记警告不让生成失败
                        if let Some(warnings) = recorder.warnings.as_deref_mut() {
                            warnings
                                .push(format!("{}；error 列按 yacc 惯例取移进优先", text));
                        }
                    } else {
                        recorder.unresolved.push(crate::analysis::LrConflict {
                            kind: "移进/归约冲突".to_string(),
                            state: *state_id,
                            token: lookahead_key_text(key),
                            text,
                        });
                    }
                    continue;
                }
            }
            recorder.record(*state_id, key, *value, &first, &lookahead_key_text(key));
        }
    }
    // 归约列的编号：按 k 元组的字典序排，保证同一份文法每次生成的列号一致
    let mut columns: BTreeSet<String> = BTreeSet::new();
    for (_, key) in out.action.keys() {
        if key != "END" && !terminal_set.contains(key) {
            columns.insert(key.clone());
        }
    }
    out.lookahead_columns.clear();
    out.lookahead_column_index.clear();
    for key in &columns {
        out.lookahead_column_index
            .insert(key.clone(), out.lookahead_columns.len() as i32);
        out.lookahead_columns
            .push(crate::analysis::lookahead_key_symbols(key));
    }
    for ((state_id, symbol), target) in transitions {
        if !terminal_set.contains(symbol) {
            let nonterm_id = crate::error::expect_internal(
                nonterm_ids.get(symbol),
                "GOTO 符号不在非终结符表（内部一致性错误）",
            );
            out.goto_table.insert((*state_id, *nonterm_id), *target);
        }
    }
    if resolve_reduce_reduce {
        crate::analysis::detail::append_reduce_reduce_warning(
            label,
            &out.resolutions,
            resolutions_before,
            &mut out.warnings,
        );
    }
}

/// 按编号取状态引用；越界时视为内部一致性错误并终止。
/// # Panics
/// 编号越界时终止（仅允许用于生成器自身组装错误的场景）。
fn expect_state<'a>(states: &'a [LalrState], state_id: i32) -> &'a LalrState {
    match states.get(state_id as usize) {
        Some(state) => state,
        None => fatal_internal("状态编号越界（内部一致性错误）"),
    }
}

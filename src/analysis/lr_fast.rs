//! LR 自动机的整数项编号 + 位集快速构造（对应 C++ `analysis_lr_fast.cpp`）。
//!
//! LR(0) 项（core）与终结符都编成整数，展望符集合用位集表示：
//! - LALR / GLR / IELR 的快速路径直接走 LR(0) 项集 + lookahead 传播；
//! - 规范 LR(1) 自动机也走同样的整数编号与位集实现；
//! - 对外仍转成旧的 [`LrItem`] / [`Lr1Item`] 容器，分析层其余代码不变。

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::analysis::detail::{lr0_build_automaton, rhs_of, unique_in_order, Rules};
use crate::analysis::{LalrState, Lr1Item, LrItem, SlrState};
use crate::grammar_types::EPSILON;

/// 展望符位集。
pub type BitSet = Vec<u64>;

/// 规范 LR(1) 状态的紧凑表示：每项一个 core 编号 + 展望符位集。
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct CanonState {
    /// (core 编号, 展望符位集)，按 core 编号升序排列。
    pub items: Vec<(i32, BitSet)>,
}

/// 按规则表顺序给所有 LR(0) core 编号。
fn build_cores(rules: &Rules) -> Vec<LrItem> {
    let mut cores = Vec::new();
    for (lhs, productions) in rules {
        for prod in 0..productions.len() {
            let length = productions[prod].rhs.len();
            for dot in 0..=length {
                cores.push(LrItem {
                    lhs: lhs.clone(),
                    prod: prod as i32,
                    dot: dot as i32,
                });
            }
        }
    }
    cores
}

/// 终结符索引：按终结符表顺序编号，并给出位集宽度。
struct TokenIndex {
    ids: BTreeMap<String, i32>,
    words: usize,
}

impl TokenIndex {
    /// 按终结符列表建立「名字 → 编号」索引，并算出位集需要的 u64 字数。
    fn new(terminals: &[String]) -> Self {
        let mut ids = BTreeMap::new();
        for name in terminals {
            ids.insert(name.clone(), ids.len() as i32);
        }
        let words = std::cmp::max(1, (ids.len() + 63) / 64);
        TokenIndex { ids, words }
    }

    /// 创建一个全零的终结符位集。
    fn empty(&self) -> BitSet {
        vec![0u64; self.words]
    }

    /// 返回终结符的编号；未登记返回 -1。
    fn id_of(&self, name: &str) -> i32 {
        self.ids.get(name).copied().unwrap_or(-1)
    }

    /// 返回位集占用的 u64 字数。
    fn words(&self) -> usize {
        self.words
    }
}

/// 位集按位或；返回目标是否变化。
fn or_into(dst: &mut BitSet, src: &[u64]) -> bool {
    let mut changed = false;
    for index in 0..dst.len() {
        let value = src[index];
        if (dst[index] | value) != dst[index] {
            dst[index] |= value;
            changed = true;
        }
    }
    changed
}

/// 位集是否非空。
fn any_bit(bits: &[u64]) -> bool {
    bits.iter().any(|word| *word != 0)
}

/// 把位集还原成终结符名集合。
fn tokens_of(bits: &[u64], tokens: &[String]) -> BTreeSet<String> {
    let mut result = BTreeSet::new();
    for (index, token) in tokens.iter().enumerate() {
        if (bits[index / 64] >> (index % 64)) & 1 == 1 {
            result.insert(token.clone());
        }
    }
    result
}

/// 单个 core 的闭包/转移元数据。
struct CoreMeta {
    /// 圆点后的符号（圆点在末尾时为空）
    symbol: String,
    /// 圆点后符号的字典序编号（无符号为 -1）
    symbol_id: i32,
    /// 移进该符号后的 core 编号
    shift_core: i32,
    /// 圆点后是非终结符时，其各产生式的起始 core
    closure_targets: Vec<i32>,
    /// FIRST(β) 中非 ε 的终结符位集
    spontaneous: BitSet,
    /// β 是否可空（决定是否传播整组展望符）
    nullable: bool,
}

/// core 编号器 + FIRST(β) 预计算。
struct LrContext {
    tokens: TokenIndex,
    cores: Vec<LrItem>,
    core_ids: BTreeMap<LrItem, i32>,
    symbol_names: Vec<String>,
    meta: Vec<CoreMeta>,
    start_core: i32,
    end_bits: BitSet,
}

impl LrContext {
    /// 用产生式、非终结符集、开始符、FIRST 集与终结符表构造快速 LR 核心集。
    fn new(
        rules: &Rules,
        nonterm_set: &BTreeSet<String>,
        start: &str,
        first: &BTreeMap<String, BTreeSet<String>>,
        terminals: &[String],
    ) -> Self {
        let tokens = TokenIndex::new(terminals);
        let cores = build_cores(rules);
        let mut core_ids = BTreeMap::new();
        for (index, item) in cores.iter().enumerate() {
            core_ids.insert(item.clone(), index as i32);
        }
        // 「圆点后符号」按字典序编号：规范 LR(1) 每状态的符号处理顺序
        // 与 C++ 的 std::set<std::string> 完全一致，状态编号因此不变。
        let mut symbols = BTreeSet::new();
        for item in &cores {
            let rhs = rhs_of(rules, &item.lhs, item.prod);
            if (item.dot as usize) < rhs.len() {
                symbols.insert(rhs[item.dot as usize].clone());
            }
        }
        let symbol_names: Vec<String> = symbols.into_iter().collect();
        let mut symbol_ids = BTreeMap::new();
        for (index, name) in symbol_names.iter().enumerate() {
            symbol_ids.insert(name.clone(), index as i32);
        }
        let mut meta: Vec<CoreMeta> = cores
            .iter()
            .map(|_item| CoreMeta {
                symbol: String::new(),
                symbol_id: -1,
                shift_core: -1,
                closure_targets: Vec::new(),
                spontaneous: tokens.empty(),
                nullable: false,
            })
            .collect();
        for core_id in 0..cores.len() {
            init_meta(
                rules,
                nonterm_set,
                first,
                &tokens,
                &core_ids,
                &symbol_ids,
                core_id,
                &cores,
                &mut meta,
            );
        }
        let start_core = core_ids
            .get(&LrItem { lhs: start.to_string(), prod: 0, dot: 0 })
            .copied()
            .unwrap_or(-1);
        let mut end_bits = tokens.empty();
        let end_id = tokens.id_of("END");
        if end_id >= 0 {
            end_bits[end_id as usize / 64] |= 1u64 << (end_id as usize % 64);
        }
        LrContext {
            tokens,
            cores,
            core_ids,
            symbol_names,
            meta,
            start_core,
            end_bits,
        }
    }

    /// 返回核心项目集的数量。
    fn core_count(&self) -> usize {
        self.cores.len()
    }

    /// 返回开始项目对应的核心编号。
    fn start_core(&self) -> i32 {
        self.start_core
    }
}

/// 初始化单个 core 的元数据。
#[allow(clippy::too_many_arguments)]
fn init_meta(
    rules: &Rules,
    nonterm_set: &BTreeSet<String>,
    first: &BTreeMap<String, BTreeSet<String>>,
    tokens: &TokenIndex,
    core_ids: &BTreeMap<LrItem, i32>,
    symbol_ids: &BTreeMap<String, i32>,
    core_id: usize,
    cores: &[LrItem],
    meta: &mut [CoreMeta],
) {
    let item = cores[core_id].clone();
    let rhs = rhs_of(rules, &item.lhs, item.prod);
    let dot = item.dot as usize;
    if dot >= rhs.len() {
        // 圆点在末尾：symbol/shift_core/闭包目标全默认，spontaneous 全零
        return;
    }
    let symbol = rhs[dot].clone();
    let symbol_id = symbol_ids.get(&symbol).copied().unwrap_or(-1);
    let shift_core = core_ids
        .get(&LrItem { lhs: item.lhs.clone(), prod: item.prod, dot: item.dot + 1 })
        .copied()
        .unwrap_or(-1);
    let mut closure_targets = Vec::new();
    let mut nullable = false;
    let mut spontaneous = tokens.empty();
    if nonterm_set.contains(&symbol) {
        if let Some(target_rule) = rules.get(&symbol) {
            for index in 0..target_rule.len() {
                if let Some(target) = core_ids.get(&LrItem {
                    lhs: symbol.clone(),
                    prod: index as i32,
                    dot: 0,
                }) {
                    closure_targets.push(*target);
                }
            }
        }
        nullable = true;
        for index in dot + 1..rhs.len() {
            let next = &rhs[index];
            if !nonterm_set.contains(next) {
                add_token(&mut spontaneous, next, tokens);
                nullable = false;
                break;
            }
            match first.get(next) {
                Some(first_set) => {
                    for token in first_set {
                        if token != EPSILON {
                            add_token(&mut spontaneous, token, tokens);
                        }
                    }
                    if !first_set.contains(EPSILON) {
                        nullable = false;
                        break;
                    }
                }
                None => {
                    nullable = false;
                    break;
                }
            }
        }
    }
    meta[core_id] = CoreMeta {
        symbol,
        symbol_id,
        shift_core,
        closure_targets,
        spontaneous,
        nullable,
    };
}

/// 把一个终结符放进位集。
fn add_token(bits: &mut BitSet, name: &str, tokens: &TokenIndex) {
    let id = tokens.id_of(name);
    if id < 0 {
        return;
    }
    bits[id as usize / 64] |= 1u64 << (id as usize % 64);
}

/// LR(0) 状态转成按 core 编号排序的整数序列。
fn cores_of_state(state: &SlrState, ctx: &LrContext) -> Vec<i32> {
    let mut result = Vec::with_capacity(state.items.len());
    for item in &state.items {
        if let Some(core_id) = ctx.core_ids.get(item) {
            result.push(*core_id);
        }
    }
    result.sort_unstable();
    result
}

/// 规范 LR(1) 构造的复用缓冲区。
struct CanonScratch {
    la: Vec<BitSet>,
    seeds: Vec<BitSet>,
    present: Vec<u8>,
    spontaneous_done: Vec<u8>,
    queued: Vec<u8>,
    used: Vec<u8>,
    work: VecDeque<i32>,
    seed_list: Vec<(i32, BitSet)>,
}

impl CanonScratch {
    /// 按核心数与位集字数分配规范 LR 闭包的工作区。
    fn new(core_count: usize, bit_words: usize) -> Self {
        CanonScratch {
            la: vec![vec![0u64; bit_words]; core_count],
            seeds: vec![vec![0u64; bit_words]; core_count],
            present: vec![0; core_count],
            spontaneous_done: vec![0; core_count],
            queued: vec![0; core_count],
            used: vec![0; core_count],
            work: VecDeque::new(),
            seed_list: Vec::new(),
        }
    }

    /// 清空闭包工作区（seed_list 由 GOTO 持有，不清）。
    fn reset_closure(&mut self) {
        for bits in &mut self.la {
            bits.fill(0);
        }
        self.present.fill(0);
        self.spontaneous_done.fill(0);
        self.queued.fill(0);
        self.work.clear();
    }

    /// 清空 GOTO 工作区。
    fn reset_goto(&mut self) {
        for bits in &mut self.seeds {
            bits.fill(0);
        }
        self.used.fill(0);
        self.seed_list.clear();
    }
}

/// 闭包工作区的加位集 + 入队。
fn closure_add(scratch: &mut CanonScratch, core: i32, bits: &[u64]) {
    if !any_bit(bits) {
        return;
    }
    let la = &mut scratch.la[core as usize];
    if or_into(la, bits) {
        scratch.present[core as usize] = 1;
        if scratch.queued[core as usize] == 0 {
            scratch.queued[core as usize] = 1;
            scratch.work.push_back(core);
        }
    } else {
        scratch.present[core as usize] = 1;
    }
}

/// 规范 LR(1) 闭包：给定的项 + 展望符种子扩展到完整状态。
fn canonical_closure(ctx: &LrContext, seed: &[(i32, BitSet)], scratch: &mut CanonScratch) -> CanonState {
    let count = ctx.core_count();
    scratch.reset_closure();
    for (core, bits) in seed {
        closure_add(scratch, *core, bits);
    }
    while let Some(core) = scratch.work.pop_front() {
        scratch.queued[core as usize] = 0;
        let spontaneous = ctx.meta[core as usize].spontaneous.clone();
        let closure_targets = ctx.meta[core as usize].closure_targets.clone();
        if scratch.spontaneous_done[core as usize] == 0 {
            scratch.spontaneous_done[core as usize] = 1;
            for target in &closure_targets {
                closure_add(scratch, *target, &spontaneous);
            }
        }
        if !ctx.meta[core as usize].nullable {
            continue;
        }
        let la_copy = scratch.la[core as usize].clone();
        for target in &closure_targets {
            closure_add(scratch, *target, &la_copy);
        }
    }
    let mut result = CanonState::default();
    for core in 0..count {
        if scratch.present[core] == 1 && any_bit(&scratch.la[core]) {
            result.items.push((core as i32, scratch.la[core].clone()));
        }
    }
    result
}

/// 规范 LR(1) 的 GOTO 转移。
fn canonical_goto(ctx: &LrContext, state: &CanonState, symbol_id: i32, scratch: &mut CanonScratch) -> CanonState {
    let count = ctx.core_count();
    scratch.reset_goto();
    for (core, bits) in &state.items {
        let meta = &ctx.meta[*core as usize];
        if meta.shift_core >= 0 && meta.symbol_id == symbol_id {
            let shift_core = meta.shift_core as usize;
            let seeds = &mut scratch.seeds[shift_core];
            or_into(seeds, bits);
            scratch.used[shift_core] = 1;
        }
    }
    for core in 0..count {
        if scratch.used[core] == 1 && any_bit(&scratch.seeds[core]) {
            scratch.seed_list.push((core as i32, scratch.seeds[core].clone()));
        }
    }
    if scratch.seed_list.is_empty() {
        return CanonState::default();
    }
    let seed_list = scratch.seed_list.clone();
    canonical_closure(ctx, &seed_list, scratch)
}

/// 直接构造 LALR 项集族与 GOTO 转移（LR(0) 自动机 + lookahead 传播）。
pub fn build_lalr(
    rules: &Rules,
    nonterm_set: &BTreeSet<String>,
    start: &str,
    first: &BTreeMap<String, BTreeSet<String>>,
    terminals: &[String],
    out_states: &mut Vec<LalrState>,
    out_transitions: &mut BTreeMap<(i32, String), i32>,
) {
    let ctx = LrContext::new(rules, nonterm_set, start, first, terminals);
    let mut lr0_states: Vec<SlrState> = Vec::new();
    let mut lr0_transitions: BTreeMap<(i32, String), i32> = BTreeMap::new();
    lr0_build_automaton(rules, nonterm_set, start, &mut lr0_states, &mut lr0_transitions);
    let state_count = lr0_states.len();
    let core_count = ctx.core_count();
    let mut state_cores: Vec<Vec<i32>> = Vec::with_capacity(state_count);
    for state in &lr0_states {
        state_cores.push(cores_of_state(state, &ctx));
    }

    let words = ctx.tokens.words();
    let instance_id = |state: usize, core: i32| -> usize { state * core_count + core as usize };
    let mut la: Vec<BitSet> = vec![vec![0u64; words]; state_count * core_count];
    let mut links: Vec<Vec<usize>> = vec![Vec::new(); state_count * core_count];
    let mut work: VecDeque<usize> = VecDeque::new();
    let mut queued = vec![0u8; state_count * core_count];

    // 闭包目标里的自发展望符 + 可空传播链
    for state in 0..state_count {
        for core in &state_cores[state] {
            let meta = &ctx.meta[*core as usize];
            let source = instance_id(state, *core);
            for target in &meta.closure_targets {
                let destination = instance_id(state, *target);
                if any_bit(&meta.spontaneous) {
                    let la_ref = &mut la[destination];
                    if or_into(la_ref, &meta.spontaneous) {
                        if queued[destination] == 0 {
                            queued[destination] = 1;
                            work.push_back(destination);
                        }
                    }
                }
                if meta.nullable {
                    links[source].push(destination);
                }
            }
        }
    }

    // 转移边上的展望符传播链
    for ((source_state, symbol), target_state) in &lr0_transitions {
        let source_state = *source_state as usize;
        let target_state = *target_state as usize;
        for core in &state_cores[source_state] {
            let meta = &ctx.meta[*core as usize];
            if meta.shift_core >= 0 && meta.symbol == *symbol {
                links[instance_id(source_state, *core)].push(instance_id(target_state, meta.shift_core));
            }
        }
    }

    // 起始项的 END 展望符
    if !la.is_empty() && ctx.start_core() >= 0 && !ctx.end_bits.is_empty() {
        let start_instance = instance_id(0, ctx.start_core());
        let end_bits = ctx.end_bits.clone();
        if or_into(&mut la[start_instance], &end_bits) && queued[start_instance] == 0 {
            queued[start_instance] = 1;
            work.push_back(start_instance);
        }
    }

    // 逐实例传播
    while let Some(source) = work.pop_front() {
        queued[source] = 0;
        let la_source = la[source].clone();
        for destination in &links[source] {
            let la_ref = &mut la[*destination];
            if or_into(la_ref, &la_source) && queued[*destination] == 0 {
                queued[*destination] = 1;
                work.push_back(*destination);
            }
        }
    }

    out_states.clear();
    out_states.reserve(state_count);
    for state in 0..state_count {
        let mut result = LalrState::default();
        for core in &state_cores[state] {
            let tokens = tokens_of(&la[instance_id(state, *core)], terminals);
            if !tokens.is_empty() {
                result.items.insert(ctx.cores[*core as usize].clone(), tokens);
            }
        }
        out_states.push(result);
    }
    *out_transitions = lr0_transitions;
}

/// 构造规范 LR(1) 项集族（整数项编号 + 位集实现）。
pub fn build_canonical_lr1(
    rules: &Rules,
    nonterm_set: &BTreeSet<String>,
    start: &str,
    first: &BTreeMap<String, BTreeSet<String>>,
    terminals: &[String],
    out_states: &mut Vec<CanonState>,
    out_transitions: &mut BTreeMap<(i32, String), i32>,
) {
    let ctx = LrContext::new(rules, nonterm_set, start, first, terminals);
    out_states.clear();
    out_transitions.clear();
    if ctx.start_core() < 0 {
        return;
    }
    let mut scratch = CanonScratch::new(ctx.core_count(), ctx.tokens.words());
    let end_bits = ctx.end_bits.clone();
    let initial = canonical_closure(&ctx, &[(ctx.start_core(), end_bits)], &mut scratch);
    out_states.push(initial.clone());
    // 状态去重（哈希分桶在 C++ 里只影响内存效率，这里直接用有序映射去重，
    // 状态编号与去重结果完全一致）
    let mut seen: BTreeMap<CanonState, i32> = BTreeMap::new();
    seen.insert(initial, 0);
    let mut pending: Vec<i32> = vec![0];
    let mut cursor = 0usize;
    while cursor < pending.len() {
        let state_id = pending[cursor];
        cursor += 1;
        // 用整数符号编号收集本状态的出边符号；遍历顺序与字典序一致。
        let symbol_count = ctx.symbol_names.len();
        let mut seen_symbols = vec![0u8; symbol_count];
        for (core, _bits) in &out_states[state_id as usize].items {
            let symbol_id = ctx.meta[*core as usize].symbol_id;
            if symbol_id >= 0 {
                seen_symbols[symbol_id as usize] = 1;
            }
        }
        for symbol_index in 0..symbol_count {
            if seen_symbols[symbol_index] == 0 {
                continue;
            }
            let symbol = ctx.symbol_names[symbol_index].clone();
            let target = canonical_goto(
                &ctx,
                &out_states[state_id as usize],
                symbol_index as i32,
                &mut scratch,
            );
            if target.items.is_empty() {
                continue;
            }
            let target_id = match seen.get(&target) {
                Some(existing) => *existing,
                None => {
                    let new_id = out_states.len() as i32;
                    out_states.push(target.clone());
                    seen.insert(target, new_id);
                    pending.push(new_id);
                    new_id
                }
            };
            out_transitions.insert((state_id, symbol), target_id);
        }
    }
}

/// 把紧凑 LR(1) 状态转回旧的 [`Lr1Item`] 集合。
pub fn canonical_to_lr1_items(
    states: &[CanonState],
    rules: &Rules,
    terminals: &[String],
    out_states: &mut Vec<BTreeSet<Lr1Item>>,
) {
    let cores = build_cores(rules);
    out_states.clear();
    out_states.reserve(states.len());
    for state in states {
        let mut converted = BTreeSet::new();
        for (core_id, bits) in &state.items {
            let core = &cores[*core_id as usize];
            for (token, name) in terminals.iter().enumerate() {
                if (bits[token / 64] >> (token % 64)) & 1 == 1 {
                    converted.insert(Lr1Item {
                        lhs: core.lhs.clone(),
                        prod: core.prod,
                        dot: core.dot,
                        lookahead: name.clone(),
                    });
                }
            }
        }
        out_states.push(converted);
    }
}

/// 把紧凑 LR(1) 状态转成 [`LalrState`]（可选同心合并）。
pub fn canonical_to_lalr_states(
    states: &[CanonState],
    rules: &Rules,
    terminals: &[String],
    merge_cores: bool,
    out_states: &mut Vec<LalrState>,
    out_state_map: Option<&mut Vec<i32>>,
) {
    let cores = build_cores(rules);
    out_states.clear();
    let mut state_map: Vec<i32> = Vec::new();
    let mut core_ids: BTreeMap<Vec<i32>, i32> = BTreeMap::new();
    for state in states {
        let mut converted = LalrState::default();
        let mut core: Vec<i32> = Vec::new();
        for (core_id, bits) in &state.items {
            if !any_bit(bits) {
                continue;
            }
            core.push(*core_id);
            converted
                .items
                .insert(cores[*core_id as usize].clone(), tokens_of(bits, terminals));
        }
        let mapped;
        if merge_cores {
            match core_ids.get(&core) {
                Some(existing) => {
                    mapped = *existing;
                    let target = &mut out_states[mapped as usize];
                    for (item, tokens) in &converted.items {
                        target.items.entry(item.clone()).or_default().extend(tokens.clone());
                    }
                }
                None => {
                    mapped = out_states.len() as i32;
                    core_ids.insert(core, mapped);
                    out_states.push(converted);
                }
            }
        } else {
            mapped = out_states.len() as i32;
            out_states.push(converted);
        }
        state_map.push(mapped);
    }
    if let Some(map) = out_state_map {
        *map = state_map;
    }
}

/// 统计紧凑 LR(1) 状态按 core 合并后的状态数。
pub fn canonical_merged_state_count(states: &[CanonState]) -> i32 {
    let mut core_ids: BTreeMap<Vec<i32>, ()> = BTreeMap::new();
    for state in states {
        let mut core: Vec<i32> = Vec::new();
        for (core_id, bits) in &state.items {
            if any_bit(bits) {
                core.push(*core_id);
            }
        }
        core_ids.insert(core, ());
    }
    core_ids.len() as i32
}

/// 从规则表和 FIRST 集合收集规范 LR(1) 构建需要的终结符表（一定含 END）。
pub fn collect_terminals_for_lr1(
    rules: &Rules,
    nonterm_set: &BTreeSet<String>,
    first: &BTreeMap<String, BTreeSet<String>>,
) -> Vec<String> {
    let mut terminals: Vec<String> = vec!["END".to_string()];
    for productions in rules.values() {
        for production in productions {
            for symbol in &production.rhs {
                if !nonterm_set.contains(symbol) && symbol != EPSILON {
                    terminals.push(symbol.clone());
                }
            }
        }
    }
    for set in first.values() {
        for symbol in set {
            if symbol != EPSILON {
                terminals.push(symbol.clone());
            }
        }
    }
    unique_in_order(&terminals)
}

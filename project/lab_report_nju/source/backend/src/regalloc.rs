//! 教学用寄存器分配：活跃变量、干涉图、图着色 / 线性扫描与溢出重写。
//!
//! 输入复用 [`crate::ir`] 的 TT3 程序；所有公开接口都返回 `Result`、`Option`
//! 或值，不使用 panic。

use std::collections::{BTreeMap, BTreeSet};

pub use crate::ir::Program;
use crate::ir::{self, Block, Instruction};

/// 一段程序里的活跃性结果。
#[derive(Clone, Debug, Default)]
pub struct Liveness {
    /// 每块的活跃入口集合。
    pub live_in: Vec<BTreeSet<String>>,
    /// 每块的活跃出口集合。
    pub live_out: Vec<BTreeSet<String>>,
    /// 逐指令统计的峰值活跃变量数。
    pub peak_live: usize,
}

/// 干涉图（邻接表）。
#[derive(Clone, Debug, Default)]
pub struct Interference {
    /// 每个变量与哪些变量干涉。
    pub edges: BTreeMap<String, BTreeSet<String>>,
}

impl Interference {
    /// 一个变量的度（邻居个数）。
    pub fn degree(&self, name: &str) -> usize {
        self.edges.get(name).map(|set| set.len()).unwrap_or(0)
    }

    /// 无向边数（每条边只数一次）。
    pub fn edge_count(&self) -> usize {
        self.edges.values().map(|set| set.len()).sum::<usize>() / 2
    }
}

/// 目标机描述。
#[derive(Clone, Debug, Default)]
pub struct Machine {
    /// 参与分配的物理寄存器（顺序即编号）。
    pub registers: Vec<String>,
    /// 被调用者保存的寄存器。
    pub callee_saved: BTreeSet<String>,
    /// 溢出槽名前缀。
    pub spill_prefix: String,
}

impl Machine {
    /// 内建教学机：A/B/C/D…，前两个被调用者保存。
    pub fn teaching(count: usize) -> Self {
        let names = ["A", "B", "C", "D", "E", "F", "G", "H"];
        let registers = names
            .iter()
            .take(count.min(names.len()))
            .map(|name| name.to_string())
            .collect::<Vec<_>>();
        let mut callee_saved = BTreeSet::new();
        if let Some(name) = registers.first() {
            callee_saved.insert(name.clone());
        }
        if let Some(name) = registers.get(1) {
            callee_saved.insert(name.clone());
        }
        Self {
            registers,
            callee_saved,
            spill_prefix: "spill".to_string(),
        }
    }

    /// 物理寄存器个数（着色颜色数 K）。
    pub fn colors(&self) -> usize {
        self.registers.len()
    }
}

/// 分配结果。
#[derive(Clone, Debug, Default)]
pub struct Allocation {
    /// 虚拟寄存器 → 物理寄存器。
    pub assignment: BTreeMap<String, String>,
    /// 溢出到栈的虚拟寄存器。
    pub spilled: BTreeSet<String>,
    /// 实际用到的物理寄存器数。
    pub colors_used: usize,
    /// 被合并掉的 mov 条数。
    pub coalesced_moves: usize,
    /// 算法名：`chaitin` / `linear`。
    pub algorithm: String,
}

/// 分配选项。
#[derive(Clone, Debug)]
pub struct Options {
    /// 最多重写几轮。
    pub max_spill_rounds: usize,
    /// 是否做保守合并。
    pub coalesce: bool,
    /// 线性扫描的溢出代价阈值（保留字段）。
    pub linear_scan_spill_limit: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            max_spill_rounds: 8,
            coalesce: true,
            linear_scan_spill_limit: 1,
        }
    }
}

/// 溢出重写结果。
#[derive(Clone, Debug, Default)]
pub struct Rewrite {
    /// 重写后的程序。
    pub program: Program,
    /// 插入的 load 条数。
    pub inserted_loads: usize,
    /// 插入的 store 条数。
    pub inserted_stores: usize,
    /// 溢出槽个数。
    pub spill_slots: usize,
    /// 因两端同色而删除的 mov 条数。
    pub eliminated_moves: usize,
}

/// 指标。
#[derive(Clone, Debug, Default)]
pub struct Stats {
    /// 虚拟寄存器数。
    pub virtual_registers: usize,
    /// 峰值活跃变量数。
    pub peak_live: usize,
    /// 干涉边数。
    pub interference_edges: usize,
    /// 物理寄存器数。
    pub colors: usize,
    /// 实际用到的颜色数。
    pub colors_used: usize,
    /// 溢出寄存器数。
    pub spilled_registers: usize,
    /// 插入的 load 数。
    pub spill_loads: usize,
    /// 插入的 store 数。
    pub spill_stores: usize,
    /// 溢出槽数。
    pub spill_slots: usize,
    /// 删除的冗余 mov 数。
    pub eliminated_moves: usize,
    /// 优化前指令数。
    pub instructions_before: usize,
    /// 优化后指令数。
    pub instructions_after: usize,
    /// 优化前访存数。
    pub memory_ops_before: usize,
    /// 优化后访存数。
    pub memory_ops_after: usize,
    /// 合并掉的 mov 数。
    pub coalesced_moves: usize,
    /// 迭代轮数。
    pub rounds: usize,
    /// 算法名。
    pub algorithm: String,
}

/// 一次完整分配的结果。
#[derive(Clone, Debug, Default)]
pub struct AllocResult {
    /// 首轮分配结果。
    pub allocation: Allocation,
    /// 重写结果。
    pub rewritten: Rewrite,
    /// 指标。
    pub stats: Stats,
    /// 提示信息。
    pub notes: Vec<String>,
}

/// 是否是可分配的虚拟寄存器名。
fn is_name(text: &str) -> bool {
    if text.is_empty() || text == "_" {
        return false;
    }
    let mut chars = text.chars();
    let first = match chars.next() {
        Some(c) => c,
        None => return false,
    };
    if !first.is_ascii_alphabetic() && first != '_' {
        return false;
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
}

/// 内存操作数 `[x]` 里的符号名。
fn memory_name(operand: &str) -> String {
    if operand.len() >= 3 && operand.starts_with('[') && operand.ends_with(']') {
        operand[1..operand.len() - 1].trim().to_string()
    } else {
        String::new()
    }
}

/// 一条指令的定义 / 使用（只含可分配虚拟寄存器）。
fn def_use(
    ins: &Instruction,
    labels: &BTreeSet<String>,
    physical: &BTreeSet<String>,
    defs: &mut BTreeSet<String>,
    uses: &mut BTreeSet<String>,
) {
    let mut add_use = |operand: &str| {
        if memory_name(operand).is_empty() && is_allocatable(operand, labels, physical) {
            uses.insert(operand.to_string());
        }
    };
    if matches!(ins.op.as_str(), "label" | "jmp" | "ret" | "halt" | "call") {
        return;
    }
    if ins.op == "store" {
        add_use(&ins.src1);
        add_use(&ins.src2);
        return;
    }
    if is_allocatable(&ins.dst, labels, physical) {
        defs.insert(ins.dst.clone());
    }
    add_use(&ins.src1);
    add_use(&ins.src2);
}

/// 名字是否可参与寄存器分配。
fn is_allocatable(name: &str, labels: &BTreeSet<String>, physical: &BTreeSet<String>) -> bool {
    !name.is_empty()
        && name != "_"
        && is_name(name)
        && !labels.contains(name)
        && !physical.contains(name)
}

/// 收集块标号与跳转目标。
fn label_set(program: &Program) -> BTreeSet<String> {
    let mut labels = BTreeSet::new();
    for block in &program.blocks {
        if !block.label.is_empty() {
            labels.insert(block.label.clone());
        }
        for ins in &block.code {
            if ins.op == "jmp" {
                labels.insert(ins.src1.clone());
            } else if ins.is_branch() {
                labels.insert(ins.src2.clone());
            }
        }
    }
    labels
}

/// 物理寄存器与保留的 scratch 名。
fn physical_set(machine: &Machine) -> BTreeSet<String> {
    let mut names: BTreeSet<String> = machine.registers.iter().cloned().collect();
    names.insert("SCRATCH".to_string());
    names.insert("SCRATCH2".to_string());
    names
}

/// 给干涉图加一条无向边。
fn add_edge(graph: &mut Interference, a: &str, b: &str) {
    if a == b || a.is_empty() || b.is_empty() {
        return;
    }
    graph.edges.entry(a.to_string()).or_default().insert(b.to_string());
    graph.edges.entry(b.to_string()).or_default().insert(a.to_string());
}

/// 解析三地址文本。
pub fn parse(text: &str) -> Result<Program, Vec<String>> {
    ir::parse_program(text)
}

/// 打印程序。
pub fn print(program: &Program) -> String {
    let mut shared = Program::default();
    shared.blocks = program.blocks.clone();
    ir::plain_text(&shared)
}

/// 程序里的全部虚拟寄存器（按名字排序）。
pub fn virtual_registers(program: &Program) -> Vec<String> {
    let labels = label_set(program);
    let physical = BTreeSet::new();
    let mut names = BTreeSet::new();
    for block in &program.blocks {
        for ins in &block.code {
            let mut defs = BTreeSet::new();
            let mut uses = BTreeSet::new();
            def_use(ins, &labels, &physical, &mut defs, &mut uses);
            names.extend(defs);
            names.extend(uses);
        }
    }
    names.into_iter().collect()
}

/// 反向数据流活跃性。
fn liveness_with(program: &Program, reserved: &BTreeSet<String>) -> Liveness {
    let labels = label_set(program);
    let n = program.blocks.len();
    let mut result = Liveness {
        live_in: vec![BTreeSet::new(); n],
        live_out: vec![BTreeSet::new(); n],
        peak_live: 0,
    };
    let mut use_sets = vec![BTreeSet::new(); n];
    let mut def_sets = vec![BTreeSet::new(); n];
    for (b, block) in program.blocks.iter().enumerate() {
        for ins in &block.code {
            let mut defs = BTreeSet::new();
            let mut uses = BTreeSet::new();
            def_use(ins, &labels, reserved, &mut defs, &mut uses);
            for name in uses {
                if !def_sets[b].contains(&name) {
                    use_sets[b].insert(name);
                }
            }
            def_sets[b].extend(defs);
        }
    }
    let mut changed = true;
    while changed {
        changed = false;
        for b in (0..n).rev() {
            let mut out = BTreeSet::new();
            for successor in &program.blocks[b].successors {
                out.extend(result.live_in[*successor].iter().cloned());
            }
            let mut input = use_sets[b].clone();
            for name in &out {
                if !def_sets[b].contains(name) {
                    input.insert(name.clone());
                }
            }
            if input != result.live_in[b] || out != result.live_out[b] {
                result.live_in[b] = input;
                result.live_out[b] = out;
                changed = true;
            }
        }
    }
    for b in 0..n {
        let mut live = result.live_out[b].clone();
        result.peak_live = result.peak_live.max(live.len());
        for ins in program.blocks[b].code.iter().rev() {
            let mut defs = BTreeSet::new();
            let mut uses = BTreeSet::new();
            def_use(ins, &labels, reserved, &mut defs, &mut uses);
            for name in defs {
                live.remove(&name);
            }
            live.extend(uses);
            result.peak_live = result.peak_live.max(live.len());
        }
    }
    result
}

/// 反向数据流活跃性（所有名字都参与）。
pub fn liveness(program: &Program) -> Liveness {
    liveness_with(program, &BTreeSet::new())
}

/// 构造干涉图。
fn interference_with(
    program: &Program,
    live: &Liveness,
    reserved: &BTreeSet<String>,
) -> Interference {
    let labels = label_set(program);
    let mut graph = Interference::default();
    for b in 0..program.blocks.len() {
        let mut active = live.live_out[b].clone();
        for ins in program.blocks[b].code.iter().rev() {
            let mut defs = BTreeSet::new();
            let mut uses = BTreeSet::new();
            def_use(ins, &labels, reserved, &mut defs, &mut uses);
            for definition in &defs {
                for other in &active {
                    if other == definition {
                        continue;
                    }
                    if ins.is_move() && other == &ins.src1 {
                        continue;
                    }
                    add_edge(&mut graph, definition, other);
                }
            }
            for definition in defs {
                active.remove(&definition);
            }
            active.extend(uses);
        }
    }
    graph
}

/// 构造干涉图（公开版本）。
pub fn build_interference(program: &Program, live: &Liveness) -> Interference {
    interference_with(program, live, &BTreeSet::new())
}

/// 溢出代价估计：使用比定义更贵，循环里的权重更高。
pub fn spill_costs(program: &Program) -> BTreeMap<String, f64> {
    let labels = label_set(program);
    let physical = BTreeSet::new();
    let mut costs: BTreeMap<String, f64> = BTreeMap::new();
    let visit = |block: &Block, costs: &mut BTreeMap<String, f64>| {
        for ins in &block.code {
            let mut defs = BTreeSet::new();
            let mut uses = BTreeSet::new();
            def_use(ins, &labels, &physical, &mut defs, &mut uses);
            for name in defs {
                *costs.entry(name).or_insert(0.0) += 1.0;
            }
            for name in uses {
                *costs.entry(name).or_insert(0.0) += 2.0;
            }
        }
    };
    for block in &program.blocks {
        visit(block, &mut costs);
    }
    for block in &program.blocks {
        let is_loop = block.successors.iter().any(|successor| *successor <= block_index(program, block));
        if is_loop {
            visit(block, &mut costs);
        }
    }
    costs
}

/// 取块在程序里的下标。
fn block_index(program: &Program, block: &Block) -> usize {
    program
        .blocks
        .iter()
        .position(|candidate| std::ptr::eq(candidate, block))
        .unwrap_or(0)
}

/// 把物理寄存器作为预着色节点加入图。
fn add_precolored(program: &Program, machine: &Machine, graph: &mut Interference) {
    let labels = label_set(program);
    let physical = physical_set(machine);
    for block in &program.blocks {
        for ins in &block.code {
            if !ins.is_call() {
                continue;
            }
            let mut live = BTreeSet::new();
            for other in &block.code {
                let mut defs = BTreeSet::new();
                let mut uses = BTreeSet::new();
                def_use(other, &labels, &physical, &mut defs, &mut uses);
                live.extend(defs);
                live.extend(uses);
            }
            for register in &machine.registers {
                if machine.callee_saved.contains(register) {
                    continue;
                }
                for value in &live {
                    add_edge(graph, &format!("%{}", register), value);
                }
            }
        }
    }
}

/// Chaitin-Briggs 风格图着色。
pub fn color_by_graph(program: &Program, machine: &Machine, options: &Options) -> Allocation {
    let mut allocation = Allocation {
        algorithm: "chaitin".to_string(),
        ..Allocation::default()
    };
    let labels = label_set(program);
    let physical = physical_set(machine);
    let live = liveness_with(program, &physical);
    let mut graph = interference_with(program, &live, &physical);
    add_precolored(program, machine, &mut graph);
    let costs = spill_costs(program);
    let k = machine.colors();
    if k == 0 {
        return allocation;
    }

    if options.coalesce {
        for block in &program.blocks {
            for ins in &block.code {
                if !ins.is_move() || ins.dst.is_empty() || ins.src1.is_empty() || ins.dst == ins.src1 {
                    continue;
                }
                if !is_allocatable(&ins.dst, &labels, &physical)
                    || !is_allocatable(&ins.src1, &labels, &physical)
                {
                    continue;
                }
                if graph
                    .edges
                    .get(&ins.dst)
                    .map(|set| set.contains(&ins.src1))
                    .unwrap_or(false)
                {
                    continue;
                }
                let neighbours_b = graph.edges.get(&ins.src1).cloned().unwrap_or_default();
                let mut merged = graph.edges.get(&ins.dst).cloned().unwrap_or_default();
                merged.extend(neighbours_b.iter().cloned());
                let heavy = merged
                    .iter()
                    .filter(|name| *name != &ins.dst && *name != &ins.src1)
                    .filter(|name| graph.degree(name) >= k)
                    .count();
                if heavy >= k {
                    continue;
                }
                for neighbour in neighbours_b {
                    if neighbour == ins.dst {
                        continue;
                    }
                    graph.edges.entry(ins.dst.clone()).or_default().insert(neighbour.clone());
                    if let Some(set) = graph.edges.get_mut(&neighbour) {
                        set.remove(&ins.src1);
                        set.insert(ins.dst.clone());
                    }
                }
                graph.edges.remove(&ins.src1);
                allocation.coalesced_moves += 1;
            }
        }
    }

    let mut stack = Vec::new();
    let mut remaining: BTreeSet<String> = virtual_registers(program)
        .into_iter()
        .filter(|name| !physical.contains(name))
        .collect();
    while !remaining.is_empty() {
        let mut pushed = false;
        let names: Vec<String> = remaining.iter().cloned().collect();
        for name in names {
            let degree = graph.edges.get(&name).map(|set| set.iter().filter(|n| remaining.contains(*n)).count()).unwrap_or(0);
            if degree < k {
                stack.push(name.clone());
                remaining.remove(&name);
                pushed = true;
            }
        }
        if pushed {
            continue;
        }
        let mut best = String::new();
        let mut best_score = -1.0f64;
        for name in &remaining {
            let degree = graph.edges.get(name).map(|set| set.iter().filter(|n| remaining.contains(*n)).count()).unwrap_or(0);
            let cost = costs.get(name).copied().unwrap_or(1.0);
            let score = degree as f64 / (cost + 1.0);
            if score > best_score {
                best_score = score;
                best = name.clone();
            }
        }
        if best.is_empty() {
            break;
        }
        stack.push(best.clone());
        remaining.remove(&best);
    }

    let mut assignment: BTreeMap<String, String> = BTreeMap::new();
    while let Some(name) = stack.pop() {
        let mut used = BTreeSet::new();
        if let Some(neighbours) = graph.edges.get(&name) {
            for neighbour in neighbours {
                let color = machine
                    .registers
                    .iter()
                    .find(|register| *register == neighbour.strip_prefix('%').unwrap_or(neighbour))
                    .cloned()
                    .or_else(|| assignment.get(neighbour).cloned());
                if let Some(color) = color {
                    used.insert(color);
                }
            }
        }
        let chosen = machine.registers.iter().find(|color| !used.contains(*color)).cloned();
        match chosen {
            Some(color) => {
                assignment.insert(name, color);
            }
            None => {
                allocation.spilled.insert(name);
            }
        }
    }
    allocation.assignment = assignment;
    allocation.colors_used = allocation.assignment.values().collect::<BTreeSet<_>>().len();
    allocation
}

/// 线性扫描（Poletto-Sarkar 风格）。
pub fn linear_scan(program: &Program, machine: &Machine, _options: &Options) -> Allocation {
    let mut allocation = Allocation {
        algorithm: "linear".to_string(),
        ..Allocation::default()
    };
    let labels = label_set(program);
    let physical = physical_set(machine);
    let costs = spill_costs(program);
    #[derive(Clone, Debug)]
    struct Interval {
        name: String,
        start: usize,
        end: usize,
        spans_call: bool,
        cost: f64,
    }
    let mut intervals: BTreeMap<String, Interval> = BTreeMap::new();
    let mut call_orders = Vec::new();
    let mut order = 0usize;
    for block in &program.blocks {
        for ins in &block.code {
            if ins.is_call() {
                call_orders.push(order);
            }
            let mut defs = BTreeSet::new();
            let mut uses = BTreeSet::new();
            def_use(ins, &labels, &physical, &mut defs, &mut uses);
            for name in defs.iter().chain(uses.iter()) {
                let entry = intervals.entry(name.clone()).or_insert(Interval {
                    name: name.clone(),
                    start: usize::MAX,
                    end: 0,
                    spans_call: false,
                    cost: 1.0,
                });
                entry.start = entry.start.min(order);
                entry.end = entry.end.max(order);
            }
            order += 1;
        }
    }
    let mut all: Vec<Interval> = intervals.into_values().collect();
    for interval in &mut all {
        if interval.start == usize::MAX {
            interval.start = 0;
        }
        interval.cost = costs.get(&interval.name).copied().unwrap_or(1.0);
        interval.spans_call = call_orders.iter().any(|call| *call >= interval.start && *call <= interval.end);
    }
    all.sort_by(|a, b| a.start.cmp(&b.start).then(a.name.cmp(&b.name)));
    let mut active: Vec<Interval> = Vec::new();
    let free_register = |current: &Interval,
                         active: &[Interval],
                         assignment: &BTreeMap<String, String>| -> Option<String> {
        machine.registers.iter().find(|register| {
            if current.spans_call && !machine.callee_saved.contains(*register) {
                return false;
            }
            !active.iter().any(|other| {
                assignment.get(&other.name).map(|color| color == *register).unwrap_or(false)
            })
        }).cloned()
    };
    for interval in all {
        active.retain(|other| other.end >= interval.start);
        if let Some(register) = free_register(&interval, &active, &allocation.assignment) {
            allocation.assignment.insert(interval.name.clone(), register);
            active.push(interval);
            continue;
        }
        let mut victim: Option<Interval> = None;
        let mut worst = interval.cost / (interval.end.saturating_sub(interval.start) + 1) as f64;
        for other in &active {
            let score = other.cost / (other.end.saturating_sub(other.start) + 1) as f64;
            if other.end > interval.end || score < worst {
                victim = Some(other.clone());
                worst = worst.min(score);
            }
        }
        if let Some(victim) = victim {
            allocation.spilled.insert(victim.name.clone());
            allocation.assignment.remove(&victim.name);
            active.retain(|other| other.name != victim.name);
            if let Some(register) = free_register(&interval, &active, &allocation.assignment) {
                allocation.assignment.insert(interval.name.clone(), register);
                active.push(interval);
                continue;
            }
        }
        allocation.spilled.insert(interval.name);
    }
    allocation.colors_used = allocation.assignment.values().collect::<BTreeSet<_>>().len();
    allocation
}

/// 按分配结果重写程序。
pub fn rewrite(program: &Program, allocation: &Allocation, machine: &Machine, scratch: &str) -> Rewrite {
    let mut result = Rewrite {
        program: Program {
            declarations: program.declarations.clone(),
            blocks: Vec::new(),
        },
        ..Rewrite::default()
    };
    let labels = label_set(program);
    let physical = physical_set(machine);
    let scratch2 = format!("{}2", scratch);
    let is_spilled = |name: &str| is_allocatable(name, &labels, &physical) && allocation.spilled.contains(name);
    let map_name = |name: &str| -> String {
        if !memory_name(name).is_empty() || !is_name(name) || labels.contains(name) {
            return name.to_string();
        }
        allocation.assignment.get(name).cloned().unwrap_or_else(|| name.to_string())
    };
    let mut slot_names = BTreeSet::new();
    for block in &program.blocks {
        let mut out = Block {
            label: block.label.clone(),
            ..Block::default()
        };
        for ins in &block.code {
            if ins.is_move()
                && !ins.dst.is_empty()
                && !ins.src1.is_empty()
                && !is_spilled(&ins.dst)
                && !is_spilled(&ins.src1)
                && map_name(&ins.dst) == map_name(&ins.src1)
            {
                result.eliminated_moves += 1;
                continue;
            }
            let mut reload = |operand: &str, target: &str| -> String {
                if !is_spilled(operand) {
                    return map_name(operand);
                }
                let mut load = Instruction::new();
                load.op = "load".to_string();
                load.dst = target.to_string();
                load.src1 = format!("[{}.{}]", machine.spill_prefix, operand);
                out.code.push(load);
                result.inserted_loads += 1;
                slot_names.insert(operand.to_string());
                target.to_string()
            };
            let src1 = reload(&ins.src1, scratch);
            let src2 = reload(&ins.src2, &scratch2);
            let mut rewritten = ins.clone();
            rewritten.dst = if is_spilled(&ins.dst) {
                scratch.to_string()
            } else {
                map_name(&ins.dst)
            };
            if ins.op == "store" {
                rewritten.src1 = src1;
                rewritten.src2 = ins.src2.clone();
            } else {
                rewritten.src1 = src1;
                rewritten.src2 = src2;
            }
            out.code.push(rewritten);
            if is_spilled(&ins.dst) {
                let mut store = Instruction::new();
                store.op = "store".to_string();
                store.src1 = scratch.to_string();
                store.src2 = format!("[{}.{}]", machine.spill_prefix, ins.dst);
                out.code.push(store);
                result.inserted_stores += 1;
                slot_names.insert(ins.dst.clone());
            }
        }
        result.program.blocks.push(out);
    }
    result.spill_slots = slot_names.len();
    result
}

/// 统计指令条数。
fn instruction_count(program: &Program) -> usize {
    program.blocks.iter().map(|block| block.code.len()).sum()
}

/// 统计访存指令条数。
fn memory_ops(program: &Program) -> usize {
    program
        .blocks
        .iter()
        .flat_map(|block| block.code.iter())
        .filter(|ins| ins.op == "load" || ins.op == "store")
        .count()
}

/// 完整分配：分配 + 溢出重写（迭代到不再溢出或达到轮数上限）。
pub fn allocate(program: &Program, machine: &Machine, algorithm: &str, options: &Options) -> AllocResult {
    let mut result = AllocResult {
        ..AllocResult::default()
    };
    result.stats.colors = machine.colors();
    result.stats.algorithm = algorithm.to_string();
    result.stats.instructions_before = instruction_count(program);
    result.stats.memory_ops_before = memory_ops(program);
    let reserved = physical_set(machine);
    let live = liveness_with(program, &reserved);
    result.stats.peak_live = live.peak_live;
    result.stats.interference_edges = interference_with(program, &live, &reserved).edge_count();

    let mut current = program.clone();
    for round in 0..options.max_spill_rounds.max(1) {
        result.stats.rounds = round + 1;
        let allocation = if algorithm == "linear" {
            linear_scan(&current, machine, options)
        } else {
            color_by_graph(&current, machine, options)
        };
        if round == 0 {
            result.allocation = allocation.clone();
            result.stats.colors_used = allocation.colors_used;
            result.stats.coalesced_moves = allocation.coalesced_moves;
        }
        let rewritten = rewrite(&current, &allocation, machine, "SCRATCH");
        if allocation.spilled.is_empty() {
            result.stats.eliminated_moves += rewritten.eliminated_moves;
            result.rewritten = rewritten;
            break;
        }
        result.stats.spilled_registers = allocation.spilled.len();
        result.stats.spill_loads += rewritten.inserted_loads;
        result.stats.spill_stores += rewritten.inserted_stores;
        result.stats.spill_slots = rewritten.spill_slots;
        result.stats.eliminated_moves += rewritten.eliminated_moves;
        result.rewritten = rewritten.clone();
        current = rewritten.program;
    }
    result.stats.instructions_after = instruction_count(&result.rewritten.program);
    result.stats.memory_ops_after = memory_ops(&result.rewritten.program);
    result.stats.virtual_registers = virtual_registers(program).len();
    if result.stats.spilled_registers != 0 {
        result.notes.push(format!(
            "有 {} 个虚拟寄存器溢出，已插入 load/store 重写",
            result.stats.spilled_registers
        ));
    }
    if result.stats.colors_used > 0 && result.stats.colors_used == result.stats.colors {
        result.notes.push("所有物理寄存器都用上了，说明寄存器压力接近上限".to_string());
    }
    result
}

/// 生成分配结果报告。
pub fn report(result: &AllocResult, machine: &Machine) -> String {
    let mut out = format!(
        "算法：{}\n物理寄存器：{} 个（{}）\n虚拟寄存器：{}\n峰值活跃：{}\n干涉图边数：{}\n用到的颜色：{} / {}\n溢出寄存器：{}\n溢出槽：{}\n插入 load/store：{} / {}\n合并掉的 mov：{}\n删除的冗余 mov：{}\n指令数：{} → {}\n访存次数：{} → {}\n迭代轮数：{}\n",
        result.stats.algorithm,
        machine.colors(),
        machine.registers.join(", "),
        result.stats.virtual_registers,
        result.stats.peak_live,
        result.stats.interference_edges,
        result.stats.colors_used,
        result.stats.colors,
        result.stats.spilled_registers,
        result.stats.spill_slots,
        result.stats.spill_loads,
        result.stats.spill_stores,
        result.stats.coalesced_moves,
        result.stats.eliminated_moves,
        result.stats.instructions_before,
        result.stats.instructions_after,
        result.stats.memory_ops_before,
        result.stats.memory_ops_after,
        result.stats.rounds
    );
    for note in &result.notes {
        out.push_str(&format!("提示：{}\n", note));
    }
    out
}

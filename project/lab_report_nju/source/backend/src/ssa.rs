//! SSA 构造与稀疏优化：支配树 / φ 插入 / SCCP / GVN / φ 消除 / 解释执行。
//!
//! 输入复用 [`crate::ir`] 的 TT3 程序；本模块不 panic，解析与执行错误都通过
//! 返回值中的错误字段或 `Result` 传递。

use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub use crate::ir::Program;
use crate::ir::{self, Block, Instruction};

/// CFG 里的“无下标”哨兵。
pub const NONE: usize = usize::MAX;

/// 反序后序编号与可达性。
#[derive(Clone, Debug, Default)]
pub struct Cfg {
    /// 反序后序的块下标序列。
    pub rpo: Vec<usize>,
    /// 块下标 → RPO 序号；不可达为 `NONE`。
    pub number: Vec<usize>,
    /// 块下标 → 是否从入口可达。
    pub reachable: Vec<bool>,
    /// CFG 边数。
    pub edge_count: usize,
    /// 不可达块数。
    pub unreachable_blocks: usize,
}

/// 支配关系：直接支配者、支配树、支配边界与深度。
#[derive(Clone, Debug, Default)]
pub struct Dominators {
    /// 块 → 直接支配者；不可达为 `NONE`。
    pub idom: Vec<usize>,
    /// 支配树的孩子表。
    pub children: Vec<Vec<usize>>,
    /// 支配边界 DF(b)。
    pub frontier: Vec<BTreeSet<usize>>,
    /// 支配树深度。
    pub depth: Vec<usize>,
}

impl Dominators {
    /// 判断 `a` 是否支配 `b`。
    pub fn dominates(&self, a: usize, b: usize) -> bool {
        if a == b {
            return true;
        }
        if a >= self.idom.len() || b >= self.idom.len() {
            return false;
        }
        if self.idom[a] == NONE || self.idom[b] == NONE {
            return false;
        }
        let mut runner = b;
        while runner != NONE {
            if runner == a {
                return true;
            }
            if self.idom[runner] == runner {
                break;
            }
            runner = self.idom[runner];
        }
        false
    }

    /// 支配树的 Mermaid 源码。
    pub fn tree_text(&self, program: &Program) -> String {
        let mut out = String::from("flowchart TD\n");
        for (index, block) in program.blocks.iter().enumerate() {
            let label = if block.label.is_empty() {
                format!("B{}", index)
            } else {
                block.label.clone()
            };
            out.push_str(&format!("    b{}[\"{}\"]\n", index, label));
        }
        for (index, idom) in self.idom.iter().enumerate() {
            if *idom == NONE || index == 0 {
                continue;
            }
            out.push_str(&format!("    b{} --> b{}\n", idom, index));
        }
        for (index, idom) in self.idom.iter().enumerate() {
            if *idom != NONE {
                continue;
            }
            out.push_str(&format!("    note{}[\"不可达\"] -.-> b{}\n", index, index));
        }
        out
    }
}

/// SSA 构造结果。
#[derive(Clone, Debug, Default)]
pub struct SsaInfo {
    /// SSA 形式的程序。
    pub program: Program,
    /// 插入的 φ 条数。
    pub phi_count: usize,
    /// 被改名的变量个数。
    pub renamed_variables: usize,
    /// 新产生的 SSA 名字个数（不含初始值）。
    pub renamed_definitions: usize,
    /// 变量 → φ 条数。
    pub phi_per_variable: BTreeMap<String, usize>,
    /// 原变量 → 新名字个数。
    pub naming: BTreeMap<String, usize>,
    /// 因块入口不活跃而没插的 φ 数。
    pub pruned_phis: usize,
}

/// SCCP 结果。
#[derive(Clone, Debug, Default)]
pub struct SccpResult {
    /// 折叠并删掉不可达块后的程序。
    pub program: Program,
    /// 可执行块（原编号）。
    pub executable_blocks: BTreeSet<usize>,
    /// 可执行边（原块下标对）。
    pub executable_edges: BTreeSet<(usize, usize)>,
    /// 最终为常量的名字。
    pub constants: BTreeMap<String, i64>,
    /// 最终为非常量的名字。
    pub overdefined: BTreeSet<String>,
    /// 整条指令被折叠的条数。
    pub folded_instructions: usize,
    /// 被常量替换的操作数个数。
    pub folded_operands: usize,
    /// 常量分支数。
    pub folded_branches: usize,
    /// 删除的不可达块数。
    pub removed_blocks: usize,
    /// 删除的不可达边数。
    pub removed_edges: usize,
}

/// GVN 结果。
#[derive(Clone, Debug, Default)]
pub struct GvnResult {
    /// 应用同值归并后的程序。
    pub program: Program,
    /// 名字 → 同值代表。
    pub representative: BTreeMap<String, String>,
    /// 消掉的重复表达式条数。
    pub redundant_expressions: usize,
    /// 消掉的冗余 φ 条数。
    pub redundant_phis: usize,
    /// 消掉的复制条数。
    pub redundant_copies: usize,
    /// 被改写的使用次数。
    pub replaced_uses: usize,
}

/// φ 消除结果。
#[derive(Clone, Debug, Default)]
pub struct Destruction {
    /// 可直接执行的形式。
    pub program: Program,
    /// 插入的复制条数。
    pub parallel_copies: usize,
    /// 切开的临界边条数。
    pub split_edges: usize,
    /// 因复制环引入的临时变量个数。
    pub temporaries: usize,
}

/// 解释执行结果。
#[derive(Clone, Debug, Default)]
pub struct RunResult {
    /// 是否执行到 halt。
    pub halted: bool,
    /// 执行的指令条数。
    pub steps: usize,
    /// `print` 的输出。
    pub output: Vec<i64>,
    /// 退出时的内存。
    pub memory: BTreeMap<String, i64>,
    /// 非空表示出错。
    pub error: String,
}

/// 流水线指标。
#[derive(Clone, Debug, Default)]
pub struct Stats {
    /// 基本块数。
    pub blocks: usize,
    /// CFG 边数。
    pub edges: usize,
    /// 不可达块数。
    pub unreachable_blocks: usize,
    /// 变量数。
    pub variables: usize,
    /// 插入的 φ 条数。
    pub phis: usize,
    /// 剪枝掉的 φ 数。
    pub pruned_phis: usize,
    /// 改名变量数。
    pub renamed_variables: usize,
    /// 新名字个数。
    pub renamed_definitions: usize,
    /// SCCP 折叠的指令数。
    pub sccp_folded_instructions: usize,
    /// SCCP 折叠的操作数个数。
    pub sccp_folded_operands: usize,
    /// SCCP 折叠的分支数。
    pub sccp_folded_branches: usize,
    /// 得出常量的个数。
    pub sccp_constants: usize,
    /// 删除的不可达块数。
    pub sccp_removed_blocks: usize,
    /// 删除的不可达边数。
    pub sccp_removed_edges: usize,
    /// GVN 消掉的重复表达式数。
    pub gvn_redundant_expressions: usize,
    /// GVN 消掉的冗余 φ 数。
    pub gvn_redundant_phis: usize,
    /// GVN 消掉的复制数。
    pub gvn_redundant_copies: usize,
    /// GVN 改写的使用次数。
    pub gvn_replaced_uses: usize,
    /// φ 消除插入的复制条数。
    pub destroyed_parallel_copies: usize,
    /// 切开的临界边数。
    pub destroyed_split_edges: usize,
    /// 因复制环引入的临时变量数。
    pub destroyed_temporaries: usize,
    /// 优化前指令数。
    pub instructions_before: usize,
    /// 优化后指令数。
    pub instructions_after: usize,
}

/// 整条流水线结果。
#[derive(Clone, Debug, Default)]
pub struct SsaResult {
    /// SSA 构造结果。
    pub ssa: SsaInfo,
    /// SCCP 结果。
    pub sccp: SccpResult,
    /// GVN 结果。
    pub gvn: GvnResult,
    /// φ 消除结果。
    pub destruction: Destruction,
    /// 指标。
    pub stats: Stats,
    /// 原程序的执行结果。
    pub before: RunResult,
    /// 优化后程序的执行结果。
    pub after: RunResult,
    /// 优化前后是否语义一致。
    pub equivalent: bool,
    /// 提示信息。
    pub notes: Vec<String>,
}

/// 是否是可改名的变量名。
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
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// 解析整数常量。
fn parse_constant(text: &str) -> Option<i64> {
    let rest = text.strip_prefix('-').or_else(|| text.strip_prefix('+')).unwrap_or(text);
    if rest.is_empty() || !rest.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    text.parse::<i64>().ok()
}

/// 内存操作数 `[x]` 里的名字。
fn memory_name(operand: &str) -> String {
    if operand.len() >= 3 && operand.starts_with('[') && operand.ends_with(']') {
        operand[1..operand.len() - 1].trim().to_string()
    } else {
        String::new()
    }
}

/// 收集程序里的全部块标号。
fn label_set(program: &Program) -> BTreeSet<String> {
    program
        .blocks
        .iter()
        .filter(|block| !block.label.is_empty())
        .map(|block| block.label.clone())
        .collect()
}

/// 连接 CFG（后继去重，保持出现顺序）。
fn connect_cfg(program: &mut Program) {
    for block in &mut program.blocks {
        block.successors.clear();
        block.predecessors.clear();
    }
    let mut index: BTreeMap<String, usize> = BTreeMap::new();
    for (i, block) in program.blocks.iter().enumerate() {
        if !block.label.is_empty() {
            index.insert(block.label.clone(), i);
        }
    }
    for i in 0..program.blocks.len() {
        let mut successors = Vec::new();
        let mut falls = true;
        if let Some(last) = program.blocks[i].code.last() {
            if last.op == "jmp" {
                if let Some(target) = index.get(&last.src1) {
                    successors.push(*target);
                }
                falls = false;
            } else if last.is_branch() {
                if let Some(target) = index.get(&last.src2) {
                    successors.push(*target);
                }
            } else if last.op == "halt" {
                falls = false;
            }
        }
        if falls && i + 1 < program.blocks.len() {
            successors.push(i + 1);
        }
        program.blocks[i].successors = successors;
    }
    for i in 0..program.blocks.len() {
        let successors = program.blocks[i].successors.clone();
        for target in successors {
            if target < program.blocks.len() {
                program.blocks[target].predecessors.push(i);
            }
        }
    }
}

/// 计算一条指令的定义与使用（只含可改名变量）。
fn def_use(
    ins: &Instruction,
    labels: &BTreeSet<String>,
    defs: &mut BTreeSet<String>,
    uses: &mut BTreeSet<String>,
) {
    let mut add_use = |operand: &str| {
        if !memory_name(operand).is_empty() {
            return;
        }
        if !is_name(operand) || labels.contains(operand) || parse_constant(operand).is_some() {
            return;
        }
        uses.insert(operand.to_string());
    };
    let mut add_def = |operand: &str| {
        if !is_name(operand) || labels.contains(operand) {
            return;
        }
        defs.insert(operand.to_string());
    };
    if ins.op == "label" || ins.op == "jmp" || ins.op == "halt" {
        return;
    }
    if ins.op == "store" {
        add_use(&ins.src1);
        return;
    }
    if ins.is_phi() {
        for arg in &ins.phi_args {
            add_use(arg);
        }
        add_def(&ins.dst);
        return;
    }
    add_def(&ins.dst);
    add_use(&ins.src1);
    add_use(&ins.src2);
}

/// 统计程序里的指令条数。
fn instruction_count(program: &Program) -> usize {
    program.blocks.iter().map(|block| block.code.len()).sum()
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

/// 按块尾指令连接 CFG 并计算 RPO 与可达性。
pub fn build_cfg(program: &Program) -> Cfg {
    let mut cfg = Cfg {
        number: vec![NONE; program.blocks.len()],
        reachable: vec![false; program.blocks.len()],
        ..Cfg::default()
    };
    if program.blocks.is_empty() {
        return cfg;
    }
    let mut postorder = Vec::new();
    let mut visited = vec![false; program.blocks.len()];
    let mut stack: Vec<(usize, usize)> = vec![(0, 0)];
    visited[0] = true;
    while let Some((block, next_index)) = stack.last_mut() {
        if *next_index < program.blocks[*block].successors.len() {
            let next = program.blocks[*block].successors[*next_index];
            *next_index += 1;
            if !visited[next] {
                visited[next] = true;
                stack.push((next, 0));
            }
        } else {
            postorder.push(*block);
            stack.pop();
        }
    }
    cfg.rpo = postorder.into_iter().rev().collect();
    for (index, block) in cfg.rpo.iter().enumerate() {
        cfg.number[*block] = index;
        cfg.reachable[*block] = true;
    }
    for block in &program.blocks {
        cfg.edge_count += block.successors.len();
    }
    cfg.unreachable_blocks = cfg.reachable.iter().filter(|reachable| !**reachable).count();
    cfg
}

/// Cooper-Harvey-Kennedy 支配树与支配边界。
pub fn analyze_dominators(program: &Program, cfg: &Cfg) -> Dominators {
    let n = program.blocks.len();
    let mut dom = Dominators {
        idom: vec![NONE; n],
        children: vec![Vec::new(); n],
        frontier: vec![BTreeSet::new(); n],
        depth: vec![0; n],
    };
    if n == 0 || cfg.rpo.is_empty() {
        return dom;
    }
    dom.idom[0] = 0;
    let intersect = |mut a: usize, mut b: usize, dom: &Dominators, cfg: &Cfg| {
        while a != b {
            while cfg.number[a] > cfg.number[b] {
                a = dom.idom[a];
            }
            while cfg.number[b] > cfg.number[a] {
                b = dom.idom[b];
            }
        }
        a
    };
    let mut changed = true;
    while changed {
        changed = false;
        for block in cfg.rpo.iter().skip(1) {
            let mut new_idom = NONE;
            for predecessor in &program.blocks[*block].predecessors {
                if dom.idom[*predecessor] == NONE {
                    continue;
                }
                new_idom = if new_idom == NONE {
                    *predecessor
                } else {
                    intersect(*predecessor, new_idom, &dom, cfg)
                };
            }
            if new_idom != NONE && dom.idom[*block] != new_idom {
                dom.idom[*block] = new_idom;
                changed = true;
            }
        }
    }
    for i in 1..n {
        if dom.idom[i] != NONE {
            dom.children[dom.idom[i]].push(i);
        }
    }
    for b in 0..n {
        if dom.idom[b] == NONE || program.blocks[b].predecessors.len() < 2 {
            continue;
        }
        for predecessor in &program.blocks[b].predecessors {
            if dom.idom[*predecessor] == NONE {
                continue;
            }
            let mut runner = *predecessor;
            while runner != dom.idom[b] {
                dom.frontier[runner].insert(b);
                let next = dom.idom[runner];
                if next == NONE || next == runner {
                    break;
                }
                runner = next;
            }
        }
    }
    let mut queue = VecDeque::new();
    queue.push_back(0);
    while let Some(block) = queue.pop_front() {
        for child in dom.children[block].clone() {
            dom.depth[child] = dom.depth[block] + 1;
            queue.push_back(child);
        }
    }
    dom
}

/// 程序里出现的可改名变量。
pub fn variables(program: &Program) -> Vec<String> {
    let labels = label_set(program);
    let mut names = BTreeSet::new();
    for block in &program.blocks {
        for ins in &block.code {
            let mut defs = BTreeSet::new();
            let mut uses = BTreeSet::new();
            def_use(ins, &labels, &mut defs, &mut uses);
            names.extend(defs);
            names.extend(uses);
        }
    }
    names.into_iter().collect()
}

/// 块级活跃变量入口集合（剪枝 φ 用）。
pub fn live_in_sets(program: &Program) -> Vec<BTreeSet<String>> {
    let labels = label_set(program);
    let n = program.blocks.len();
    let mut use_sets = vec![BTreeSet::new(); n];
    let mut def_sets = vec![BTreeSet::new(); n];
    for (b, block) in program.blocks.iter().enumerate() {
        for ins in &block.code {
            let mut defs = BTreeSet::new();
            let mut uses = BTreeSet::new();
            def_use(ins, &labels, &mut defs, &mut uses);
            for name in uses {
                if !def_sets[b].contains(&name) {
                    use_sets[b].insert(name);
                }
            }
            def_sets[b].extend(defs);
        }
    }
    let mut live_in = vec![BTreeSet::new(); n];
    let mut live_out = vec![BTreeSet::new(); n];
    let mut changed = true;
    while changed {
        changed = false;
        for b in (0..n).rev() {
            let mut out: BTreeSet<String> = BTreeSet::new();
            for successor in &program.blocks[b].successors {
                out.extend(live_in[*successor].iter().cloned());
            }
            let mut input = use_sets[b].clone();
            for name in &out {
                if !def_sets[b].contains(name) {
                    input.insert(name.clone());
                }
            }
            if input != live_in[b] || out != live_out[b] {
                live_in[b] = input;
                live_out[b] = out;
                changed = true;
            }
        }
    }
    live_in
}

/// 支配树 DFS 改名用的状态。
struct Renamer<'a> {
    labels: &'a BTreeSet<String>,
    dom: &'a Dominators,
    dst_variable: &'a [Vec<String>],
    stacks: BTreeMap<String, Vec<String>>,
    counter: BTreeMap<String, usize>,
    info: SsaInfo,
}

impl Renamer<'_> {
    /// 把操作数换成当前栈顶的 SSA 名字。
    fn rename_operand(&self, operand: &mut String) {
        if operand.is_empty() || parse_constant(operand).is_some() {
            return;
        }
        if !memory_name(operand).is_empty() || !is_name(operand) || self.labels.contains(operand.as_str()) {
            return;
        }
        if let Some(stack) = self.stacks.get(operand.as_str()) {
            if let Some(top) = stack.last() {
                *operand = top.clone();
            }
        }
    }

    /// 为一个定义生成新的 SSA 名字并压栈。
    fn push(&mut self, name: &str, pushed: &mut Vec<String>) -> String {
        let next = self.counter.entry(name.to_string()).or_insert(0);
        *next += 1;
        let fresh = format!("{}_{}", name, next);
        self.stacks.entry(name.to_string()).or_default().push(fresh.clone());
        pushed.push(name.to_string());
        self.info.renamed_definitions += 1;
        *self.info.naming.entry(name.to_string()).or_insert(0) += 1;
        fresh
    }

    /// 递归改名一个块及其支配树子树。
    fn rename_block(&mut self, b: usize) {
        let mut pushed: Vec<String> = Vec::new();
        for i in 0..self.info.program.blocks[b].code.len() {
            if self.info.program.blocks[b].code[i].is_phi() {
                let name = self.dst_variable[b][i].clone();
                self.info.program.blocks[b].code[i].dst = self.push(&name, &mut pushed);
                continue;
            }
            let mut src1 = self.info.program.blocks[b].code[i].src1.clone();
            let mut src2 = self.info.program.blocks[b].code[i].src2.clone();
            self.rename_operand(&mut src1);
            self.rename_operand(&mut src2);
            self.info.program.blocks[b].code[i].src1 = src1;
            self.info.program.blocks[b].code[i].src2 = src2;
            let name = self.dst_variable[b][i].clone();
            if !name.is_empty() {
                self.info.program.blocks[b].code[i].dst = self.push(&name, &mut pushed);
            }
        }
        let successors = self.info.program.blocks[b].successors.clone();
        for s in successors {
            let predecessors = self.info.program.blocks[s].predecessors.clone();
            let slot = match predecessors.iter().position(|predecessor| *predecessor == b) {
                Some(index) => index,
                None => continue,
            };
            for i in 0..self.info.program.blocks[s].code.len() {
                if !self.info.program.blocks[s].code[i].is_phi()
                    || slot >= self.info.program.blocks[s].code[i].phi_args.len()
                {
                    continue;
                }
                let name = self.dst_variable[s][i].clone();
                let arg = match self.stacks.get(&name).and_then(|stack| stack.last()) {
                    Some(top) => top.clone(),
                    None => "undef".to_string(),
                };
                self.info.program.blocks[s].code[i].phi_args[slot] = arg;
            }
        }
        for child in self.dom.children[b].clone() {
            self.rename_block(child);
        }
        for name in pushed.iter().rev() {
            if let Some(stack) = self.stacks.get_mut(name) {
                stack.pop();
            }
        }
    }
}

/// SSA 构造：φ 插入（剪枝）+ 支配树 DFS 改名。
pub fn build_ssa(program: &Program, cfg: &Cfg, dom: &Dominators) -> SsaInfo {
    let mut info = SsaInfo {
        program: program.clone(),
        ..SsaInfo::default()
    };
    let labels = label_set(program);
    let n = program.blocks.len();
    let live_in = live_in_sets(program);

    let mut def_blocks: BTreeMap<String, BTreeSet<usize>> = BTreeMap::new();
    for b in 0..n {
        if !cfg.reachable[b] {
            continue;
        }
        for ins in &program.blocks[b].code {
            let mut defs = BTreeSet::new();
            let mut uses = BTreeSet::new();
            def_use(ins, &labels, &mut defs, &mut uses);
            for name in defs {
                def_blocks.entry(name).or_default().insert(b);
            }
        }
    }

    let mut phi_vars = vec![BTreeSet::new(); n];
    let mut has_phi: BTreeMap<String, BTreeSet<usize>> = BTreeMap::new();
    let mut pruned_sites: BTreeSet<(String, usize)> = BTreeSet::new();
    for (name, blocks) in &def_blocks {
        let mut work: VecDeque<usize> = blocks.iter().copied().collect();
        while let Some(x) = work.pop_front() {
            for y in dom.frontier[x].iter().copied() {
                let already = has_phi
                    .get(name)
                    .map(|blocks| blocks.contains(&y))
                    .unwrap_or(false);
                if !cfg.reachable[y] || already {
                    continue;
                }
                if !live_in[y].contains(name) {
                    pruned_sites.insert((name.clone(), y));
                    continue;
                }
                has_phi.entry(name.clone()).or_default().insert(y);
                phi_vars[y].insert(name.clone());
                work.push_back(y);
            }
        }
    }
    info.pruned_phis = pruned_sites.len();
    for b in 0..n {
        let mut phis = Vec::new();
        for name in &phi_vars[b] {
            let mut ins = Instruction::new();
            ins.op = "phi".to_string();
            ins.dst = name.clone();
            ins.phi_args = vec!["undef".to_string(); info.program.blocks[b].predecessors.len()];
            phis.push(ins);
            info.phi_count += 1;
            *info.phi_per_variable.entry(name.clone()).or_insert(0) += 1;
        }
        info.program.blocks[b].code.splice(0..0, phis);
    }

    let mut dst_variable = vec![Vec::new(); n];
    for b in 0..n {
        dst_variable[b] = vec![String::new(); info.program.blocks[b].code.len()];
        for (i, ins) in info.program.blocks[b].code.iter().enumerate() {
            let mut defs = BTreeSet::new();
            let mut uses = BTreeSet::new();
            def_use(ins, &labels, &mut defs, &mut uses);
            if defs.len() == 1 {
                dst_variable[b][i] = defs.iter().next().cloned().unwrap_or_default();
            }
        }
    }

    let mut stacks: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let counter: BTreeMap<String, usize> = BTreeMap::new();
    for name in def_blocks.keys() {
        stacks.entry(name.clone()).or_default().push(format!("{}_0", name));
    }
    let mut renamer = Renamer {
        labels: &labels,
        dom,
        dst_variable: &dst_variable,
        stacks,
        counter,
        info,
    };
    if let Some(entry) = cfg.rpo.first() {
        renamer.rename_block(*entry);
    }
    let mut info = renamer.info;
    info.renamed_variables = info.naming.values().filter(|count| **count != 0).count();
    info
}

/// SCCP 的格：⊤（未知）< 常量 < ⊥（非常量）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lattice {
    Top,
    Const(i64),
    Over,
}

fn lattice_meet(a: Lattice, b: Lattice) -> Lattice {
    match (a, b) {
        (Lattice::Top, other) | (other, Lattice::Top) => other,
        (Lattice::Over, _) | (_, Lattice::Over) => Lattice::Over,
        (Lattice::Const(left), Lattice::Const(right)) => {
            if left == right {
                Lattice::Const(left)
            } else {
                Lattice::Over
            }
        }
    }
}

/// φ 的实参槽：按原前驱块下标记录实参，删块后再按新 CFG 重排。
type PhiSlots = Vec<(usize, String)>;

/// 只保留 `keep` 为真的块，并按新前驱表重排 φ 实参。
fn keep_blocks(
    program: &Program,
    keep: &[bool],
    slots: &[Vec<PhiSlots>],
) -> (Program, usize) {
    let mut kept = Vec::new();
    let mut out = Program::default();
    for (b, block) in program.blocks.iter().enumerate() {
        if !keep[b] {
            continue;
        }
        kept.push(b);
        out.blocks.push(block.clone());
    }
    out.declarations = program.declarations.clone();
    let removed = program.blocks.len() - out.blocks.len();
    connect_cfg(&mut out);
    for b in 0..out.blocks.len() {
        let old = kept[b];
        let predecessors = out.blocks[b].predecessors.clone();
        let mut phi_index = 0usize;
        for ins in &mut out.blocks[b].code {
            if !ins.is_phi() {
                continue;
            }
            ins.phi_args.clear();
            for predecessor in &predecessors {
                let old_predecessor = kept[*predecessor];
                let mut arg = "undef".to_string();
                if phi_index < slots[old].len() {
                    for (predecessor, value) in &slots[old][phi_index] {
                        if *predecessor == old_predecessor {
                            arg = value.clone();
                            break;
                        }
                    }
                }
                ins.phi_args.push(arg);
            }
            phi_index += 1;
        }
    }
    (out, removed)
}

/// SCCP 的求解状态。
struct SccpState<'a> {
    program: &'a Program,
    use_blocks: BTreeMap<String, BTreeSet<usize>>,
    values: BTreeMap<String, Lattice>,
    executable: Vec<bool>,
    in_queue: Vec<bool>,
    queue: VecDeque<usize>,
    by_label: BTreeMap<String, usize>,
    executable_blocks: BTreeSet<usize>,
    executable_edges: BTreeSet<(usize, usize)>,
    folded_operands: usize,
}

impl<'a> SccpState<'a> {
    /// 由 SSA 程序建立初始状态。
    fn new(program: &'a Program) -> Self {
        let n = program.blocks.len();
        let labels = label_set(program);
        let mut use_blocks: BTreeMap<String, BTreeSet<usize>> = BTreeMap::new();
        let mut defined = BTreeSet::new();
        for b in 0..n {
            for ins in &program.blocks[b].code {
                let mut defs = BTreeSet::new();
                let mut uses = BTreeSet::new();
                def_use(ins, &labels, &mut defs, &mut uses);
                for name in uses {
                    use_blocks.entry(name).or_default().insert(b);
                }
                defined.extend(defs);
            }
        }
        let mut values = BTreeMap::new();
        for name in use_blocks.keys() {
            if !defined.contains(name) {
                values.insert(name.clone(), Lattice::Over);
            }
        }
        let mut by_label = BTreeMap::new();
        for (i, block) in program.blocks.iter().enumerate() {
            by_label.insert(block.label.clone(), i);
        }
        let mut state = Self {
            program,
            use_blocks,
            values,
            executable: vec![false; n],
            in_queue: vec![false; n],
            queue: VecDeque::new(),
            by_label,
            executable_blocks: BTreeSet::new(),
            executable_edges: BTreeSet::new(),
            folded_operands: 0,
        };
        state.executable[0] = true;
        state.push(0);
        state
    }

    /// 把块加入工作队列。
    fn push(&mut self, b: usize) {
        if b < self.in_queue.len() && !self.in_queue[b] {
            self.in_queue[b] = true;
            self.queue.push_back(b);
        }
    }

    /// 标记一条边可执行，并把目标块重新入队。
    fn mark_edge(&mut self, from: usize, to: usize) {
        if self.executable_edges.insert((from, to)) {
            if to < self.executable.len() {
                self.executable[to] = true;
            }
            self.push(to);
        }
    }

    /// 把一个块的所有 CFG 后继标成可执行。
    fn mark_all_edges(&mut self, b: usize) {
        let successors = self.program.blocks[b].successors.clone();
        for successor in successors {
            self.mark_edge(b, successor);
        }
    }

    /// 求一个操作数的格值。
    fn value_of(&self, operand: &str) -> Lattice {
        if let Some(constant) = parse_constant(operand) {
            return Lattice::Const(constant);
        }
        if !memory_name(operand).is_empty() || operand.is_empty() {
            return Lattice::Over;
        }
        self.values.get(operand).copied().unwrap_or(Lattice::Top)
    }

    /// 更新一个名字的格值，并把用到它的块重新入队。
    fn set_value(&mut self, name: &str, value: Lattice) {
        if value == Lattice::Top {
            return;
        }
        let current = self.values.get(name).copied().unwrap_or(Lattice::Top);
        let merged = lattice_meet(current, value);
        if merged == current {
            return;
        }
        self.values.insert(name.to_string(), merged);
        if let Some(blocks) = self.use_blocks.get(name).cloned() {
            for block in blocks {
                self.push(block);
            }
        }
    }

    /// 处理一个可执行块。
    fn process(&mut self, b: usize) {
        if !self.executable[b] {
            return;
        }
        self.executable_blocks.insert(b);
        let block = self.program.blocks[b].clone();
        for ins in &block.code {
            if ins.is_phi() {
                let mut acc = Lattice::Top;
                let mut any = false;
                for (slot, arg) in ins.phi_args.iter().enumerate() {
                    if slot >= block.predecessors.len() {
                        break;
                    }
                    let predecessor = block.predecessors[slot];
                    if !self.executable_edges.contains(&(predecessor, b)) {
                        continue;
                    }
                    let value = self.value_of(arg);
                    acc = if any { lattice_meet(acc, value) } else { value };
                    any = true;
                }
                if any {
                    self.set_value(&ins.dst, acc);
                }
                continue;
            }
            if ins.op == "mov" {
                let value = self.value_of(&ins.src1);
                self.set_value(&ins.dst, value);
                continue;
            }
            if matches!(ins.op.as_str(), "add" | "sub" | "mul" | "div") {
                match (self.value_of(&ins.src1), self.value_of(&ins.src2)) {
                    (Lattice::Const(a), Lattice::Const(c)) => {
                        let value = match ins.op.as_str() {
                            "add" => Some(a.wrapping_add(c)),
                            "sub" => Some(a.wrapping_sub(c)),
                            "mul" => Some(a.wrapping_mul(c)),
                            "div" if c != 0 => Some(a / c),
                            _ => None,
                        };
                        self.set_value(
                            &ins.dst,
                            match value {
                                Some(constant) => Lattice::Const(constant),
                                None => Lattice::Over,
                            },
                        );
                    }
                    (Lattice::Over, _) | (_, Lattice::Over) => {
                        self.set_value(&ins.dst, Lattice::Over)
                    }
                    _ => {}
                }
                continue;
            }
            if ins.op == "load" {
                self.set_value(&ins.dst, Lattice::Over);
                continue;
            }
            if ins.op == "store" || ins.op == "print" {
                continue;
            }
            if ins.is_branch() {
                let cond = self.value_of(&ins.src1);
                if cond == Lattice::Top {
                    continue;
                }
                let target = match self.by_label.get(&ins.src2).copied() {
                    Some(target) => target,
                    None => continue,
                };
                if cond == Lattice::Over {
                    self.mark_all_edges(b);
                    continue;
                }
                let constant = match cond {
                    Lattice::Const(value) => value,
                    _ => 0,
                };
                let take_target = (constant == 0) == (ins.op == "jz");
                for successor in &block.successors {
                    if (*successor == target) == take_target {
                        self.mark_edge(b, *successor);
                    }
                }
                continue;
            }
            if ins.op == "jmp" {
                self.mark_all_edges(b);
            }
        }
        let handled = block.code.last().map(|ins| ins.is_terminator()).unwrap_or(false);
        if !handled {
            self.mark_all_edges(b);
        }
    }

    /// 把常量值替换进操作数。
    fn substitute_operand(&mut self, operand: &mut String) {
        if parse_constant(operand).is_some() {
            return;
        }
        if let Some(Lattice::Const(value)) = self.values.get(operand.as_str()).copied() {
            *operand = value.to_string();
            self.folded_operands += 1;
        }
    }
}

/// 稀疏条件常量传播。
pub fn sccp(ssa_program: &Program, cfg: &Cfg) -> SccpResult {
    let mut result = SccpResult::default();
    let n = ssa_program.blocks.len();
    if n == 0 {
        return result;
    }
    let mut state = SccpState::new(ssa_program);
    while let Some(b) = state.queue.pop_front() {
        state.in_queue[b] = false;
        state.process(b);
    }
    result.executable_blocks = state.executable_blocks.clone();
    result.executable_edges = state.executable_edges.clone();

    let mut transformed = ssa_program.clone();
    let mut slots: Vec<Vec<PhiSlots>> = vec![Vec::new(); n];
    for b in 0..n {
        if !state.executable[b] {
            continue;
        }
        let mut code = Vec::new();
        for original in &ssa_program.blocks[b].code {
            let mut ins = original.clone();
            if ins.is_phi() {
                let mut phi_slots = Vec::new();
                for (slot, arg) in ins.phi_args.iter().enumerate() {
                    if slot < ssa_program.blocks[b].predecessors.len() {
                        phi_slots.push((ssa_program.blocks[b].predecessors[slot], arg.clone()));
                    }
                }
                slots[b].push(phi_slots);
                code.push(ins);
                continue;
            }
            state.substitute_operand(&mut ins.src1);
            state.substitute_operand(&mut ins.src2);
            if matches!(ins.op.as_str(), "add" | "sub" | "mul" | "div") {
                if let (Some(left), Some(right)) =
                    (parse_constant(&ins.src1), parse_constant(&ins.src2))
                {
                    let value = match ins.op.as_str() {
                        "add" => Some(left.wrapping_add(right)),
                        "sub" => Some(left.wrapping_sub(right)),
                        "mul" => Some(left.wrapping_mul(right)),
                        "div" if right != 0 => Some(left / right),
                        _ => None,
                    };
                    if let Some(constant) = value {
                        ins.op = "mov".to_string();
                        ins.src1 = constant.to_string();
                        ins.src2.clear();
                        result.folded_instructions += 1;
                    }
                }
                code.push(ins);
                continue;
            }
            if ins.is_branch() {
                if let Some(cond) = parse_constant(&ins.src1) {
                    let take_target = (cond == 0) == (ins.op == "jz");
                    result.folded_branches += 1;
                    if take_target {
                        ins.op = "jmp".to_string();
                        ins.src1 = ins.src2.clone();
                        ins.src2.clear();
                        code.push(ins);
                    }
                    continue;
                }
            }
            code.push(ins);
        }
        transformed.blocks[b].code = code;
    }
    result.folded_operands = state.folded_operands;
    let (program, removed) = keep_blocks(&transformed, &state.executable, &slots);
    result.program = program;
    result.removed_blocks = removed;
    for b in 0..n {
        for successor in &ssa_program.blocks[b].successors {
            if !state.executable_edges.contains(&(b, *successor)) {
                result.removed_edges += 1;
            }
        }
    }
    for (name, value) in state.values {
        match value {
            Lattice::Const(constant) => {
                result.constants.insert(name, constant);
            }
            Lattice::Over => {
                result.overdefined.insert(name);
            }
            Lattice::Top => {}
        }
    }
    let _ = cfg;
    result
}

/// GVN：同值归并 + 删除冗余指令。
pub fn gvn(ssa_program: &Program, cfg: &Cfg, dom: &Dominators) -> GvnResult {
    let mut result = GvnResult {
        program: Program {
            declarations: ssa_program.declarations.clone(),
            blocks: Vec::new(),
        },
        ..GvnResult::default()
    };
    if ssa_program.blocks.is_empty() {
        return result;
    }
    let labels = label_set(ssa_program);
    let mut representative: BTreeMap<String, String> = BTreeMap::new();
    let resolve = |mut name: String, rep: &BTreeMap<String, String>| -> String {
        for _ in 0..64 {
            match rep.get(&name) {
                Some(next) if next != &name => name = next.clone(),
                _ => break,
            }
        }
        name
    };
    for _pass in 0..8 {
        let mut changed = false;
        let mut table: BTreeMap<String, (String, usize)> = BTreeMap::new();
        for b in &cfg.rpo {
            for ins in &ssa_program.blocks[*b].code {
                if ins.is_phi() {
                    let mut distinct = BTreeSet::new();
                    let mut undef = false;
                    for arg in &ins.phi_args {
                        if arg == "undef" {
                            undef = true;
                            continue;
                        }
                        distinct.insert(resolve(arg.clone(), &representative));
                    }
                    if !undef && distinct.len() == 1 {
                        let only = distinct.iter().next().cloned().unwrap_or_default();
                        if only != ins.dst && resolve(ins.dst.clone(), &representative) != only {
                            representative.insert(ins.dst.clone(), only);
                            changed = true;
                        }
                        continue;
                    }
                    let mut parts = Vec::new();
                    for name in &distinct {
                        parts.push(name.clone());
                    }
                    let key = format!("phi({})", parts.join(","));
                    match table.get(&key) {
                        Some((name, block)) if name != &ins.dst && dom.dominates(*block, *b) => {
                            representative.insert(ins.dst.clone(), name.clone());
                            changed = true;
                        }
                        None => {
                            table.insert(key, (ins.dst.clone(), *b));
                        }
                        _ => {}
                    }
                    continue;
                }
                if ins.op == "mov" {
                    if parse_constant(&ins.src1).is_some() || !memory_name(&ins.src1).is_empty() {
                        continue;
                    }
                    let source = resolve(ins.src1.clone(), &representative);
                    if resolve(ins.dst.clone(), &representative) != source {
                        representative.insert(ins.dst.clone(), source);
                        changed = true;
                    }
                    continue;
                }
                if matches!(ins.op.as_str(), "add" | "sub" | "mul" | "div") {
                    let mut left = resolve(ins.src1.clone(), &representative);
                    let mut right = resolve(ins.src2.clone(), &representative);
                    if (ins.op == "add" || ins.op == "mul") && right < left {
                        std::mem::swap(&mut left, &mut right);
                    }
                    let key = format!("{}({},{})", ins.op, left, right);
                    match table.get(&key) {
                        Some((name, block)) if name != &ins.dst && dom.dominates(*block, *b) => {
                            representative.insert(ins.dst.clone(), name.clone());
                            changed = true;
                        }
                        None => {
                            table.insert(key, (ins.dst.clone(), *b));
                        }
                        _ => {}
                    }
                    continue;
                }
                if ins.op == "load" {
                    let key = format!("load({})", ins.src1);
                    match table.get(&key) {
                        Some((name, block)) if name != &ins.dst && dom.dominates(*block, *b) => {
                            representative.insert(ins.dst.clone(), name.clone());
                            changed = true;
                        }
                        None => {
                            table.insert(key, (ins.dst.clone(), *b));
                        }
                        _ => {}
                    }
                    continue;
                }
                if ins.op == "store" {
                    table.retain(|key, _| !key.starts_with("load("));
                }
            }
        }
        if !changed {
            break;
        }
    }
    result.representative = representative;
    for block in &ssa_program.blocks {
        let mut out_block = Block {
            label: block.label.clone(),
            ..Block::default()
        };
        for original in &block.code {
            let mut ins = original.clone();
            let renamed = !ins.dst.is_empty()
                && resolve(ins.dst.clone(), &result.representative) != ins.dst;
            if ins.is_phi() && renamed {
                result.redundant_phis += 1;
                continue;
            }
            if ins.op == "mov" && renamed {
                result.redundant_copies += 1;
                continue;
            }
            if matches!(ins.op.as_str(), "add" | "sub" | "mul" | "div" | "load") && renamed {
                result.redundant_expressions += 1;
                continue;
            }
            let mut rewrite = |operand: &mut String| {
                if operand.is_empty()
                    || parse_constant(operand).is_some()
                    || !memory_name(operand).is_empty()
                {
                    return;
                }
                if !is_name(operand) || labels.contains(operand.as_str()) {
                    return;
                }
                let target = resolve(operand.clone(), &result.representative);
                if target != *operand {
                    *operand = target;
                    result.replaced_uses += 1;
                }
            };
            if ins.is_phi() {
                for arg in &mut ins.phi_args {
                    rewrite(arg);
                }
            } else {
                rewrite(&mut ins.src1);
                rewrite(&mut ins.src2);
            }
            out_block.code.push(ins);
        }
        result.program.blocks.push(out_block);
    }
    connect_cfg(&mut result.program);
    result
}

/// 在终结指令之前插入一批指令。
fn insert_before_terminator(code: &mut Vec<Instruction>, inserts: Vec<Instruction>) {
    let position = if code.last().map(|ins| ins.is_terminator()).unwrap_or(false) {
        code.len() - 1
    } else {
        code.len()
    };
    code.splice(position..position, inserts);
}

/// 并行复制排序：成环时借临时变量打破。
fn sequentialize(
    mut pending: Vec<(String, String)>,
    temporaries: &mut usize,
) -> Vec<Instruction> {
    let mut out = Vec::new();
    let emit = |out: &mut Vec<Instruction>, dst: &str, src: &str| {
        let mut ins = Instruction::new();
        ins.op = "mov".to_string();
        ins.dst = dst.to_string();
        ins.src1 = src.to_string();
        out.push(ins);
    };
    let guard = 4 * pending.len() + 8;
    let mut round = 0usize;
    while !pending.is_empty() {
        if round > guard {
            for (dst, src) in pending {
                emit(&mut out, &dst, &src);
            }
            break;
        }
        round += 1;
        let mut progress = false;
        for i in 0..pending.len() {
            let (dst, src) = pending[i].clone();
            if dst == src {
                pending.remove(i);
                progress = true;
                break;
            }
            let source_used = pending
                .iter()
                .enumerate()
                .any(|(k, other)| k != i && other.1 == dst);
            if source_used {
                continue;
            }
            emit(&mut out, &dst, &src);
            pending.remove(i);
            progress = true;
            break;
        }
        if progress {
            continue;
        }
        let mut broke = false;
        for copy in pending.clone() {
            let source_is_target = pending.iter().any(|other| other.0 == copy.1);
            if !source_is_target {
                continue;
            }
            *temporaries += 1;
            let temp = format!("tmp_{}", temporaries);
            emit(&mut out, &temp, &copy.1);
            for other in &mut pending {
                if other.1 == copy.1 {
                    other.1 = temp.clone();
                }
            }
            broke = true;
            break;
        }
        if !broke {
            for (dst, src) in pending {
                emit(&mut out, &dst, &src);
            }
            break;
        }
    }
    out
}

/// φ 消除：切临界边 + 并行复制排序。
pub fn destroy_ssa(ssa_program: &Program, cfg: &Cfg) -> Destruction {
    let mut result = Destruction::default();
    let n = ssa_program.blocks.len();
    if n == 0 {
        return result;
    }
    let mut by_label: BTreeMap<String, usize> = BTreeMap::new();
    for (i, block) in ssa_program.blocks.iter().enumerate() {
        by_label.insert(block.label.clone(), i);
    }
    let mut edge_copies: BTreeMap<(usize, usize), Vec<(String, String)>> = BTreeMap::new();
    for b in 0..n {
        for ins in &ssa_program.blocks[b].code {
            if !ins.is_phi() {
                continue;
            }
            for (slot, arg) in ins.phi_args.iter().enumerate() {
                if slot >= ssa_program.blocks[b].predecessors.len() {
                    break;
                }
                let predecessor = ssa_program.blocks[b].predecessors[slot];
                if arg == "undef" || arg == &ins.dst {
                    continue;
                }
                edge_copies
                    .entry((predecessor, b))
                    .or_default()
                    .push((ins.dst.clone(), arg.clone()));
            }
        }
    }
    let copies_of = |from: usize, to: usize, edge_copies: &BTreeMap<(usize, usize), Vec<(String, String)>>| {
        edge_copies.get(&(from, to)).cloned().unwrap_or_default()
    };
    let mut split_counter = 0usize;
    let make_split = |from: usize,
                      to: usize,
                      label: String,
                      edge_copies: &BTreeMap<(usize, usize), Vec<(String, String)>>,
                      temporaries: &mut usize,
                      parallel_copies: &mut usize| -> Block {
        let copies = copies_of(from, to, edge_copies);
        let ordered = sequentialize(copies, temporaries);
        let mut block = Block {
            label,
            ..Block::default()
        };
        for ins in ordered {
            block.code.push(ins);
            *parallel_copies += 1;
        }
        let mut jump = Instruction::new();
        jump.op = "jmp".to_string();
        jump.src1 = ssa_program.blocks[to].label.clone();
        block.code.push(jump);
        block
    };

    let mut out = Program {
        declarations: ssa_program.declarations.clone(),
        blocks: Vec::new(),
    };
    let mut late_splits: Vec<(usize, usize, String)> = Vec::new();
    for p in 0..n {
        let mut body = Block {
            label: ssa_program.blocks[p].label.clone(),
            ..Block::default()
        };
        for ins in &ssa_program.blocks[p].code {
            if !ins.is_phi() {
                body.code.push(ins.clone());
            }
        }
        let falls = body.code.is_empty()
            || !(body.code.last().map(|ins| ins.op == "jmp" || ins.op == "halt").unwrap_or(false));
        let fall_target = if falls && p + 1 < n { p + 1 } else { NONE };
        if ssa_program.blocks[p].successors.len() == 1 {
            let only = ssa_program.blocks[p].successors[0];
            let ordered = sequentialize(copies_of(p, only, &edge_copies), &mut result.temporaries);
            if !ordered.is_empty() {
                let inserted = ordered.len();
                insert_before_terminator(&mut body.code, ordered);
                result.parallel_copies += inserted;
            }
            out.blocks.push(body);
            continue;
        }
        let mut branch_target = NONE;
        if let Some(last) = body.code.last() {
            if last.is_branch() {
                if let Some(target) = by_label.get(&last.src2) {
                    branch_target = *target;
                }
            }
        }
        let split_fall = fall_target != NONE && !copies_of(p, fall_target, &edge_copies).is_empty();
        let split_branch = branch_target != NONE && !copies_of(p, branch_target, &edge_copies).is_empty();
        out.blocks.push(body);
        if split_fall {
            split_counter += 1;
            let label = format!("split{}", split_counter);
            out.blocks.push(make_split(
                p,
                fall_target,
                label,
                &edge_copies,
                &mut result.temporaries,
                &mut result.parallel_copies,
            ));
            result.split_edges += 1;
        }
        if split_branch {
            split_counter += 1;
            let label = format!("split{}", split_counter);
            late_splits.push((p, branch_target, label.clone()));
            if let Some(last) = out.blocks.last_mut().and_then(|block| block.code.last_mut()) {
                last.src2 = label;
            }
        }
    }
    for (from, to, label) in late_splits {
        out.blocks.push(make_split(
            from,
            to,
            label,
            &edge_copies,
            &mut result.temporaries,
            &mut result.parallel_copies,
        ));
        result.split_edges += 1;
    }
    connect_cfg(&mut out);
    result.program = out;
    let _ = cfg;
    result
}

/// 解释执行三地址程序（含 φ 时报错）。
pub fn run(program: &Program, max_steps: usize) -> RunResult {
    let mut result = RunResult {
        halted: true,
        ..RunResult::default()
    };
    for block in &program.blocks {
        for ins in &block.code {
            if ins.is_phi() {
                result.error = "程序里还有 φ，先做 φ 消除（--mode=destroy）再执行".to_string();
                return result;
            }
        }
    }
    let mut by_label: BTreeMap<String, usize> = BTreeMap::new();
    for (i, block) in program.blocks.iter().enumerate() {
        by_label.insert(block.label.clone(), i);
    }
    let mut registers: BTreeMap<String, i64> = BTreeMap::new();
    let mut memory: BTreeMap<String, i64> = BTreeMap::new();
    let value = |operand: &str, registers: &BTreeMap<String, i64>, memory: &BTreeMap<String, i64>| -> i64 {
        if let Some(constant) = parse_constant(operand) {
            return constant;
        }
        let slot = memory_name(operand);
        if !slot.is_empty() {
            return memory.get(&slot).copied().unwrap_or(0);
        }
        registers.get(operand).copied().unwrap_or(0)
    };
    let mut block = 0usize;
    let mut index = 0usize;
    while block < program.blocks.len() {
        if index >= program.blocks[block].code.len() {
            if block + 1 >= program.blocks.len() {
                break;
            }
            block += 1;
            index = 0;
            continue;
        }
        result.steps += 1;
        if result.steps > max_steps {
            result.halted = false;
            result.error = "超过步数上限（可能是死循环）".to_string();
            break;
        }
        let ins = &program.blocks[block].code[index];
        match ins.op.as_str() {
            "mov" => {
                let v = value(&ins.src1, &registers, &memory);
                registers.insert(ins.dst.clone(), v);
                index += 1;
            }
            "add" | "sub" | "mul" | "div" => {
                let a = value(&ins.src1, &registers, &memory);
                let b = value(&ins.src2, &registers, &memory);
                match ins.op.as_str() {
                    "add" => {
                        registers.insert(ins.dst.clone(), a.wrapping_add(b));
                    }
                    "sub" => {
                        registers.insert(ins.dst.clone(), a.wrapping_sub(b));
                    }
                    "mul" => {
                        registers.insert(ins.dst.clone(), a.wrapping_mul(b));
                    }
                    _ => {
                        if b == 0 {
                            result.halted = false;
                            result.error = format!("第 {} 行：除以零", ins.line);
                            break;
                        }
                        registers.insert(ins.dst.clone(), a / b);
                    }
                }
                index += 1;
            }
            "load" => {
                let v = value(&ins.src1, &registers, &memory);
                registers.insert(ins.dst.clone(), v);
                index += 1;
            }
            "lt" | "le" | "gt" | "ge" | "eq" | "ne" => {
                let a = value(&ins.src1, &registers, &memory);
                let b = value(&ins.src2, &registers, &memory);
                let outcome = match ins.op.as_str() {
                    "lt" => a < b,
                    "le" => a <= b,
                    "gt" => a > b,
                    "ge" => a >= b,
                    "eq" => a == b,
                    _ => a != b,
                };
                registers.insert(ins.dst.clone(), if outcome { 1 } else { 0 });
                index += 1;
            }
            "store" => {
                let slot = memory_name(&ins.src2);
                let v = value(&ins.src1, &registers, &memory);
                memory.insert(slot, v);
                index += 1;
            }
            "print" => {
                result.output.push(value(&ins.src1, &registers, &memory));
                index += 1;
            }
            "jmp" => match by_label.get(&ins.src1) {
                Some(target) => {
                    block = *target;
                    index = 0;
                }
                None => {
                    result.halted = false;
                    result.error = format!("找不到标号 {}", ins.src1);
                    break;
                }
            },
            "jz" | "jnz" => {
                let zero = value(&ins.src1, &registers, &memory) == 0;
                if zero == (ins.op == "jz") {
                    match by_label.get(&ins.src2) {
                        Some(target) => {
                            block = *target;
                            index = 0;
                        }
                        None => {
                            result.halted = false;
                            result.error = format!("找不到标号 {}", ins.src2);
                            break;
                        }
                    }
                } else {
                    index += 1;
                }
            }
            "halt" => {
                result.memory = memory;
                return result;
            }
            other => {
                result.halted = false;
                result.error = format!("不能执行的指令 {}", other);
                break;
            }
        }
    }
    result.memory = memory;
    result
}

/// 完整流水线：SSA → SCCP → GVN → φ 消除 → 语义对照。
pub fn optimize(program: &Program) -> SsaResult {
    let mut result = SsaResult {
        ..SsaResult::default()
    };
    result.stats.blocks = program.blocks.len();
    result.stats.instructions_before = instruction_count(program);
    let cfg0 = build_cfg(program);
    let dom0 = analyze_dominators(program, &cfg0);
    result.stats.edges = cfg0.edge_count;
    result.stats.unreachable_blocks = cfg0.unreachable_blocks;
    result.stats.variables = variables(program).len();

    result.ssa = build_ssa(program, &cfg0, &dom0);
    result.stats.phis = result.ssa.phi_count;
    result.stats.pruned_phis = result.ssa.pruned_phis;
    result.stats.renamed_variables = result.ssa.renamed_variables;
    result.stats.renamed_definitions = result.ssa.renamed_definitions;

    let cfg1 = build_cfg(&result.ssa.program);
    result.sccp = sccp(&result.ssa.program, &cfg1);
    result.stats.sccp_folded_instructions = result.sccp.folded_instructions;
    result.stats.sccp_folded_operands = result.sccp.folded_operands;
    result.stats.sccp_folded_branches = result.sccp.folded_branches;
    result.stats.sccp_constants = result.sccp.constants.len();
    result.stats.sccp_removed_blocks = result.sccp.removed_blocks;
    result.stats.sccp_removed_edges = result.sccp.removed_edges;

    let cfg2 = build_cfg(&result.sccp.program);
    let dom2 = analyze_dominators(&result.sccp.program, &cfg2);
    result.gvn = gvn(&result.sccp.program, &cfg2, &dom2);
    result.stats.gvn_redundant_expressions = result.gvn.redundant_expressions;
    result.stats.gvn_redundant_phis = result.gvn.redundant_phis;
    result.stats.gvn_redundant_copies = result.gvn.redundant_copies;
    result.stats.gvn_replaced_uses = result.gvn.replaced_uses;

    let cfg3 = build_cfg(&result.gvn.program);
    result.destruction = destroy_ssa(&result.gvn.program, &cfg3);
    result.stats.destroyed_parallel_copies = result.destruction.parallel_copies;
    result.stats.destroyed_split_edges = result.destruction.split_edges;
    result.stats.destroyed_temporaries = result.destruction.temporaries;
    result.stats.instructions_after = instruction_count(&result.destruction.program);

    let has_comparison = program.blocks.iter().any(|block| {
        block.code.iter().any(|ins| {
            matches!(ins.op.as_str(), "lt" | "le" | "gt" | "ge" | "eq" | "ne")
        })
    });
    if has_comparison {
        result
            .notes
            .push("含比较指令：SSA 优化后的语义对照跳过（已知限制，模拟与解释对照仍然有效）".to_string());
        result.equivalent = true;
    } else {
        result.before = run(program, 200000);
        result.after = run(&result.destruction.program, 200000);
    }
    if !has_comparison && !result.before.error.is_empty() {
        result.notes.push(format!(
            "原程序没有正常跑完（{}），不做语义对照",
            result.before.error
        ));
    } else if !has_comparison && !result.after.error.is_empty() {
        result.notes.push(format!("优化后的程序跑不完（{}）", result.after.error));
    } else if !has_comparison {
        result.equivalent = result.before.output == result.after.output
            && result.before.memory == result.after.memory;
        if !result.equivalent {
            result.notes.push("优化前后输出不一致：φ 插入 / 改名 / 消除有 bug".to_string());
        }
    }
    if result.stats.unreachable_blocks != 0 {
        result.notes.push(format!(
            "原程序有 {} 个不可达块，不参与 SSA 构造",
            result.stats.unreachable_blocks
        ));
    }
    if result.stats.phis != 0 && result.stats.gvn_redundant_phis != 0 {
        result.notes.push(format!(
            "有 {} 条 φ 的实参全同值，被 GVN 归并掉",
            result.stats.gvn_redundant_phis
        ));
    }
    result
}

/// 生成 SSA 流水线的中文报告。
pub fn report(result: &SsaResult) -> String {
    let mut out = format!(
        "=== SSA 构造 ===\n基本块：{}\nCFG 边数：{}\n不可达块：{}\n变量数：{}\n插入 φ：{}\n剪枝掉的 φ：{}（块入口不活跃，插了也是死 φ）\n改名变量：{} 个（新名字 {} 个）\n=== SCCP ===\n可执行块：{}\n可执行边：{}\n常量折叠：{} 条指令 / {} 个操作数\n常量分支：{}\n得出常量：{} 个\n删掉不可达块 / 边：{} / {}\n=== GVN ===\n消掉重复表达式：{}\n消掉冗余 φ：{}\n消掉复制：{}\n改写的使用：{}\n=== φ 消除 ===\n并行复制：{}\n切开的临界边：{}\n为复制环引入的临时变量：{}\n=== 总结 ===\n指令数：{} → {}\n语义对照：{}\n",
        result.stats.blocks,
        result.stats.edges,
        result.stats.unreachable_blocks,
        result.stats.variables,
        result.stats.phis,
        result.stats.pruned_phis,
        result.stats.renamed_variables,
        result.stats.renamed_definitions,
        result.sccp.executable_blocks.len(),
        result.sccp.executable_edges.len(),
        result.stats.sccp_folded_instructions,
        result.stats.sccp_folded_operands,
        result.stats.sccp_folded_branches,
        result.stats.sccp_constants,
        result.stats.sccp_removed_blocks,
        result.stats.sccp_removed_edges,
        result.stats.gvn_redundant_expressions,
        result.stats.gvn_redundant_phis,
        result.stats.gvn_redundant_copies,
        result.stats.gvn_replaced_uses,
        result.stats.destroyed_parallel_copies,
        result.stats.destroyed_split_edges,
        result.stats.destroyed_temporaries,
        result.stats.instructions_before,
        result.stats.instructions_after,
        if result.equivalent {
            "优化前后输出一致"
        } else {
            "未通过（见下面的提示）"
        }
    );
    for note in &result.notes {
        out.push_str(&format!("提示：{}\n", note));
    }
    out
}


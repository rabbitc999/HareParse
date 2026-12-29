//! 教学用数据流框架：格元素、四种分析、两种求解器与报告输出。
//!
//! 分析实例复用 [`crate::ir`] 的 TT3 指令与 CFG；格元素支持集合与映射两种
//! 形状，求解器完全不关心具体分析是什么。所有公开接口都返回 `Result`、
//! `Option` 或值，不使用 panic。

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::ir::{self, Instruction, Program};

/// 数据流方向。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// 前向分析：信息沿 CFG 边从入口向外传播。
    Forward,
    /// 后向分析：信息沿 CFG 边从出口向内传播。
    Backward,
}

/// 格元素：集合型（LIVE / RD / AE）或映射型（常量传播）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Element {
    /// 是否是映射型；`false` 表示集合型。
    pub is_map: bool,
    /// 集合型元素的成员。
    pub items: BTreeSet<String>,
    /// 映射型元素的键值；`⊤` / `⊥` 用字符串表示。
    pub values: BTreeMap<String, String>,
}

impl Element {
    /// 构造集合型格元素。
    pub fn of_set<I, S>(items: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            is_map: false,
            items: items.into_iter().map(Into::into).collect(),
            values: BTreeMap::new(),
        }
    }

    /// 构造映射型格元素。
    pub fn of_map(values: BTreeMap<String, String>) -> Self {
        Self {
            is_map: true,
            items: BTreeSet::new(),
            values,
        }
    }
}

/// 格式化格元素：`{a, b}` 或 `{x=1, y=⊥}`。
pub fn format_element(element: &Element) -> String {
    let mut parts = Vec::new();
    if element.is_map {
        for (key, value) in &element.values {
            parts.push(format!("{}={}", key, value));
        }
    } else {
        parts.extend(element.items.iter().cloned());
    }
    format!("{{{}}}", parts.join(", "))
}

/// 一个数据流分析 = 方向 + 单位元 + 边界 + 合并 + 传递函数。
pub trait Analysis {
    /// 分析名：`live` / `reach` / `avail` / `const`。
    fn name(&self) -> &str;
    /// 中文标题。
    fn title(&self) -> &str;
    /// 传播方向。
    fn direction(&self) -> Direction;
    /// 合并的单位元。
    fn identity(&self) -> Element;
    /// 边界初值。
    fn boundary(&self) -> Element;
    /// 合并两个格元素。
    fn merge(&self, a: &Element, b: &Element) -> Element;
    /// 判断两个格元素是否相等。
    fn equal(&self, a: &Element, b: &Element) -> bool {
        a == b
    }
    /// 格序 `a ⪯ b`：缺省用 `merge(a, b) == b`。
    fn less_equal(&self, a: &Element, b: &Element) -> bool {
        self.equal(&self.merge(a, b), b)
    }
    /// 一条指令的传递函数。
    fn transfer(
        &self,
        program: &Program,
        block: usize,
        index: usize,
        ins: &Instruction,
        state: &Element,
    ) -> Element;
}

/// 全部分析名，顺序固定。
pub fn analysis_names() -> Vec<String> {
    vec![
        "live".to_string(),
        "reach".to_string(),
        "avail".to_string(),
        "const".to_string(),
    ]
}

/// 按名字造分析；未知名字返回 `None`。
pub fn make_analysis(name: &str, program: &Program) -> Option<Box<dyn Analysis>> {
    match name {
        "live" => Some(Box::new(LiveAnalysis)),
        "reach" => Some(Box::new(ReachAnalysis)),
        "avail" => Some(Box::new(AvailAnalysis::new(program))),
        "const" => Some(Box::new(ConstAnalysis)),
        _ => None,
    }
}

/// 是否是整数字面量。
fn parse_constant(text: &str) -> Option<i64> {
    let rest = text.strip_prefix('-').or_else(|| text.strip_prefix('+')).unwrap_or(text);
    if rest.is_empty() || !rest.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    text.parse::<i64>().ok()
}

/// 内存操作数 `[x]` 里的名字；不是内存操作数时返回空串。
fn memory_name(operand: &str) -> String {
    if operand.len() >= 3 && operand.starts_with('[') && operand.ends_with(']') {
        operand[1..operand.len() - 1].trim().to_string()
    } else {
        String::new()
    }
}

/// 操作数是不是可改名的虚拟变量（常量、标号、`[内存]` 都不算）。
fn is_variable(operand: &str) -> bool {
    if operand.is_empty() || parse_constant(operand).is_some() {
        return false;
    }
    if !memory_name(operand).is_empty() {
        return false;
    }
    let mut chars = operand.chars();
    let first = match chars.next() {
        Some(c) => c,
        None => return false,
    };
    if !first.is_ascii_alphabetic() && first != '_' {
        return false;
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// 表达式里是否用到了某个变量（按标识符切词）。
fn expression_uses(expression: &str, name: &str) -> bool {
    let mut token = String::new();
    let mut chars: Vec<char> = expression.chars().collect();
    chars.push(' ');
    for c in chars {
        if c.is_ascii_alphanumeric() || c == '_' {
            token.push(c);
            continue;
        }
        if token == name {
            return true;
        }
        token.clear();
    }
    false
}

/// 一条指令产生的表达式；不产生表达式返回空串。
fn expression_of(ins: &Instruction) -> String {
    match ins.op.as_str() {
        "add" | "sub" | "mul" | "div" => {
            let mut left = ins.src1.clone();
            let mut right = ins.src2.clone();
            if (ins.op == "add" || ins.op == "mul") && right < left {
                std::mem::swap(&mut left, &mut right);
            }
            format!("{} {} {}", left, ins.op, right)
        }
        "load" => {
            let slot = memory_name(&ins.src1);
            if slot.is_empty() {
                String::new()
            } else {
                format!("[{}]", slot)
            }
        }
        _ => String::new(),
    }
}

/// 程序里出现过的表达式（可用表达式分析的“全集”）。
pub fn expressions(program: &Program) -> Vec<String> {
    let mut found = BTreeSet::new();
    for block in &program.blocks {
        for ins in &block.code {
            let expression = expression_of(ins);
            if !expression.is_empty() {
                found.insert(expression);
            }
        }
    }
    found.into_iter().collect()
}

/// 一条指令定义的变量。
pub fn defined_variables(ins: &Instruction) -> Vec<String> {
    match ins.op.as_str() {
        "mov" | "add" | "sub" | "mul" | "div" | "load" => {
            if is_variable(&ins.dst) {
                vec![ins.dst.clone()]
            } else {
                Vec::new()
            }
        }
        _ => Vec::new(),
    }
}

/// 一条指令使用的变量。
pub fn used_variables(ins: &Instruction) -> Vec<String> {
    let mut uses = Vec::new();
    let mut add = |operand: &str| {
        if is_variable(operand) {
            uses.push(operand.to_string());
        }
    };
    match ins.op.as_str() {
        "mov" => add(&ins.src1),
        "add" | "sub" | "mul" | "div" => {
            add(&ins.src1);
            add(&ins.src2);
        }
        "store" | "print" => add(&ins.src1),
        "jz" | "jnz" => add(&ins.src1),
        _ => {}
    }
    uses
}

/// 打印分块程序。
pub fn print(program: &Program) -> String {
    let mut shared = Program::default();
    shared.blocks = program.blocks.clone();
    ir::plain_text(&shared)
}

/// 解析三地址文本为分块程序（委托给共享 IR）。
pub fn parse(text: &str) -> Result<Program, Vec<String>> {
    ir::parse_program(text)
}

/// 指令在某块里的全局序号。
fn global_index(program: &Program, block: usize, index: usize) -> usize {
    let mut total = index;
    for previous in program.blocks.iter().take(block) {
        total += previous.code.len();
    }
    total
}

/// 到达定值 key：`变量@序号`。
fn definition_key(variable: &str, index: usize) -> String {
    format!("{}@{}", variable, index)
}

/// 从定值 key 里取变量名。
fn definition_variable(key: &str) -> String {
    match key.find('@') {
        Some(index) => key[..index].to_string(),
        None => key.to_string(),
    }
}

struct LiveAnalysis;

impl Analysis for LiveAnalysis {
    fn name(&self) -> &str {
        "live"
    }
    fn title(&self) -> &str {
        "活跃变量"
    }
    fn direction(&self) -> Direction {
        Direction::Backward
    }
    fn identity(&self) -> Element {
        Element::of_set(Vec::<String>::new())
    }
    fn boundary(&self) -> Element {
        self.identity()
    }
    fn merge(&self, a: &Element, b: &Element) -> Element {
        let mut result = a.clone();
        result.items.extend(b.items.iter().cloned());
        result
    }
    fn transfer(
        &self,
        _program: &Program,
        _block: usize,
        _index: usize,
        ins: &Instruction,
        state: &Element,
    ) -> Element {
        let mut result = state.clone();
        for def in defined_variables(ins) {
            result.items.remove(&def);
        }
        for use_name in used_variables(ins) {
            result.items.insert(use_name);
        }
        result
    }
}

struct ReachAnalysis;

impl Analysis for ReachAnalysis {
    fn name(&self) -> &str {
        "reach"
    }
    fn title(&self) -> &str {
        "到达定值"
    }
    fn direction(&self) -> Direction {
        Direction::Forward
    }
    fn identity(&self) -> Element {
        Element::of_set(Vec::<String>::new())
    }
    fn boundary(&self) -> Element {
        self.identity()
    }
    fn merge(&self, a: &Element, b: &Element) -> Element {
        let mut result = a.clone();
        result.items.extend(b.items.iter().cloned());
        result
    }
    fn transfer(
        &self,
        program: &Program,
        block: usize,
        index: usize,
        ins: &Instruction,
        state: &Element,
    ) -> Element {
        let mut result = state.clone();
        for def in defined_variables(ins) {
            result
                .items
                .retain(|item| definition_variable(item) != def);
            result.items.insert(definition_key(&def, global_index(program, block, index)));
        }
        result
    }
}

struct AvailAnalysis {
    universe: BTreeSet<String>,
}

impl AvailAnalysis {
    fn new(program: &Program) -> Self {
        Self {
            universe: expressions(program).into_iter().collect(),
        }
    }
}

impl Analysis for AvailAnalysis {
    fn name(&self) -> &str {
        "avail"
    }
    fn title(&self) -> &str {
        "可用表达式"
    }
    fn direction(&self) -> Direction {
        Direction::Forward
    }
    fn identity(&self) -> Element {
        Element::of_set(self.universe.iter().cloned())
    }
    fn boundary(&self) -> Element {
        Element::of_set(Vec::<String>::new())
    }
    fn merge(&self, a: &Element, b: &Element) -> Element {
        let items: BTreeSet<String> = a.items.intersection(&b.items).cloned().collect();
        Element::of_set(items)
    }
    fn transfer(
        &self,
        _program: &Program,
        _block: usize,
        _index: usize,
        ins: &Instruction,
        state: &Element,
    ) -> Element {
        let mut result = state.clone();
        let mut killed = BTreeSet::new();
        for def in defined_variables(ins) {
            for expression in &result.items {
                if expression_uses(expression, &def) {
                    killed.insert(expression.clone());
                }
            }
        }
        if ins.op == "store" {
            let slot = memory_name(&ins.src2);
            if !slot.is_empty() {
                let target = format!("[{}]", slot);
                for expression in &result.items {
                    if expression.contains(&target) {
                        killed.insert(expression.clone());
                    }
                }
            }
        }
        for expression in killed {
            result.items.remove(&expression);
        }
        let expression = expression_of(ins);
        if !expression.is_empty() {
            result.items.insert(expression);
        }
        result
    }
}

struct ConstAnalysis;

impl ConstAnalysis {
    fn value_of(element: &Element, key: &str) -> String {
        element
            .values
            .get(key)
            .cloned()
            .unwrap_or_else(|| "⊤".to_string())
    }

    fn set_value(element: &mut Element, key: &str, value: &str) {
        if !is_variable(key) {
            return;
        }
        if value == "⊤" {
            element.values.remove(key);
        } else {
            element.values.insert(key.to_string(), value.to_string());
        }
    }

    fn value_of_operand(element: &Element, operand: &str) -> String {
        if let Some(constant) = parse_constant(operand) {
            return constant.to_string();
        }
        if !memory_name(operand).is_empty() {
            return "⊥".to_string();
        }
        if !is_variable(operand) {
            return "⊤".to_string();
        }
        Self::value_of(element, operand)
    }

    fn merge_value(a: &str, b: &str) -> String {
        if a == "⊤" {
            return b.to_string();
        }
        if b == "⊤" {
            return a.to_string();
        }
        if a == b {
            a.to_string()
        } else {
            "⊥".to_string()
        }
    }

    fn fold(op: &str, a: &str, b: &str) -> String {
        if a == "⊥" || b == "⊥" {
            return "⊥".to_string();
        }
        if a == "⊤" || b == "⊤" {
            return "⊤".to_string();
        }
        let (left, right) = match (a.parse::<i64>(), b.parse::<i64>()) {
            (Ok(left), Ok(right)) => (left, right),
            _ => return "⊥".to_string(),
        };
        match op {
            "add" => (left.wrapping_add(right)).to_string(),
            "sub" => (left.wrapping_sub(right)).to_string(),
            "mul" => (left.wrapping_mul(right)).to_string(),
            "div" if right != 0 => (left / right).to_string(),
            _ => "⊥".to_string(),
        }
    }
}

impl Analysis for ConstAnalysis {
    fn name(&self) -> &str {
        "const"
    }
    fn title(&self) -> &str {
        "常量传播"
    }
    fn direction(&self) -> Direction {
        Direction::Forward
    }
    fn identity(&self) -> Element {
        Element::of_map(BTreeMap::new())
    }
    fn boundary(&self) -> Element {
        self.identity()
    }
    fn merge(&self, a: &Element, b: &Element) -> Element {
        let mut keys: BTreeSet<String> = BTreeSet::new();
        keys.extend(a.values.keys().cloned());
        keys.extend(b.values.keys().cloned());
        let mut values = BTreeMap::new();
        for key in keys {
            let merged = Self::merge_value(
                &Self::value_of(a, &key),
                &Self::value_of(b, &key),
            );
            if merged != "⊤" {
                values.insert(key, merged);
            }
        }
        Element::of_map(values)
    }
    fn transfer(
        &self,
        _program: &Program,
        _block: usize,
        _index: usize,
        ins: &Instruction,
        state: &Element,
    ) -> Element {
        let mut result = state.clone();
        match ins.op.as_str() {
            "mov" => Self::set_value(
                &mut result,
                &ins.dst,
                &Self::value_of_operand(state, &ins.src1),
            ),
            "add" | "sub" | "mul" | "div" => {
                let value = Self::fold(
                    &ins.op,
                    &Self::value_of_operand(state, &ins.src1),
                    &Self::value_of_operand(state, &ins.src2),
                );
                Self::set_value(&mut result, &ins.dst, &value);
            }
            "load" => Self::set_value(&mut result, &ins.dst, "⊥"),
            _ => {}
        }
        result
    }
}

/// 求解器选项。
#[derive(Clone, Debug)]
pub struct Options {
    /// 工作队列是否后进先出。
    pub lifo: bool,
    /// 是否把所有块都作为初始种子。
    pub seed_all: bool,
    /// 每次更新是否检查单调性。
    pub check_monotone: bool,
    /// 兜底轮数上限。
    pub max_rounds: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            lifo: false,
            seed_all: false,
            check_monotone: true,
            max_rounds: 10000,
        }
    }
}

/// 求解结果。
#[derive(Clone, Debug)]
pub struct Solution {
    /// 每块的 IN。
    pub input: Vec<Element>,
    /// 每块的 OUT。
    pub output: Vec<Element>,
    /// 是否收敛。
    pub converged: bool,
    /// 每次更新是否都沿格往上走。
    pub monotone: bool,
    /// 传递函数调用次数。
    pub transfer_applications: usize,
    /// 合并次数。
    pub merges: usize,
    /// 块被处理次数。
    pub block_visits: usize,
    /// 每块访问次数。
    pub visits_per_block: Vec<usize>,
    /// 求解器名：`worklist` / `naive`。
    pub solver: String,
    /// 分析名。
    pub analysis: String,
}

impl Solution {
    fn new(name: &str, solver: &str, size: usize, identity: Element) -> Self {
        Self {
            input: vec![identity.clone(); size],
            output: vec![identity; size],
            converged: true,
            monotone: true,
            transfer_applications: 0,
            merges: 0,
            block_visits: 0,
            visits_per_block: vec![0; size],
            solver: solver.to_string(),
            analysis: name.to_string(),
        }
    }
}

/// 在块内应用传递函数。
fn apply_block(
    program: &Program,
    analysis: &dyn Analysis,
    block: usize,
    start: &Element,
    direction: Direction,
    solution: &mut Solution,
) -> Element {
    let mut state = start.clone();
    let code = &program.blocks[block].code;
    if direction == Direction::Forward {
        for (index, ins) in code.iter().enumerate() {
            state = analysis.transfer(program, block, index, ins, &state);
            solution.transfer_applications += 1;
        }
    } else {
        for index in (0..code.len()).rev() {
            state = analysis.transfer(program, block, index, &code[index], &state);
            solution.transfer_applications += 1;
        }
    }
    state
}

/// 若格元素发生变化则更新，并在必要时标记非单调。
fn update_element(
    analysis: &dyn Analysis,
    options: &Options,
    next: Element,
    slot: &mut Element,
    monotone: &mut bool,
) -> bool {
    if analysis.equal(&next, slot) {
        return false;
    }
    if options.check_monotone && !analysis.less_equal(slot, &next) {
        *monotone = false;
    }
    *slot = next;
    true
}

/// 处理一个块，返回 IN/OUT 是否发生变化。
fn process_block(
    program: &Program,
    analysis: &dyn Analysis,
    options: &Options,
    direction: Direction,
    block: usize,
    solution: &mut Solution,
) -> bool {
    let forward = direction == Direction::Forward;
    solution.block_visits += 1;
    solution.visits_per_block[block] += 1;
    let mut changed = false;
    if forward {
        let new_in = if block == 0 {
            analysis.boundary()
        } else {
            let mut value = analysis.identity();
            for predecessor in &program.blocks[block].predecessors {
                value = analysis.merge(&value, &solution.output[*predecessor]);
                solution.merges += 1;
            }
            value
        };
        changed |= update_element(
            analysis,
            options,
            new_in,
            &mut solution.input[block],
            &mut solution.monotone,
        );
        let start = solution.input[block].clone();
        let out = apply_block(program, analysis, block, &start, direction, solution);
        changed |= update_element(
            analysis,
            options,
            out,
            &mut solution.output[block],
            &mut solution.monotone,
        );
    } else {
        let new_out = if program.blocks[block].successors.is_empty() {
            analysis.boundary()
        } else {
            let mut value = analysis.identity();
            for successor in &program.blocks[block].successors {
                value = analysis.merge(&value, &solution.input[*successor]);
                solution.merges += 1;
            }
            value
        };
        changed |= update_element(
            analysis,
            options,
            new_out,
            &mut solution.output[block],
            &mut solution.monotone,
        );
        let start = solution.output[block].clone();
        let input = apply_block(program, analysis, block, &start, direction, solution);
        changed |= update_element(
            analysis,
            options,
            input,
            &mut solution.input[block],
            &mut solution.monotone,
        );
    }
    changed
}

/// 工作队列求解器。
pub fn solve_worklist(
    program: &Program,
    analysis: &dyn Analysis,
    options: &Options,
) -> Solution {
    let mut solution = Solution::new(
        analysis.name(),
        "worklist",
        program.blocks.len(),
        analysis.identity(),
    );
    let n = program.blocks.len();
    if n == 0 {
        return solution;
    }
    let mut queued = vec![false; n];
    let mut visited = vec![false; n];
    let mut queue: VecDeque<usize> = VecDeque::new();
    let push = |block: usize, queue: &mut VecDeque<usize>, queued: &mut Vec<bool>| {
        if queued[block] {
            return;
        }
        queued[block] = true;
        queue.push_back(block);
    };
    if options.seed_all {
        for block in 0..n {
            push(block, &mut queue, &mut queued);
        }
    } else if analysis.direction() == Direction::Forward {
        for (block, body) in program.blocks.iter().enumerate() {
            if body.predecessors.is_empty() {
                push(block, &mut queue, &mut queued);
            }
        }
    } else {
        for (block, body) in program.blocks.iter().enumerate() {
            if body.successors.is_empty() {
                push(block, &mut queue, &mut queued);
            }
        }
    }
    while let Some(block) = if options.lifo { queue.pop_back() } else { queue.pop_front() } {
        queued[block] = false;
        if solution.block_visits >= options.max_rounds {
            solution.converged = false;
            break;
        }
        let changed = process_block(
            program,
            analysis,
            options,
            analysis.direction(),
            block,
            &mut solution,
        );
        let first_visit = !visited[block];
        visited[block] = true;
        if !changed && (options.seed_all || !first_visit) {
            continue;
        }
        let neighbours = if analysis.direction() == Direction::Forward {
            program.blocks[block].successors.clone()
        } else {
            program.blocks[block].predecessors.clone()
        };
        for neighbour in neighbours {
            push(neighbour, &mut queue, &mut queued);
        }
    }
    solution
}

/// 朴素轮询求解器：每轮顺序处理所有块。
pub fn solve_naive(
    program: &Program,
    analysis: &dyn Analysis,
    options: &Options,
) -> Solution {
    let mut solution = Solution::new(
        analysis.name(),
        "naive",
        program.blocks.len(),
        analysis.identity(),
    );
    let n = program.blocks.len();
    if n == 0 {
        return solution;
    }
    for _ in 0..options.max_rounds {
        let mut changed = false;
        for block in 0..n {
            if process_block(
                program,
                analysis,
                options,
                analysis.direction(),
                block,
                &mut solution,
            ) {
                changed = true;
            }
        }
        if !changed {
            return solution;
        }
    }
    solution.converged = false;
    solution
}

/// 两种求解器的结果是否逐块一致。
pub fn same_solution(a: &Solution, b: &Solution, program: &Program) -> bool {
    if a.input.len() != b.input.len() || a.output.len() != b.output.len() {
        return false;
    }
    for index in 0..program.blocks.len() {
        if a.input[index] != b.input[index] || a.output[index] != b.output[index] {
            return false;
        }
    }
    true
}

/// 生成两种求解器的指标对照报告。
pub fn report(
    program: &Program,
    analysis: &dyn Analysis,
    worklist: &Solution,
    naive: &Solution,
) -> String {
    let line = |who: &str, solution: &Solution| {
        format!(
            "{}：块访问 {}，传递函数 {} 次，合并 {} 次，单调 {}，收敛 {}\n",
            who,
            solution.block_visits,
            solution.transfer_applications,
            solution.merges,
            if solution.monotone { "✓" } else { "✗（格写错了？）" },
            if solution.converged { "✓" } else { "✗（超过轮数上限）" }
        )
    };
    let mut out = format!(
        "分析：{}（{}）\n方向：{}\n基本块：{}\n",
        analysis.title(),
        analysis.name(),
        if analysis.direction() == Direction::Forward {
            "前向"
        } else {
            "后向"
        },
        program.blocks.len()
    );
    out.push_str(&line("工作队列", worklist));
    out.push_str(&line("朴素轮询", naive));
    out.push_str(&format!(
        "两种求解器结果一致：{}\n",
        if same_solution(worklist, naive, program) {
            "是"
        } else {
            "否"
        }
    ));
    if worklist.block_visits != 0 && naive.block_visits != 0 {
        out.push_str(&format!(
            "块访问次数之比（工作队列 / 朴素）：{} / {}\n",
            worklist.block_visits, naive.block_visits
        ));
    }
    out
}

/// 每块 IN / OUT 明细表。
pub fn dump_sets(program: &Program, analysis: &dyn Analysis, solution: &Solution) -> String {
    let mut out = format!("分析：{}（{}）\n", analysis.title(), analysis.name());
    for (index, block) in program.blocks.iter().enumerate() {
        let label = if block.label.is_empty() {
            format!("B{}", index)
        } else {
            block.label.clone()
        };
        out.push_str(&format!(
            "块 {} {}（{} 条指令）\n  IN  = {}\n  OUT = {}\n",
            index,
            label,
            block.code.len(),
            format_element(&solution.input[index]),
            format_element(&solution.output[index])
        ));
    }
    out
}

/// CFG + IN / OUT 的 Mermaid 源码。
pub fn mermaid(program: &Program, analysis: &dyn Analysis, solution: &Solution) -> String {
    let body = |element: &Element| {
        let text = format_element(element);
        let inner = if text.len() >= 2 {
            text[1..text.len() - 1].to_string()
        } else {
            String::new()
        };
        if inner.is_empty() {
            "∅".to_string()
        } else {
            inner
        }
    };
    let mut out = "flowchart TD\n".to_string();
    for (index, block) in program.blocks.iter().enumerate() {
        let label = if block.label.is_empty() {
            format!("B{}", index)
        } else {
            block.label.clone()
        };
        out.push_str(&format!(
            "    b{}[\"{}<br/>IN: {}<br/>OUT: {}\"]\n",
            index,
            label,
            body(&solution.input[index]),
            body(&solution.output[index])
        ));
    }
    for (index, block) in program.blocks.iter().enumerate() {
        for successor in &block.successors {
            out.push_str(&format!("    b{} --> b{}\n", index, successor));
        }
    }
    out.push_str(&format!(
        "    %% {}（{}）{}\n",
        analysis.title(),
        analysis.name(),
        if analysis.direction() == Direction::Forward {
            "：前向"
        } else {
            "：后向"
        }
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIAMOND: &str = "
label entry
  mov a, 1
  mov b, 2
  add c, a, b
  jz c, L1
  mov d, a
  jmp L2
label L1
  mov d, b
label L2
  print d
  halt
";

    const LOOP: &str = "
label entry
  mov i, 0
  mov s, 0
label L1
  add s, s, i
  add i, i, 1
  mov k, i
  sub k, k, 3
  jnz k, L1
label L2
  print s
  halt
";

    fn parse_or_die(text: &str) -> Program {
        match parse(text) {
            Ok(program) => program,
            Err(errors) => {
                for error in errors {
                    eprintln!("解析错误: {}", error);
                }
                Program::default()
            }
        }
    }

    #[test]
    fn test_parse_and_expressions() {
        let program = parse_or_die(DIAMOND);
        assert_eq!(program.blocks.len(), 4);
        assert_eq!(program.blocks[0].successors.len(), 2);
        assert_eq!(program.blocks[3].predecessors.len(), 2);
        let again = parse_or_die(&print(&program));
        assert_eq!(again.blocks.len(), program.blocks.len());
        assert_eq!(expressions(&program).len(), 1);
    }

    #[test]
    fn test_lattice_laws() {
        let program = parse_or_die(DIAMOND);
        for name in analysis_names() {
            let analysis = make_analysis(&name, &program).expect("analysis exists");
            let solution = solve_worklist(&program, analysis.as_ref(), &Options::default());
            for element in &solution.output {
                assert!(analysis.equal(&analysis.merge(&analysis.identity(), element), element));
                assert!(analysis.equal(&analysis.merge(element, &analysis.identity()), element));
                assert!(analysis.equal(&analysis.merge(element, element), element));
                assert!(analysis.less_equal(element, element));
            }
        }
    }

    #[test]
    fn test_live_reach_avail_const() {
        let program = parse_or_die(DIAMOND);
        let analysis = make_analysis("live", &program).expect("live exists");
        let solution = solve_worklist(&program, analysis.as_ref(), &Options::default());
        assert_eq!(analysis.direction(), Direction::Backward);
        assert_eq!(format_element(&solution.input[0]), "{}");
        assert_eq!(format_element(&solution.output[0]), "{a, b}");
        assert_eq!(format_element(&solution.input[1]), "{a}");
        assert_eq!(format_element(&solution.output[1]), "{d}");
        assert_eq!(format_element(&solution.input[3]), "{d}");

        let analysis = make_analysis("reach", &program).expect("reach exists");
        let solution = solve_worklist(&program, analysis.as_ref(), &Options::default());
        assert_eq!(
            format_element(&solution.input[3]),
            "{a@0, b@1, c@2, d@4, d@6}"
        );

        let analysis = make_analysis("avail", &program).expect("avail exists");
        let solution = solve_worklist(&program, analysis.as_ref(), &Options::default());
        assert_eq!(format_element(&solution.output[1]), "{a add b}");
        assert_eq!(format_element(&solution.input[3]), "{a add b}");

        let analysis = make_analysis("const", &program).expect("const exists");
        let solution = solve_worklist(&program, analysis.as_ref(), &Options::default());
        assert_eq!(format_element(&solution.output[0]), "{a=1, b=2, c=3}");
        assert_eq!(format_element(&solution.input[3]), "{a=1, b=2, c=3, d=⊥}");
    }

    #[test]
    fn test_solvers_agree() {
        for text in [DIAMOND, LOOP] {
            let program = parse_or_die(text);
            for name in analysis_names() {
                let analysis = make_analysis(&name, &program).expect("analysis exists");
                let options = Options::default();
                let worklist = solve_worklist(&program, analysis.as_ref(), &options);
                let naive = solve_naive(&program, analysis.as_ref(), &options);
                assert!(worklist.converged);
                assert!(naive.converged);
                assert!(worklist.monotone);
                assert!(naive.monotone);
                assert!(same_solution(&worklist, &naive, &program));
                assert!(worklist.transfer_applications <= naive.transfer_applications);
            }
        }
    }
}

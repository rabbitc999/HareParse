//! 全库统一的带位数三地址指令（TT3）与四元式降级。
//!
//! 这里定义 `dataflow` / `ssa` / `regalloc` 共用的指令、基本块与 CFG，
//! 并提供文本解析、打印、四元式到 TT3 的降级。所有公开函数都返回
//! `Result` 或布尔值，不依赖 panic。

use std::collections::{BTreeMap, BTreeSet};

use quad_transfer::{op_base as quad_op_base, op_type as quad_op_type, Program as QuadProgram};

/// 一条 TT3 指令：`op:类型 dst, src1, src2`，phi 的实参单独存放。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Instruction {
    /// 操作名：`mov` / `add` / `ld` / `st` / `jmp` / `jz` / `jnz` / `print` / `halt` / `phi`。
    pub op: String,
    /// 类型后缀；空串按 `i16` 处理。
    pub ty: String,
    /// 结果操作数。
    pub dst: String,
    /// 第一源操作数。
    pub src1: String,
    /// 第二源操作数。
    pub src2: String,
    /// phi 指令按前驱顺序排列的实参。
    pub phi_args: Vec<String>,
    /// 源文本行号（从 1 开始）。
    pub line: usize,
}

impl Instruction {
    /// 创建一条空指令。
    pub fn new() -> Self {
        Self {
            op: String::new(),
            ty: String::new(),
            dst: String::new(),
            src1: String::new(),
            src2: String::new(),
            phi_args: Vec::new(),
            line: 0,
        }
    }

    /// 是否是 phi 指令。
    pub fn is_phi(&self) -> bool {
        self.op == "phi"
    }

    /// 是否是复制指令。
    pub fn is_move(&self) -> bool {
        self.op == "mov"
    }

    /// 是否是复制指令（与 `is_move` 同义）。
    pub fn is_copy(&self) -> bool {
        self.is_move()
    }

    /// 是否是条件跳转。
    pub fn is_branch(&self) -> bool {
        self.op == "jz" || self.op == "jnz"
    }

    /// 是否是任意跳转（含无条件跳转）。
    pub fn is_any_jump(&self) -> bool {
        self.is_branch() || self.op == "jmp"
    }

    /// 是否是基本块终结指令。
    pub fn is_terminator(&self) -> bool {
        self.op == "jmp" || self.is_branch() || self.op == "halt" || self.op == "ret"
    }

    /// 是否是调用指令。
    pub fn is_call(&self) -> bool {
        self.op == "call"
    }

    /// 取内存操作数 `[x:u16]` 里的位数；不是内存操作数时返回空串。
    pub fn memory_type(operand: &str) -> String {
        if operand.len() < 2 || !operand.starts_with('[') || !operand.ends_with(']') {
            return String::new();
        }
        let inner = &operand[1..operand.len() - 1];
        match inner.find(':') {
            Some(index) => inner[index + 1..].to_string(),
            None => String::new(),
        }
    }
}

impl Default for Instruction {
    fn default() -> Self {
        Self::new()
    }
}

/// 扁平的 TT3 程序：声明表 + 指令序列。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TypedProgram {
    /// `(名字, 类型)` 声明表。
    pub declarations: Vec<(String, String)>,
    /// 指令序列。
    pub instructions: Vec<Instruction>,
}

/// 一个基本块：标号、指令、前后继。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Block {
    /// 块标号，入口块也可能为空。
    pub label: String,
    /// 块内指令。
    pub code: Vec<Instruction>,
    /// 后继块下标。
    pub successors: Vec<usize>,
    /// 前驱块下标。
    pub predecessors: Vec<usize>,
}

/// 分块后的 TT3 程序。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Program {
    /// `(名字, 类型)` 声明表。
    pub declarations: Vec<(String, String)>,
    /// 基本块序列；下标即块号，0 是入口。
    pub blocks: Vec<Block>,
}

impl Program {
    /// 统计程序里的指令条数（不含块标号）。
    pub fn instruction_count(&self) -> usize {
        self.blocks.iter().map(|block| block.code.len()).sum()
    }
}

/// 四元式降级结果。
#[derive(Clone, Debug, Default)]
pub struct Lowering {
    /// 降级后的 TT3 程序。
    pub program: TypedProgram,
    /// 带类型的文本形式。
    pub text: String,
    /// 去掉类型后缀的名字视图。
    pub plain: String,
    /// 成功翻译的四元式条数。
    pub mapped: usize,
    /// 翻译不了的条数。
    pub skipped: usize,
    /// 翻译不了的操作名及次数。
    pub skipped_ops: BTreeMap<String, usize>,
}

/// 去掉首尾空白。
fn trim(text: &str) -> &str {
    text.trim_matches(|c: char| c == ' ' || c == '\t' || c == '\r' || c == '\n')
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

/// 是否是整数字面量（可带正负号）。
fn is_integer_literal(text: &str) -> bool {
    let rest = text.strip_prefix('-').or_else(|| text.strip_prefix('+')).unwrap_or(text);
    !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit())
}

/// 操作数是否合法（空、变量名、整数、内存操作数）。
fn clean_operand(operand: &str) -> bool {
    if operand.is_empty() || operand == "_" {
        return true;
    }
    if is_name(operand) || is_integer_literal(operand) {
        return true;
    }
    operand.starts_with('[') && operand.ends_with(']')
}

/// 去掉内存操作数里的位数：`[x:u16]` → `[x]`。
fn plain_operand(operand: &str) -> String {
    if operand.len() < 2 || !operand.starts_with('[') || !operand.ends_with(']') {
        return operand.to_string();
    }
    let inner = &operand[1..operand.len() - 1];
    match inner.find(':') {
        Some(index) => format!("[{}]", &inner[..index]),
        None => operand.to_string(),
    }
}

/// 按逗号切分操作数并逐项去空白。
fn split_operands(text: &str) -> Vec<String> {
    text.split(',')
        .map(trim)
        .filter(|item| !item.is_empty())
        .map(str::to_string)
        .collect()
}

/// 一条指令的有效类型：显式写着就用它，否则 `i16`。
pub fn effective_type(ins: &Instruction) -> String {
    if ins.ty.is_empty() {
        "i16".to_string()
    } else {
        ins.ty.clone()
    }
}

/// 打印扁平 TT3 程序。
pub fn print(program: &TypedProgram) -> String {
    let mut out = String::new();
    for (name, ty) in &program.declarations {
        out.push_str(&format!("decl {}, {}\n", name, ty));
    }
    for ins in &program.instructions {
        if ins.op == "label" {
            out.push_str(&format!("label {}\n", ins.dst));
            continue;
        }
        out.push_str(&format!("  {}:{}", ins.op, effective_type(ins)));
        let operands: Vec<String> = if ins.is_phi() {
            let mut list = vec![ins.dst.clone()];
            list.extend(ins.phi_args.iter().cloned());
            list
        } else if ins.op == "st" {
            vec![ins.src1.clone(), ins.src2.clone()]
        } else if ins.op == "halt" || ins.op == "ret" {
            Vec::new()
        } else if ins.is_branch() {
            vec![ins.src1.clone(), ins.src2.clone()]
        } else if ins.op == "jmp" || ins.op == "call" {
            vec![ins.src1.clone()]
        } else {
            let mut list = Vec::new();
            if !ins.dst.is_empty() {
                list.push(ins.dst.clone());
            }
            if !ins.src1.is_empty() {
                list.push(ins.src1.clone());
            }
            if !ins.src2.is_empty() {
                list.push(ins.src2.clone());
            }
            list
        };
        for (index, operand) in operands.iter().enumerate() {
            if index == 0 {
                out.push(' ');
            } else {
                out.push_str(", ");
            }
            out.push_str(operand);
        }
        out.push('\n');
    }
    out
}

/// 名字视图：丢掉 `:类型`，得到分析与输出用的三地址文本。
pub fn to_plain_text(program: &TypedProgram) -> String {
    let mut out = String::new();
    for ins in &program.instructions {
        if ins.op == "label" {
            out.push_str(&format!("label {}\n", ins.dst));
            continue;
        }
        let op = match ins.op.as_str() {
            "ld" => "load",
            "st" => "store",
            other => other,
        };
        out.push_str(&format!("  {}", op));
        let operands: Vec<String> = if ins.is_phi() {
            let mut list = vec![ins.dst.clone()];
            list.extend(ins.phi_args.iter().map(|arg| plain_operand(arg)));
            list
        } else if ins.op == "st" {
            vec![plain_operand(&ins.src1), plain_operand(&ins.src2)]
        } else if ins.op == "halt" || ins.op == "ret" {
            Vec::new()
        } else if ins.is_branch() {
            vec![plain_operand(&ins.src1), ins.src2.clone()]
        } else if ins.op == "jmp" || ins.op == "call" {
            vec![ins.src1.clone()]
        } else {
            let mut list = Vec::new();
            if !ins.dst.is_empty() {
                list.push(plain_operand(&ins.dst));
            }
            if !ins.src1.is_empty() {
                list.push(plain_operand(&ins.src1));
            }
            if !ins.src2.is_empty() {
                list.push(plain_operand(&ins.src2));
            }
            list
        };
        for (index, operand) in operands.iter().enumerate() {
            if index == 0 {
                out.push(' ');
            } else {
                out.push_str(", ");
            }
            out.push_str(operand);
        }
        out.push('\n');
    }
    out
}

/// 分块程序的名字视图。
pub fn plain_text(program: &Program) -> String {
    let mut flat = TypedProgram::default();
    flat.declarations = program.declarations.clone();
    for block in &program.blocks {
        if !block.label.is_empty() {
            let mut label = Instruction::new();
            label.op = "label".to_string();
            label.dst = block.label.clone();
            flat.instructions.push(label);
        }
        flat.instructions.extend(block.code.iter().cloned());
    }
    to_plain_text(&flat)
}

/// 按块尾指令连接 CFG。
pub fn connect_cfg(program: &mut Program) {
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
            } else if last.op == "halt" || last.op == "ret" {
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

/// 解析扁平 TT3 文本。
pub fn parse(text: &str) -> Result<TypedProgram, Vec<String>> {
    let mut out = TypedProgram::default();
    let mut errors = Vec::new();
    for (line_index, raw) in text.lines().enumerate() {
        let line = line_index + 1;
        let mut body = raw.to_string();
        for marker in [";", "#", "//"] {
            if let Some(pos) = body.find(marker) {
                body.truncate(pos);
            }
        }
        let body = trim(&body);
        if body.is_empty() {
            continue;
        }
        let space = body.find(|c: char| c == ' ' || c == '\t');
        let head = match space {
            Some(index) => &body[..index],
            None => body,
        };
        let rest = match space {
            Some(index) => trim(&body[index + 1..]),
            None => "",
        };
        if head == "decl" {
            let parts = split_operands(rest);
            if parts.len() != 2 {
                errors.push(format!("第 {} 行：decl 需要 名字, 类型", line));
                continue;
            }
            out.declarations.push((parts[0].clone(), parts[1].clone()));
            continue;
        }
        if head == "label" {
            let mut ins = Instruction::new();
            ins.op = "label".to_string();
            ins.dst = rest.to_string();
            ins.line = line;
            out.instructions.push(ins);
            continue;
        }
        let mut ins = Instruction::new();
        if let Some(colon) = head.find(':') {
            ins.op = head[..colon].to_string();
            ins.ty = head[colon + 1..].to_string();
        } else {
            ins.op = head.to_string();
        }
        ins.line = line;
        let operands = split_operands(rest);
        let error = match ins.op.as_str() {
            "halt" | "ret" => {
                if ins.op == "ret" && operands.len() > 1 {
                    Some(format!("第 {} 行：ret 最多一个操作数", line))
                } else {
                    if !operands.is_empty() {
                        ins.src1 = operands[0].clone();
                    }
                    None
                }
            }
            "jmp" | "call" => {
                if operands.len() != 1 {
                    Some(format!("第 {} 行：{} 需要一个操作数", line, ins.op))
                } else {
                    ins.src1 = operands[0].clone();
                    None
                }
            }
            "st" | "store" => {
                if operands.len() != 2 {
                    Some(format!("第 {} 行：{} 需要两个操作数", line, ins.op))
                } else if ins.op == "st" {
                    ins.src1 = operands[0].clone();
                    ins.src2 = operands[1].clone();
                    None
                } else {
                    ins.src1 = operands[1].clone();
                    ins.src2 = operands[0].clone();
                    None
                }
            }
            "print" | "mov" | "ld" | "load" => {
                let needed = if ins.op == "print" { 1 } else { 2 };
                if operands.len() != needed {
                    Some(format!("第 {} 行：{} 需要 {} 个操作数", line, ins.op, needed))
                } else if ins.op == "print" {
                    ins.src1 = operands[0].clone();
                    None
                } else {
                    ins.dst = operands[0].clone();
                    ins.src1 = operands[1].clone();
                    None
                }
            }
            "jz" | "jnz" => {
                if operands.len() != 2 {
                    Some(format!("第 {} 行：条件跳转需要两个操作数", line))
                } else {
                    ins.src1 = operands[0].clone();
                    ins.src2 = operands[1].clone();
                    None
                }
            }
            "phi" => {
                if operands.len() < 2 {
                    Some(format!("第 {} 行：phi 至少要两个操作数", line))
                } else {
                    ins.dst = operands[0].clone();
                    ins.phi_args = operands[1..].to_vec();
                    None
                }
            }
            "add" | "sub" | "mul" | "div" | "lt" | "le" | "gt" | "ge" | "eq" | "ne" => {
                if operands.len() != 3 {
                    Some(format!("第 {} 行：该运算需要三个操作数", line))
                } else {
                    ins.dst = operands[0].clone();
                    ins.src1 = operands[1].clone();
                    ins.src2 = operands[2].clone();
                    None
                }
            }
            other => Some(format!("第 {} 行：不认识的指令 {}", line, other)),
        };
        if let Some(message) = error {
            errors.push(message);
            continue;
        }
        out.instructions.push(ins);
    }
    if out.instructions.is_empty() {
        errors.push("程序是空的".to_string());
    }
    if errors.is_empty() {
        Ok(out)
    } else {
        Err(errors)
    }
}

/// 解析并连接 CFG。
pub fn parse_program(text: &str) -> Result<Program, Vec<String>> {
    let flat = parse(text)?;
    let mut out = Program {
        declarations: flat.declarations,
        blocks: Vec::new(),
    };
    let mut current = Block::default();
    let flush = |blocks: &mut Vec<Block>, current: &mut Block| {
        if !current.label.is_empty() || !current.code.is_empty() {
            blocks.push(std::mem::take(current));
        }
    };
    for ins in flat.instructions {
        if ins.op == "label" {
            flush(&mut out.blocks, &mut current);
            current.label = ins.dst.clone();
            continue;
        }
        if let Some(last) = current.code.last() {
            if last.is_terminator() {
                flush(&mut out.blocks, &mut current);
            }
        }
        current.code.push(ins);
    }
    flush(&mut out.blocks, &mut current);
    if out.blocks.is_empty() {
        return Err(vec!["程序是空的".to_string()]);
    }
    connect_cfg(&mut out);
    for block in &mut out.blocks {
        for ins in &mut block.code {
            if ins.is_phi() {
                ins.phi_args.resize(block.predecessors.len(), "undef".to_string());
            }
        }
    }
    Ok(out)
}

/// 统计三地址文本里的指令条数（跳过 `label` 行与空行）。
pub fn count_instructions(text: &str) -> usize {
    text.lines()
        .filter(|line| {
            let first = line.find(|c: char| c != ' ' && c != '\t');
            match first {
                Some(index) => !line[index..].starts_with("label"),
                None => false,
            }
        })
        .count()
}

/// 去掉 `print` 行。
pub fn strip_print(text: &str) -> String {
    let mut out = String::new();
    for line in text.lines() {
        let first = line.find(|c: char| c != ' ' && c != '\t');
        if let Some(index) = first {
            if line[index..].starts_with("print") {
                continue;
            }
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// 类型 → 指令条数（空类型按 `i16` 计）。
pub fn width_histogram(program: &TypedProgram) -> BTreeMap<String, usize> {
    let mut histogram = BTreeMap::new();
    for ins in &program.instructions {
        if ins.op == "label" || ins.op == "halt" || ins.op == "jmp" {
            continue;
        }
        *histogram.entry(effective_type(ins)).or_insert(0) += 1;
    }
    histogram
}

/// 把四元式降级成 TT3，保留类型并统计跳过的指令。
pub fn lower_quads(program: &QuadProgram) -> Lowering {
    let mut lowering = Lowering::default();
    let mut declared: BTreeMap<String, String> = BTreeMap::new();
    for quad in program {
        if quad_op_base(&quad.op) == "decl" && is_name(&quad.result) {
            declared.insert(quad.result.clone(), quad.a.clone());
        }
    }
    let type_of = |explicit: &str, result: &str, first: &str| -> String {
        if !explicit.is_empty() {
            return explicit.to_string();
        }
        if let Some(ty) = declared.get(result) {
            return ty.clone();
        }
        if let Some(ty) = declared.get(first) {
            return ty.clone();
        }
        "i16".to_string()
    };
    let mut skip = |op: &str| {
        lowering.skipped += 1;
        *lowering.skipped_ops.entry(op.to_string()).or_insert(0) += 1;
    };
    for quad in program {
        let op = quad_op_base(&quad.op);
        if op == "decl" {
            if is_name(&quad.result) {
                lowering
                    .program
                    .declarations
                    .push((quad.result.clone(), quad.a.clone()));
                lowering.mapped += 1;
            } else {
                skip(&quad.op);
            }
            continue;
        }
        if !quad.extra.is_empty() && quad.extra != "_" {
            skip(&quad.op);
            continue;
        }
        let explicit = quad_op_type(&quad.op);
        let mut ins = Instruction::new();
        match op {
            "label" => {
                if !is_name(&quad.result) {
                    skip(&quad.op);
                    continue;
                }
                ins.op = "label".to_string();
                ins.dst = quad.result.clone();
            }
            ":=" => {
                ins.op = "mov".to_string();
                ins.ty = type_of(explicit, &quad.result, &quad.a);
                ins.dst = quad.result.clone();
                ins.src1 = quad.a.clone();
            }
            "+" | "-" | "*" | "/" => {
                ins.op = match op {
                    "+" => "add",
                    "-" => "sub",
                    "*" => "mul",
                    _ => "div",
                }
                .to_string();
                ins.ty = type_of(explicit, &quad.result, &quad.a);
                ins.dst = quad.result.clone();
                ins.src1 = quad.a.clone();
                ins.src2 = quad.b.clone();
            }
            "<" | "<=" | ">" | ">=" | "==" | "!=" => {
                ins.op = match op {
                    "<" => "lt",
                    "<=" => "le",
                    ">" => "gt",
                    ">=" => "ge",
                    "==" => "eq",
                    _ => "ne",
                }
                .to_string();
                ins.ty = type_of(explicit, &quad.a, &quad.a);
                ins.dst = quad.result.clone();
                ins.src1 = quad.a.clone();
                ins.src2 = quad.b.clone();
            }
            "j" => {
                if !is_name(&quad.result) {
                    skip(&quad.op);
                    continue;
                }
                ins.op = "jmp".to_string();
                ins.src1 = quad.result.clone();
            }
            "jz" | "jnz" => {
                if !is_name(&quad.result) {
                    skip(&quad.op);
                    continue;
                }
                ins.op = op.to_string();
                ins.ty = type_of(explicit, &quad.a, &quad.a);
                ins.src1 = quad.a.clone();
                ins.src2 = quad.result.clone();
            }
            "write" => {
                ins.op = "print".to_string();
                ins.ty = type_of(explicit, &quad.a, &quad.a);
                ins.src1 = quad.a.clone();
            }
            "halt" => {
                ins.op = "halt".to_string();
            }
            "ld" | "load" => {
                ins.op = "ld".to_string();
                ins.ty = type_of(explicit, &quad.result, &quad.a);
                ins.dst = quad.result.clone();
                ins.src1 = quad.a.clone();
            }
            "st" | "store" => {
                ins.op = "st".to_string();
                ins.ty = type_of(explicit, "", &quad.b);
                ins.src1 = quad.a.clone();
                ins.src2 = quad.b.clone();
            }
            _ => {
                skip(&quad.op);
                continue;
            }
        }
        if !clean_operand(&ins.dst) || !clean_operand(&ins.src1) || !clean_operand(&ins.src2) {
            skip(&quad.op);
            continue;
        }
        lowering.program.instructions.push(ins);
        lowering.mapped += 1;
    }
    lowering.text = print(&lowering.program);
    lowering.plain = to_plain_text(&lowering.program);
    lowering
}

/// 把带类型的四元式程序转换成统一 CFG 程序。
pub fn lower_to_program(quads: &QuadProgram) -> Result<Program, Vec<String>> {
    let lowering = lower_quads(quads);
    let text = to_plain_text(&lowering.program);
    parse_program(&text)
}

/// 取一个表达式指令的标准文本（供可用表达式分析使用）。
pub fn expression_of(ins: &Instruction) -> Option<String> {
    match ins.op.as_str() {
        "add" | "sub" | "mul" | "div" => Some(format!(
            "{} {} {}",
            plain_operand(&ins.src1),
            ins.op,
            plain_operand(&ins.src2)
        )),
        _ => None,
    }
}

/// 稳定排序的集合，避免哈希顺序影响输出。
pub fn sorted_set(items: &BTreeSet<String>) -> Vec<String> {
    items.iter().cloned().collect()
}

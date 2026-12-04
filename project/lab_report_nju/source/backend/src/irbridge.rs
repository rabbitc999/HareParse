//! 三元式 ↔ 四元式互转，以及导出到 `quad_transfer` 的四元式文本。
//!
//! 文本格式与仓库里的 PL/0 fixture 一致：`i: (op, a, b)` 与
//! `i: (op, a, b, result)`。所有公开接口都返回 `Result`，不使用 panic。

use std::collections::{BTreeMap, BTreeSet};

/// 三元式：`(op, a, b)`，结果用 `(k)` 引用下一条位置。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Triple {
    /// 操作名。
    pub op: String,
    /// 第一操作数。
    pub a: String,
    /// 第二操作数。
    pub b: String,
}

/// 四元式：`(op, a, b, result)`。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Quad {
    /// 操作名。
    pub op: String,
    /// 第一操作数。
    pub a: String,
    /// 第二操作数。
    pub b: String,
    /// 结果名。
    pub result: String,
}

/// 三元式序列。
pub type Triples = Vec<Triple>;
/// 四元式序列。
pub type Quads = Vec<Quad>;

/// 是否是整数字面量。
fn is_integer(text: &str) -> bool {
    let rest = text.strip_prefix('-').or_else(|| text.strip_prefix('+')).unwrap_or(text);
    !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit())
}

/// 是否是可改名标识符。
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

/// 是否是临时量名（`t12` / `__tr_3`）。
pub fn is_temporary(name: &str) -> bool {
    if name.starts_with("__tr_") {
        return true;
    }
    name.len() > 1
        && name.starts_with('t')
        && name[1..].chars().all(|c| c.is_ascii_digit())
}

/// 解析 `(k)` 形式的引用。
pub fn parse_ref(text: &str) -> Option<usize> {
    let value = text.trim();
    if value.len() < 3 || !value.starts_with('(') || !value.ends_with(')') {
        return None;
    }
    let inner = &value[1..value.len() - 1];
    if !is_integer(inner) {
        return None;
    }
    inner.parse::<usize>().ok()
}

/// 拆分一条记录：`i: (op, a, b[, r])`。
fn split_record(line: &str) -> Result<Vec<String>, String> {
    let text = line.trim();
    if text.is_empty() {
        return Err("空行".to_string());
    }
    let open = match text.find('(') {
        Some(index) => index,
        None => return Err("缺少括号（应形如 i: (op, a, b)）".to_string()),
    };
    if !text.ends_with(')') {
        return Err("缺少括号（应形如 i: (op, a, b)）".to_string());
    }
    let prefix = text[..open].trim();
    if !prefix.is_empty() {
        if !prefix.ends_with(':') {
            return Err("行首下标格式应为 i:".to_string());
        }
        let digits = prefix[..prefix.len() - 1].trim();
        if !digits.is_empty() && !is_integer(digits) {
            return Err("行首不是整数下标".to_string());
        }
    }
    let body = &text[open + 1..text.len() - 1];
    let mut fields = Vec::new();
    for field in body.split(',') {
        fields.push(field.trim().to_string());
    }
    if fields.len() < 2 {
        return Err("字段太少".to_string());
    }
    Ok(fields)
}

/// 读取三元式文本；表头与注释行会被跳过。
pub fn read_triples(text: &str) -> Result<Triples, Vec<String>> {
    let mut out = Vec::new();
    let mut errors = Vec::new();
    for (line_index, raw) in text.lines().enumerate() {
        let line = line_index + 1;
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !trimmed.contains('(') {
            if trimmed.contains('：')
                || trimmed.contains(':')
                || trimmed.starts_with('#')
                || trimmed.starts_with("//")
            {
                continue;
            }
            errors.push(format!("{}: 无法识别的内容", line));
            continue;
        }
        match split_record(trimmed) {
            Ok(fields) if fields.len() == 3 => out.push(Triple {
                op: fields[0].clone(),
                a: fields[1].clone(),
                b: fields[2].clone(),
            }),
            Ok(_) => errors.push(format!("{}: 三元式应有三字段（op, arg1, arg2）", line)),
            Err(reason) => errors.push(format!("{}: {}", line, reason)),
        }
    }
    if errors.is_empty() {
        Ok(out)
    } else {
        Err(errors)
    }
}

/// 读取四元式文本；表头与注释行会被跳过。
pub fn read_quads(text: &str) -> Result<Quads, Vec<String>> {
    let mut out = Vec::new();
    let mut errors = Vec::new();
    for (line_index, raw) in text.lines().enumerate() {
        let line = line_index + 1;
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !trimmed.contains('(') {
            if trimmed.contains('：')
                || trimmed.contains(':')
                || trimmed.starts_with('#')
                || trimmed.starts_with("//")
            {
                continue;
            }
            errors.push(format!("{}: 无法识别的内容", line));
            continue;
        }
        match split_record(trimmed) {
            Ok(fields) if fields.len() == 4 => out.push(Quad {
                op: fields[0].clone(),
                a: fields[1].clone(),
                b: fields[2].clone(),
                result: fields[3].clone(),
            }),
            Ok(_) => errors.push(format!("{}: 四元式应有四字段（op, arg1, arg2, result）", line)),
            Err(reason) => errors.push(format!("{}: {}", line, reason)),
        }
    }
    if errors.is_empty() {
        Ok(out)
    } else {
        Err(errors)
    }
}

/// 按仓库 fixture 的固定格式写回三元式。
pub fn write_triples(triples: &Triples) -> String {
    let mut out = format!("三元式：共 {} 条\n", triples.len());
    for (index, triple) in triples.iter().enumerate() {
        out.push_str(&format!(
            "{:>3}: ({}, {}, {})\n",
            index, triple.op, triple.a, triple.b
        ));
    }
    out
}

/// 按仓库 fixture 的固定格式写回四元式。
pub fn write_quads(quads: &Quads) -> String {
    let mut out = format!("四元式：共 {} 条\n", quads.len());
    for (index, quad) in quads.iter().enumerate() {
        out.push_str(&format!(
            "{:>3}: ({}, {}, {}, {})\n",
            index, quad.op, quad.a, quad.b, quad.result
        ));
    }
    out
}

/// 是否是比较运算符。
fn is_compare_op(op: &str) -> bool {
    matches!(op, "==" | "!=" | "<" | "<=" | ">" | ">=")
}

/// 三元式 → 四元式：`(k)` 换成第 k 条结果的显式名字。
pub fn triples_to_quads(triples: &Triples) -> Result<Quads, Vec<String>> {
    let mut out = Vec::new();
    let mut errors = Vec::new();
    let mut referenced = vec![false; triples.len()];
    for triple in triples {
        for operand in [&triple.a, &triple.b] {
            if let Some(index) = parse_ref(operand) {
                if index >= triples.len() {
                    errors.push(format!("引用 ({}) 超出三元式范围", index));
                } else {
                    referenced[index] = true;
                }
            }
        }
    }
    let name_of = |index: usize| format!("t{}", index);
    let resolve = |operand: &str, errors: &mut Vec<String>| -> Option<String> {
        let index = match parse_ref(operand) {
            Some(index) => index,
            None => return Some(operand.to_string()),
        };
        if index >= triples.len() {
            errors.push(format!("引用 ({}) 超出三元式范围", index));
            return None;
        }
        let op = triples[index].op.as_str();
        if matches!(op, "label" | "j" | "write") {
            errors.push(format!("引用 ({}) 指向不产生值的 {}", index, op));
            return None;
        }
        Some(name_of(index))
    };
    for (index, triple) in triples.iter().enumerate() {
        let a = match resolve(&triple.a, &mut errors) {
            Some(value) => value,
            None => continue,
        };
        let b = match resolve(&triple.b, &mut errors) {
            Some(value) => value,
            None => continue,
        };
        match triple.op.as_str() {
            "label" => out.push(Quad {
                op: "label".to_string(),
                a: "_".to_string(),
                b: "_".to_string(),
                result: triple.a.clone(),
            }),
            "j" => out.push(Quad {
                op: "j".to_string(),
                a: "_".to_string(),
                b: "_".to_string(),
                result: triple.b.clone(),
            }),
            "jz" | "jnz" => out.push(Quad {
                op: triple.op.clone(),
                a,
                b: "_".to_string(),
                result: triple.b.clone(),
            }),
            "write" => out.push(Quad {
                op: "write".to_string(),
                a,
                b: "_".to_string(),
                result: "_".to_string(),
            }),
            "read" => out.push(Quad {
                op: "read".to_string(),
                a: "_".to_string(),
                b: "_".to_string(),
                result: triple.a.clone(),
            }),
            "halt" => out.push(Quad {
                op: "halt".to_string(),
                a: "_".to_string(),
                b: "_".to_string(),
                result: "_".to_string(),
            }),
            ":=" => out.push(Quad {
                op: ":=".to_string(),
                a,
                b: "_".to_string(),
                result: triple.b.clone(),
            }),
            "neg" | "odd" | "~" => out.push(Quad {
                op: triple.op.clone(),
                a,
                b: "_".to_string(),
                result: if referenced[index] { name_of(index) } else { "_".to_string() },
            }),
            op if is_compare_op(op)
                || matches!(op, "+" | "-" | "*" | "/" | "%" | "<<" | ">>" | "&" | "|" | "^") =>
            {
                out.push(Quad {
                    op: op.to_string(),
                    a,
                    b,
                    result: if referenced[index] { name_of(index) } else { "_".to_string() },
                });
            }
            op => errors.push(format!("第 {} 条的操作 {} 不认识", index, op)),
        }
    }
    if errors.is_empty() {
        Ok(out)
    } else {
        Err(errors)
    }
}

/// 四元式 → 三元式：值名折回 `(k)` 引用。
pub fn quads_to_triples(quads: &Quads) -> Result<Triples, Vec<String>> {
    let mut out = Vec::new();
    let errors = Vec::new();
    if quads.is_empty() {
        return Ok(out);
    }
    let mut variables = BTreeSet::new();
    for quad in quads {
        if quad.op == ":=" && is_name(&quad.result) {
            variables.insert(quad.result.clone());
        }
        for operand in [&quad.a, &quad.b] {
            if is_name(operand) && !is_temporary(operand) {
                variables.insert(operand.clone());
            }
        }
        if quad.op == "read" && is_name(&quad.result) {
            variables.insert(quad.result.clone());
        }
    }
    let mut value_index: BTreeMap<String, usize> = BTreeMap::new();
    let is_value = |name: &str| is_name(name) && (is_temporary(name) || !variables.contains(name));
    fn operand(text: &str, value_index: &BTreeMap<String, usize>) -> String {
        match value_index.get(text) {
            Some(index) => format!("({})", index),
            None => text.to_string(),
        }
    }
    for quad in quads {
        match quad.op.as_str() {
            "label" => out.push(Triple {
                op: "label".to_string(),
                a: quad.result.clone(),
                b: "_".to_string(),
            }),
            "j" => out.push(Triple {
                op: "j".to_string(),
                a: "_".to_string(),
                b: quad.result.clone(),
            }),
            "jz" | "jnz" => out.push(Triple {
                op: quad.op.clone(),
                a: operand(&quad.a, &value_index),
                b: quad.result.clone(),
            }),
            "halt" => out.push(Triple {
                op: "halt".to_string(),
                a: "_".to_string(),
                b: "_".to_string(),
            }),
            "write" => out.push(Triple {
                op: "write".to_string(),
                a: operand(&quad.a, &value_index),
                b: "_".to_string(),
            }),
            "read" => out.push(Triple {
                op: "read".to_string(),
                a: quad.result.clone(),
                b: "_".to_string(),
            }),
            ":=" => out.push(Triple {
                op: ":=".to_string(),
                a: operand(&quad.a, &value_index),
                b: quad.result.clone(),
            }),
            _ => {
                let index = out.len();
                let unary = matches!(quad.op.as_str(), "neg" | "odd" | "~");
                out.push(Triple {
                    op: quad.op.clone(),
                    a: operand(&quad.a, &value_index),
                    b: if unary { "_".to_string() } else { operand(&quad.b, &value_index) },
                });
                if is_name(&quad.result) {
                    if is_value(&quad.result) {
                        value_index.insert(quad.result.clone(), index);
                    } else {
                        out.push(Triple {
                            op: ":=".to_string(),
                            a: format!("({})", index),
                            b: quad.result.clone(),
                        });
                    }
                }
            }
        }
    }
    if errors.is_empty() {
        Ok(out)
    } else {
        Err(errors)
    }
}

/// 导出 `quad_transfer` 可直接读的四元式文本。
pub fn to_transfer(quads: &Quads, with_decls: bool) -> String {
    let mut out = String::from("# irbridge 导出：library/transfer 可直接读的四元式\n");
    if with_decls {
        let mut variables = BTreeSet::new();
        for quad in quads {
            if quad.op == "read" && is_name(&quad.result) {
                variables.insert(quad.result.clone());
            }
            if quad.op == ":=" && is_name(&quad.result) && !is_temporary(&quad.result) {
                variables.insert(quad.result.clone());
            }
        }
        for name in variables {
            out.push_str(&format!("(decl, i16, global, {})\n", name));
        }
    }
    for (index, quad) in quads.iter().enumerate() {
        out.push_str(&format!(
            "{}: ({}, {}, {}, {})\n",
            index, quad.op, quad.a, quad.b, quad.result
        ));
    }
    out
}

/// 从三元式导出四元式文本；转换失败时在文本里以 `#` 注释给出错误。
pub fn to_transfer_from_triples(triples: &Triples, with_decls: bool) -> String {
    match triples_to_quads(triples) {
        Ok(quads) => to_transfer(&quads, with_decls),
        Err(errors) => {
            let mut text = String::from("# irbridge 导出失败：\n");
            for error in errors {
                text.push_str(&format!("# {}\n", error));
            }
            text
        }
    }
}

/// 统计文本。
fn stats_common(ops: &[String], count: usize, temps: usize) -> String {
    let mut arithmetic = 0usize;
    let mut compare = 0usize;
    let mut jump = 0usize;
    let mut io = 0usize;
    let mut assign = 0usize;
    let mut label = 0usize;
    let mut other = 0usize;
    for op in ops {
        if matches!(op.as_str(), "+" | "-" | "*" | "/" | "%" | "neg" | "odd" | "~" | "<<" | ">>" | "&" | "|" | "^") {
            arithmetic += 1;
        } else if is_compare_op(op) {
            compare += 1;
        } else if matches!(op.as_str(), "j" | "jz" | "jnz") {
            jump += 1;
        } else if matches!(op.as_str(), "read" | "write") {
            io += 1;
        } else if op == ":=" {
            assign += 1;
        } else if op == "label" {
            label += 1;
        } else {
            other += 1;
        }
    }
    format!(
        "总条数：{}\n算术 / 移位 / 按位：{}\n比较：{}\n跳转：{}\n标签：{}\n赋值：{}\n输入输出：{}\n临时量：{}\n其它：{}\n",
        count, arithmetic, compare, jump, label, assign, io, temps, other
    )
}

/// 四元式统计信息。
pub fn statistics_quads(quads: &Quads) -> String {
    let ops: Vec<String> = quads.iter().map(|quad| quad.op.clone()).collect();
    let mut temps = BTreeSet::new();
    for quad in quads {
        if is_name(&quad.result) && (is_temporary(&quad.result) || quad.op != ":=") {
            temps.insert(quad.result.clone());
        }
    }
    stats_common(&ops, quads.len(), temps.len())
}

/// 三元式统计信息。
pub fn statistics_triples(triples: &Triples) -> String {
    let ops: Vec<String> = triples.iter().map(|triple| triple.op.clone()).collect();
    let mut refs = 0usize;
    for triple in triples {
        if parse_ref(&triple.a).is_some() {
            refs += 1;
        }
        if parse_ref(&triple.b).is_some() {
            refs += 1;
        }
    }
    let mut text = stats_common(&ops, triples.len(), refs);
    text.push_str(&format!("被 (k) 引用的次数：{}\n", refs));
    text
}

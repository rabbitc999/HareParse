//! Rust 语言后端：生成期只算表 / 算标志位 / 转义字符串字面量，产物正文全部
//! 交给 `templates/rust_*.tmpl` 渲染。
//!
//! 对应 C++ `code_gen_rust.cpp`。产物片段一律走模板渲染；不走模板的是
//! `rust_string()`（字符串字面量转义器，产出的是「值」）。可选 DFA 词法器
//! （`%lexer dfa`）在生成期用自带编译器把正则编译成转移表。

use crate::action_translator::{translate_action, UnionValueSpec};
use crate::analysis::{build_chart_grammar, expected_fallback_text, expected_tokens_by_row, lookahead_key_of, AnalysisResult};
use crate::analysis_mode::{is_dd_mode, is_glr_mode, is_lex_mode, is_lr_mode, mode_label_text};
use crate::code_gen::{render_template_internal, render_value_template};
use crate::error::{Error, Result};
use crate::grammar_types::{blank_chars, literal_can_start_blank, LexSpec, UnionMember};
use crate::project::ProjectRequest;
use crate::regex_dfa::compile_all;
use crate::template_engine::Value;
use crate::utils::load_template;
use std::collections::{BTreeMap, BTreeSet};

/// 生成 Rust 字符串字面量（控制字符转成 `\u{..}` 转义）。
/// 与 C++ 一致：ASCII 特殊字符转义，其余字符（含多字节 UTF-8）原样保留。
fn rust_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{{{:x}}}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// 把一维数组按每行 `per_line` 项拼成带缩进的源码行，供模板逐行输出。
///
/// 模板引擎的条件表达式只支持布尔路径，不能对 `loop_index` 取模，因此在生成期
/// 先把长数组切成行；这样 256 项的字节映射表与 DFA 转移表都不会出现「一行一个数」
/// 的冗长产物。
///
/// # 参数
/// - `values`：已转义或已转成文本的数组元素；
/// - `per_line`：每行最多放几项（0 视为 1，避免无限循环）。
fn chunk_array_lines(values: &[Value], per_line: usize) -> Vec<Value> {
    // 每行固定 4 空格缩进、逗号分隔并保留末尾逗号，直接作为一行源码使用。
    let width = per_line.max(1);
    values
        .chunks(width)
        .map(|chunk| {
            let items: Vec<String> = chunk.iter().map(Value::to_text).collect();
            Value::str(format!("    {},", items.join(", ")))
        })
        .collect()
}

/// 字面量在 Rust 里占几个 `char`（UTF-16 代码单元口径：4 字节序列算 2）。
fn rust_char_count(text: &str) -> usize {
    text.chars()
        .map(|ch| if (ch as u32) > 0xFFFF { 2 } else { 1 })
        .sum()
}

/// 非终结符到编号的映射。
fn nonterm_ids(nonterms: &[String]) -> BTreeMap<&str, i32> {
    let mut ids = BTreeMap::new();
    for (index, nonterm) in nonterms.iter().enumerate() {
        ids.insert(nonterm.as_str(), index as i32);
    }
    ids
}

/// 取 Token 名在终结符表里的下标；找不到返回 0。
fn terminal_index(terminals: &[String], name: &str) -> usize {
    terminals.iter().position(|item| item == name).unwrap_or(0)
}

/// 一维整数表 -> 模板的元素数组（哪几个数之后换行在这里算）。
fn int_items(values: &[i64], per_line: usize) -> Value {
    let items: Vec<Value> = values
        .iter()
        .enumerate()
        .map(|(index, value)| {
            Value::Object(vec![
                ("br".to_string(), Value::bool(index != 0 && index % per_line == 0)),
                ("value".to_string(), Value::int(*value)),
            ])
        })
        .collect();
    Value::Array(items)
}

/// 一维整数表的正文（不含方括号）：每行 per_line 个，续行缩进 indent。
fn int_list_text(values: &[i64], indent: &str, per_line: usize) -> String {
    render_value_template(
        "rust_int_array.txt",
        vec![
            ("values".to_string(), int_items(values, per_line)),
            ("indent".to_string(), Value::str(indent)),
        ],
    )
}

/// 二维整数表（`&[&[...], ...]`）：方括号、换行、缩进都在模板里。
fn int_rows_text(rows: &[Vec<i64>], indent: &str) -> String {
    let lines: Vec<Value> = rows
        .iter()
        .map(|row| Value::Object(vec![("items".to_string(), int_items(row, 12))]))
        .collect();
    render_value_template(
        "rust_int_rows.txt",
        vec![
            ("rows".to_string(), Value::Array(lines)),
            ("indent".to_string(), Value::str(indent)),
        ],
    )
}

/// 语义值类型信息。
struct RustValueInfo {
    type_text: String,
    token_type_text: String,
    is_union: bool,
}

/// 取语义值类型信息（%union > %value_type > 缺省 i64）。
fn rust_value_info(request: &ProjectRequest<'_>) -> RustValueInfo {
    if request.symbol_value_member.is_some() {
        return RustValueInfo {
            type_text: "ParserValue".to_string(),
            token_type_text: "crate::parser::ParserValue".to_string(),
            is_union: true,
        };
    }
    if let Some(value_type) = request.value_type {
        return RustValueInfo {
            type_text: value_type.to_string(),
            token_type_text: value_type.to_string(),
            is_union: false,
        };
    }
    RustValueInfo {
        type_text: "i64".to_string(),
        token_type_text: "i64".to_string(),
        is_union: false,
    }
}

/// 取 %union 成员的类型原文（Rust 成员写成 `名字: 类型`，类型是冒号右边那段）。
fn rust_member_type(member: &UnionMember) -> String {
    let text = &member.c_type;
    let colon = match text.find(':') {
        Some(found) => found,
        None => return text.clone(),
    };
    let head = &text[colon + 1..];
    let trimmed = head.trim_matches([' ', '\t', '\r', '\n']);
    trimmed.to_string()
}

/// 取符号绑定的 %union 成员（名字 + 类型）。
fn symbol_member_type(request: &ProjectRequest<'_>, symbol: &str) -> Option<(String, String)> {
    let symbol_value_member = request.symbol_value_member?;
    let union_members = request.union_members?;
    let member = symbol_value_member.get(symbol)?;
    for item in union_members {
        if &item.name == member {
            return Some((item.name.clone(), rust_member_type(item)));
        }
    }
    None
}

/// 这个 Rust 类型能不能直接装下字符串。
fn rust_text_carrier(type_text: &str) -> bool {
    type_text == "String" || type_text == "std::string::String"
}

/// 这个 Rust 类型是不是能装下数值的基础类型（`as` 转换合法）。
fn rust_numeric_type(type_text: &str) -> bool {
    matches!(
        type_text,
        "i8" | "i16"
            | "i32"
            | "i64"
            | "i128"
            | "isize"
            | "u8"
            | "u16"
            | "u32"
            | "u64"
            | "u128"
            | "usize"
            | "f32"
            | "f64"
    )
}

/// 生成 `value_from_text` / `value_from_number` 两个函数。
fn rust_value_helpers(request: &ProjectRequest<'_>, terminals: &[String]) -> String {
    let info = rust_value_info(request);
    let mut text_cases: Vec<Value> = Vec::new();
    let mut has_number_member = false;
    let mut number_member = String::new();
    let mut number_type = String::new();
    if info.is_union {
        if let Some(symbol_value_member) = request.symbol_value_member {
            for entry in symbol_value_member.iter() {
                let (member, member_type) = match symbol_member_type(request, entry.0) {
                    Some(found) => found,
                    None => continue,
                };
                if !rust_text_carrier(&member_type) {
                    continue;
                }
                let kind = match terminals.iter().position(|name| name == entry.0) {
                    Some(found) => found,
                    None => continue,
                };
                text_cases.push(Value::Object(vec![
                    ("kind".to_string(), Value::int(kind as i64)),
                    ("member".to_string(), Value::str(member)),
                ]));
            }
            if let Some((member, member_type)) = symbol_member_type(request, "NUMBER") {
                if rust_numeric_type(&member_type) {
                    has_number_member = true;
                    number_member = member;
                    number_type = member_type;
                }
            }
        }
    }
    render_template_internal(
        "rust_value_helpers.rs",
        vec![
            ("value_type".to_string(), Value::str(&info.type_text)),
            ("is_union".to_string(), Value::bool(info.is_union)),
            ("text_cases".to_string(), Value::Array(text_cases)),
            ("has_number_member".to_string(), Value::bool(has_number_member)),
            ("number_member".to_string(), Value::str(&number_member)),
            ("number_type".to_string(), Value::str(&number_type)),
            (
                "is_text_carrier".to_string(),
                Value::bool(rust_text_carrier(&info.type_text)),
            ),
            ("is_numeric".to_string(), Value::bool(rust_numeric_type(&info.type_text))),
        ],
    )
}

/// GLR 的冲突候选动作表与起始符号（主动作仍在 ACTION 表里）。
///
/// 把每个冲突格的多余候选动作编码成「起始下标 + 个数 + 数据」三段紧凑表，
/// 再附上增广起始产生式对应的用户起始符号编号。
fn rust_glr_tables(analysis: &AnalysisResult) -> String {
    let state_count = analysis.state_count();
    let term_count = analysis.terminals.len();
    let cell_count = if state_count == 0 || term_count == 0 {
        1usize
    } else {
        state_count * term_count
    };
    let mut term_index: BTreeMap<&str, usize> = BTreeMap::new();
    for (index, terminal) in analysis.terminals.iter().enumerate() {
        term_index.insert(terminal.as_str(), index);
    }
    let mut starts = vec![0i64; cell_count];
    let mut counts = vec![0i64; cell_count];
    let mut data: Vec<i64> = Vec::new();
    for entry in &analysis.glr_alternatives {
        let column = match term_index.get(entry.0 .1.as_str()) {
            Some(found) => *found,
            None => continue,
        };
        if state_count == 0 {
            continue;
        }
        let cell = entry.0 .0 as usize * term_count + column;
        if cell >= cell_count {
            continue;
        }
        let mut extras: Vec<i64> = Vec::new();
        for action in entry.1.iter().skip(1) {
            let value = match action.kind {
                crate::analysis::LrActionKind::Shift => action.value as i64 + 1,
                crate::analysis::LrActionKind::Reduce => -(action.value as i64) - 1,
                crate::analysis::LrActionKind::Accept => 2147483647,
            };
            extras.push(value);
        }
        if extras.is_empty() {
            continue;
        }
        starts[cell] = data.len() as i64;
        counts[cell] = extras.len() as i64;
        data.extend(extras);
    }
    let to_rows = |use_start: bool| -> Vec<Vec<i64>> {
        if state_count == 0 || term_count == 0 {
            return vec![vec![0]];
        }
        let mut rows: Vec<Vec<i64>> = Vec::new();
        for state in 0..state_count {
            let mut row: Vec<i64> = Vec::new();
            for index in 0..term_count {
                let cell = state * term_count + index;
                if use_start {
                    row.push(if counts[cell] > 0 { starts[cell] } else { 65535 });
                } else {
                    row.push(counts[cell]);
                }
            }
            rows.push(row);
        }
        rows
    };
    // 接受状态由增广产生式 S' -> S . 触发；进入该状态的边符号是用户起始符号 S。
    let mut start_symbol = analysis.grammar.start.clone();
    if let Some(start_rules) = analysis.grammar.rules.get(&analysis.grammar.start) {
        if let Some(first_rule) = start_rules.first() {
            if let Some(front) = first_rule.rhs.first() {
                start_symbol = front.clone();
            }
        }
    }
    let mut start_id = 0usize;
    for (index, nonterm) in analysis.nonterms.iter().enumerate() {
        if *nonterm == start_symbol {
            start_id = index;
            break;
        }
    }
    let empty = [0i64];
    let data_ref: &[i64] = if data.is_empty() { &empty } else { &data };
    render_template_internal(
        "rust_glr_tables.rs",
        vec![
            ("start_symbol".to_string(), Value::int((term_count + start_id) as i64)),
            ("extra_start".to_string(), Value::str(int_rows_text(&to_rows(true), ""))),
            ("extra_count".to_string(), Value::str(int_rows_text(&to_rows(false), ""))),
            ("extra_data".to_string(), Value::str(int_list_text(data_ref, "    ", 16))),
        ],
    )
}

/// ACTION / GOTO / 产生式元数据表（LR 家族）。
///
/// 依次渲染状态 × 终结符的 ACTION 表、状态 × 非终结符的 GOTO 表、
/// 产生式长度与左部编号；当前瞻长度大于 1 时再追加归约表与前瞻编码表。
fn rust_lr_tables(analysis: &AnalysisResult) -> Result<String> {
    let state_count = analysis.state_count();
    let mut actions: Vec<Vec<i64>> = Vec::new();
    for state in 0..state_count {
        let mut row: Vec<i64> = Vec::new();
        for terminal in &analysis.terminals {
            let value = match analysis.action.get(&(state as i32, terminal.clone())) {
                None => 0,
                Some(action) => match action.kind {
                    crate::analysis::LrActionKind::Shift => action.value as i64 + 1,
                    crate::analysis::LrActionKind::Reduce => -(action.value as i64) - 1,
                    crate::analysis::LrActionKind::Accept => 2147483647,
                },
            };
            row.push(value);
        }
        actions.push(row);
    }
    let mut gotos: Vec<Vec<i64>> = Vec::new();
    for state in 0..state_count {
        let mut row: Vec<i64> = Vec::new();
        for index in 0..analysis.nonterms.len() {
            let value = match analysis.goto_table.get(&(state as i32, index as i32)) {
                None => 65535,
                Some(found) => *found as i64,
            };
            row.push(value);
        }
        gotos.push(row);
    }
    let ids = nonterm_ids(&analysis.nonterms);
    let mut lengths: Vec<i64> = Vec::new();
    let mut lhs: Vec<i64> = Vec::new();
    for production in &analysis.productions {
        lengths.push(production.rhs.len() as i64);
        let id = match ids.get(production.lhs.as_str()) {
            Some(found) => *found,
            None => {
                return Err(Error::new(
                    format!("产生式左部 {} 不在非终结符表中", production.lhs),
                    0,
                ))
            }
        };
        lhs.push(id as i64);
    }
    let has_reduce = analysis.lookahead_k > 1;
    let mut reduces: Vec<Vec<i64>> = Vec::new();
    let mut code_list: Vec<i64> = Vec::new();
    let mut column_list: Vec<i64> = Vec::new();
    if has_reduce {
        let column_count = analysis.lookahead_columns.len();
        let mut terminal_ids: BTreeMap<&str, i32> = BTreeMap::new();
        for (index, terminal) in analysis.terminals.iter().enumerate() {
            terminal_ids.insert(terminal.as_str(), index as i32);
        }
        for state in 0..state_count {
            let mut row: Vec<i64> = Vec::new();
            for column in 0..column_count {
                let key = lookahead_key_of(&analysis.lookahead_columns[column]);
                let value = match analysis.action.get(&(state as i32, key)) {
                    None => 0,
                    Some(action) => match action.kind {
                        crate::analysis::LrActionKind::Reduce => -(action.value as i64) - 1,
                        crate::analysis::LrActionKind::Accept => 2147483647,
                        _ => 0,
                    },
                };
                row.push(value);
            }
            reduces.push(row);
        }
        let base = analysis.terminals.len() as i64;
        let mut codes: Vec<(i64, usize)> = Vec::new();
        for column in 0..column_count {
            let mut code: i64 = 0;
            let mut scale: i64 = 1;
            for symbol in &analysis.lookahead_columns[column] {
                let id = match terminal_ids.get(symbol.as_str()) {
                    Some(found) => *found,
                    None => {
                        return Err(Error::new(
                            format!("前瞻符号 {} 不在终结符表中", symbol),
                            0,
                        ))
                    }
                };
                code += id as i64 * scale;
                scale *= base;
            }
            codes.push((code, column));
        }
        codes.sort();
        for (code, column) in &codes {
            code_list.push(*code);
            column_list.push(*column as i64);
        }
    }
    Ok(render_template_internal(
        "rust_lr_tables.rs",
        vec![
            ("action".to_string(), Value::str(int_rows_text(&actions, ""))),
            ("goto".to_string(), Value::str(int_rows_text(&gotos, ""))),
            ("has_reduce".to_string(), Value::bool(has_reduce)),
            ("reduce".to_string(), Value::str(int_rows_text(&reduces, ""))),
            ("lookahead_code".to_string(), Value::str(int_list_text(&code_list, "    ", 12))),
            ("lookahead_column".to_string(), Value::str(int_list_text(&column_list, "    ", 16))),
            ("production_length".to_string(), Value::str(int_list_text(&lengths, "    ", 16))),
            ("production_lhs".to_string(), Value::str(int_list_text(&lhs, "    ", 16))),
        ],
    ))
}

/// 预测分析表与左递归空尾标记表（LL 家族）。
///
/// 先按前瞻列生成非终结符 × 列的选择表，再补左递归空尾标记、
/// 多符号前瞻编码表以及 FOLLOW 集合表。
fn rust_ll_tables(analysis: &AnalysisResult) -> Result<String> {
    let k = analysis.lookahead_k;
    let column_keys: Vec<String> = if k == 0 {
        vec![String::new()]
    } else if k == 1 {
        analysis.terminals.clone()
    } else {
        analysis
            .lookahead_columns
            .iter()
            .map(|column| lookahead_key_of(column))
            .collect()
    };
    let mut table: Vec<Vec<i64>> = Vec::new();
    for nonterm in &analysis.nonterms {
        let mut row: Vec<i64> = Vec::new();
        for column_key in &column_keys {
            let value = match analysis.table.get(&(nonterm.clone(), column_key.clone())) {
                None => -1,
                Some(found) => *found as i64,
            };
            row.push(value);
        }
        table.push(row);
    }
    let mut left_empty: Vec<i64> = Vec::new();
    for production in &analysis.productions {
        left_empty.push(if production.transform == "left_empty" { 1 } else { 0 });
    }
    let has_columns = k >= 2;
    let mut code_list: Vec<i64> = Vec::new();
    let mut column_list: Vec<i64> = Vec::new();
    if has_columns {
        let mut terminal_ids: BTreeMap<&str, i32> = BTreeMap::new();
        for (index, terminal) in analysis.terminals.iter().enumerate() {
            terminal_ids.insert(terminal.as_str(), index as i32);
        }
        let base = analysis.terminals.len() as i64;
        let mut codes: Vec<(i64, usize)> = Vec::new();
        for column in 0..analysis.lookahead_columns.len() {
            let mut code: i64 = 0;
            let mut scale: i64 = 1;
            for symbol in &analysis.lookahead_columns[column] {
                let id = match terminal_ids.get(symbol.as_str()) {
                    Some(found) => *found,
                    None => {
                        return Err(Error::new(
                            format!("前瞻符号 {} 不在终结符表中", symbol),
                            0,
                        ))
                    }
                };
                code += id as i64 * scale;
                scale *= base;
            }
            codes.push((code, column));
        }
        codes.sort();
        for (code, column) in &codes {
            code_list.push(*code);
            column_list.push(*column as i64);
        }
    }
    let has_follow = k != 0;
    let mut follow_rows: Vec<Vec<i64>> = Vec::new();
    if has_follow {
        for nonterm in &analysis.nonterms {
            let mut row: Vec<i64> = Vec::new();
            for (index, terminal) in analysis.terminals.iter().enumerate() {
                let in_follow = analysis
                    .follow
                    .get(nonterm)
                    .map(|set| set.contains(terminal))
                    .unwrap_or(false);
                if in_follow {
                    row.push(index as i64);
                }
            }
            follow_rows.push(row);
        }
    }
    Ok(render_template_internal(
        "rust_ll_tables.rs",
        vec![
            ("ll_table".to_string(), Value::str(int_rows_text(&table, ""))),
            ("has_columns".to_string(), Value::bool(has_columns)),
            ("lookahead_code".to_string(), Value::str(int_list_text(&code_list, "    ", 16))),
            ("lookahead_column".to_string(), Value::str(int_list_text(&column_list, "    ", 16))),
            ("left_empty".to_string(), Value::str(int_list_text(&left_empty, "    ", 16))),
            ("has_follow".to_string(), Value::bool(has_follow)),
            ("follow".to_string(), Value::str(int_rows_text(&follow_rows, ""))),
        ],
    ))
}

/// 语法树元数据：每条产生式的右部符号表。
///
/// 终结符编号沿用终结符表顺序，非终结符编号在其后顺延，统一编码成
/// `prod_start` / `prod_length` / `prod_symbols` 三张一维表。
fn rust_tree_tables(analysis: &AnalysisResult) -> Result<String> {
    let ids = nonterm_ids(&analysis.nonterms);
    let term_count = analysis.terminals.len() as i64;
    let mut starts: Vec<i64> = Vec::new();
    let mut lengths: Vec<i64> = Vec::new();
    let mut symbols: Vec<i64> = Vec::new();
    for production in &analysis.productions {
        starts.push(symbols.len() as i64);
        lengths.push(production.rhs.len() as i64);
        for symbol in &production.rhs {
            if let Some(index) = analysis.terminals.iter().position(|name| name == symbol) {
                symbols.push(index as i64);
            } else {
                let id = match ids.get(symbol.as_str()) {
                    Some(found) => *found,
                    None => {
                        return Err(Error::new(
                            format!("产生式右部符号 {} 不是终结符也不是非终结符", symbol),
                            0,
                        ))
                    }
                };
                symbols.push(term_count + id as i64);
            }
        }
    }
    let empty = [0i64];
    let symbols_ref: &[i64] = if symbols.is_empty() { &empty } else { &symbols };
    Ok(render_template_internal(
        "rust_tree_tables.rs",
        vec![
            ("prod_start".to_string(), Value::str(int_list_text(&starts, "    ", 16))),
            ("prod_length".to_string(), Value::str(int_list_text(&lengths, "    ", 16))),
            ("prod_symbols".to_string(), Value::str(int_list_text(symbols_ref, "    ", 16))),
        ],
    ))
}

/// Earley 原文法表 / CYK CNF 表。
fn rust_chart_tables(analysis: &AnalysisResult) -> String {
    let chart = build_chart_grammar(analysis);
    let list = |values: &[i64]| int_list_text(values, "    ", 16);
    let mut unary_lhs: Vec<i64> = Vec::new();
    let mut unary_token: Vec<i64> = Vec::new();
    let mut binary_lhs: Vec<i64> = Vec::new();
    let mut binary_left: Vec<i64> = Vec::new();
    let mut binary_right: Vec<i64> = Vec::new();
    for rule in &chart.terminal_rules {
        unary_lhs.push(rule.lhs as i64);
        unary_token.push(rule.token as i64);
    }
    for rule in &chart.binary_rules {
        binary_lhs.push(rule.lhs as i64);
        binary_left.push(rule.left as i64);
        binary_right.push(rule.right as i64);
    }
    let to_i64 = |values: &[i32]| values.iter().map(|&v| v as i64).collect::<Vec<i64>>();
    render_template_internal(
        "rust_chart_tables.rs",
        vec![
            ("start".to_string(), Value::int(chart.start_nonterm as i64)),
            ("terminal_count".to_string(), Value::int(chart.terminal_count as i64)),
            ("nonterm_count".to_string(), Value::int(chart.nonterm_count as i64)),
            ("production_count".to_string(), Value::int(chart.lhs.len() as i64)),
            ("unary_count".to_string(), Value::int(unary_lhs.len() as i64)),
            ("binary_count".to_string(), Value::int(binary_lhs.len() as i64)),
            ("accepts_empty".to_string(), Value::bool(chart.accepts_empty)),
            ("lhs".to_string(), Value::str(list(&to_i64(&chart.lhs)))),
            ("rhs_start".to_string(), Value::str(list(&to_i64(&chart.rhs_start)))),
            ("rhs_length".to_string(), Value::str(list(&to_i64(&chart.rhs_length)))),
            ("rhs_symbols".to_string(), Value::str(list(&to_i64(&chart.rhs_symbols)))),
            ("unary_lhs".to_string(), Value::str(list(&unary_lhs))),
            ("unary_token".to_string(), Value::str(list(&unary_token))),
            ("binary_lhs".to_string(), Value::str(list(&binary_lhs))),
            ("binary_left".to_string(), Value::str(list(&binary_left))),
            ("binary_right".to_string(), Value::str(list(&binary_right))),
        ],
    )
}

/// 递归下降的表：非终结符 -> 产生式区间 + 语义槽位个数。
fn rust_dd_tables(analysis: &AnalysisResult) -> String {
    let mut starts: Vec<i64> = Vec::new();
    let mut counts: Vec<i64> = Vec::new();
    let mut slots: Vec<i64> = Vec::new();
    let total = analysis.productions.len();
    for nonterm in &analysis.nonterms {
        let mut first = total;
        let mut count = 0usize;
        let mut max_rhs = 0usize;
        for (index, production) in analysis.productions.iter().enumerate() {
            if production.lhs != *nonterm {
                continue;
            }
            if first == total {
                first = index;
            }
            count += 1;
            max_rhs = max_rhs.max(production.rhs.len());
        }
        starts.push(if first == total { 0 } else { first } as i64);
        counts.push(count as i64);
        // 语义槽位：第 0 个留空，所以是「最长的右部 + 1」
        slots.push((max_rhs + 1) as i64);
    }
    render_template_internal(
        "rust_dd_tables.rs",
        vec![
            ("prod_start".to_string(), Value::str(int_list_text(&starts, "    ", 16))),
            ("prod_count".to_string(), Value::str(int_list_text(&counts, "    ", 16))),
            ("prod_slots".to_string(), Value::str(int_list_text(&slots, "    ", 16))),
        ],
    )
}

/// 固定字面量词法规则表（按长度降序）。
fn rust_lex_rules(
    token_defs: &BTreeMap<String, Vec<String>>,
    terminals: &[String],
    token_lex_order: &BTreeMap<String, i32>,
) -> Vec<Value> {
    /// 词法规则收集项：字面量、token 名、字面量长度与顺序信息。
    struct Rule {
        literal: String,
        token_name: String,
        length: usize,
        order: usize,
        decl_order: i64,
    }
    let mut rules: Vec<Rule> = Vec::new();
    let mut order = 0usize;
    for entry in token_defs.iter() {
        let decl_order = match token_lex_order.get(entry.0) {
            Some(found) => *found as i64,
            None => order as i64,
        };
        for literal in entry.1 {
            rules.push(Rule {
                literal: literal.clone(),
                token_name: entry.0.clone(),
                length: rust_char_count(literal),
                order,
                decl_order,
            });
            order += 1;
        }
    }
    rules.sort_by(|left, right| {
        right
            .length
            .cmp(&left.length)
            .then_with(|| left.order.cmp(&right.order))
    });
    rules.iter()
        .map(|rule| {
            Value::Object(vec![
                ("text".to_string(), Value::str(rust_string(&rule.literal))),
                ("type".to_string(), Value::int(terminal_index(terminals, &rule.token_name) as i64)),
                ("length".to_string(), Value::int(rule.length as i64)),
                (
                    "blank".to_string(),
                    Value::int(if literal_can_start_blank(&rule.literal) { 1 } else { 0 }),
                ),
                ("order".to_string(), Value::int(rule.decl_order)),
            ])
        })
        .collect()
}

/// 可选 DFA 词法器的全部数据。
#[derive(Default)]
pub struct RustLexDfaData {
    /// 是否启用生成期 DFA 词法器
    pub enabled: bool,
    /// 是否存在 `%token regex` 规则
    pub has_regex: bool,
    /// 是否存在 `%identifier` 规则
    pub has_identifier: bool,
    /// 是否存在 `%commit` 规则
    pub has_commit: bool,
    /// 字符类总数（DFA 的字母表大小）
    pub class_count: usize,
    /// 字节 0..255 到字符类编号的映射
    pub class_map: Vec<i64>,
    /// DFA 表与描述符的模板渲染结果
    pub tables: String,
    /// 按表扫描 DFA 的辅助函数片段
    pub skip_helpers: String,
}

/// 组装 Rust 生成期 DFA 词法器。
///
/// 只要有一条规则不属于已证明等价的 ASCII 子集，就报错拒绝生成。
/// 先把所有正则（含 `%identifier` 与 `%commit`）编成统一的字符类划分，
/// 再逐条摊平转移表、接受表和描述符，最后交给模板渲染成词法数据段。
///
/// # Errors
/// 正则语法有误或含不支持的特性时返回 `Error`；字符类表缺失时同样返回 `Error`。
pub fn build_rust_lex_dfa(request: &ProjectRequest<'_>) -> Result<RustLexDfaData> {
    let empty_lex = LexSpec::default();
    let lex_spec = request.lex_spec.unwrap_or(&empty_lex);
    let mut data = RustLexDfaData::default();

    // 收集所有需要编译的正则：%token regex + %identifier + %commit。
    let mut entries: Vec<(String, String)> = Vec::new();
    for entry in lex_spec.regex.iter() {
        entries.push((entry.0.clone(), entry.1.clone()));
    }
    let mut patterns = entries.clone();
    if let Some(identifier) = &lex_spec.identifier {
        patterns.push(("__identifier__".to_string(), identifier.clone()));
    }
    for (index, commit) in lex_spec.commits.iter().enumerate() {
        patterns.push((format!("__commit{}__", index), commit.pattern.clone()));
    }

    // 只保留 DFA：编译期由 compile_all 自己校验规则；不支持的正则直接报错，
    // 不再回退到标准库正则。
    data.enabled = true;
    data.has_regex = !entries.is_empty();
    data.has_identifier = lex_spec.identifier.is_some();
    data.has_commit = !lex_spec.commits.is_empty();

    data.skip_helpers = render_template_internal("rust_lex_dfa_scan.rs", vec![]);

    // 没有正则规则：只需字符类表与扫描器（都退化成空/最小），不生成 DFA 行。
    // 字节映射表也按每行 25 项切好，保持与其它产物一致的排版。
    if patterns.is_empty() {
        let class_map: Vec<Value> = (0..256).map(|_| Value::int(0)).collect();
        data.tables = render_template_internal(
            "rust_lex_dfa.rs",
            vec![
                ("class_count".to_string(), Value::int(1)),
                (
                    "class_map_lines".to_string(),
                    Value::Array(chunk_array_lines(&class_map, 25)),
                ),
                ("regex_count".to_string(), Value::int(0)),
                ("regex_entries".to_string(), Value::Array(Vec::new())),
                ("commit_count".to_string(), Value::int(0)),
                ("commit_entries".to_string(), Value::Array(Vec::new())),
                ("rows".to_string(), Value::Array(Vec::new())),
                ("has_regex".to_string(), Value::bool(false)),
                ("has_identifier".to_string(), Value::bool(false)),
                ("has_commit".to_string(), Value::bool(false)),
            ],
        );
        return Ok(data);
    }

    let compiled = compile_all(&patterns)?;
    data.class_count = compiled.cells.len();

    // 0..255 字节 -> 字符类（DFA 模式只处理 ASCII，高字节一律落陷阱类）。
    for code in 0..256usize {
        let class = match compiled.byte_map.get(code) {
            Some(found) => *found,
            None => {
                return Err(Error::new(
                    format!("DFA 字节映射表缺少字节 {}", code),
                    0,
                ))
            }
        };
        data.class_map.push(class as i64);
    }

    // 元信息：%token regex 的 Token / 声明序。
    let mut regex_entries: Vec<Value> = Vec::new();
    for entry in &entries {
        let order = match lex_spec.token_lex_order.get(&entry.0) {
            Some(found) => *found,
            None => regex_entries.len() as i32,
        };
        regex_entries.push(Value::Object(vec![
            ("token".to_string(), Value::str(&entry.0)),
            ("order".to_string(), Value::str(order.to_string())),
        ]));
    }

    // 元信息：%commit 的类型 / 别名 / skip / 声明序。
    let mut commit_entries: Vec<Value> = Vec::new();
    for commit in &lex_spec.commits {
        commit_entries.push(Value::Object(vec![
            ("type".to_string(), Value::str(rust_string(&commit.kind))),
            ("alias".to_string(), Value::str(rust_string(&commit.alias))),
            ("placeholder".to_string(), Value::bool(false)),
            ("skip".to_string(), Value::bool(commit.is_skip)),
            ("order".to_string(), Value::str(commit.order.to_string())),
        ]));
    }

    // 逐条摊平 DFA 转移表与接受表，按每行 25 项切行后交给模板输出；
    // 同时把生成期算出的陷阱状态号写进描述符，供扫描器立即停止。
    let mut rows: Vec<Value> = Vec::new();
    let mut regex_slot = 0usize;
    let mut commit_index = 0usize;
    for item in &compiled.compiled {
        let identifier = item.name == "__identifier__";
        let commit = item.name.starts_with("__commit");
        let (kind, label, slot, order, kind_id): (&str, String, String, String, &str);
        let (name, accept_name): (String, String);
        let is_regex;
        let is_commit;
        let is_identifier;
        if identifier {
            kind = "Identifier";
            label = "标识符".to_string();
            slot = "0".to_string();
            order = "0".to_string();
            kind_id = "1";
            is_identifier = true;
            is_regex = false;
            is_commit = false;
            name = "S_LEX_IDENTIFIER_TRANS".to_string();
            accept_name = "S_LEX_IDENTIFIER_ACCEPT".to_string();
        } else if commit {
            let index = commit_index.to_string();
            commit_index += 1;
            kind = "Commit";
            label = format!("commit #{}", index);
            slot = index.clone();
            order = "0".to_string();
            kind_id = "2";
            is_identifier = false;
            is_regex = false;
            is_commit = true;
            name = format!("S_LEX_COMMIT{}_TRANS", index);
            accept_name = format!("S_LEX_COMMIT{}_ACCEPT", index);
        } else {
            let index = regex_slot.to_string();
            kind = "Regex";
            label = item.name.clone();
            slot = index.clone();
            kind_id = "0";
            is_identifier = false;
            is_regex = true;
            is_commit = false;
            let order_value = match lex_spec.token_lex_order.get(&item.name) {
                Some(found) => *found,
                None => regex_slot as i32,
            };
            order = order_value.to_string();
            name = format!("S_LEX_TOKEN{}_TRANS", index);
            accept_name = format!("S_LEX_TOKEN{}_ACCEPT", index);
            regex_slot += 1;
        }
        let mut trans: Vec<Value> = Vec::new();
        let mut accept: Vec<Value> = Vec::new();
        for state in 0..item.dfa.state_count {
            for cls in 0..data.class_count as i32 {
                let target = item
                    .dfa
                    .transitions
                    .get(&state)
                    .and_then(|row| row.get(&cls))
                    .copied()
                    .unwrap_or(0);
                trans.push(Value::int(target as i64));
            }
            accept.push(Value::int(if item.dfa.accept.contains(&state) { 1 } else { 0 }));
        }
        // 陷阱状态（死状态）由生成期 DFA 直接给出，扫描器一旦进入就立即停止，
        // 不必在运行时猜测哪个状态是死状态。
        let dead_name = accept_name.replace("_ACCEPT", "_DEAD");
        let row: Vec<(String, Value)> = vec![
            ("kind".to_string(), Value::str(kind)),
            ("label".to_string(), Value::str(label)),
            ("slot".to_string(), Value::str(slot)),
            ("order".to_string(), Value::str(order)),
            ("name".to_string(), Value::str(&name)),
            ("accept_name".to_string(), Value::str(&accept_name)),
            ("dead_name".to_string(), Value::str(&dead_name)),
            ("dead".to_string(), Value::int(item.dfa.trap as i64)),
            ("kind_id".to_string(), Value::str(kind_id)),
            ("is_regex".to_string(), Value::bool(is_regex)),
            ("is_commit".to_string(), Value::bool(is_commit)),
            ("is_identifier".to_string(), Value::bool(is_identifier)),
            (
                "trans_lines".to_string(),
                Value::Array(chunk_array_lines(&trans, 25)),
            ),
            (
                "accept_lines".to_string(),
                Value::Array(chunk_array_lines(&accept, 25)),
            ),
        ];
        rows.push(Value::Object(row));
    }

    // 渲染 DFA 表段：所有一维长数组统一按每行 25 项切行，保持产物紧凑。
    let class_map_values: Vec<Value> = data.class_map.iter().map(|&v| Value::int(v)).collect();
    data.tables = render_template_internal(
        "rust_lex_dfa.rs",
        vec![
            ("class_count".to_string(), Value::int(data.class_count as i64)),
            (
                "class_map_lines".to_string(),
                Value::Array(chunk_array_lines(&class_map_values, 25)),
            ),
            ("regex_count".to_string(), Value::int(entries.len() as i64)),
            ("regex_entries".to_string(), Value::Array(regex_entries)),
            ("commit_count".to_string(), Value::int(lex_spec.commits.len() as i64)),
            ("commit_entries".to_string(), Value::Array(commit_entries)),
            ("rows".to_string(), Value::Array(rows)),
            ("has_regex".to_string(), Value::bool(data.has_regex)),
            ("has_identifier".to_string(), Value::bool(data.has_identifier)),
            ("has_commit".to_string(), Value::bool(data.has_commit)),
        ],
    );
    Ok(data)
}

/// 词法表段（固定字面量规则 + `%space` + 正则表 / DFA 表）。
fn rust_lex_tables(
    request: &ProjectRequest<'_>,
    terminals: &[String],
    dfa: &RustLexDfaData,
) -> String {
    let empty_token_defs = BTreeMap::new();
    let token_defs = request.token_defs.unwrap_or(&empty_token_defs);
    let empty_lex = LexSpec::default();
    let lex_spec = request.lex_spec.unwrap_or(&empty_lex);
    let chars = match request.space_chars {
        Some(chars) => chars,
        None => blank_chars(),
    };
    let mut out = render_template_internal(
        "rust_lex_tables.rs",
        vec![
            (
                "rules".to_string(),
                Value::Array(rust_lex_rules(token_defs, terminals, &lex_spec.token_lex_order)),
            ),
            ("skip_chars".to_string(), Value::str(rust_string(chars))),
        ],
    );
    out.push_str(&dfa.tables);
    out
}

/// 同步 Token / error 伪 Token / 非终结符名表等杂项表。
fn rust_misc_tables(request: &ProjectRequest<'_>, analysis: &AnalysisResult) -> String {
    let mut sync_types: Vec<i64> = Vec::new();
    if let Some(tokens) = request.sync_tokens {
        for token in tokens {
            if let Some(found) = analysis.terminals.iter().position(|name| name == token) {
                sync_types.push(found as i64);
            }
        }
    }
    let mut error_token_id = 0usize;
    if request.uses_error {
        if let Some(found) = analysis.terminals.iter().position(|name| name == "error") {
            error_token_id = found;
        }
    }
    let nonterm_names: Vec<Value> = analysis
        .nonterms
        .iter()
        .map(|nonterm| Value::str(rust_string(nonterm)))
        .collect();
    render_template_internal(
        "rust_misc_tables.rs",
        vec![
            ("sync_tokens".to_string(), Value::str(int_list_text(&sync_types, "    ", 16))),
            ("has_error_token".to_string(), Value::bool(request.uses_error)),
            ("error_token_id".to_string(), Value::int(error_token_id as i64)),
            ("nonterm_names".to_string(), Value::Array(nonterm_names)),
        ],
    )
}

/// 组装语义值类型定义（%union 时生成 `ParserValue` 结构体）。
fn rust_value_type_decl(request: &ProjectRequest<'_>) -> String {
    let union_members = match (request.symbol_value_member, request.union_members) {
        (Some(_), Some(members)) => members,
        _ => return String::new(),
    };
    let members: Vec<Value> = union_members
        .iter()
        .map(|member| Value::str(member.c_type.clone()))
        .collect();
    render_template_internal(
        "rust_value_type_decl.rs",
        vec![("members".to_string(), Value::Array(members))],
    )
}

/// 容量常量段与「期望 Token」表。
///
/// 终结符 / 非终结符 / 状态数、起始非终结符编号与报错提示文本先落地，
/// 再把每行出错时可能期望的 Token 编号表编码进模板。
fn rust_constants(analysis: &AnalysisResult, mode: &str) -> String {
    let ids = nonterm_ids(&analysis.nonterms);
    let start_id = ids
        .get(analysis.grammar.start.as_str())
        .copied()
        .unwrap_or(0);
    let mut expected_ids: BTreeMap<&str, i32> = BTreeMap::new();
    for (index, terminal) in analysis.terminals.iter().enumerate() {
        expected_ids.insert(terminal.as_str(), index as i32);
    }
    let mut expected_rows: Vec<Value> = Vec::new();
    for row in expected_tokens_by_row(analysis) {
        let row_ids: Vec<i64> = row
            .iter()
            .map(|token| expected_ids.get(token.as_str()).copied().unwrap_or(0) as i64)
            .collect();
        expected_rows.push(Value::Object(vec![("items".to_string(), int_items(&row_ids, 16))]));
    }
    render_template_internal(
        "rust_constants.rs",
        vec![
            ("terminal_count".to_string(), Value::int(analysis.terminals.len() as i64)),
            ("nonterm_count".to_string(), Value::int(analysis.nonterms.len() as i64)),
            ("start_id".to_string(), Value::int(start_id as i64)),
            (
                "state_count".to_string(),
                Value::int(if is_lr_mode(mode) { analysis.state_count() } else { 0 } as i64),
            ),
            ("lookahead_k".to_string(), Value::int(analysis.lookahead_k.max(0) as i64)),
            (
                "lookahead_column_count".to_string(),
                Value::int(analysis.lookahead_columns.len() as i64),
            ),
            ("expected_rows".to_string(), Value::Array(expected_rows)),
            (
                "expected_fallback".to_string(),
                Value::str(rust_string(expected_fallback_text(&analysis.mode))),
            ),
            ("dd".to_string(), Value::bool(is_dd_mode(mode))),
        ],
    )
}

/// Token 类型段（常量 + 名字表），进 token.rs。
fn rust_token_types(
    terminals: &[String],
    aliases: &BTreeMap<String, String>,
) -> String {
    let tokens: Vec<Value> = terminals
        .iter()
        .enumerate()
        .map(|(index, terminal)| {
            Value::Object(vec![
                ("name".to_string(), Value::str(terminal.clone())),
                ("value".to_string(), Value::int(index as i64)),
            ])
        })
        .collect();
    let names: Vec<Value> = terminals
        .iter()
        .map(|terminal| Value::str(rust_string(terminal)))
        .collect();
    let alias_rows: Vec<Value> = aliases
        .iter()
        .map(|entry| {
            Value::Object(vec![
                ("name".to_string(), Value::str(rust_string(entry.0))),
                ("alias".to_string(), Value::str(rust_string(entry.1))),
            ])
        })
        .collect();
    render_template_internal(
        "rust_token_types.rs",
        vec![
            ("tokens".to_string(), Value::Array(tokens)),
            ("invalid_value".to_string(), Value::int(terminals.len() as i64)),
            ("names_count".to_string(), Value::int((terminals.len() + 1) as i64)),
            ("names".to_string(), Value::Array(names)),
            ("aliases".to_string(), Value::Array(alias_rows)),
        ],
    )
}

/// 语义动作分支（LR / LL 共用一套 `apply_action`）。
fn rust_action_cases(
    analysis: &AnalysisResult,
    translate_mode: &str,
    request: &ProjectRequest<'_>,
    file_name: &str,
) -> Result<String> {
    /// 去掉字符串首尾的空格、制表、换行及 C 控制字符（垂直制表、换页）。
    fn trim(text: &str) -> &str {
        text.trim_matches([' ', '\t', '\n', '\r', '\u{0b}', '\u{0c}'])
    }
    let mut rows: Vec<Value> = Vec::new();
    for production in &analysis.productions {
        if production.transform == "left_empty" {
            continue;
        }
        let first = rows.is_empty();
        let mut body: Vec<Value> = Vec::new();
        let mut has_line = false;
        let mut line = 0i64;
        let action = trim(&production.action);
        if !action.is_empty() {
            let union_arg = request.symbol_value_member.map(|symbol_member| {
                let mut spec = UnionValueSpec {
                    symbol_member: Some(symbol_member),
                    lhs_symbol: production.lhs.clone(),
                    slot_symbols: production.rhs.clone(),
                    production_id: production.id,
                };
                if production.transform == "left_continue" && !production.owner.is_empty() {
                    spec.lhs_symbol = production.owner.clone();
                    spec.slot_symbols = Vec::new();
                    spec.slot_symbols.push(production.owner.clone());
                    spec.slot_symbols.extend(production.rhs.iter().cloned());
                }
                spec
            });
            let translated = match translate_action(action, translate_mode, production.rhs.len() as i32, union_arg.as_ref(), false, true, false) {
                Ok(text) => text,
                Err(mut error) => {
                    if error.line == 0 && production.action_line != 0 {
                        error.line = production.action_line;
                    }
                    return Err(error);
                }
            };
            for part in translated.split('\n') {
                let part = trim(part);
                if !part.is_empty() {
                    body.push(Value::str(part));
                }
            }
            has_line = production.action_line != 0;
            line = production.action_line as i64;
        }
        rows.push(Value::Object(vec![
            ("first".to_string(), Value::bool(first)),
            ("id".to_string(), Value::int(production.id as i64)),
            ("has_line".to_string(), Value::bool(has_line)),
            ("line".to_string(), Value::int(line)),
            ("body".to_string(), Value::Array(body)),
            ("file_name".to_string(), Value::str(file_name)),
        ]));
    }
    Ok(render_template_internal(
        "rust_action_cases.rs",
        vec![("cases".to_string(), Value::Array(rows))],
    ))
}

/// 产生式展开分支（只有 LL 用）。
///
/// 把每条产生式摊平成 `rust_expand_cases.rs` 模板需要的步骤序列：
/// 终结符发 `_ITEM_TERMINAL`，非终结符发 `_ITEM_NONTERM`，
/// 左递归消除产生的规则再插入 `_ITEM_LEFT_LOOP` 与 `_ITEM_ACTION_KEEP`。
fn rust_expand_cases(analysis: &AnalysisResult, terminals: &[String]) -> Result<String> {
    let terminal_set: BTreeSet<&str> = terminals.iter().map(|name| name.as_str()).collect();
    let ids = nonterm_ids(&analysis.nonterms);
    let push_call = |steps: &mut Vec<Value>, kind: &str, symbol: String, slot: i32| {
        steps.push(Value::Object(vec![
            ("is_comment".to_string(), Value::bool(false)),
            ("kind".to_string(), Value::str(kind)),
            ("symbol".to_string(), Value::str(symbol)),
            ("slot".to_string(), Value::int(slot as i64)),
        ]));
    };
    let push_symbol = |steps: &mut Vec<Value>, symbol: &str, slot: i32| -> Result<()> {
        if terminal_set.contains(symbol) {
            let index = terminals.iter().position(|name| name == symbol).unwrap_or(0);
            push_call(steps, "_ITEM_TERMINAL", index.to_string(), slot);
            return Ok(());
        }
        let id = match ids.get(symbol) {
            Some(found) => found,
            None => {
                return Err(Error::new(
                    format!("展开步骤里的符号 {} 不在非终结符表中", symbol),
                    0,
                ))
            }
        };
        push_call(steps, "_ITEM_NONTERM", id.to_string(), slot);
        Ok(())
    };
    // 左递归消除后的规则，其循环符号保存在右部最后一位
    let left_loop_symbol = |rhs: &[String]| -> Result<String> {
        let last = match rhs.last() {
            Some(found) => found,
            None => return Err(Error::new("左递归规则右部为空", 0)),
        };
        match ids.get(last.as_str()) {
            Some(found) => Ok(found.to_string()),
            None => Err(Error::new(
                format!("左递归循环符号 {} 不在非终结符表中", last),
                0,
            )),
        }
    };
    let mut rows: Vec<Value> = Vec::new();
    for production in &analysis.productions {
        let rhs = &production.rhs;
        let transform = production.transform.as_str();
        let mut steps: Vec<Value> = Vec::new();
        if transform == "left_base" {
            let base_length = production.base_rhs_length;
            push_call(&mut steps, "_ITEM_LEFT_LOOP", left_loop_symbol(rhs)?, 0);
            push_call(&mut steps, "_ITEM_ACTION_KEEP", production.id.to_string(), 0);
            let mut index = base_length as usize;
            while index > 0 {
                index -= 1;
                push_symbol(&mut steps, &rhs[index], 1 + index as i32)?;
            }
        } else if transform == "left_continue" {
            push_call(&mut steps, "_ITEM_LEFT_LOOP", left_loop_symbol(rhs)?, 0);
            push_call(&mut steps, "_ITEM_ACTION_KEEP", production.id.to_string(), 0);
            let mut index = rhs.len() - 1;
            while index > 0 {
                index -= 1;
                push_symbol(&mut steps, &rhs[index], 2 + index as i32)?;
            }
        } else if transform == "left_empty" {
            steps.push(Value::Object(vec![
                ("is_comment".to_string(), Value::bool(true)),
                ("kind".to_string(), Value::str("")),
                ("symbol".to_string(), Value::str("")),
                ("slot".to_string(), Value::int(0)),
            ]));
        } else {
            push_call(&mut steps, "_ITEM_ACTION", production.id.to_string(), 0);
            let mut index = rhs.len();
            while index > 0 {
                index -= 1;
                push_symbol(&mut steps, &rhs[index], 1 + index as i32)?;
            }
        }
        rows.push(Value::Object(vec![
            ("id".to_string(), Value::int(production.id as i64)),
            ("steps".to_string(), Value::Array(steps)),
        ]));
    }
    Ok(render_template_internal(
        "rust_expand_cases.rs",
        vec![("prods".to_string(), Value::Array(rows))],
    ))
}

/// 本模式的解析主循环入口（`run_loop`）。
fn rust_run_loop(mode: &str) -> String {
    let target = if is_dd_mode(mode) {
        "run_dd_loop"
    } else if is_glr_mode(mode) {
        "run_glr_loop"
    } else if is_lr_mode(mode) {
        "run_lr_loop"
    } else {
        "run_ll_loop"
    };
    render_template_internal(
        "rust_run_loop.rs",
        vec![("target".to_string(), Value::str(target))],
    )
}

/// `%import` 展开成的 `use NAME;` 行；列表为空时给空串。
fn rust_import_lines(request: &ProjectRequest<'_>) -> String {
    let imports = match request.imports {
        Some(imports) if !imports.is_empty() => imports,
        _ => return String::new(),
    };
    let items: Vec<Value> = imports.iter().map(|name| Value::str(name.clone())).collect();
    render_template_internal(
        "rust_import_lines.rs",
        vec![("imports".to_string(), Value::Array(items))],
    )
}

/// `%package` 在产物里留下的注释（Rust 没有 package / namespace）。
fn rust_package_comment(request: &ProjectRequest<'_>) -> String {
    if request.package_name.is_empty() {
        return String::new();
    }
    render_template_internal(
        "rust_package_comment.rs",
        vec![
            ("package".to_string(), Value::str(&request.package_name)),
            ("crate".to_string(), Value::str(crate_name(request))),
        ],
    )
}

/// 词法器各段的替换表。
struct RustLexerBlocks {
    string_block: String,
    match_block: String,
    number_block: String,
    identifier_block: String,
}

/// 组装词法器各段（按文法声明决定哪几块要发）。
///
/// 字符串 / 数字 / 标识符内建块只在对应 Token 没被 `%token` 或 `%token regex`
/// 覆盖时发出；正则循环与 commit 循环只在声明了相应规则时插入。
fn build_rust_lexer_blocks(request: &ProjectRequest<'_>) -> RustLexerBlocks {
    let empty_token_defs = BTreeMap::new();
    let token_defs = request.token_defs.unwrap_or(&empty_token_defs);
    let empty_lex = LexSpec::default();
    let lex_spec = request.lex_spec.unwrap_or(&empty_lex);
    let overridden =
        |name: &str| token_defs.contains_key(name) || lex_spec.regex.contains_key(name);
    let string_block = if !overridden("STRING") {
        load_template("rust_lexer_string.rs").as_str().to_string()
    } else {
        String::new()
    };
    let regex_loop = if !lex_spec.regex.is_empty() {
        load_template("rust_lexer_regex_loop_dfa.rs").as_str().to_string()
    } else {
        String::new()
    };
    let commit_loop = if !lex_spec.commits.is_empty() {
        load_template("rust_lexer_commit_loop_dfa.rs")
        .as_str()
        .to_string()
    } else {
        String::new()
    };
    let match_block = render_template_internal(
        "rust_lexer_match.rs",
        vec![
            ("lex_regex_loop".to_string(), Value::str(&regex_loop)),
            ("lex_commit_loop".to_string(), Value::str(&commit_loop)),
        ],
    );
    let number_block = if !overridden("NUMBER") {
        load_template("rust_lexer_number.rs").as_str().to_string()
    } else {
        String::new()
    };
    let identifier_block = if lex_spec.identifier.is_some() {
        load_template("rust_lexer_identifier_dfa_scan.rs")
        .as_str()
        .to_string()
    } else if !overridden("VARIABLE") {
        load_template("rust_lexer_identifier.rs").as_str().to_string()
    } else {
        String::new()
    };
    RustLexerBlocks {
        string_block,
        match_block,
        number_block,
        identifier_block,
    }
}

/// 组装词法器（解析与词法模式共用同一份模板）。
fn rust_lexer_text(request: &ProjectRequest<'_>) -> String {
    let blocks = build_rust_lexer_blocks(request);
    let empty_lex = LexSpec::default();
    let lex_spec = request.lex_spec.unwrap_or(&empty_lex);
    render_template_internal(
        "rust_lexer.rs",
        vec![
            ("post_lex".to_string(), Value::str(&lex_spec.post_lex)),
            ("lex_string_block".to_string(), Value::str(&blocks.string_block)),
            ("lex_match_block".to_string(), Value::str(&blocks.match_block)),
            ("lex_number_block".to_string(), Value::str(&blocks.number_block)),
            ("lex_identifier_block".to_string(), Value::str(&blocks.identifier_block)),
        ],
    )
}

/// 取 %code … %endcode 的正文（带前后行标记）。
fn rust_user_code(request: &ProjectRequest<'_>, file_name: &str) -> String {
    let lines = match request.lines.as_ref() {
        Some(lines) if lines.user_blocks.len() == lines.user_block_lines.len() => lines,
        _ => return request.user_code.clone(),
    };
    let mut blocks: Vec<Value> = Vec::new();
    for index in 0..lines.user_blocks.len() {
        let block = &lines.user_blocks[index];
        if block.is_empty() {
            continue;
        }
        blocks.push(Value::str(with_line_markers(
            block,
            lines.user_block_lines[index],
            "",
            file_name,
        )));
    }
    if blocks.is_empty() {
        return String::new();
    }
    render_value_template(
        "rust_user_code.rs",
        vec![("blocks".to_string(), Value::Array(blocks))],
    )
}

/// 关键字表段（只有 %identifier 声明时才发）。
fn rust_keyword_section(request: &ProjectRequest<'_>) -> String {
    let empty_token_defs = BTreeMap::new();
    let token_defs = request.token_defs.unwrap_or(&empty_token_defs);
    let empty_lex = LexSpec::default();
    let lex_spec = request.lex_spec.unwrap_or(&empty_lex);
    if lex_spec.identifier.is_none() {
        return String::new();
    }
    let mut rows: Vec<Value> = Vec::new();
    for entry in token_defs.iter() {
        for literal in entry.1 {
            let bytes = literal.as_bytes();
            let mut identifier = !literal.is_empty()
                && (bytes[0].is_ascii_alphabetic() || bytes[0] == b'_');
            let mut index = 1;
            while identifier && index < bytes.len() {
                identifier = bytes[index].is_ascii_alphanumeric() || bytes[index] == b'_';
                index += 1;
            }
            if !identifier {
                continue;
            }
            rows.push(Value::Object(vec![
                ("literal".to_string(), Value::str(rust_string(literal))),
                ("token".to_string(), Value::str(entry.0.clone())),
            ]));
        }
    }
    render_template_internal(
        "rust_lexer_keyword.rs",
        vec![("rows".to_string(), Value::Array(rows))],
    )
}

/// %class_body 正文（插成一段 `impl Parser { ... }`）。
fn rust_class_body(request: &ProjectRequest<'_>) -> String {
    let body = match request.class_body {
        Some(body) if !body.is_empty() => body,
        _ => return String::new(),
    };
    render_template_internal(
        "rust_class_body.rs",
        vec![(
            "body".to_string(),
            Value::str(with_line_markers(body, request.class_body_line + 1, "    ", "parser.rs")),
        )],
    )
}

/// 组装 parser.rs（解析模式）。
fn build_parser_rs(
    request: &mut ProjectRequest<'_>,
    mode: &str,
    analysis: &AnalysisResult,
) -> Result<String> {
    let info = rust_value_info(request);
    let terminals = &analysis.terminals;
    let mut max_slots = 4usize;
    for production in &analysis.productions {
        max_slots = max_slots.max(production.rhs.len() + 3);
    }
    // Rust 词法器固定使用生成期 DFA。
    let dfa = build_rust_lex_dfa(request)?;
    let use_dfa = true;
    // 与 C++ 一致：parserRs 回写 rustDfaActive，供 cargoToml / 模板判断
    request.rust_dfa_active = use_dfa;
    // 词法表与分析表分段拼装：按解析模式选择 LR / LL 分析表，
    // 再按需追加语法树、GLR 冲突、Earley/CYK 图表与 DD 递归下降表。
    let mut tables = rust_lex_tables(request, terminals, &dfa);
    tables.push_str(&render_template_internal(
        "rust_section_marker.txt",
        vec![("title".to_string(), Value::str("分析表"))],
    ));
    if is_lr_mode(mode) {
        tables.push_str(&rust_lr_tables(analysis)?);
    } else {
        tables.push_str(&rust_ll_tables(analysis)?);
    }
    if !is_lr_mode(mode) {
        tables.push_str(&render_template_internal(
            "rust_section_marker.txt",
            vec![("title".to_string(), Value::str("语法树表"))],
        ));
        tables.push_str(&rust_tree_tables(analysis)?);
    }
    if is_glr_mode(mode) {
        tables.push_str(&rust_glr_tables(analysis));
        if mode == "earley" || mode == "cyk" {
            tables.push_str(&rust_chart_tables(analysis));
        }
    }
    if is_dd_mode(mode) {
        tables.push_str(&rust_dd_tables(analysis));
    }
    tables.push_str(&rust_misc_tables(request, analysis));

    let translate_mode = if is_dd_mode(mode) {
        "dd"
    } else if is_lr_mode(mode) {
        analysis.mode.as_str()
    } else {
        "ll1"
    };
    let action_cases = rust_action_cases(analysis, translate_mode, request, "parser.rs")?;
    // `rust_lr_action.rs` 是产物正文（自带换行），走 renderValues 别收尾。
    let mut lr_text = render_template_internal(
        "rust_lr_action.rs",
        vec![
            ("value_type".to_string(), Value::str(&info.type_text)),
            ("lr_action_cases".to_string(), Value::str(&action_cases)),
        ],
    );
    let mut ll_text = String::new();
    let mut dd_text = String::new();
    if is_dd_mode(mode) {
        // DD：动作分支 + 带回溯的递归下降驱动（不建表，直接照文法走）
        dd_text = render_template_internal(
            "rust_dd.rs",
            vec![("value_type".to_string(), Value::str(&info.type_text))],
        );
    } else if is_glr_mode(mode) {
        // GLR：动作分支 + 图结构栈驱动（替代 LR 的分析栈驱动）
        lr_text.push_str(&render_template_internal(
            "rust_glr.rs",
            vec![
                ("value_type".to_string(), Value::str(&info.type_text)),
                (
                    "post_tokens".to_string(),
                    Value::bool(
                        request
                            .lex_spec
                            .map(|lex| !lex.post_tokens.is_empty())
                            .unwrap_or(false),
                    ),
                ),
                ("chart".to_string(), Value::bool(mode == "earley" || mode == "cyk")),
            ],
        ));
        if mode == "earley" || mode == "cyk" {
            lr_text.push_str(&render_template_internal(
                "rust_chart.rs",
                vec![("earley".to_string(), Value::bool(mode == "earley"))],
            ));
        }
    } else if is_lr_mode(mode) {
        lr_text.push_str(&render_template_internal(
            "rust_lr.rs",
            vec![
                ("value_type".to_string(), Value::str(&info.type_text)),
                ("lr_incremental".to_string(), Value::bool(true)),
            ],
        ));
    } else {
        ll_text = render_template_internal(
            "rust_ll.rs",
            vec![
                (
                    "ll_expand_cases".to_string(),
                    Value::str(rust_expand_cases(analysis, terminals)?),
                ),
            ],
        );
    }

    let mut constants = rust_value_type_decl(request);
    constants.push_str(&rust_constants(analysis, mode));

    let lr_incremental_mode = is_lr_mode(mode) && !is_glr_mode(mode);
    let incremental_mode =
        lr_incremental_mode || is_dd_mode(mode) || (!is_lr_mode(mode) && !is_lex_mode(mode));
    // DFA 模式下 helpers 不生成 regex 函数，改为附加按表扫描的辅助函数。
    let mut lexer_helpers = render_template_internal(
        "rust_lexer_helpers.rs",
        vec![("dfa".to_string(), Value::bool(use_dfa))],
    );
    lexer_helpers.push_str(&dfa.skip_helpers);
    let empty_lex = LexSpec::default();
    let lex_spec = request.lex_spec.unwrap_or(&empty_lex);
    let engine = render_template_internal(
        "rust_engine.rs",
        vec![
            ("post_tokens".to_string(), Value::str(&lex_spec.post_tokens)),
            ("mode_name".to_string(), Value::str(mode_label_text(mode))),
            ("max_stack_depth".to_string(), Value::int(request.max_stack_depth.unwrap_or(0) as i64)),
            ("max_errors".to_string(), Value::int(request.max_errors.unwrap_or(8) as i64)),
            (
                "error_recovery_tokens".to_string(),
                Value::int(request.error_recovery_tokens.unwrap_or(3) as i64),
            ),
            ("value_slots".to_string(), Value::int(max_slots as i64)),
            ("constants".to_string(), Value::str(&constants)),
            ("tables".to_string(), Value::str(&tables)),
            ("lexer_helpers".to_string(), Value::str(&lexer_helpers)),
            ("value_helpers".to_string(), Value::str(rust_value_helpers(request, terminals))),
            ("keyword_method".to_string(), Value::str(rust_keyword_section(request))),
            ("glr".to_string(), Value::bool(is_glr_mode(mode))),
            ("dd".to_string(), Value::bool(is_dd_mode(mode))),
            ("incremental".to_string(), Value::bool(incremental_mode)),
            ("lr_incremental".to_string(), Value::bool(lr_incremental_mode)),
            ("run_loop".to_string(), Value::str(rust_run_loop(mode))),
            ("lexer".to_string(), Value::str(rust_lexer_text(request))),
            ("lr".to_string(), Value::str(&lr_text)),
            ("ll".to_string(), Value::str(&ll_text)),
            ("dd_body".to_string(), Value::str(&dd_text)),
            ("value_type".to_string(), Value::str(&info.type_text)),
        ],
    );

    Ok(render_template_internal(
        "rust_parser.rs",
        vec![
            ("mode_name".to_string(), Value::str(mode_label_text(mode))),
            ("package_comment".to_string(), Value::str(rust_package_comment(request))),
            ("imports".to_string(), Value::str(rust_import_lines(request))),
            ("user_code".to_string(), Value::str(rust_user_code(request, "parser.rs"))),
            ("engine".to_string(), Value::str(&engine)),
            ("class_body".to_string(), Value::str(rust_class_body(request))),
            ("dfa".to_string(), Value::bool(true)),
        ],
    ))
}

/// 「动作来自 .gram 第 N 行」的注释行；行号 0 返回空串。
pub fn grammar_line_marker(line_number: usize) -> String {
    if line_number == 0 {
        return String::new();
    }
    render_template_internal(
        "rust_line_marker.rs",
        vec![("line".to_string(), Value::int(line_number as i64))],
    )
}

/// %code / %class_body 正文的行号注释包装。
pub fn with_line_markers(
    body: &str,
    line_number: usize,
    indent: &str,
    file_name: &str,
) -> String {
    let mut text = body.to_string();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    render_template_internal(
        "rust_with_line_markers.rs",
        vec![
            ("has_line".to_string(), Value::bool(line_number != 0)),
            ("line".to_string(), Value::int(line_number as i64)),
            ("indent".to_string(), Value::str(indent)),
            ("body".to_string(), Value::str(text)),
            ("file_name".to_string(), Value::str(file_name)),
        ],
    )
}

/// 生成解析产物 parser.rs 的正文。
///
/// 产物正文由内联模板渲染，词法 DFA、分析表、语义动作翻译与行号标记均在此
/// 阶段组装完毕；调用方拿到正文后再写盘。
///
/// # Errors
/// 正则 DFA 编译失败、动作翻译失败，或分析表数据不一致时返回 `Error`。
pub fn parser_rs(
    request: &mut ProjectRequest<'_>,
    mode: &str,
    analysis: &AnalysisResult,
) -> Result<String> {
    build_parser_rs(request, mode, analysis)
}

/// 生成 token.rs 的正文。
pub fn token_rs(request: &ProjectRequest<'_>, terminals: &[String]) -> String {
    let info = rust_value_info(request);
    let empty_aliases = BTreeMap::new();
    let aliases = request
        .lex_spec
        .map(|lex| &lex.token_aliases)
        .unwrap_or(&empty_aliases);
    render_template_internal(
        "rust_token.rs",
        vec![
            ("package_comment".to_string(), Value::str(rust_package_comment(request))),
            ("value_type".to_string(), Value::str(&info.token_type_text)),
            ("token_types".to_string(), Value::str(rust_token_types(terminals, aliases))),
        ],
    )
}

/// 演示 main 里的 %commit + location 打印片段（Rust）。
fn rust_demo_commit_print(request: &ProjectRequest<'_>) -> String {
    let empty_lex = LexSpec::default();
    let lex_spec = request.lex_spec.unwrap_or(&empty_lex);
    if lex_spec.commits.is_empty() {
        return String::new();
    }
    // 纯静态片段，但正文里有 {# #} 说明块：要过一遍引擎把注释收掉
    render_template_internal("rust_demo_commit_print.rs", vec![])
}

/// 生成 main.rs 正文（%main 正文或内建 demo）。
pub fn main_rs(request: &ProjectRequest<'_>, mode: &str, main_body: &str) -> String {
    let body = if !main_body.is_empty() {
        render_template_internal(
            "rust_main_body.rs",
            vec![("body".to_string(), Value::str(main_body))],
        )
    } else if is_glr_mode(mode) {
        let print = if request.tree {
            "    for index in 0..engine.glr_result_count()\n\
             \x20   {\n\
             \x20       println!(\"结果[{}] 语法树:\", index);\n\
             \x20       if let Some(tree) = engine.glr_tree(index)\n\
             \x20       {\n\
             \x20           tree.print();\n\
             \x20       }\n\
             \x20   }\n"
                .to_string()
        } else {
            "    for index in 0..engine.glr_result_count()\n\
             \x20   {\n\
             \x20       if let Some(value) = engine.glr_result(index)\n\
             \x20       {\n\
             \x20           println!(\"结果[{}]: {:?}\", index, value);\n\
             \x20       }\n\
             \x20   }\n"
                .to_string()
        };
        render_template_internal(
            "rust_glr_demo_main.rs",
            vec![
                (
                    "glr_run".to_string(),
                    Value::str(if request.tree {
                        "engine.run_glr_tree(&input_text)"
                    } else {
                        "engine.run_glr(&input_text)"
                    }),
                ),
                ("glr_print".to_string(), Value::str(print)),
                ("demo_commits".to_string(), Value::str(rust_demo_commit_print(request))),
            ],
        )
    } else {
        render_template_internal(
            "rust_demo_main.rs",
            vec![
                ("tree".to_string(), Value::bool(request.tree)),
                ("dd".to_string(), Value::bool(is_dd_mode(mode))),
                ("demo_commits".to_string(), Value::str(rust_demo_commit_print(request))),
            ],
        )
    };
    render_template_internal(
        "rust_main.rs",
        vec![
            ("mode_name".to_string(), Value::str(mode_label_text(mode))),
            ("imports".to_string(), Value::str(rust_import_lines(request))),
            ("main_body".to_string(), Value::str(body)),
        ],
    )
}

/// 生成词法模式 main.rs 正文。
pub fn lexer_main_rs(request: &ProjectRequest<'_>, main_body: &str) -> String {
    let body = if !main_body.is_empty() {
        render_template_internal(
            "rust_main_body.rs",
            vec![("body".to_string(), Value::str(main_body))],
        )
    } else {
        load_template("rust_lex_demo_main.rs").as_str().to_string()
    };
    render_template_internal(
        "rust_lex_main.rs",
        vec![
            ("mode_name".to_string(), Value::str("LEX(词法模式)")),
            ("imports".to_string(), Value::str(rust_import_lines(request))),
            ("main_body".to_string(), Value::str(body)),
        ],
    )
}

/// 生成词法模式 parser.rs 正文。
///
/// 先编译正则得到 DFA 数据，再拼装词法表、扫描辅助函数与引擎模板。
///
/// # Errors
/// 正则 DFA 编译失败或分析表数据不一致时返回 `Error`。
pub fn lexer_rs(request: &mut ProjectRequest<'_>, terminals: &[String]) -> Result<String> {
    let dfa = build_rust_lex_dfa(request)?;
    let use_dfa = true;
    // 与 C++ 一致：lexerRs 回写 rustDfaActive，供 cargoToml 判断
    request.rust_dfa_active = use_dfa;
    let tables = rust_lex_tables(request, terminals, &dfa);
    let mut lexer_helpers = render_template_internal(
        "rust_lexer_helpers.rs",
        vec![("dfa".to_string(), Value::bool(use_dfa))],
    );
    lexer_helpers.push_str(&dfa.skip_helpers);
    let engine = render_template_internal(
        "rust_lex_engine.rs",
        vec![
            (
                "constants".to_string(),
                Value::str(render_template_internal(
                    "rust_lex_constants.rs",
                    vec![("terminal_count".to_string(), Value::int(terminals.len() as i64))],
                )),
            ),
            ("tables".to_string(), Value::str(&tables)),
            ("lexer_helpers".to_string(), Value::str(&lexer_helpers)),
            ("value_helpers".to_string(), Value::str(rust_value_helpers(request, terminals))),
            ("keyword_method".to_string(), Value::str(rust_keyword_section(request))),
            ("max_errors".to_string(), Value::int(request.max_errors.unwrap_or(8) as i64)),
            ("lexer".to_string(), Value::str(rust_lexer_text(request))),
        ],
    );
    Ok(render_template_internal(
        "rust_parser.rs",
        vec![
            ("mode_name".to_string(), Value::str("LEX(词法模式)")),
            ("package_comment".to_string(), Value::str(rust_package_comment(request))),
            ("imports".to_string(), Value::str(rust_import_lines(request))),
            ("user_code".to_string(), Value::str(rust_user_code(request, "parser.rs"))),
            ("engine".to_string(), Value::str(&engine)),
            ("class_body".to_string(), Value::str(rust_class_body(request))),
            ("dfa".to_string(), Value::bool(use_dfa)),
        ],
    ))
}

/// crate 名（%package 的 `.` 换成 `_`；没写时是 parser_demo）。
pub fn crate_name(request: &ProjectRequest<'_>) -> String {
    if request.package_name.is_empty() {
        return "parser_demo".to_string();
    }
    request.package_name.replace('.', "_")
}

/// 生成 Cargo.toml 正文（dfa 标志由调用方按 parser_rs 的实际路径预先设置）。
pub fn cargo_toml(request: &ProjectRequest<'_>) -> String {
    render_template_internal(
        "rust_cargo.toml",
        vec![
            ("package_name".to_string(), Value::str(crate_name(request))),
            ("dfa".to_string(), Value::bool(request.rust_dfa_active)),
        ],
    )
}

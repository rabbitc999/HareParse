//! C# 语言后端：生成期只换语法，产物正文交给 `templates/csharp_*.tmpl` 渲染。
//!
//! 对应 C++ `code_gen_csharp.cpp`。产物片段一律走模板渲染；不走模板的是
//! `cs_string()`（字符串字面量转义器，产出的是「值」）与 `with_line_markers`
//! （纯字符串拼接）。工程组装（Parser.cs / Token.cs / Program.cs /
//! parser.csproj 的落盘管线）随 #28。

use crate::action_translator::{translate_action, UnionValueSpec};
use crate::analysis::{expected_fallback_text, expected_tokens_by_row, lookahead_key_of, AnalysisResult};
use crate::analysis_mode::{is_dd_mode, is_glr_mode, is_lr_mode, mode_label_text};
use crate::code_gen::{render_template_internal, render_value_template};
use crate::error::Result;
use crate::grammar_types::{blank_chars, literal_can_start_blank, LexSpec, UnionMember};
use crate::project::ProjectRequest;
use crate::template_engine::Value;
use crate::utils::load_template;
use std::collections::{BTreeMap, BTreeSet};

/// 生成 C# 字符串字面量（控制字符转成 \u 转义）。
/// 与 C++ 一致按字节遍历：>= 0x20 的字节（含多字节 UTF-8）原样保留。
fn cs_string(text: &str) -> String {
    let mut out: Vec<u8> = Vec::with_capacity(text.len() + 2);
    out.push(b'"');
    for raw in text.bytes() {
        match raw {
            b'\\' => out.extend_from_slice(b"\\\\"),
            b'"' => out.extend_from_slice(b"\\\""),
            b'\n' => out.extend_from_slice(b"\\n"),
            b'\r' => out.extend_from_slice(b"\\r"),
            b'\t' => out.extend_from_slice(b"\\t"),
            _ => {
                if raw < 0x20 {
                    out.extend_from_slice(format!("\\u{:04x}", raw).as_bytes());
                } else {
                    out.push(raw);
                }
            }
        }
    }
    out.push(b'"');
    String::from_utf8(out).expect("cs_string 输出保持合法 UTF-8")
}

/// 字面量在 C# 里占几个 char（UTF-16 代码单元；代理对占 2）。
fn cs_char_count(text: &str) -> usize {
    text.chars().map(|ch| if (ch as u32) > 0xFFFF { 2 } else { 1 }).sum()
}

/// 一维整数表 → C# 数组字面量（每 perLine 个换行 + indent）。
fn cs_int_array(values: &[i64], indent: &str, per_line: usize) -> String {
    let items: Vec<Value> = values
        .iter()
        .enumerate()
        .map(|(index, value)| {
            let sep = if index == 0 {
                String::new()
            } else if index % per_line == 0 {
                format!(",\n{}", indent)
            } else {
                ", ".to_string()
            };
            Value::Object(vec![
                ("sep".to_string(), Value::str(sep)),
                ("value".to_string(), Value::int(*value)),
            ])
        })
        .collect();
    render_value_template(
        "csharp_int_array.txt",
        vec![("values".to_string(), Value::Array(items))],
    )
}

/// 二维整数表（锯齿数组字面量）。
fn cs_int_rows(rows: &[Vec<i64>], indent: &str) -> String {
    // C# 的锯齿数组初始化器里，每个元素都要显式 new（`{{1,2}}` 不合法）
    let lines: Vec<Value> = rows
        .iter()
        .map(|row| {
            Value::Object(vec![
                ("indent".to_string(), Value::str(format!("{}    ", indent))),
                (
                    "cells".to_string(),
                    Value::str(cs_int_array(row, &format!("{}     ", indent), 12)),
                ),
            ])
        })
        .collect();
    render_value_template(
        "csharp_int_rows.txt",
        vec![
            ("rows".to_string(), Value::Array(lines)),
            ("indent".to_string(), Value::str(indent)),
        ],
    )
}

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

/// 语义值类型信息。
struct CsValueInfo {
    type_text: String,
    is_union: bool,
    is_object: bool,
}

/// 取语义值类型信息（%union > %value_type > 缺省 object）。
fn cs_value_info(request: &ProjectRequest<'_>) -> CsValueInfo {
    if request.symbol_value_member.is_some() {
        return CsValueInfo {
            type_text: "ParserValue".to_string(),
            is_union: true,
            is_object: false,
        };
    }
    if let Some(value_type) = request.value_type {
        return CsValueInfo {
            type_text: value_type.to_string(),
            is_union: false,
            is_object: false,
        };
    }
    CsValueInfo {
        type_text: "object".to_string(),
        is_union: false,
        is_object: true,
    }
}

/// 取 %union 成员的「类型原文」（成员名后的类型部分）。
fn union_member_type(member: &UnionMember) -> String {
    let text = &member.c_type;
    if text.len() >= member.name.len()
        && text[text.len() - member.name.len()..] == member.name
    {
        let mut head = &text[..text.len() - member.name.len()];
        head = head.trim_end_matches([' ', '\t', '\r', '\n']);
        return head.to_string();
    }
    text.clone()
}

/// 取符号绑定的 %union 成员（名字 + 类型）。
fn symbol_member_type(request: &ProjectRequest<'_>, symbol: &str) -> Option<(String, String)> {
    let symbol_value_member = request.symbol_value_member?;
    let union_members = request.union_members?;
    let member = symbol_value_member.get(symbol)?;
    for item in union_members {
        if &item.name == member {
            return Some((item.name.clone(), union_member_type(item)));
        }
    }
    None
}

/// 这个 C# 类型能不能直接装下字符串。
fn cs_text_carrier(type_text: &str) -> bool {
    matches!(type_text, "string" | "String" | "object" | "Object")
}

/// 这个 C# 类型是不是能装下数值的值类型。
fn cs_numeric_type(type_text: &str) -> bool {
    matches!(
        type_text,
        "sbyte" | "byte"
            | "short"
            | "ushort"
            | "int"
            | "uint"
            | "long"
            | "ulong"
            | "char"
            | "float"
            | "double"
            | "decimal"
    )
}

/// 生成 `_newValue` / `_valueFromText` / `_valueFromNumber` 三个静态方法。
fn cs_value_helpers(request: &ProjectRequest<'_>, terminals: &[String]) -> String {
    let info = cs_value_info(request);
    let type_text = &info.type_text;

    // %union：能装字符串的成员各来一条 `case`（词素直接塞进对应字段）
    let mut text_cases: Vec<Value> = Vec::new();
    if info.is_union {
        if let Some(symbol_value_member) = request.symbol_value_member {
            for entry in symbol_value_member.iter() {
                let (member, member_type) = match symbol_member_type(request, entry.0) {
                    Some(found) => found,
                    None => continue,
                };
                if !cs_text_carrier(&member_type) {
                    continue;
                }
                let kind = match terminals.iter().position(|name| name == entry.0) {
                    Some(found) => found,
                    None => continue,
                };
                text_cases.push(Value::Object(vec![
                    ("id".to_string(), Value::int(kind as i64)),
                    ("member".to_string(), Value::str(member)),
                ]));
            }
        }
    }

    let (has_number_member, number_member, number_member_type) =
        match symbol_member_type(request, "NUMBER") {
            Some((member, member_type)) if cs_numeric_type(&member_type) => {
                (true, member, member_type)
            }
            _ => (false, String::new(), String::new()),
        };

    // 三个「怎么造值」的表达式：语言分支留在 Rust，产物里的措辞交给模板
    let new_value_expr = if info.is_union {
        "new ParserValue()".to_string()
    } else {
        format!("default({})", type_text)
    };

    let from_text_expr = if cs_text_carrier(type_text) {
        "text".to_string()
    } else if type_text == "char" {
        "(text.Length == 0) ? (char) 0 : text[0]".to_string()
    } else if cs_numeric_type(type_text) {
        format!("({}) 0", type_text)
    } else {
        format!("default({})", type_text)
    };

    let from_number_expr = if cs_numeric_type(type_text) {
        format!("({}) number", type_text)
    } else if info.is_object {
        "isFloat ? (object) number\n                       : (object) (int) number".to_string()
    } else if cs_text_carrier(type_text) {
        "number.ToString(System.Globalization.CultureInfo.InvariantCulture)".to_string()
    } else {
        format!("default({})", type_text)
    };

    render_template_internal(
        "csharp_value_helpers.cs",
        vec![
            ("value_type".to_string(), Value::str(type_text)),
            ("new_value_expr".to_string(), Value::str(&new_value_expr)),
            ("is_union".to_string(), Value::bool(info.is_union)),
            ("text_cases".to_string(), Value::Array(text_cases)),
            ("from_text_expr".to_string(), Value::str(&from_text_expr)),
            ("has_number_member".to_string(), Value::bool(has_number_member)),
            ("number_member".to_string(), Value::str(&number_member)),
            ("number_member_type".to_string(), Value::str(&number_member_type)),
            ("from_number_expr".to_string(), Value::str(&from_number_expr)),
        ],
    )
}

/// ACTION / GOTO / 产生式元数据（LR 家族共用）。
fn cs_lr_tables(analysis: &AnalysisResult) -> String {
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
        lhs.push(ids[production.lhs.as_str()] as i64);
    }
    let has_lookahead = analysis.lookahead_k > 1;
    let mut reduce_text = String::new();
    let mut lookahead_code = String::new();
    let mut lookahead_column = String::new();
    if has_lookahead {
        let column_count = analysis.lookahead_columns.len();
        let mut terminal_ids: BTreeMap<&str, i32> = BTreeMap::new();
        for (index, terminal) in analysis.terminals.iter().enumerate() {
            terminal_ids.insert(terminal.as_str(), index as i32);
        }
        let mut reduces: Vec<Vec<i64>> = Vec::new();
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
                code += terminal_ids[symbol.as_str()] as i64 * scale;
                scale *= base;
            }
            codes.push((code, column));
        }
        codes.sort();
        let mut code_list: Vec<i64> = Vec::new();
        let mut column_list: Vec<i64> = Vec::new();
        for (code, column) in &codes {
            code_list.push(*code);
            column_list.push(*column as i64);
        }
        reduce_text = cs_int_rows(&reduces, "    ");
        lookahead_code = cs_int_array(&code_list, "        ", 12);
        lookahead_column = cs_int_array(&column_list, "        ", 16);
    }
    render_template_internal(
        "csharp_lr_tables.cs",
        vec![
            ("action".to_string(), Value::str(cs_int_rows(&actions, "    "))),
            ("goto_table".to_string(), Value::str(cs_int_rows(&gotos, "    "))),
            ("has_lookahead".to_string(), Value::bool(has_lookahead)),
            ("reduce".to_string(), Value::str(&reduce_text)),
            ("lookahead_code".to_string(), Value::str(&lookahead_code)),
            ("lookahead_column".to_string(), Value::str(&lookahead_column)),
            ("production_length".to_string(), Value::str(cs_int_array(&lengths, "        ", 16))),
            ("production_lhs".to_string(), Value::str(cs_int_array(&lhs, "        ", 16))),
        ],
    )
}

/// GLR 冲突候选与图表数据：ACTION 主动作仍由 LR 表提供。
fn cs_glr_tables(analysis: &AnalysisResult) -> String {
    let term_count = analysis.terminals.len();
    let state_count = analysis.state_count();
    let cell_count = state_count * term_count;
    let mut term_ids: BTreeMap<&str, usize> = BTreeMap::new();
    for (index, terminal) in analysis.terminals.iter().enumerate() {
        term_ids.insert(terminal.as_str(), index);
    }
    let mut starts = vec![0i64; cell_count];
    let mut counts = vec![0i64; cell_count];
    let mut data: Vec<i64> = Vec::new();
    for entry in &analysis.glr_alternatives {
        let column = match term_ids.get(entry.0 .1.as_str()) {
            Some(found) => *found,
            None => continue,
        };
        let cell = entry.0 .0 as usize * term_count + column;
        if cell >= cell_count || entry.1.len() < 2 {
            continue;
        }
        starts[cell] = data.len() as i64;
        for action in entry.1.iter().skip(1) {
            let value = match action.kind {
                crate::analysis::LrActionKind::Shift => action.value as i64 + 1,
                crate::analysis::LrActionKind::Reduce => -(action.value as i64) - 1,
                crate::analysis::LrActionKind::Accept => 2147483647,
            };
            data.push(value);
            counts[cell] += 1;
        }
    }
    // 接受状态由增广产生式 S' -> S . 触发；进入该状态的边符号是用户起始符号 S。
    let mut start_symbol = analysis.grammar.start.clone();
    if let Some(start_rules) = analysis.grammar.rules.get(&analysis.grammar.start) {
        if let Some(first_rule) = start_rules.first() {
            if let Some(front) = first_rule.rhs.first() {
                start_symbol = front.clone();
            }
        }
    }
    let mut start_id = term_count as i64;
    for (index, nonterm) in analysis.nonterms.iter().enumerate() {
        if *nonterm == start_symbol {
            start_id = term_count as i64 + index as i64;
            break;
        }
    }
    render_template_internal(
        "csharp_glr_tables.cs",
        vec![
            ("start_symbol".to_string(), Value::int(start_id)),
            ("extra_start".to_string(), Value::str(cs_int_array(&starts, "        ", 16))),
            ("extra_count".to_string(), Value::str(cs_int_array(&counts, "        ", 16))),
            ("extra_data".to_string(), Value::str(cs_int_array(&data, "        ", 16))),
        ],
    )
}

/// Earley 原文法表 / CYK CNF 表。
fn cs_chart_tables(analysis: &AnalysisResult) -> String {
    let chart = crate::analysis::build_chart_grammar(analysis);
    let array = |values: &[i64]| cs_int_array(values, "        ", 16);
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
        "csharp_chart_tables.cs",
        vec![
            ("start".to_string(), Value::int(chart.start_nonterm as i64)),
            ("production_count".to_string(), Value::int(chart.lhs.len() as i64)),
            ("accepts_empty".to_string(), Value::bool(chart.accepts_empty)),
            ("lhs".to_string(), Value::str(array(&to_i64(&chart.lhs)))),
            ("rhs_start".to_string(), Value::str(array(&to_i64(&chart.rhs_start)))),
            ("rhs_length".to_string(), Value::str(array(&to_i64(&chart.rhs_length)))),
            ("rhs_symbols".to_string(), Value::str(array(&to_i64(&chart.rhs_symbols)))),
            ("unary_lhs".to_string(), Value::str(array(&unary_lhs))),
            ("unary_token".to_string(), Value::str(array(&unary_token))),
            ("binary_lhs".to_string(), Value::str(array(&binary_lhs))),
            ("binary_left".to_string(), Value::str(array(&binary_left))),
            ("binary_right".to_string(), Value::str(array(&binary_right))),
        ],
    )
}

/// 预测分析表与左递归空尾标记表（LL）。
fn cs_ll_tables(analysis: &AnalysisResult) -> String {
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
    let mut lookahead_code = String::new();
    let mut lookahead_column = String::new();
    let has_lookahead = k >= 2;
    if has_lookahead {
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
                code += terminal_ids[symbol.as_str()] as i64 * scale;
                scale *= base;
            }
            codes.push((code, column));
        }
        codes.sort();
        let mut code_list: Vec<i64> = Vec::new();
        let mut column_list: Vec<i64> = Vec::new();
        for (code, column) in &codes {
            code_list.push(*code);
            column_list.push(*column as i64);
        }
        lookahead_code = cs_int_array(&code_list, "        ", 12);
        lookahead_column = cs_int_array(&column_list, "        ", 16);
    }
    let has_follow = k != 0;
    let mut ll_follow = String::new();
    if has_follow {
        let mut follow_rows: Vec<Vec<i64>> = Vec::new();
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
        ll_follow = cs_int_rows(&follow_rows, "    ");
    }
    render_template_internal(
        "csharp_ll_tables.cs",
        vec![
            ("ll_table".to_string(), Value::str(cs_int_rows(&table, "    "))),
            ("has_lookahead".to_string(), Value::bool(has_lookahead)),
            ("lookahead_code".to_string(), Value::str(&lookahead_code)),
            ("lookahead_column".to_string(), Value::str(&lookahead_column)),
            ("production_is_left_empty".to_string(), Value::str(cs_int_array(&left_empty, "        ", 16))),
            ("has_follow".to_string(), Value::bool(has_follow)),
            ("ll_follow".to_string(), Value::str(&ll_follow)),
        ],
    )
}

/// 语法树元数据：产生式右部符号表。
fn cs_tree_tables(analysis: &AnalysisResult) -> String {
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
                symbols.push(term_count + ids[symbol.as_str()] as i64);
            }
        }
    }
    let empty = [0i64];
    let symbols_ref: &[i64] = if symbols.is_empty() { &empty } else { &symbols };
    render_template_internal(
        "csharp_tree_tables.cs",
        vec![
            ("tree_prod_start".to_string(), Value::str(cs_int_array(&starts, "        ", 16))),
            ("tree_prod_length".to_string(), Value::str(cs_int_array(&lengths, "        ", 16))),
            ("tree_prod_symbols".to_string(), Value::str(cs_int_array(symbols_ref, "        ", 16))),
        ],
    )
}

/// 递归下降的表：非终结符 -> 产生式区间 + 语义槽位个数。
fn cs_dd_tables(analysis: &AnalysisResult) -> String {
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
        "csharp_dd_tables.cs",
        vec![
            ("prod_start".to_string(), Value::str(cs_int_array(&starts, "        ", 16))),
            ("prod_count".to_string(), Value::str(cs_int_array(&counts, "        ", 16))),
            ("prod_slots".to_string(), Value::str(cs_int_array(&slots, "        ", 16))),
        ],
    )
}

/// 固定字面量词法规则表（按长度降序）。
fn cs_lex_rules(
    token_defs: &BTreeMap<String, Vec<String>>,
    terminals: &[String],
    token_lex_order: &BTreeMap<String, i32>,
) -> String {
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
                length: cs_char_count(literal),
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
    let rows: Vec<Value> = rules
        .iter()
        .map(|rule| {
            Value::Object(vec![
                ("text".to_string(), Value::str(cs_string(&rule.literal))),
                ("type".to_string(), Value::int(terminal_index(terminals, &rule.token_name) as i64)),
                ("length".to_string(), Value::int(rule.length as i64)),
                (
                    "blank".to_string(),
                    Value::str(if literal_can_start_blank(&rule.literal) { "1" } else { "0" }),
                ),
                ("order".to_string(), Value::int(rule.decl_order)),
            ])
        })
        .collect();
    render_template_internal(
        "csharp_lex_rules.cs",
        vec![("rules".to_string(), Value::Array(rows))],
    )
}

/// 取 Token 前跳过的空白字符集（`%space`）。
fn cs_skip_chars(space_chars: Option<&str>) -> String {
    let chars = match space_chars {
        Some(chars) => chars,
        None => blank_chars(),
    };
    render_template_internal(
        "csharp_lex_skip_chars.cs",
        vec![("skip_chars".to_string(), Value::str(cs_string(chars)))],
    )
}

/// 关键字表。
fn cs_keyword_method(
    token_defs: &BTreeMap<String, Vec<String>>,
    terminals: &[String],
) -> String {
    let mut keywords: Vec<Value> = Vec::new();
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
            keywords.push(Value::Object(vec![
                ("literal".to_string(), Value::str(cs_string(literal))),
                ("id".to_string(), Value::int(terminal_index(terminals, entry.0) as i64)),
            ]));
        }
    }
    render_template_internal(
        "csharp_keyword_method.cs",
        vec![("keywords".to_string(), Value::Array(keywords))],
    )
}

/// `%token regex` / `%identifier` / `%commit` 的正则表（.NET 自带的 Regex）。
#[allow(clippy::explicit_counter_loop)]
fn cs_lex_regexes(
    lex_spec: &LexSpec,
    terminals: &[String],
) -> String {
    let has_identifier = lex_spec.identifier.is_some();
    let mut regex_rows: Vec<Value> = Vec::new();
    let mut fallback_order = 0i64;
    for entry in lex_spec.regex.iter() {
        let order = match lex_spec.token_lex_order.get(entry.0) {
            Some(found) => *found as i64,
            None => fallback_order,
        };
        fallback_order += 1;
        regex_rows.push(Value::Object(vec![
            ("pattern".to_string(), Value::str(cs_string(entry.1))),
            ("type".to_string(), Value::int(terminal_index(terminals, entry.0) as i64)),
            ("order".to_string(), Value::int(order)),
        ]));
    }
    let mut commit_rows: Vec<Value> = Vec::new();
    let mut alias_rows: Vec<Value> = Vec::new();
    for commit in &lex_spec.commits {
        commit_rows.push(Value::Object(vec![
            ("pattern".to_string(), Value::str(cs_string(&commit.pattern))),
            ("type".to_string(), Value::str(cs_string(&commit.kind))),
            ("skip".to_string(), Value::str(if commit.is_skip { "true" } else { "false" })),
            ("order".to_string(), Value::int(commit.order as i64)),
        ]));
        if !commit.alias.is_empty() {
            alias_rows.push(Value::Object(vec![
                ("type".to_string(), Value::str(cs_string(&commit.kind))),
                ("alias".to_string(), Value::str(cs_string(&commit.alias))),
            ]));
        }
    }
    render_template_internal(
        "csharp_lex_regexes.cs",
        vec![
            ("regexes".to_string(), Value::Array(regex_rows)),
            (
                "identifier_re".to_string(),
                Value::str(match has_identifier {
                    true => format!(
                        "new Regex({})",
                        cs_string(lex_spec.identifier.as_deref().unwrap_or(""))
                    ),
                    false => "null".to_string(),
                }),
            ),
            ("commits".to_string(), Value::Array(commit_rows)),
            ("commit_aliases".to_string(), Value::Array(alias_rows)),
        ],
    )
}

/// 同步 Token / error 伪 Token / 非终结符名表等杂项表。
fn cs_misc_tables(request: &ProjectRequest<'_>, analysis: &AnalysisResult) -> String {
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
    let nonterms: Vec<Value> = analysis
        .nonterms
        .iter()
        .map(|nonterm| Value::str(cs_string(nonterm)))
        .collect();
    render_template_internal(
        "csharp_misc_tables.cs",
        vec![
            ("sync_tokens".to_string(), Value::str(cs_int_array(&sync_types, "        ", 16))),
            ("has_error_token".to_string(), Value::str(if request.uses_error { "true" } else { "false" })),
            ("error_token_id".to_string(), Value::int(error_token_id as i64)),
            ("nonterms".to_string(), Value::Array(nonterms)),
        ],
    )
}

/// 组装语义值类型定义（%union 时生成 ParserValue 类）。
fn cs_value_type_decl(request: &ProjectRequest<'_>) -> String {
    let union_members = match (request.symbol_value_member, request.union_members) {
        (Some(_), Some(members)) => members,
        _ => return String::new(),
    };
    let members: Vec<Value> = union_members
        .iter()
        .map(|member| Value::str(member.c_type.clone()))
        .collect();
    render_template_internal(
        "csharp_value_type_decl.cs",
        vec![("members".to_string(), Value::Array(members))],
    )
}

/// 容量常量段。
fn cs_constants(analysis: &AnalysisResult, mode: &str) -> String {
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
        expected_rows.push(Value::str(cs_int_array(&row_ids, "         ", 16)));
    }
    render_template_internal(
        "csharp_constants.cs",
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
                Value::str(cs_string(expected_fallback_text(&analysis.mode))),
            ),
        ],
    )
}

/// Token 类型段（常量 + 名字表），进 Token.cs。
fn cs_token_types(
    terminals: &[String],
    aliases: &BTreeMap<String, String>,
) -> String {
    let tokens: Vec<Value> = terminals
        .iter()
        .enumerate()
        .map(|(index, terminal)| {
            Value::Object(vec![
                ("name".to_string(), Value::str(terminal.clone())),
                ("id".to_string(), Value::int(index as i64)),
                ("quoted".to_string(), Value::str(cs_string(terminal))),
            ])
        })
        .collect();
    let alias_list: Vec<Value> = aliases
        .iter()
        .map(|entry| {
            Value::Object(vec![
                ("key".to_string(), Value::str(cs_string(entry.0))),
                ("value".to_string(), Value::str(cs_string(entry.1))),
            ])
        })
        .collect();
    render_template_internal(
        "csharp_token_types.cs",
        vec![
            ("tokens".to_string(), Value::Array(tokens)),
            ("token_count".to_string(), Value::int(terminals.len() as i64)),
            ("aliases".to_string(), Value::Array(alias_list)),
        ],
    )
}

/// 语义动作分支（LR / LL 共用一套 `_applyAction`）。
fn cs_action_cases(
    analysis: &AnalysisResult,
    translate_mode: &str,
    request: &ProjectRequest<'_>,
    file_name: &str,
) -> Result<String> {
    fn trim(text: &str) -> &str {
        text.trim_matches([' ', '\t', '\n', '\r', '\u{0b}', '\u{0c}'])
    }
    let mut cases: Vec<Value> = Vec::new();
    for production in &analysis.productions {
        if production.transform == "left_empty" {
            continue;
        }
        let action = trim(&production.action);
        let mut body = String::new();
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
            let translated = match translate_action(
                action,
                translate_mode,
                production.rhs.len() as i32,
                union_arg.as_ref(),
                false,
                false,
                true,
                false,
                false,
            ) {
                Ok(text) => text,
                Err(mut error) => {
                    if error.line == 0 && production.action_line != 0 {
                        error.line = production.action_line;
                    }
                    return Err(error);
                }
            };
            let mut pos = 0usize;
            while pos <= translated.len() {
                let found = translated[pos..].find('\n').map(|offset| pos + offset);
                let end = found.unwrap_or(translated.len());
                let line = trim(&translated[pos..end]);
                if !line.is_empty() {
                    if !body.is_empty() {
                        body.push_str("\n            ");
                    }
                    body.push_str(line);
                }
                if found.is_none() {
                    break;
                }
                pos = end + 1;
            }
        }
        let keyword = if cases.is_empty() {
            "if (production == "
        } else {
            "else if (production == "
        };
        let has_line = !body.is_empty() && production.action_line != 0;
        cases.push(Value::Object(vec![
            ("id".to_string(), Value::int(production.id as i64)),
            ("keyword".to_string(), Value::str(keyword)),
            ("has_line".to_string(), Value::bool(has_line)),
            ("line".to_string(), Value::int(production.action_line as i64)),
            ("body".to_string(), Value::str(&body)),
        ]));
    }
    Ok(render_template_internal(
        "csharp_action_cases.cs",
        vec![
            ("cases".to_string(), Value::Array(cases)),
            ("file".to_string(), Value::str(file_name)),
        ],
    ))
}

/// 产生式展开分支（仅 LL）。
fn cs_expand_cases(analysis: &AnalysisResult, terminals: &[String]) -> String {
    let terminal_set: BTreeSet<&str> = terminals.iter().map(|name| name.as_str()).collect();
    let ids = nonterm_ids(&analysis.nonterms);
    let push_call = |kind: &str, symbol: &str, slot: i32| {
        render_template_internal(
            "csharp_ll_push.txt",
            vec![
                ("kind".to_string(), Value::str(kind)),
                ("symbol".to_string(), Value::str(symbol)),
                ("slot".to_string(), Value::int(slot as i64)),
            ],
        )
    };
    let push_symbol = |symbol: &str, slot: i32| {
        if terminal_set.contains(symbol) {
            let index = terminals.iter().position(|name| name == symbol).unwrap_or(0);
            return push_call("_ITEM_TERMINAL", &index.to_string(), slot);
        }
        push_call("_ITEM_NONTERM", &ids[symbol].to_string(), slot)
    };
    let mut cases: Vec<Value> = Vec::new();
    for production in &analysis.productions {
        let rhs = &production.rhs;
        let transform = production.transform.as_str();
        let mut pushes = String::new();
        if transform == "left_base" {
            let base_length = production.base_rhs_length;
            pushes.push_str(&push_call(
                "_ITEM_LEFT_LOOP",
                ids[rhs.last().expect("左递归右部非空").as_str()].to_string().as_str(),
                0,
            ));
            pushes.push_str(&push_call("_ITEM_ACTION_KEEP", &production.id.to_string(), 0));
            let mut index = base_length as usize;
            while index > 0 {
                index -= 1;
                pushes.push_str(&push_symbol(&rhs[index], 1 + index as i32));
            }
        } else if transform == "left_continue" {
            pushes.push_str(&push_call(
                "_ITEM_LEFT_LOOP",
                ids[rhs.last().expect("左递归右部非空").as_str()].to_string().as_str(),
                0,
            ));
            pushes.push_str(&push_call("_ITEM_ACTION_KEEP", &production.id.to_string(), 0));
            let mut index = rhs.len() - 1;
            while index > 0 {
                index -= 1;
                pushes.push_str(&push_symbol(&rhs[index], 2 + index as i32));
            }
        } else if transform == "left_empty" {
            pushes.push_str("            // 空尾规则由 LeftLoop 直接完成\n");
        } else {
            pushes.push_str(&push_call("_ITEM_ACTION", &production.id.to_string(), 0));
            let mut index = rhs.len();
            while index > 0 {
                index -= 1;
                pushes.push_str(&push_symbol(&rhs[index], 1 + index as i32));
            }
        }
        // 收掉结尾换行：模板里这一串独占一行，那个换行由模板补
        while pushes.ends_with('\n') {
            pushes.pop();
        }
        cases.push(Value::Object(vec![
            ("id".to_string(), Value::int(production.id as i64)),
            ("pushes".to_string(), Value::str(&pushes)),
        ]));
    }
    render_template_internal(
        "csharp_expand_cases.cs",
        vec![("cases".to_string(), Value::Array(cases))],
    )
}

/// 模式入口 `_runLoop`。
fn cs_run_loop(mode: &str) -> String {
    let target = if is_dd_mode(mode) {
        "_runDdLoop"
    } else if is_glr_mode(mode) {
        "_runGlrLoop"
    } else if is_lr_mode(mode) {
        "_runLrLoop"
    } else {
        "_runLlLoop"
    };
    render_template_internal(
        "csharp_run_loop.cs",
        vec![("target".to_string(), Value::str(target))],
    )
}

/// `using` 指令（`%import` 的展开 + 运行时要用的 System.Collections.Generic）。
fn cs_import_lines(request: &ProjectRequest<'_>, with_regex: bool) -> String {
    let mut out = String::new();
    let mut has_generic = false;
    let mut has_regex = false;
    if let Some(imports) = request.imports {
        for name in imports {
            if name == "System.Collections.Generic" {
                has_generic = true;
            }
            if name == "System.Text.RegularExpressions" {
                has_regex = true;
            }
            out.push_str(&render_template_internal(
                "csharp_import_line.txt",
                vec![("name".to_string(), Value::str(name))],
            ));
        }
    }
    if !has_generic {
        out.push_str(&render_template_internal(
            "csharp_import_line.txt",
            vec![("name".to_string(), Value::str("System.Collections.Generic"))],
        ));
    }
    if with_regex && !has_regex {
        out.push_str(&render_template_internal(
            "csharp_import_line.txt",
            vec![(
                "name".to_string(),
                Value::str("System.Text.RegularExpressions"),
            )],
        ));
    }
    out
}

/// 文件级 `namespace NAME;`（没写 `%package` 时是空串）。
fn cs_namespace_line(request: &ProjectRequest<'_>) -> String {
    if request.package_name.is_empty() {
        return String::new();
    }
    format!("namespace {};\n", request.package_name)
}

/// 词法器各段的替换表。
struct CsLexerBlocks {
    string_block: String,
    match_block: String,
    number_block: String,
    identifier_block: String,
}

/// 组装词法器各段。
fn build_cs_lexer_blocks(request: &ProjectRequest<'_>) -> CsLexerBlocks {
    let empty_token_defs = BTreeMap::new();
    let token_defs = request.token_defs.unwrap_or(&empty_token_defs);
    let empty_lex = LexSpec::default();
    let lex_spec = request.lex_spec.unwrap_or(&empty_lex);
    let overridden =
        |name: &str| token_defs.contains_key(name) || lex_spec.regex.contains_key(name);
    let string_block = if !overridden("STRING") {
        load_template("csharp_lexer_string.cs").as_str().to_string()
    } else {
        String::new()
    };
    let regex_loop = if !lex_spec.regex.is_empty() {
        load_template("csharp_lexer_regex_loop.cs").as_str().to_string()
    } else {
        String::new()
    };
    let match_block = render_template_internal(
        "csharp_lexer_match.cs",
        vec![("lex_regex_loop".to_string(), Value::str(&regex_loop))],
    );
    let number_block = if !overridden("NUMBER") {
        load_template("csharp_lexer_number.cs").as_str().to_string()
    } else {
        String::new()
    };
    let identifier_block = if lex_spec.identifier.is_some() {
        load_template("csharp_lexer_identifier_dfa.cs").as_str().to_string()
    } else if !overridden("VARIABLE") {
        load_template("csharp_lexer_identifier.cs").as_str().to_string()
    } else {
        String::new()
    };
    CsLexerBlocks {
        string_block,
        match_block,
        number_block,
        identifier_block,
    }
}

/// 词法表段（固定字面量规则 + %space + 正则表）。
fn cs_lex_tables(request: &ProjectRequest<'_>, terminals: &[String]) -> String {
    let empty_token_defs = BTreeMap::new();
    let token_defs = request.token_defs.unwrap_or(&empty_token_defs);
    let empty_lex = LexSpec::default();
    let lex_spec = request.lex_spec.unwrap_or(&empty_lex);
    let mut out = cs_lex_rules(token_defs, terminals, &lex_spec.token_lex_order);
    out.push_str(&cs_skip_chars(request.space_chars));
    out.push_str(&cs_lex_regexes(lex_spec, terminals));
    out
}

/// 组装词法器（解析与词法模式共用同一份模板）。
fn cs_lexer_text(request: &ProjectRequest<'_>) -> String {
    let blocks = build_cs_lexer_blocks(request);
    let empty_lex = LexSpec::default();
    let lex_spec = request.lex_spec.unwrap_or(&empty_lex);
    render_template_internal(
        "csharp_lexer.cs",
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
fn cs_user_code(request: &ProjectRequest<'_>, file_name: &str) -> String {
    let lines = match request.lines.as_ref() {
        Some(lines) if lines.user_blocks.len() == lines.user_block_lines.len() => lines,
        _ => return request.user_code.clone(),
    };
    let mut out = String::new();
    for index in 0..lines.user_blocks.len() {
        let block = &lines.user_blocks[index];
        if block.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&with_line_markers(
            block,
            lines.user_block_lines[index],
            "",
            file_name,
        ));
    }
    out
}

/// 组装 Parser.cs（解析模式）。
fn build_parser_cs(
    request: &ProjectRequest<'_>,
    mode: &str,
    analysis: &AnalysisResult,
) -> Result<String> {
    let info = cs_value_info(request);
    let terminals = &analysis.terminals;
    let mut max_slots = 4usize;
    for production in &analysis.productions {
        max_slots = max_slots.max(production.rhs.len() + 3);
    }
    let lex_tables = cs_lex_tables(request, terminals);
    let is_lr = is_lr_mode(mode);
    let is_glr = is_glr_mode(mode);
    let chart_mode = mode == "earley" || mode == "cyk";
    let mut analysis_tables = if is_lr {
        cs_lr_tables(analysis)
    } else {
        cs_ll_tables(analysis)
    };
    if is_glr {
        analysis_tables.push_str(&cs_glr_tables(analysis));
        if chart_mode {
            analysis_tables.push_str(&cs_chart_tables(analysis));
        }
    }
    // 「非 LR 的表」这一格里，DD 还要多一份递归下降表（产生式区间 + 槽位个数）
    let mut tree_tables = if is_lr {
        String::new()
    } else {
        cs_tree_tables(analysis)
    };
    if is_dd_mode(mode) {
        tree_tables.push_str(&cs_dd_tables(analysis));
    }
    let misc_tables = cs_misc_tables(request, analysis);

    let translate_mode = if is_lr_mode(mode) {
        analysis.mode.as_str()
    } else if is_dd_mode(mode) {
        // DD 的 values 与 LL 的语义帧同一个约定（第 0 个槽位留空），错误恢复
        // 那套 yyerrok / yyclearin 在递归下降里没有落点，所以传 "dd"
        "dd"
    } else {
        "ll1"
    };
    let action_cases = cs_action_cases(analysis, translate_mode, request, "Parser.cs")?;
    let value_helpers = cs_value_helpers(request, terminals);
    let keyword_method = {
        let empty_token_defs = BTreeMap::new();
        let token_defs = request.token_defs.unwrap_or(&empty_token_defs);
        let empty_lex = LexSpec::default();
        let lex_spec = request.lex_spec.unwrap_or(&empty_lex);
        if lex_spec.identifier.is_some() {
            cs_keyword_method(token_defs, terminals)
        } else {
            String::new()
        }
    };
    // 注意：`csharp_lr_action.cs` / `csharp_lr.cs` 里的 `{{ value_type }}` 以前是靠
    // 全局替换兜底的（占位符替换会一路扫进插进来的片段里），换成模板引擎后值
    // 不会二次解析，必须在这两份渲染时就把值给齐。
    let mut lr_text = render_template_internal(
        "csharp_lr_action.cs",
        vec![
            ("lr_action_cases".to_string(), Value::str(&action_cases)),
            ("value_type".to_string(), Value::str(&info.type_text)),
        ],
    );
    let mut ll_text = String::new();
    let mut dd_text = String::new();
    if is_lr_mode(mode) {
        lr_text.push_str(&render_template_internal(
            "csharp_lr.cs",
            vec![("value_type".to_string(), Value::str(&info.type_text))],
        ));
    } else if is_dd_mode(mode) {
        // DD：动作分支 + 带回溯的递归下降驱动（不建表，直接照文法走）
        dd_text = render_template_internal(
            "csharp_dd.cs",
            vec![("value_type".to_string(), Value::str(&info.type_text))],
        );
    } else {
        ll_text = render_template_internal(
            "csharp_ll.cs",
            vec![
                (
                    "ll_expand_cases".to_string(),
                    Value::str(cs_expand_cases(analysis, terminals)),
                ),
            ],
        );
    }
    let empty_lex = LexSpec::default();
    let lex_spec = request.lex_spec.unwrap_or(&empty_lex);
    let engine = render_template_internal(
        "csharp_engine.cs",
        vec![
            ("post_tokens".to_string(), Value::str(&lex_spec.post_tokens)),
            ("constants".to_string(), Value::str(cs_constants(analysis, mode))),
            ("lex_tables".to_string(), Value::str(&lex_tables)),
            ("analysis_tables".to_string(), Value::str(&analysis_tables)),
            ("tree_tables".to_string(), Value::str(&tree_tables)),
            ("glr".to_string(), Value::bool(is_glr)),
            ("is_ll".to_string(), Value::bool(!is_lr)),
            ("misc_tables".to_string(), Value::str(&misc_tables)),
            ("value_helpers".to_string(), Value::str(&value_helpers)),
            ("keyword_method".to_string(), Value::str(&keyword_method)),
            (
                "max_stack_depth".to_string(),
                Value::str(request.max_stack_depth.unwrap_or(0).to_string()),
            ),
            (
                "max_errors".to_string(),
                Value::str(request.max_errors.unwrap_or(8).to_string()),
            ),
            (
                "error_recovery_tokens".to_string(),
                Value::str(request.error_recovery_tokens.unwrap_or(3).to_string()),
            ),
            ("value_slots".to_string(), Value::str(max_slots.to_string())),
            ("run_loop".to_string(), Value::str(cs_run_loop(mode))),
            ("lexer".to_string(), Value::str(cs_lexer_text(request))),
            ("lr".to_string(), Value::str(&lr_text)),
            (
                "glr_body".to_string(),
                Value::str(if is_glr {
                    render_template_internal(
                        "csharp_glr.cs",
                        vec![
                            ("value_type".to_string(), Value::str(&info.type_text)),
                            ("chart".to_string(), Value::bool(chart_mode)),
                            (
                                "chart_body".to_string(),
                                Value::str(if chart_mode {
                                    render_template_internal(
                                        "csharp_chart.cs",
                                        vec![(
                                            "earley".to_string(),
                                            Value::bool(mode == "earley"),
                                        )],
                                    )
                                } else {
                                    String::new()
                                }),
                            ),
                        ],
                    )
                } else {
                    String::new()
                }),
            ),
            ("ll".to_string(), Value::str(&ll_text)),
            ("dd".to_string(), Value::bool(is_dd_mode(mode))),
            ("dd_body".to_string(), Value::str(&dd_text)),
            ("value_type".to_string(), Value::str(&info.type_text)),
        ],
    );

    let class_body = match request.class_body {
        Some(body) if !body.is_empty() => render_value_template(
            "csharp_class_body.txt",
            vec![(
                "class_body".to_string(),
                Value::str(with_line_markers(body, request.class_body_line + 1, "    ", "Parser.cs")),
            )],
        ),
        _ => String::new(),
    };
    let mut file_level = cs_value_type_decl(request);
    let user_code = cs_user_code(request, "Parser.cs");
    if !file_level.is_empty() && !user_code.is_empty() {
        file_level.push('\n');
    }
    Ok(render_template_internal(
        "csharp_parser.cs",
        vec![
            ("mode_name".to_string(), Value::str(mode_label_text(mode))),
            ("imports".to_string(), Value::str(cs_import_lines(request, true))),
            ("package".to_string(), Value::str(cs_namespace_line(request))),
            ("user_code".to_string(), Value::str(format!("{}{}", file_level, user_code))),
            ("engine".to_string(), Value::str(&engine)),
            ("class_body".to_string(), Value::str(&class_body)),
        ],
    ))
}

/// 「动作来自 .gram 第 N 行」的注释行；行号 0 返回空串。
pub fn grammar_line_marker(line_number: usize) -> String {
    if line_number == 0 {
        return String::new();
    }
    format!(
        "// 在 {} 的第 {} 行\n",
        crate::code_gen::GRAMMAR_FILE_PLACEHOLDER,
        line_number
    )
}

/// %code / %class_body 正文的行号注释包装。
pub fn with_line_markers(
    body: &str,
    line_number: usize,
    indent: &str,
    file_name: &str,
) -> String {
    let mut out = String::new();
    if line_number != 0 {
        out.push_str(indent);
        out.push_str(&grammar_line_marker(line_number));
    }
    out.push_str(body);
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    if line_number != 0 {
        out.push_str(indent);
        out.push_str(&format!("// 继续 {} 的正文\n", file_name));
    }
    out
}

/// 生成解析产物 Parser.cs 的正文。
pub fn parser_cs(request: &ProjectRequest<'_>, mode: &str, analysis: &AnalysisResult) -> Result<String> {
    build_parser_cs(request, mode, analysis)
}

/// 生成 Token.cs 的正文。
pub fn token_cs(request: &ProjectRequest<'_>, terminals: &[String]) -> String {
    let info = cs_value_info(request);
    let empty_aliases = BTreeMap::new();
    let aliases = request
        .lex_spec
        .map(|lex| &lex.token_aliases)
        .unwrap_or(&empty_aliases);
    render_template_internal(
        "csharp_token.cs",
        vec![
            ("package".to_string(), Value::str(cs_namespace_line(request))),
            ("value_type".to_string(), Value::str(&info.type_text)),
            ("token_types".to_string(), Value::str(cs_token_types(terminals, aliases))),
        ],
    )
}

/// 演示 main 里的 `%commit` + location 打印片段。
fn cs_demo_commit_print(request: &ProjectRequest<'_>) -> String {
    let empty_lex = LexSpec::default();
    let lex_spec = request.lex_spec.unwrap_or(&empty_lex);
    if lex_spec.commits.is_empty() {
        return String::new();
    }
    // 整段固定的产物片段，没有可变部分：静态模板原样取出，不引模板引擎。
    load_template("csharp_demo_commit_print.cs").as_str().to_string()
}

/// 生成 Program.cs 正文（%main 正文或内建 demo）。
pub fn main_cs(request: &ProjectRequest<'_>, mode: &str, main_body: &str) -> String {
    let body = if !main_body.is_empty() {
        render_template_internal(
            "csharp_user_main.txt",
            vec![("main_body".to_string(), Value::str(main_body))],
        )
    } else if is_glr_mode(mode) {
        render_template_internal(
            "csharp_glr_demo_main.cs",
            vec![
                ("tree".to_string(), Value::bool(request.tree)),
                ("demo_commits".to_string(), Value::str(cs_demo_commit_print(request))),
            ],
        )
    } else {
        let print = if request.tree {
            "        Parser.Tree tree = engine.parseTree(inputText);\n\
             \x20       if (tree != null)\n\
             \x20       {\n\
             \x20           System.Console.WriteLine(\"语法树:\");\n\
             \x20           tree.print();\n\
             \x20       }\n"
                .to_string()
        } else {
            "        System.Console.WriteLine(\"解析结果: \" + engine.result());\n".to_string()
        };
        render_template_internal(
            "csharp_demo_main.cs",
            vec![
                ("demo_print".to_string(), Value::str(print)),
                ("dd".to_string(), Value::bool(is_dd_mode(mode))),
                ("demo_commits".to_string(), Value::str(cs_demo_commit_print(request))),
            ],
        )
    };
    render_template_internal(
        "csharp_program.cs",
        vec![
            ("mode_name".to_string(), Value::str(mode_label_text(mode))),
            ("imports".to_string(), Value::str(cs_import_lines(request, false))),
            ("package".to_string(), Value::str(cs_namespace_line(request))),
            ("main_body".to_string(), Value::str(body)),
        ],
    )
}

/// 生成词法模式 Program.cs 正文。
pub fn lexer_main_cs(request: &ProjectRequest<'_>, main_body: &str) -> String {
    let body = if !main_body.is_empty() {
        render_template_internal(
            "csharp_user_main.txt",
            vec![("main_body".to_string(), Value::str(main_body))],
        )
    } else {
        load_template("csharp_lex_demo_main.cs").as_str().to_string()
    };
    render_template_internal(
        "csharp_lex_program.cs",
        vec![
            ("mode_name".to_string(), Value::str("LEX(词法模式)")),
            ("imports".to_string(), Value::str(cs_import_lines(request, false))),
            ("package".to_string(), Value::str(cs_namespace_line(request))),
            ("main_body".to_string(), Value::str(body)),
        ],
    )
}

/// 生成词法模式 Parser.cs 正文。
pub fn lexer_cs(request: &ProjectRequest<'_>, terminals: &[String]) -> String {
    let info = cs_value_info(request);
    let tables = cs_lex_tables(request, terminals);
    let keyword_method = {
        let empty_token_defs = BTreeMap::new();
        let token_defs = request.token_defs.unwrap_or(&empty_token_defs);
        let empty_lex = LexSpec::default();
        let lex_spec = request.lex_spec.unwrap_or(&empty_lex);
        if lex_spec.identifier.is_some() {
            cs_keyword_method(token_defs, terminals)
        } else {
            String::new()
        }
    };
    let value_helpers = cs_value_helpers(request, terminals);
    let constants = render_template_internal(
        "csharp_lex_constants.cs",
        vec![("terminal_count".to_string(), Value::int(terminals.len() as i64))],
    );
    let engine = render_template_internal(
        "csharp_lex_engine.cs",
        vec![
            ("constants".to_string(), Value::str(&constants)),
            ("tables".to_string(), Value::str(&tables)),
            ("value_helpers".to_string(), Value::str(&value_helpers)),
            ("keyword_method".to_string(), Value::str(&keyword_method)),
            ("max_errors".to_string(), Value::str(request.max_errors.unwrap_or(8).to_string())),
            ("lexer".to_string(), Value::str(cs_lexer_text(request))),
            ("value_type".to_string(), Value::str(&info.type_text)),
        ],
    );
    let class_body = match request.class_body {
        Some(body) if !body.is_empty() => render_value_template(
            "csharp_class_body.txt",
            vec![(
                "class_body".to_string(),
                Value::str(with_line_markers(body, request.class_body_line + 1, "    ", "Parser.cs")),
            )],
        ),
        _ => String::new(),
    };
    let mut file_level = cs_value_type_decl(request);
    let user_code = cs_user_code(request, "Parser.cs");
    if !file_level.is_empty() && !user_code.is_empty() {
        file_level.push('\n');
    }
    render_template_internal(
        "csharp_parser.cs",
        vec![
            ("mode_name".to_string(), Value::str("LEX(词法模式)")),
            ("imports".to_string(), Value::str(cs_import_lines(request, true))),
            ("package".to_string(), Value::str(cs_namespace_line(request))),
            ("user_code".to_string(), Value::str(format!("{}{}", file_level, user_code))),
            ("engine".to_string(), Value::str(&engine)),
            ("class_body".to_string(), Value::str(&class_body)),
        ],
    )
}

/// 生成 parser.csproj 正文（纯静态模板）。
pub fn csproj(_request: &ProjectRequest<'_>) -> String {
    load_template("csharp_csproj.xml").as_str().to_string()
}

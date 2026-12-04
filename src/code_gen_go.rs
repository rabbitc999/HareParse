//! Go 语言后端：生成期只换语法，其余全部交给 `templates/go_*.tmpl` 渲染。
//!
//! 对应 C++ `code_gen_go.cpp`。产物片段一律走模板渲染；唯一不走模板的是
//! `go_string()`（字符串字面量转义器，产出的是「值」）。工程组装
//! （parser.go / token.go / main.go / go.mod 的落盘管线）随 #28。

use crate::action_translator::{translate_action, UnionValueSpec};
use crate::analysis::{expected_fallback_text, expected_tokens_by_row, lookahead_key_of, AnalysisResult};
use crate::analysis_mode::{is_dd_mode, is_glr_mode, is_lr_mode, mode_label_text};
use crate::code_gen::{render_template_internal, render_value_template};
use crate::error::Result;
use crate::grammar_types::{blank_chars, literal_can_start_blank, CommitSpec, LexSpec, UnionMember};
use crate::project::ProjectRequest;
use crate::regex_dfa::compile_all;
use crate::template_engine::Value;
use crate::utils::load_template;
use std::collections::{BTreeMap, BTreeSet};

/// 一维整数表 → 模板的元素数组。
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

/// 一维整数表的正文（不含花括号）：每行 per_line 个，续行缩进 indent。
fn int_list_text(values: &[i64], indent: &str, per_line: usize) -> String {
    render_value_template(
        "go_int_array.txt",
        vec![
            ("values".to_string(), int_items(values, per_line)),
            ("indent".to_string(), Value::str(indent)),
        ],
    )
}

/// 二维整数表（`[][]int32{…}`）：花括号、换行、缩进都在模板里。
fn int_rows_text(rows: &[Vec<i64>], indent: &str) -> String {
    let lines: Vec<Value> = rows
        .iter()
        .map(|row| Value::Object(vec![("items".to_string(), int_items(row, 12))]))
        .collect();
    render_value_template(
        "go_int_rows.txt",
        vec![
            ("rows".to_string(), Value::Array(lines)),
            ("indent".to_string(), Value::str(indent)),
        ],
    )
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
    terminals
        .iter()
        .position(|item| item == name)
        .unwrap_or(0)
}

/// 生成 Go 字符串字面量（解释型双引号字符串，控制字符用 \uXXXX）。
/// 与 C++ 一致按字节遍历：>= 0x20 的字节（含多字节 UTF-8）原样保留。
fn go_string(text: &str) -> String {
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
    String::from_utf8(out).expect("go_string 输出保持合法 UTF-8")
}

/// 字面量在 Go 里占几个 rune（Unicode 码点）。
fn go_rune_count(text: &str) -> usize {
    text.chars().count()
}

/// 语义值类型信息。
struct GoValueInfo {
    type_text: String,
    is_union: bool,
}

/// 取语义值类型信息（%union > %value_type > 缺省 int64）。
fn go_value_info(request: &ProjectRequest<'_>) -> GoValueInfo {
    if request.symbol_value_member.is_some() {
        return GoValueInfo { type_text: "ParserValue".to_string(), is_union: true };
    }
    if let Some(value_type) = request.value_type {
        return GoValueInfo { type_text: value_type.to_string(), is_union: false };
    }
    GoValueInfo { type_text: "int64".to_string(), is_union: false }
}

/// 取 %union 成员的「类型原文」（成员名后的类型部分）。
fn go_member_type(member: &UnionMember) -> String {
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

/// 取 %union 成员拼成 Go 字段写法（`成员名 类型`）。
fn go_member_field(member: &UnionMember) -> String {
    format!("{} {}", member.name, go_member_type(member))
}

/// 取符号绑定的 %union 成员（名字 + 类型）。
fn symbol_member_type<'a>(
    request: &ProjectRequest<'a>,
    symbol: &str,
) -> Option<(String, String)> {
    let symbol_value_member = request.symbol_value_member?;
    let union_members = request.union_members?;
    let member = symbol_value_member.get(symbol)?;
    for item in union_members {
        if &item.name == member {
            return Some((item.name.clone(), go_member_type(item)));
        }
    }
    None
}

/// 这个 Go 类型能不能直接装下字符串。
fn go_text_carrier(type_text: &str) -> bool {
    type_text == "string" || type_text == "[]byte"
}

/// 这个 Go 类型是不是能装下数值的基础类型（`T(x)` 转换合法）。
fn go_numeric_type(type_text: &str) -> bool {
    matches!(
        type_text,
        "int" | "int8"
            | "int16"
            | "int32"
            | "int64"
            | "uint"
            | "uint8"
            | "uint16"
            | "uint32"
            | "uint64"
            | "float32"
            | "float64"
            | "byte"
            | "rune"
    )
}

/// 一份产物要用到的词法开关。
#[derive(Debug, Clone, Default)]
struct GoLexFlags {
    has_regex: bool,
    has_commits: bool,
    has_identifier: bool,
    need_strconv: bool,
    /// 生成期 DFA 是否真正启用（所有正则都在等价 ASCII 子集内）。
    use_dfa: bool,
}

/// 取词法开关。
fn go_lex_flags(request: &ProjectRequest<'_>) -> GoLexFlags {
    let empty_token_defs = BTreeMap::new();
    let token_defs = request.token_defs.unwrap_or(&empty_token_defs);
    let empty_lex = LexSpec::default();
    let lex_spec = request.lex_spec.unwrap_or(&empty_lex);
    let has_identifier = lex_spec.identifier.is_some();
    let has_commits = !lex_spec.commits.is_empty();
    let has_regex = !lex_spec.regex.is_empty() || has_identifier || has_commits;
    let need_strconv = !token_defs.contains_key("NUMBER") && !lex_spec.regex.contains_key("NUMBER");
    GoLexFlags { has_regex, has_commits, has_identifier, need_strconv, use_dfa: false }
}

/// 生成期 DFA 词法器数据（`%go_lexer dfa`）。
#[derive(Debug, Clone, Default)]
struct GoLexDfaData {
    enabled: bool,
    tables: String,
}

/// 为 Go 产物编译独立 DFA 词法器。
///
/// 只要有一条正则不属于已证明等价的 ASCII 子集，整份词法器就回退标准库
/// `regexp`，与 C++17 / Rust 的 DFA 档保持同一条兼容边界。
fn build_go_lex_dfa(request: &ProjectRequest<'_>, terminals: &[String]) -> Result<GoLexDfaData> {
    let empty_lex = LexSpec::default();
    let lex_spec = request.lex_spec.unwrap_or(&empty_lex);
    let mut data = GoLexDfaData::default();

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
    for pattern in &patterns {
        if !crate::regex_check::cpp_dfa_compatible(&pattern.1) {
            return Ok(data);
        }
    }

    let compiled = compile_all(&patterns)?;
    data.enabled = true;
    let class_count = compiled.cells.len();
    let class_map: Vec<i64> = compiled.byte_map.iter().map(|&value| value as i64).collect();

    let mut regex_rows: Vec<Value> = Vec::new();
    for entry in &entries {
        let order = match lex_spec.token_lex_order.get(&entry.0) {
            Some(found) => *found as i64,
            None => regex_rows.len() as i64,
        };
        regex_rows.push(Value::Object(vec![
            ("type".to_string(), Value::int(terminal_index(terminals, &entry.0) as i64)),
            ("order".to_string(), Value::int(order)),
        ]));
    }

    let mut commit_rows: Vec<Value> = Vec::new();
    let mut commit_aliases: Vec<Value> = Vec::new();
    for commit in &lex_spec.commits {
        commit_rows.push(Value::Object(vec![
            ("type".to_string(), Value::str(go_string(&commit.kind))),
            ("alias".to_string(), Value::str(go_string(&commit.alias))),
            ("skip".to_string(), Value::bool(commit.is_skip)),
            ("order".to_string(), Value::int(commit.order as i64)),
        ]));
        if !commit.alias.is_empty() {
            commit_aliases.push(Value::Object(vec![
                ("type".to_string(), Value::str(go_string(&commit.kind))),
                ("alias".to_string(), Value::str(go_string(&commit.alias))),
            ]));
        }
    }

    let mut rows: Vec<Value> = Vec::new();
    let mut regex_slot = 0usize;
    let mut commit_index = 0usize;
    for item in &compiled.compiled {
        let identifier = item.name == "__identifier__";
        let commit = item.name.starts_with("__commit");
        let (kind_id, slot, token_type, order): (i64, usize, i64, i64);
        if identifier {
            kind_id = 1;
            slot = 0;
            token_type = 0;
            order = 0;
        } else if commit {
            let index = commit_index;
            commit_index += 1;
            kind_id = 2;
            slot = index;
            token_type = 0;
            order = lex_spec.commits[index].order as i64;
        } else {
            let index = regex_slot;
            regex_slot += 1;
            kind_id = 0;
            slot = index;
            token_type = terminal_index(terminals, &item.name) as i64;
            order = match lex_spec.token_lex_order.get(&item.name) {
                Some(found) => *found as i64,
                None => index as i64,
            };
        }
        let mut trans: Vec<i64> = Vec::new();
        let mut accept: Vec<i64> = Vec::new();
        for state in 0..item.dfa.state_count {
            for cls in 0..class_count as i32 {
                let target = item
                    .dfa
                    .transitions
                    .get(&state)
                    .and_then(|row| row.get(&cls))
                    .copied()
                    .unwrap_or(0);
                trans.push(target as i64);
            }
            accept.push(if item.dfa.accept.contains(&state) { 1 } else { 0 });
        }
        rows.push(Value::Object(vec![
            ("kind".to_string(), Value::int(kind_id)),
            ("slot".to_string(), Value::int(slot as i64)),
            ("type".to_string(), Value::int(token_type)),
            ("order".to_string(), Value::int(order)),
            ("trans".to_string(), int_items(&trans, 12)),
            ("accept".to_string(), int_items(&accept, 16)),
        ]));
    }

    data.tables = render_template_internal(
        "go_lex_dfa.go",
        vec![
            ("class_count".to_string(), Value::int(class_count as i64)),
            ("class_map".to_string(), int_items(&class_map, 16)),
            ("has_regex".to_string(), Value::bool(!entries.is_empty())),
            ("regexes".to_string(), Value::Array(regex_rows)),
            ("has_commits".to_string(), Value::bool(!commit_rows.is_empty())),
            ("commits".to_string(), Value::Array(commit_rows)),
            ("commit_aliases".to_string(), Value::Array(commit_aliases)),
            ("rows".to_string(), Value::Array(rows)),
        ],
    );
    Ok(data)
}

/// GLR 的冲突候选动作表、起始符号与运行期上限。
fn go_glr_tables(analysis: &AnalysisResult) -> String {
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
        "go_glr_tables.go",
        vec![
            ("start_symbol".to_string(), Value::int((term_count + start_id) as i64)),
            ("max_recovery_deletes".to_string(), Value::int(256)),
            ("max_path_depth".to_string(), Value::int(64)),
            ("max_path_visits".to_string(), Value::int(200000)),
            ("extra_start".to_string(), Value::str(int_rows_text(&to_rows(true), ""))),
            ("extra_count".to_string(), Value::str(int_rows_text(&to_rows(false), ""))),
            (
                "extra_data".to_string(),
                Value::str(int_list_text(data_ref, "\t", 16)),
            ),
        ],
    )
}

/// Earley 原文法表 / CYK CNF 表。
fn go_chart_tables(analysis: &AnalysisResult) -> String {
    let chart = crate::analysis::build_chart_grammar(analysis);
    let list = |values: &[i64]| int_list_text(values, "\t", 16);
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
    let lhs: Vec<i64> = chart.lhs.iter().map(|&v| v as i64).collect();
    let rhs_start: Vec<i64> = chart.rhs_start.iter().map(|&v| v as i64).collect();
    let rhs_length: Vec<i64> = chart.rhs_length.iter().map(|&v| v as i64).collect();
    let rhs_symbols: Vec<i64> = chart.rhs_symbols.iter().map(|&v| v as i64).collect();
    render_template_internal(
        "go_chart_tables.go",
        vec![
            ("start".to_string(), Value::int(chart.start_nonterm as i64)),
            ("terminal_count".to_string(), Value::int(chart.terminal_count as i64)),
            ("nonterm_count".to_string(), Value::int(chart.nonterm_count as i64)),
            ("production_count".to_string(), Value::int(chart.lhs.len() as i64)),
            ("unary_count".to_string(), Value::int(unary_lhs.len() as i64)),
            ("binary_count".to_string(), Value::int(binary_lhs.len() as i64)),
            ("accepts_empty".to_string(), Value::bool(chart.accepts_empty)),
            ("lhs".to_string(), Value::str(list(&lhs))),
            ("rhs_start".to_string(), Value::str(list(&rhs_start))),
            ("rhs_length".to_string(), Value::str(list(&rhs_length))),
            ("rhs_symbols".to_string(), Value::str(list(&rhs_symbols))),
            ("unary_lhs".to_string(), Value::str(list(&unary_lhs))),
            ("unary_token".to_string(), Value::str(list(&unary_token))),
            ("binary_lhs".to_string(), Value::str(list(&binary_lhs))),
            ("binary_left".to_string(), Value::str(list(&binary_left))),
            ("binary_right".to_string(), Value::str(list(&binary_right))),
        ],
    )
}

/// 生成 `valueFromText` / `valueFromNumber` 两个函数。
fn go_value_helpers(request: &ProjectRequest<'_>, terminals: &[String]) -> String {
    let info = go_value_info(request);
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
                if !go_text_carrier(&member_type) {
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
                if go_numeric_type(&member_type) {
                    has_number_member = true;
                    number_member = member;
                    number_type = member_type;
                }
            }
        }
    }
    render_template_internal(
        "go_value_helpers.go",
        vec![
            ("value_type".to_string(), Value::str(&info.type_text)),
            ("is_union".to_string(), Value::bool(info.is_union)),
            ("text_cases".to_string(), Value::Array(text_cases)),
            ("has_number_member".to_string(), Value::bool(has_number_member)),
            ("number_member".to_string(), Value::str(&number_member)),
            ("number_type".to_string(), Value::str(&number_type)),
            (
                "is_text_carrier".to_string(),
                Value::bool(go_text_carrier(&info.type_text)),
            ),
            (
                "is_numeric".to_string(),
                Value::bool(go_numeric_type(&info.type_text)),
            ),
        ],
    )
}

/// ACTION / GOTO / 产生式元数据表（LR 家族）。
fn go_lr_tables(analysis: &AnalysisResult) -> String {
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
                code += terminal_ids[symbol.as_str()] as i64 * scale;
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
    render_template_internal(
        "go_lr_tables.go",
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
    )
}

/// 预测分析表与左递归空尾标记表（LL 家族）。
fn go_ll_tables(analysis: &AnalysisResult) -> String {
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
                code += terminal_ids[symbol.as_str()] as i64 * scale;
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
    render_template_internal(
        "go_ll_tables.go",
        vec![
            ("ll_table".to_string(), Value::str(int_rows_text(&table, ""))),
            ("has_columns".to_string(), Value::bool(has_columns)),
            ("lookahead_code".to_string(), Value::str(int_list_text(&code_list, "    ", 16))),
            ("lookahead_column".to_string(), Value::str(int_list_text(&column_list, "    ", 16))),
            ("left_empty".to_string(), Value::str(int_list_text(&left_empty, "    ", 16))),
            ("has_follow".to_string(), Value::bool(has_follow)),
            ("follow".to_string(), Value::str(int_rows_text(&follow_rows, ""))),
        ],
    )
}

/// 语法树元数据：每条产生式的右部符号表。
fn go_tree_tables(analysis: &AnalysisResult) -> String {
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
        "go_tree_tables.go",
        vec![
            ("prod_start".to_string(), Value::str(int_list_text(&starts, "    ", 16))),
            ("prod_length".to_string(), Value::str(int_list_text(&lengths, "    ", 16))),
            ("prod_symbols".to_string(), Value::str(int_list_text(symbols_ref, "    ", 16))),
        ],
    )
}

/// 固定字面量词法规则表（按长度降序）。
fn go_lex_rules(
    token_defs: &BTreeMap<String, Vec<String>>,
    terminals: &[String],
    token_lex_order: &BTreeMap<String, i32>,
) -> Value {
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
                length: go_rune_count(literal),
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
                ("text".to_string(), Value::str(go_string(&rule.literal))),
                ("type".to_string(), Value::int(terminal_index(terminals, &rule.token_name) as i64)),
                ("length".to_string(), Value::int(rule.length as i64)),
                ("blank".to_string(), Value::int(if literal_can_start_blank(&rule.literal) { 1 } else { 0 })),
                ("order".to_string(), Value::int(rule.decl_order)),
            ])
        })
        .collect();
    Value::Array(rows)
}

/// `%token regex` / `%identifier` / `%commit` 的正则表。
#[allow(clippy::explicit_counter_loop)]
fn go_lex_regexes(
    lex_spec: &LexSpec,
    terminals: &[String],
    flags: &GoLexFlags,
) -> String {
    if !flags.has_regex {
        return String::new();
    }
    let mut regex_rows: Vec<Value> = Vec::new();
    let mut fallback_index = 0usize;
    for entry in lex_spec.regex.iter() {
        let order = match lex_spec.token_lex_order.get(entry.0) {
            Some(found) => *found as i64,
            None => fallback_index as i64,
        };
        fallback_index += 1;
        regex_rows.push(Value::Object(vec![
            ("pattern".to_string(), Value::str(go_string(entry.1))),
            ("type".to_string(), Value::int(terminal_index(terminals, entry.0) as i64)),
            ("order".to_string(), Value::int(order)),
        ]));
    }
    let mut commit_rows: Vec<Value> = Vec::new();
    let mut commit_aliases: Vec<Value> = Vec::new();
    let commit_rows_of = |commits: &[CommitSpec], commit_rows: &mut Vec<Value>, commit_aliases: &mut Vec<Value>| {
        for commit in commits {
            commit_rows.push(Value::Object(vec![
                ("pattern".to_string(), Value::str(go_string(&commit.pattern))),
                ("type".to_string(), Value::str(go_string(&commit.kind))),
                ("skip".to_string(), Value::bool(commit.is_skip)),
                ("order".to_string(), Value::int(commit.order as i64)),
            ]));
            if !commit.alias.is_empty() {
                commit_aliases.push(Value::Object(vec![
                    ("type".to_string(), Value::str(go_string(&commit.kind))),
                    ("alias".to_string(), Value::str(go_string(&commit.alias))),
                ]));
            }
        }
    };
    commit_rows_of(&lex_spec.commits, &mut commit_rows, &mut commit_aliases);
    render_template_internal(
        "go_lex_regexes.go",
        vec![
            ("regexes".to_string(), Value::Array(regex_rows)),
            ("has_identifier".to_string(), Value::bool(flags.has_identifier)),
            (
                "identifier_pattern".to_string(),
                Value::str(match flags.has_identifier {
                    true => go_string(lex_spec.identifier.as_deref().unwrap_or("")),
                    false => String::new(),
                }),
            ),
            ("has_commits".to_string(), Value::bool(flags.has_commits)),
            ("commits".to_string(), Value::Array(commit_rows)),
            ("commit_aliases".to_string(), Value::Array(commit_aliases)),
        ],
    )
}

/// 词法表段（固定字面量规则 + %space + 正则表 / DFA 表）。
fn go_lex_tables(
    request: &ProjectRequest<'_>,
    terminals: &[String],
    flags: &GoLexFlags,
    dfa: &GoLexDfaData,
) -> String {
    let empty_token_defs = BTreeMap::new();
    let token_defs = request.token_defs.unwrap_or(&empty_token_defs);
    let empty_lex = LexSpec::default();
    let lex_spec = request.lex_spec.unwrap_or(&empty_lex);
    let chars = match request.space_chars {
        Some(c) => c,
        None => blank_chars(),
    };
    let mut out = render_template_internal(
        "go_lex_tables.go",
        vec![
            ("rules".to_string(), go_lex_rules(token_defs, terminals, &lex_spec.token_lex_order)),
            ("skip_chars".to_string(), Value::str(go_string(chars))),
        ],
    );
    if flags.use_dfa {
        out.push_str(&dfa.tables);
    } else {
        out.push_str(&go_lex_regexes(lex_spec, terminals, flags));
    }
    out
}

/// 同步 Token / error 伪 Token / 非终结符名表等杂项表。
fn go_misc_tables(request: &ProjectRequest<'_>, analysis: &AnalysisResult) -> String {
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
        .map(|nonterm| Value::str(go_string(nonterm)))
        .collect();
    render_template_internal(
        "go_misc_tables.go",
        vec![
            ("sync_tokens".to_string(), Value::str(int_list_text(&sync_types, "    ", 16))),
            ("has_error_token".to_string(), Value::bool(request.uses_error)),
            ("error_token_id".to_string(), Value::int(error_token_id as i64)),
            ("nonterm_names".to_string(), Value::Array(nonterm_names)),
        ],
    )
}

/// 组装语义值类型定义（%union 时生成 ParserValue 结构体）。
fn go_value_type_decl(request: &ProjectRequest<'_>) -> String {
    let union_members = match (request.symbol_value_member, request.union_members) {
        (Some(_), Some(members)) => members,
        _ => return String::new(),
    };
    let members: Vec<Value> = union_members
        .iter()
        .map(|member| Value::str(go_member_field(member)))
        .collect();
    render_template_internal(
        "go_value_type_decl.go",
        vec![("members".to_string(), Value::Array(members))],
    )
}

/// 容量常量段与「期望 Token」表。
fn go_constants(analysis: &AnalysisResult, mode: &str) -> String {
    let ids = nonterm_ids(&analysis.nonterms);
    let start_id = ids
        .get(analysis.grammar.start.as_str())
        .copied()
        .unwrap_or(0);
    let mut expected_ids: BTreeMap<&str, i32> = BTreeMap::new();
    for (index, terminal) in analysis.terminals.iter().enumerate() {
        expected_ids.insert(terminal.as_str(), index as i32);
    }
    let mut expected_rows: Vec<Vec<i64>> = Vec::new();
    for row in expected_tokens_by_row(analysis) {
        let row_ids: Vec<i64> = row
            .iter()
            .map(|token| expected_ids.get(token.as_str()).copied().unwrap_or(0) as i64)
            .collect();
        expected_rows.push(row_ids);
    }
    render_template_internal(
        "go_constants.go",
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
            ("expected_rows".to_string(), Value::str(int_rows_text(&expected_rows, ""))),
            (
                "expected_fallback".to_string(),
                Value::str(go_string(expected_fallback_text(&analysis.mode))),
            ),
        ],
    )
}

/// 递归下降的表：非终结符 -> 产生式区间 + 语义槽位个数。
fn go_dd_tables(analysis: &AnalysisResult) -> String {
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
        "go_dd_tables.go",
        vec![
            ("prod_start".to_string(), Value::str(int_list_text(&starts, "\t", 16))),
            ("prod_count".to_string(), Value::str(int_list_text(&counts, "\t", 16))),
            ("prod_slots".to_string(), Value::str(int_list_text(&slots, "\t", 16))),
        ],
    )
}

/// Token 类型段（常量 + 名字表），进 token.go。
fn go_token_types(terminals: &[String], aliases: &BTreeMap<String, String>) -> String {
    let mut tokens: Vec<Value> = Vec::new();
    let mut names: Vec<Value> = Vec::new();
    for (index, terminal) in terminals.iter().enumerate() {
        tokens.push(Value::Object(vec![
            ("name".to_string(), Value::str(terminal.clone())),
            ("value".to_string(), Value::int(index as i64)),
        ]));
        names.push(Value::str(go_string(terminal)));
    }
    let mut alias_rows: Vec<Value> = Vec::new();
    for entry in aliases.iter() {
        alias_rows.push(Value::Object(vec![
            ("name".to_string(), Value::str(go_string(entry.0))),
            ("alias".to_string(), Value::str(go_string(entry.1))),
        ]));
    }
    render_template_internal(
        "go_token_types.go",
        vec![
            ("tokens".to_string(), Value::Array(tokens)),
            ("invalid_value".to_string(), Value::int(terminals.len() as i64)),
            ("names_count".to_string(), Value::int((terminals.len() + 1) as i64)),
            ("names".to_string(), Value::Array(names)),
            ("aliases".to_string(), Value::Array(alias_rows)),
        ],
    )
}

/// 语义动作分支（LR / LL / DD 共用一套 applyAction）。
fn go_action_cases(
    analysis: &AnalysisResult,
    translate_mode: &str,
    request: &ProjectRequest<'_>,
    file_name: &str,
) -> Result<String> {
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
            let translated = match translate_action(
                action,
                translate_mode,
                production.rhs.len() as i32,
                union_arg.as_ref(),
                false,
                false,
                false,
                false,
                true,
            ) {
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
        "go_action_cases.go",
        vec![("cases".to_string(), Value::Array(rows))],
    ))
}

/// 产生式展开分支（只有 LL 用）。
fn go_expand_cases(analysis: &AnalysisResult, terminals: &[String]) -> String {
    let terminal_set: BTreeSet<&str> =
        terminals.iter().map(|name| name.as_str()).collect();
    let ids = nonterm_ids(&analysis.nonterms);
    let push_call = |steps: &mut Vec<Value>, kind: &str, symbol: String, slot: i32| {
        steps.push(Value::Object(vec![
            ("is_comment".to_string(), Value::bool(false)),
            ("kind".to_string(), Value::str(kind)),
            ("symbol".to_string(), Value::str(symbol)),
            ("slot".to_string(), Value::int(slot as i64)),
        ]));
    };
    let push_symbol = |steps: &mut Vec<Value>, symbol: &str, slot: i32| {
        if terminal_set.contains(symbol) {
            let index = terminals.iter().position(|name| name == symbol).unwrap_or(0);
            push_call(steps, "sItemTerminal", index.to_string(), slot);
            return;
        }
        push_call(steps, "sItemNonterm", ids[symbol].to_string(), slot);
    };
    let mut rows: Vec<Value> = Vec::new();
    for production in &analysis.productions {
        let rhs = &production.rhs;
        let transform = production.transform.as_str();
        let mut steps: Vec<Value> = Vec::new();
        if transform == "left_base" {
            let base_length = production.base_rhs_length;
            push_call(
                &mut steps,
                "sItemLeftLoop",
                ids[rhs.last().expect("左递归右部非空").as_str()].to_string(),
                0,
            );
            push_call(&mut steps, "sItemActionKeep", production.id.to_string(), 0);
            let mut index = base_length as usize;
            while index > 0 {
                index -= 1;
                push_symbol(&mut steps, &rhs[index], 1 + index as i32);
            }
        } else if transform == "left_continue" {
            push_call(
                &mut steps,
                "sItemLeftLoop",
                ids[rhs.last().expect("左递归右部非空").as_str()].to_string(),
                0,
            );
            push_call(&mut steps, "sItemActionKeep", production.id.to_string(), 0);
            let mut index = rhs.len() - 1;
            while index > 0 {
                index -= 1;
                push_symbol(&mut steps, &rhs[index], 2 + index as i32);
            }
        } else if transform == "left_empty" {
            steps.push(Value::Object(vec![
                ("is_comment".to_string(), Value::bool(true)),
                ("kind".to_string(), Value::str("")),
                ("symbol".to_string(), Value::str("")),
                ("slot".to_string(), Value::int(0)),
            ]));
        } else {
            push_call(&mut steps, "sItemAction", production.id.to_string(), 0);
            let mut index = rhs.len();
            while index > 0 {
                index -= 1;
                push_symbol(&mut steps, &rhs[index], 1 + index as i32);
            }
        }
        rows.push(Value::Object(vec![
            ("id".to_string(), Value::int(production.id as i64)),
            ("steps".to_string(), Value::Array(steps)),
        ]));
    }
    render_template_internal(
        "go_expand_cases.go",
        vec![("prods".to_string(), Value::Array(rows))],
    )
}

/// 本模式的解析主循环入口（runLoop）。
fn go_run_loop(mode: &str) -> String {
    let target = if is_dd_mode(mode) {
        "runDdLoop"
    } else if is_glr_mode(mode) {
        "runGLRLoop"
    } else if is_lr_mode(mode) {
        "runLRLoop"
    } else {
        "runLLLoop"
    };
    render_template_internal(
        "go_run_loop.go",
        vec![("target".to_string(), Value::str(target))],
    )
}

/// import 块（标准库 + %import）；自带结尾空行（走 renderValues 不收尾）。
fn go_import_lines(request: &ProjectRequest<'_>, need_strconv: bool, need_regex: bool) -> String {
    let mut lines: Vec<Value> = Vec::new();
    let push = |line: &str, lines: &mut Vec<Value>| lines.push(Value::str(line));
    push("\"fmt\"", &mut lines);
    if need_regex {
        push("\"regexp\"", &mut lines);
    }
    if need_strconv {
        push("\"strconv\"", &mut lines);
    }
    push("\"strings\"", &mut lines);
    if let Some(imports) = request.imports {
        for name in imports {
            let text = name.trim_matches([' ', '\t', '\r', '\n']);
            if text.is_empty() {
                continue;
            }
            // `::` 归一成 `/`：Go 的 import 路径里有斜杠。
            let mut fixed = String::new();
            let chars: Vec<char> = text.chars().collect();
            let mut index = 0usize;
            while index < chars.len() {
                if chars[index] == ':' && index + 1 < chars.len() && chars[index + 1] == ':' {
                    fixed.push('/');
                    index += 2;
                    continue;
                }
                fixed.push(chars[index]);
                index += 1;
            }
            // 已经带引号的（含 `别名 "路径"` 写法）原样贴，否则补上引号。
            let line = if fixed.contains('"') {
                fixed
            } else {
                go_string(&fixed)
            };
            // 与标准库那几行重复的直接跳过。
            if lines.iter().any(|existing| existing.as_str() == Some(line.as_str())) {
                continue;
            }
            push(&line, &mut lines);
        }
    }
    render_template_internal(
        "go_import_lines.go",
        vec![("imports".to_string(), Value::Array(lines))],
    )
}

/// %package 在产物里留下的注释（Go 的 module path 写在 go.mod 里）。
fn go_package_comment(request: &ProjectRequest<'_>) -> String {
    if request.package_name.is_empty() {
        return String::new();
    }
    render_template_internal(
        "go_package_comment.go",
        vec![
            ("package".to_string(), Value::str(&request.package_name)),
            ("module".to_string(), Value::str(module_name(request))),
        ],
    )
}

/// 词法器各段的替换表。
struct GoLexerBlocks {
    string_block: String,
    match_block: String,
    number_block: String,
    identifier_block: String,
}

/// 组装词法器各段（按文法声明决定哪几块要发）。
fn build_go_lexer_blocks(request: &ProjectRequest<'_>, flags: &GoLexFlags) -> GoLexerBlocks {
    let empty_token_defs = BTreeMap::new();
    let token_defs = request.token_defs.unwrap_or(&empty_token_defs);
    let empty_lex = LexSpec::default();
    let lex_spec = request.lex_spec.unwrap_or(&empty_lex);
    let overridden =
        |name: &str| token_defs.contains_key(name) || lex_spec.regex.contains_key(name);
    let string_block = if !overridden("STRING") {
        load_template("go_lexer_string.go").as_str().to_string()
    } else {
        String::new()
    };
    let regex_loop = if !lex_spec.regex.is_empty() {
        load_template(if flags.use_dfa {
            "go_lexer_regex_loop_dfa.go"
        } else {
            "go_lexer_regex_loop.go"
        })
        .as_str()
        .to_string()
    } else {
        String::new()
    };
    let commit_loop = if !lex_spec.commits.is_empty() {
        load_template(if flags.use_dfa {
            "go_lexer_commit_loop_dfa.go"
        } else {
            "go_lexer_commit_loop.go"
        })
        .as_str()
        .to_string()
    } else {
        String::new()
    };
    let match_block = render_template_internal(
        "go_lexer_match.go",
        vec![
            ("lex_regex_loop".to_string(), Value::str(&regex_loop)),
            ("lex_commit_loop".to_string(), Value::str(&commit_loop)),
            ("has_commits".to_string(), Value::bool(flags.has_commits)),
        ],
    );
    let number_block = if !overridden("NUMBER") {
        load_template("go_lexer_number.go").as_str().to_string()
    } else {
        String::new()
    };
    let identifier_block = if lex_spec.identifier.is_some() {
        load_template(if flags.use_dfa {
            "go_lexer_identifier_dfa.go"
        } else {
            "go_lexer_identifier_regex.go"
        })
        .as_str()
        .to_string()
    } else if !overridden("VARIABLE") {
        load_template("go_lexer_identifier.go").as_str().to_string()
    } else {
        String::new()
    };
    GoLexerBlocks {
        string_block,
        match_block,
        number_block,
        identifier_block,
    }
}

/// 组装词法器（解析与词法模式共用同一份模板）。
fn go_lexer_text(request: &ProjectRequest<'_>, flags: &GoLexFlags) -> String {
    let blocks = build_go_lexer_blocks(request, flags);
    let empty_lex = LexSpec::default();
    let lex_spec = request.lex_spec.unwrap_or(&empty_lex);
    render_template_internal(
        "go_lexer.go",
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
fn go_user_code(request: &ProjectRequest<'_>, file_name: &str) -> String {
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
        "go_user_code.go",
        vec![("blocks".to_string(), Value::Array(blocks))],
    )
}

/// 关键字表段（只有 %identifier 声明时才发）。
fn go_keyword_section(request: &ProjectRequest<'_>) -> String {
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
                ("literal".to_string(), Value::str(go_string(literal))),
                ("token".to_string(), Value::str(entry.0.clone())),
            ]));
        }
    }
    render_template_internal(
        "go_lexer_keyword.go",
        vec![("rows".to_string(), Value::Array(rows))],
    )
}

/// %class_body 正文（贴成一组 `func (p *Parser) …` 方法）。
fn go_class_body(request: &ProjectRequest<'_>) -> String {
    let body = match request.class_body {
        Some(body) if !body.is_empty() => body,
        _ => return String::new(),
    };
    render_template_internal(
        "go_class_body.go",
        vec![(
            "body".to_string(),
            Value::str(with_line_markers(body, request.class_body_line + 1, "", "parser.go")),
        )],
    )
}

/// 组装 parser.go（解析模式）。
fn build_parser_go(
    request: &ProjectRequest<'_>,
    mode: &str,
    analysis: &AnalysisResult,
) -> Result<String> {
    let info = go_value_info(request);
    let terminals = &analysis.terminals;
    let mut flags = go_lex_flags(request);
    let dfa = if request.go_lexer == "dfa" {
        build_go_lex_dfa(request, terminals)?
    } else {
        GoLexDfaData::default()
    };
    flags.use_dfa = dfa.enabled;
    if flags.use_dfa {
        flags.has_regex = false;
    }
    let mut max_slots = 4usize;
    for production in &analysis.productions {
        max_slots = max_slots.max(production.rhs.len() + 3);
    }
    let mut tables = go_lex_tables(request, terminals, &flags, &dfa);
    tables.push_str(&render_template_internal(
        "go_section_marker.txt",
        vec![("title".to_string(), Value::str("分析表"))],
    ));
    if is_lr_mode(mode) {
        tables.push_str(&go_lr_tables(analysis));
    } else {
        tables.push_str(&go_ll_tables(analysis));
    }
    if !is_lr_mode(mode) {
        tables.push_str(&render_template_internal(
            "go_section_marker.txt",
            vec![("title".to_string(), Value::str("语法树表"))],
        ));
        tables.push_str(&go_tree_tables(analysis));
    }
    if is_glr_mode(mode) {
        tables.push_str(&go_glr_tables(analysis));
        if mode == "earley" || mode == "cyk" {
            tables.push_str(&go_chart_tables(analysis));
        }
    }
    if is_dd_mode(mode) {
        tables.push_str(&go_dd_tables(analysis));
    }
    tables.push_str(&go_misc_tables(request, analysis));

    let translate_mode = if is_dd_mode(mode) {
        "dd"
    } else if is_lr_mode(mode) {
        analysis.mode.as_str()
    } else {
        "ll1"
    };
    let action_cases = go_action_cases(analysis, translate_mode, request, "parser.go")?;
    let lr_action = render_template_internal(
        "go_lr_action.go",
        vec![
            ("value_type".to_string(), Value::str(&info.type_text)),
            ("lr_action_cases".to_string(), Value::str(&action_cases)),
        ],
    );
    let mut lr_text = lr_action;
    let mut ll_text = String::new();
    let mut dd_text = String::new();
    if is_dd_mode(mode) {
        dd_text = render_template_internal(
            "go_dd.go",
            vec![("value_type".to_string(), Value::str(&info.type_text))],
        );
    } else if is_glr_mode(mode) {
        lr_text.push_str(&render_template_internal(
            "go_glr.go",
            vec![
                ("value_type".to_string(), Value::str(&info.type_text)),
                ("chart".to_string(), Value::bool(mode == "earley" || mode == "cyk")),
            ],
        ));
        if mode == "earley" || mode == "cyk" {
            lr_text.push_str(&render_template_internal(
                "go_chart.go",
                vec![("earley".to_string(), Value::bool(mode == "earley"))],
            ));
        }
    } else if is_lr_mode(mode) {
        lr_text.push_str(&render_template_internal(
            "go_lr.go",
            vec![("value_type".to_string(), Value::str(&info.type_text))],
        ));
    } else {
        ll_text = render_template_internal(
            "go_ll.go",
            vec![
                ("value_type".to_string(), Value::str(&info.type_text)),
                (
                    "ll_expand_cases".to_string(),
                    Value::str(go_expand_cases(analysis, terminals)),
                ),
            ],
        );
    }

    let mut constants = go_value_type_decl(request);
    constants.push_str(&go_constants(analysis, mode));

    let empty_lex = LexSpec::default();
    let lex_spec = request.lex_spec.unwrap_or(&empty_lex);
    let engine = render_template_internal(
        "go_engine.go",
        vec![
            ("post_tokens".to_string(), Value::str(&lex_spec.post_tokens)),
            ("mode_name".to_string(), Value::str(mode_label_text(mode))),
            (
                "max_stack_depth".to_string(),
                Value::int(request.max_stack_depth.unwrap_or(0) as i64),
            ),
            ("max_errors".to_string(), Value::int(request.max_errors.unwrap_or(8) as i64)),
            (
                "error_recovery_tokens".to_string(),
                Value::int(request.error_recovery_tokens.unwrap_or(3) as i64),
            ),
            ("value_slots".to_string(), Value::int(max_slots as i64)),
            ("constants".to_string(), Value::str(&constants)),
            ("tables".to_string(), Value::str(&tables)),
            (
                "lexer_helpers".to_string(),
                Value::str(render_template_internal(
                    "go_lexer_helpers.go",
                    vec![("has_regex".to_string(), Value::bool(flags.has_regex))],
                )),
            ),
            ("value_helpers".to_string(), Value::str(go_value_helpers(request, terminals))),
            ("keyword_method".to_string(), Value::str(go_keyword_section(request))),
            ("glr".to_string(), Value::bool(is_glr_mode(mode))),
            ("dd".to_string(), Value::bool(is_dd_mode(mode))),
            ("run_loop".to_string(), Value::str(go_run_loop(mode))),
            ("lexer".to_string(), Value::str(go_lexer_text(request, &flags))),
            ("lr".to_string(), Value::str(&lr_text)),
            ("ll".to_string(), Value::str(&ll_text)),
            ("dd_body".to_string(), Value::str(&dd_text)),
            ("value_type".to_string(), Value::str(&info.type_text)),
        ],
    );

    let out = render_template_internal(
        "go_parser.go",
        vec![
            ("mode_name".to_string(), Value::str(mode_label_text(mode))),
            ("package_comment".to_string(), Value::str(go_package_comment(request))),
            (
                "imports".to_string(),
                Value::str(go_import_lines(request, flags.need_strconv, flags.has_regex)),
            ),
            ("user_code".to_string(), Value::str(go_user_code(request, "parser.go"))),
            ("engine".to_string(), Value::str(&engine)),
            ("class_body".to_string(), Value::str(go_class_body(request))),
        ],
    );
    Ok(out)
}

/// 「动作来自 .gram 第 N 行」的注释行；行号 0 返回空串。
pub fn grammar_line_marker(line_number: usize) -> String {
    if line_number == 0 {
        return String::new();
    }
    render_template_internal(
        "go_line_marker.go",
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
        "go_with_line_markers.go",
        vec![
            ("has_line".to_string(), Value::bool(line_number != 0)),
            ("line".to_string(), Value::int(line_number as i64)),
            ("indent".to_string(), Value::str(indent)),
            ("body".to_string(), Value::str(text)),
            ("file_name".to_string(), Value::str(file_name)),
        ],
    )
}

/// 生成解析产物 parser.go 的正文。
pub fn parser_go(request: &ProjectRequest<'_>, mode: &str, analysis: &AnalysisResult) -> Result<String> {
    build_parser_go(request, mode, analysis)
}

/// 生成 token.go 的正文。
pub fn token_go(request: &ProjectRequest<'_>, terminals: &[String]) -> String {
    let info = go_value_info(request);
    let empty_aliases = BTreeMap::new();
    let aliases = request
        .lex_spec
        .map(|lex| &lex.token_aliases)
        .unwrap_or(&empty_aliases);
    render_template_internal(
        "go_token.go",
        vec![
            ("package_comment".to_string(), Value::str(go_package_comment(request))),
            ("value_type".to_string(), Value::str(&info.type_text)),
            ("token_types".to_string(), Value::str(go_token_types(terminals, aliases))),
        ],
    )
}

/// 演示 main 里的 %commit + location 打印片段（Go）。
fn go_demo_commit_print(request: &ProjectRequest<'_>) -> String {
    let empty_lex = LexSpec::default();
    let lex_spec = request.lex_spec.unwrap_or(&empty_lex);
    if lex_spec.commits.is_empty() {
        return String::new();
    }
    // 纯静态片段：仍然过一遍引擎，把 {# #} 说明块收掉
    render_template_internal("go_demo_commit_print.go", vec![])
}

/// 生成 main.go 正文（%main 正文或内建 demo）。
pub fn main_go(request: &ProjectRequest<'_>, mode: &str, main_body: &str) -> String {
    let body = if !main_body.is_empty() {
        render_template_internal(
            "go_main_body.go",
            vec![("body".to_string(), Value::str(main_body))],
        )
    } else if is_glr_mode(mode) {
        let print = if request.tree {
            render_template_internal("go_glr_demo_result_tree.go", vec![])
        } else {
            render_template_internal("go_glr_demo_result_value.go", vec![])
        };
        render_template_internal(
            "go_glr_demo_main.go",
            vec![
                (
                    "glr_run".to_string(),
                    Value::str(if request.tree {
                        "engine.RunGLRTree(inputText)"
                    } else {
                        "engine.RunGLR(inputText)"
                    }),
                ),
                ("glr_print".to_string(), Value::str(print)),
                ("demo_commits".to_string(), Value::str(go_demo_commit_print(request))),
            ],
        )
    } else {
        render_template_internal(
            "go_demo_main.go",
            vec![
                ("tree".to_string(), Value::bool(request.tree)),
                ("dd".to_string(), Value::bool(is_dd_mode(mode))),
                ("demo_commits".to_string(), Value::str(go_demo_commit_print(request))),
            ],
        )
    };
    render_template_internal(
        "go_main.go",
        vec![
            ("mode_name".to_string(), Value::str(mode_label_text(mode))),
            ("package_comment".to_string(), Value::str(go_package_comment(request))),
            ("main_body".to_string(), Value::str(body)),
        ],
    )
}

/// 生成词法模式 main.go 正文。
pub fn lexer_main_go(request: &ProjectRequest<'_>, main_body: &str) -> String {
    let body = if !main_body.is_empty() {
        render_template_internal(
            "go_main_body.go",
            vec![("body".to_string(), Value::str(main_body))],
        )
    } else {
        load_template("go_lex_demo_main.go").as_str().to_string()
    };
    render_template_internal(
        "go_lex_main.go",
        vec![
            ("mode_name".to_string(), Value::str("LEX(词法模式)")),
            ("package_comment".to_string(), Value::str(go_package_comment(request))),
            ("main_body".to_string(), Value::str(body)),
        ],
    )
}

/// 生成词法模式 parser.go 正文。
pub fn lexer_go(request: &ProjectRequest<'_>, terminals: &[String]) -> String {
    let mut flags = go_lex_flags(request);
    let dfa = if request.go_lexer == "dfa" {
        build_go_lex_dfa(request, terminals).unwrap_or_default()
    } else {
        GoLexDfaData::default()
    };
    flags.use_dfa = dfa.enabled;
    if flags.use_dfa {
        flags.has_regex = false;
    }
    let tables = go_lex_tables(request, terminals, &flags, &dfa);
    let engine = render_template_internal(
        "go_lex_engine.go",
        vec![
            (
                "constants".to_string(),
                Value::str(render_template_internal(
                    "go_lex_constants.go",
                    vec![("terminal_count".to_string(), Value::int(terminals.len() as i64))],
                )),
            ),
            ("tables".to_string(), Value::str(&tables)),
            (
                "lexer_helpers".to_string(),
                Value::str(render_template_internal(
                    "go_lexer_helpers.go",
                    vec![("has_regex".to_string(), Value::bool(flags.has_regex))],
                )),
            ),
            ("value_helpers".to_string(), Value::str(go_value_helpers(request, terminals))),
            ("keyword_method".to_string(), Value::str(go_keyword_section(request))),
            ("max_errors".to_string(), Value::int(request.max_errors.unwrap_or(8) as i64)),
            ("lexer".to_string(), Value::str(go_lexer_text(request, &flags))),
        ],
    );
    render_template_internal(
        "go_parser.go",
        vec![
            ("mode_name".to_string(), Value::str("LEX(词法模式)")),
            ("package_comment".to_string(), Value::str(go_package_comment(request))),
            (
                "imports".to_string(),
                Value::str(go_import_lines(request, flags.need_strconv, flags.has_regex)),
            ),
            ("user_code".to_string(), Value::str(go_user_code(request, "parser.go"))),
            ("engine".to_string(), Value::str(&engine)),
            ("class_body".to_string(), Value::str(go_class_body(request))),
        ],
    )
}

/// Go module path（%package 的 `::` 归一成 `/`；没写时是 parserdemo）。
pub fn module_name(request: &ProjectRequest<'_>) -> String {
    if request.package_name.is_empty() {
        return "parserdemo".to_string();
    }
    let mut fixed = String::new();
    let chars: Vec<char> = request.package_name.chars().collect();
    let mut index = 0usize;
    while index < chars.len() {
        if chars[index] == ':' && index + 1 < chars.len() && chars[index + 1] == ':' {
            fixed.push('/');
            index += 2;
            continue;
        }
        fixed.push(chars[index]);
        index += 1;
    }
    fixed
}

/// 生成 go.mod 正文。
pub fn go_mod(request: &ProjectRequest<'_>) -> String {
    render_template_internal(
        "go_mod",
        vec![("module_name".to_string(), Value::str(module_name(request)))],
    )
}

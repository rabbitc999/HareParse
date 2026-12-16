//! Python 语言后端：把生成期算好的表重排成 Python 字面量，再套进
//! `templates/python_*.tmpl` 里的标准库运行时。
//!
//! 对应 C++ `code_gen_python.cpp`。工程组装（parser.py + main.py + RESULT.md
//! 的落盘管线、%main / %epilogue 收尾）在 `project.cpp`（随 #28 移植）；
//! 这里只提供 `parser_py` / `main_py` / `lexer_py` / `lexer_main_py` 四个
//! 生成函数与它们的全部辅助。

use crate::action_translator::translate_action;
use crate::analysis::{expected_fallback_text, expected_tokens_by_row, lookahead_key_of, AnalysisResult};
use crate::analysis_mode::{
    is_dd_mode, is_glr_mode, is_lr_mode, is_tree_draw_mode, mode_label_text, mode_name_text,
};
use crate::code_gen::{render_template_internal, render_value_template};
use crate::error::{Error, Result};
use crate::grammar_types::{blank_chars, literal_can_start_blank, EPSILON};
use crate::project::ProjectRequest;
use crate::template_engine::Value;
use crate::utils::load_template;
use std::collections::{BTreeMap, BTreeSet};

/// 一维整数表 → 模板的元素数组（哪几个数之后要换行在这里算，排版在模板里）。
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

/// 一维整数列表的正文（不含方括号）：每行 perLine 个，续行缩进 indent。
fn py_int_list(values: &[i64], indent: &str, per_line: usize) -> String {
    render_value_template(
        "python_int_array.txt",
        vec![
            ("values".to_string(), int_items(values, per_line)),
            ("indent".to_string(), Value::str(indent)),
        ],
    )
}

/// 二维整数表（ACTION / GOTO / 预测分析表）：方括号、换行、缩进都在模板里。
fn py_int_rows(rows: &[Vec<i64>], indent: &str) -> String {
    let lines: Vec<Value> = rows
        .iter()
        .map(|row| {
            Value::Object(vec![("items".to_string(), int_items(row, 12))])
        })
        .collect();
    render_value_template(
        "python_int_rows.txt",
        vec![
            ("rows".to_string(), Value::Array(lines)),
            ("indent".to_string(), Value::str(indent)),
        ],
    )
}

/// FOLLOW 集 → 模板的行数组（一个非终结符一行；Token 名不带 `TOKEN_` 前缀，
/// 空行由模板写成 `frozenset()`）。
fn py_follow_rows(analysis: &AnalysisResult) -> Value {
    let rows: Vec<Value> = analysis
        .nonterms
        .iter()
        .map(|nonterm| {
            let members: Vec<Value> = analysis
                .terminals
                .iter()
                .filter(|terminal| {
                    analysis
                        .follow
                        .get(nonterm)
                        .map(|set| set.contains(*terminal))
                        .unwrap_or(false)
                })
                .map(|terminal| Value::str(terminal.clone()))
                .collect();
            let empty = members.is_empty();
            Value::Object(vec![
                ("empty".to_string(), Value::bool(empty)),
                ("members".to_string(), Value::Array(members)),
            ])
        })
        .collect();
    Value::Array(rows)
}

/// 计算每条 DD 产生式的首 Token 集合，供运行时跳过不可能的分支。
///
/// 空产生式（可推出 epsilon）不做剪枝——它可能靠 FOLLOW 环境成功，
/// 首 Token 集合为空并不代表「任何 Token 都不行」。
fn py_dd_first_rows(analysis: &AnalysisResult) -> Value {
    let terminal_set: BTreeSet<&str> =
        analysis.terminals.iter().map(|name| name.as_str()).collect();
    let rows: Vec<Value> = analysis
        .productions
        .iter()
        .map(|production| {
            let mut first: BTreeSet<&str> = BTreeSet::new();
            let mut nullable = true;
            for symbol in &production.rhs {
                if terminal_set.contains(symbol.as_str()) {
                    first.insert(symbol.as_str());
                    nullable = false;
                    break;
                }
                let found = match analysis.first.get(symbol) {
                    Some(set) => set,
                    None => {
                        nullable = false;
                        break;
                    }
                };
                for token in found {
                    if token != EPSILON {
                        first.insert(token.as_str());
                    }
                }
                if !found.contains(EPSILON) {
                    nullable = false;
                    break;
                }
            }
            let members: Vec<Value> = analysis
                .terminals
                .iter()
                .filter(|terminal| first.contains(terminal.as_str()))
                .map(|terminal| Value::str(terminal.clone()))
                .collect();
            Value::Object(vec![
                ("any".to_string(), Value::bool(nullable)),
                ("members".to_string(), Value::Array(members)),
            ])
        })
        .collect();
    Value::Array(rows)
}

/// 非终结符到编号的映射。
fn nonterm_ids(nonterms: &[String]) -> BTreeMap<&str, i32> {
    let mut ids = BTreeMap::new();
    for (index, nonterm) in nonterms.iter().enumerate() {
        ids.insert(nonterm.as_str(), index as i32);
    }
    ids
}

/* ---------------- 分析表 ---------------- */

/// ACTION / GOTO / 产生式元数据（LR 家族共用）。
fn py_lr_tables(analysis: &AnalysisResult) -> String {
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
        // LR(k) / LALR(k)：ACTION 的第二层——按 k 元组展望符建列的归约/接受。
        // 编码 = Σ Token号 × 终结符个数^i（低位是窗口头），与运行时的
        // _lookahead_code 一致；按编码排好序让运行时二分。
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
    // 产物文本（`_ACTION = ` 这些行、节标题、方括号与换行）都在
    // python_lr_tables.py 里，生成器只摆数据。
    render_template_internal(
        "python_lr_tables.py",
        vec![
            ("action".to_string(), Value::str(py_int_rows(&actions, ""))),
            ("goto".to_string(), Value::str(py_int_rows(&gotos, ""))),
            ("has_reduce".to_string(), Value::bool(has_reduce)),
            ("reduce".to_string(), Value::str(py_int_rows(&reduces, ""))),
            (
                "lookahead_code".to_string(),
                Value::str(py_int_list(&code_list, "            ", 16)),
            ),
            (
                "lookahead_column".to_string(),
                Value::str(py_int_list(&column_list, "            ", 16)),
            ),
            (
                "production_length".to_string(),
                Value::str(py_int_list(&lengths, "            ", 16)),
            ),
            (
                "production_lhs".to_string(),
                Value::str(py_int_list(&lhs, "            ", 16)),
            ),
        ],
    )
}

/// 预测分析表与左递归空尾标记表（LL(1) / LL(0) / LL(k)）。
fn py_ll_tables(analysis: &AnalysisResult) -> String {
    // 列轴：k = 1 是 Token（密表）、k = 0 只有一列、k >= 2 是「用到的 k 元组」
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
    let mut code_list: Vec<i64> = Vec::new();
    let mut column_list: Vec<i64> = Vec::new();
    if k >= 2 {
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
    // LL(k) 的列编码 -> 列号字典：运行时用 dict.get 取代二分查找。
    let mut column_map = String::from("{");
    for index in 0..code_list.len() {
        if index != 0 {
            column_map.push_str(", ");
        }
        column_map.push_str(&format!("{}: {}", code_list[index], column_list[index]));
    }
    column_map.push('}');
    // 产物文本全在 python_ll_tables.py 里（`_LL_TABLE = ` 这些行、节标题、
    // FOLLOW 集），生成器只摆数据。
    render_template_internal(
        "python_ll_tables.py",
        vec![
            ("ll_table".to_string(), Value::str(py_int_rows(&table, ""))),
            ("has_columns".to_string(), Value::bool(k >= 2)),
            (
                "lookahead_code".to_string(),
                Value::str(py_int_list(&code_list, "            ", 16)),
            ),
            (
                "lookahead_column".to_string(),
                Value::str(py_int_list(&column_list, "            ", 16)),
            ),
            ("lookahead_map".to_string(), Value::str(&column_map)),
            (
                "left_empty".to_string(),
                Value::str(py_int_list(&left_empty, "            ", 16)),
            ),
            ("has_follow".to_string(), Value::bool(k != 0)),
            ("follow".to_string(), py_follow_rows(analysis)),
        ],
    )
}

/// GLR 的冲突候选动作表与起始符号。
///
/// 主动作在 ACTION 表里（与其它 LR 模式同一套）；这里只放「同一个 (状态, Token)
/// 单元里除主动作外的候选」，运行时按它把一个 GSS 节点分裂成多条路径。
fn py_glr_tables(analysis: &AnalysisResult) -> String {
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
    let empty_data = [0i64];
    let data_ref: &[i64] = if data.is_empty() { &empty_data } else { &data };
    render_template_internal(
        "python_glr_tables.py",
        vec![
            (
                "start_symbol".to_string(),
                Value::int((term_count + start_id) as i64),
            ),
            ("extra_start".to_string(), Value::str(py_int_rows(&to_rows(true), ""))),
            ("extra_count".to_string(), Value::str(py_int_rows(&to_rows(false), ""))),
            (
                "extra_data".to_string(),
                Value::str(py_int_list(data_ref, "            ", 16)),
            ),
        ],
    )
}

/// 递归下降的表：非终结符 -> 产生式区间 + 语义槽位个数。
///
/// 产生式在 `analysis.productions` 里是「同一左部连续排在一起」的（摊平时按
/// 非终结符名有序、规则内按声明顺序），所以一个非终结符对应一段连续编号；
/// 回溯时依次试的就是这个顺序。右部符号不在这里重发——直接查 `_TREE_PROD_*`
/// （那一套就是按同一份产生式编号建的）。
fn py_dd_tables(analysis: &AnalysisResult) -> String {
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
        "python_dd_tables.py",
        vec![
            ("prod_start".to_string(), Value::str(py_int_list(&starts, "            ", 16))),
            ("prod_count".to_string(), Value::str(py_int_list(&counts, "            ", 16))),
            ("prod_slots".to_string(), Value::str(py_int_list(&slots, "            ", 16))),
            ("first".to_string(), py_dd_first_rows(analysis)),
        ],
    )
}

/// 语法树元数据：产生式右部符号表（LL(1) 建树用）。
fn py_tree_tables(analysis: &AnalysisResult) -> String {
    let terminal_set: BTreeSet<&str> =
        analysis.terminals.iter().map(|name| name.as_str()).collect();
    let ids = nonterm_ids(&analysis.nonterms);
    let term_count = analysis.terminals.len() as i64;
    let mut starts: Vec<i64> = Vec::new();
    let mut lengths: Vec<i64> = Vec::new();
    let mut symbols: Vec<i64> = Vec::new();
    for production in &analysis.productions {
        starts.push(symbols.len() as i64);
        lengths.push(production.rhs.len() as i64);
        for symbol in &production.rhs {
            if terminal_set.contains(symbol.as_str()) {
                let index = analysis
                    .terminals
                    .iter()
                    .position(|name| name == symbol)
                    .unwrap_or(0);
                symbols.push(index as i64);
            } else {
                symbols.push(term_count + ids[symbol.as_str()] as i64);
            }
        }
    }
    // 产物文本在 python_tree_tables.py 里（节标题、三个表的行与方括号）
    let empty = [0i64];
    let symbols_ref: &[i64] = if symbols.is_empty() { &empty } else { &symbols };
    render_template_internal(
        "python_tree_tables.py",
        vec![
            ("prod_start".to_string(), Value::str(py_int_list(&starts, "            ", 16))),
            ("prod_length".to_string(), Value::str(py_int_list(&lengths, "            ", 16))),
            (
                "prod_symbols".to_string(),
                Value::str(py_int_list(symbols_ref, "            ", 16)),
            ),
        ],
    )
}

/// Earley / CYK 的图表元数据（原始规则 + CNF 规则 + 生成期索引）。
fn py_chart_tables(analysis: &AnalysisResult) -> String {
    let chart = crate::analysis::build_chart_grammar(analysis);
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
    // 生成期索引：Earley predictor 按非终结符查产生式，CYK 按 Token 查
    // 终结符规则，把运行时的全表线性扫描降为直接查表。
    let mut by_lhs: Vec<Vec<i64>> = vec![Vec::new(); chart.nonterm_count as usize];
    for prod in 0..chart.lhs.len() {
        by_lhs[chart.lhs[prod] as usize].push(prod as i64);
    }
    let mut unary_by_token: Vec<Vec<i64>> = vec![Vec::new(); chart.terminal_count as usize];
    for rule in 0..unary_token.len() {
        unary_by_token[unary_token[rule] as usize].push(rule as i64);
    }
    // CYK 按左部非终结符查二元规则：每个 (左部, 右部) 判定不必扫描整表。
    let mut by_left: Vec<Vec<i64>> = vec![Vec::new(); chart.nonterm_count as usize];
    for rule in 0..binary_left.len() {
        by_left[binary_left[rule] as usize].push(rule as i64);
    }
    let list = |items: &[i64]| py_int_list(items, "    ", 16);
    let lhs: Vec<i64> = chart.lhs.iter().map(|&v| v as i64).collect();
    let rhs_start: Vec<i64> = chart.rhs_start.iter().map(|&v| v as i64).collect();
    let rhs_length: Vec<i64> = chart.rhs_length.iter().map(|&v| v as i64).collect();
    let rhs_symbols: Vec<i64> = chart.rhs_symbols.iter().map(|&v| v as i64).collect();
    render_template_internal(
        "python_chart_tables.py",
        vec![
            ("start".to_string(), Value::int(chart.start_nonterm as i64)),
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
            ("by_lhs".to_string(), Value::str(py_int_rows(&by_lhs, ""))),
            ("unary_by_token".to_string(), Value::str(py_int_rows(&unary_by_token, ""))),
            ("by_left".to_string(), Value::str(py_int_rows(&by_left, ""))),
        ],
    )
}

/* ---------------- 词法表 ---------------- */

/// 字面量的 UTF-8 字符数（与 C 目标的字节数无关，Python 侧一律按字符算）。
fn utf8_length(text: &str) -> usize {
    text.chars().count()
}

/// 生成 Python 字符串字面量（UTF-8 源码，控制字符转义）。
///
/// 与 C++ 一致按字节遍历：控制字符（< 0x20 与 0x7f）转义成 \xHH，
/// 其余字节（含多字节 UTF-8 序列）原样保留。
fn py_string(text: &str) -> String {
    let mut out: Vec<u8> = Vec::with_capacity(text.len() + 2);
    out.extend_from_slice(b"\"");
    for raw in text.bytes() {
        match raw {
            b'\\' => out.extend_from_slice(b"\\\\"),
            b'"' => out.extend_from_slice(b"\\\""),
            b'\n' => out.extend_from_slice(b"\\n"),
            b'\r' => out.extend_from_slice(b"\\r"),
            b'\t' => out.extend_from_slice(b"\\t"),
            _ => {
                if raw < 0x20 || raw == 0x7f {
                    out.extend_from_slice(format!("\\x{:02x}", raw).as_bytes());
                } else {
                    out.push(raw);
                }
            }
        }
    }
    out.push(b'"');
    String::from_utf8(out).expect("py_string 输出保持合法 UTF-8（除转义外字节原样保留）")
}

/// 固定字面量词法规则表（按长度降序，同长度按定义序）。
fn py_lex_rules(
    token_defs: &BTreeMap<String, Vec<String>>,
    token_lex_order: &BTreeMap<String, i32>,
) -> String {
    // PyLexRule：literal / token_name / length / blank / order（排序用）/
    // decl_order（产物最后一列）
    struct Rule {
        literal: String,
        token_name: String,
        length: i64,
        blank: bool,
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
                literal: py_string(literal),
                token_name: entry.0.clone(),
                length: utf8_length(literal) as i64,
                blank: literal_can_start_blank(literal),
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
                ("literal".to_string(), Value::str(&rule.literal)),
                ("token_name".to_string(), Value::str(&rule.token_name)),
                ("length".to_string(), Value::int(rule.length)),
                ("blank".to_string(), Value::bool(rule.blank)),
                ("decl_order".to_string(), Value::int(rule.decl_order)),
            ])
        })
        .collect();
    // 节标题与整张规则表的文本在 python_lex_rules.py 里（它同时是
    // 「# ---------- 词法表 ----------」这一节的开头）
    render_template_internal(
        "python_lex_rules.py",
        vec![("rules".to_string(), Value::Array(rows))],
    )
}

/// 取 Token 前跳过的空白字符集（`%space`）。
///
/// 字面量里的 `\b` 已经展开成六个空白字符，所以这里就是一张普通字符表。
fn py_skip_chars(space_chars: Option<&str>) -> String {
    let chars: &str = match space_chars {
        Some(chars) => chars,
        None => blank_chars(),
    };
    render_template_internal(
        "python_lex_skip_chars.py",
        vec![("chars".to_string(), Value::str(py_string(chars)))],
    )
}

/// 关键字表（像标识符的字面量）：%identifier 的 DFA 命中后查它。
fn py_keywords(token_defs: &BTreeMap<String, Vec<String>>) -> String {
    let mut keywords: Vec<(String, String)> = Vec::new();
    for entry in token_defs.iter() {
        for literal in entry.1 {
            let mut identifier = !literal.is_empty()
                && (literal.as_bytes()[0].is_ascii_alphabetic() || literal.as_bytes()[0] == b'_');
            let mut index = 1;
            while identifier && index < literal.len() {
                let ch = literal.as_bytes()[index];
                identifier = ch.is_ascii_alphanumeric() || ch == b'_';
                index += 1;
            }
            if identifier {
                keywords.push((py_string(literal), entry.0.clone()));
            }
        }
    }
    let rows: Vec<Value> = keywords
        .iter()
        .map(|keyword| {
            Value::Object(vec![
                ("literal".to_string(), Value::str(&keyword.0)),
                ("token_name".to_string(), Value::str(&keyword.1)),
            ])
        })
        .collect();
    render_template_internal(
        "python_keywords.py",
        vec![("keywords".to_string(), Value::Array(rows))],
    )
}

/// `%token regex` / `%identifier` / `%commit` 的**正则表**。
///
/// 产物里不再放 DFA 表：词法匹配交给 Python 的 `re` 模块（`re.compile` 在
/// 模块加载时编译一次）。
#[allow(clippy::explicit_counter_loop)]
fn py_lex_regexes(
    regex_defs: &BTreeMap<String, String>,
    identifier_pattern: Option<&str>,
    commits: &[crate::grammar_types::CommitSpec],
    token_lex_order: &BTreeMap<String, i32>,
    out: &mut String,
) {
    let has_identifier = identifier_pattern.is_some();
    let mut regex_rules: Vec<Value> = Vec::new();
    let mut fallback_order = 0i64;
    for entry in regex_defs.iter() {
        let order = match token_lex_order.get(entry.0) {
            Some(found) => *found as i64,
            None => fallback_order,
        };
        fallback_order += 1;
        regex_rules.push(Value::Object(vec![
            ("pattern".to_string(), Value::str(py_string(entry.1))),
            ("token_name".to_string(), Value::str(entry.0.clone())),
            ("order".to_string(), Value::int(order)),
        ]));
    }
    let mut commit_res: Vec<Value> = Vec::new();
    let mut commit_aliases: Vec<Value> = Vec::new();
    for commit in commits {
        commit_res.push(Value::Object(vec![
            ("pattern".to_string(), Value::str(py_string(&commit.pattern))),
            ("type".to_string(), Value::str(py_string(&commit.kind))),
            ("skip".to_string(), Value::bool(commit.is_skip)),
            ("order".to_string(), Value::int(commit.order as i64)),
        ]));
        if !commit.alias.is_empty() {
            commit_aliases.push(Value::Object(vec![
                ("type".to_string(), Value::str(py_string(&commit.kind))),
                ("alias".to_string(), Value::str(py_string(&commit.alias))),
            ]));
        }
    }
    out.push_str(&render_template_internal(
        "python_lex_regexes.py",
        vec![
            ("regex_rules".to_string(), Value::Array(regex_rules)),
            ("has_identifier".to_string(), Value::bool(has_identifier)),
            (
                "identifier_pattern".to_string(),
                Value::str(match identifier_pattern {
                    Some(pattern) => py_string(pattern),
                    None => String::new(),
                }),
            ),
            ("commit_res".to_string(), Value::Array(commit_res)),
            ("commit_aliases".to_string(), Value::Array(commit_aliases)),
        ],
    ));
}

/// `--lexer dfa` 的 DFA 表：把等价 ASCII 子集正则编译成生成期表。
///
/// 只要有一条 `%token regex` / `%identifier` / `%commit` 不属于已证明等价
/// 的子集，就返回 `Ok(None)`，调用方整份回退到标准库 `re`。
fn py_lex_dfa_tables(request: &ProjectRequest<'_>) -> Result<Option<String>> {
    let empty_lex = Default::default();
    let lex_spec = request.lex_spec.unwrap_or(&empty_lex);
    let mut patterns: Vec<(String, String)> = lex_spec
        .regex
        .iter()
        .map(|(name, pattern)| (name.clone(), pattern.clone()))
        .collect();
    if let Some(identifier) = &lex_spec.identifier {
        patterns.push(("__identifier__".to_string(), identifier.clone()));
    }
    for (index, commit) in lex_spec.commits.iter().enumerate() {
        patterns.push((format!("__commit{}__", index), commit.pattern.clone()));
    }
    if patterns
        .iter()
        .any(|pattern| !crate::regex_check::cpp_dfa_compatible(&pattern.1))
    {
        return Ok(None);
    }
    let compiled = crate::regex_dfa::compile_all(&patterns)?;
    let class_count = compiled.cells.len().max(1);
    let class_map: Vec<Value> = (0..256usize)
        .map(|code| Value::int(compiled.byte_map[code] as i64))
        .collect();
    let find_row = |name: &str| -> Option<&crate::regex_dfa::CompiledRegex> {
        compiled.compiled.iter().find(|entry| entry.name == name)
    };
    let dfa_values = |entry: &crate::regex_dfa::CompiledRegex| -> (String, String) {
        let mut trans = Vec::new();
        let mut accept = Vec::new();
        for state in 0..entry.dfa.state_count as usize {
            for class in 0..class_count {
                let next = entry
                    .dfa
                    .transitions
                    .get(&(state as i32))
                    .and_then(|row| row.get(&(class as i32)))
                    .copied()
                    .unwrap_or(0);
                trans.push(next.to_string());
            }
            accept.push(if entry.dfa.accept.contains(&(state as i32)) {
                "True"
            } else {
                "False"
            }
            .to_string());
        }
        (trans.join(", "), accept.join(", "))
    };
    let mut regex_rules: Vec<Value> = Vec::new();
    for (index, (name, _)) in lex_spec.regex.iter().enumerate() {
        let entry = match find_row(name) {
            Some(entry) => entry,
            None => continue,
        };
        let (trans, accept) = dfa_values(entry);
        let order = lex_spec
            .token_lex_order
            .get(name)
            .copied()
            .unwrap_or(index as i32);
        regex_rules.push(Value::Object(vec![
            ("trans".to_string(), Value::str(trans)),
            ("accept".to_string(), Value::str(accept)),
            ("token".to_string(), Value::str(name.clone())),
            ("order".to_string(), Value::int(order as i64)),
        ]));
    }
    let identifier = match find_row("__identifier__") {
        Some(entry) => {
            let (trans, accept) = dfa_values(entry);
            Value::Object(vec![
                ("trans".to_string(), Value::str(trans)),
                ("accept".to_string(), Value::str(accept)),
            ])
        }
        None => Value::str("None"),
    };
    let mut commit_rules: Vec<Value> = Vec::new();
    let mut commit_aliases: Vec<Value> = Vec::new();
    for (index, commit) in lex_spec.commits.iter().enumerate() {
        let entry = match find_row(&format!("__commit{}__", index)) {
            Some(entry) => entry,
            None => continue,
        };
        let (trans, accept) = dfa_values(entry);
        commit_rules.push(Value::Object(vec![
            ("trans".to_string(), Value::str(trans)),
            ("accept".to_string(), Value::str(accept)),
            ("type".to_string(), Value::str(py_string(&commit.kind))),
            ("skip".to_string(), Value::bool(commit.is_skip)),
            ("order".to_string(), Value::int(commit.order as i64)),
        ]));
        if !commit.alias.is_empty() {
            commit_aliases.push(Value::Object(vec![
                ("type".to_string(), Value::str(py_string(&commit.kind))),
                ("alias".to_string(), Value::str(py_string(&commit.alias))),
            ]));
        }
    }
    Ok(Some(render_template_internal(
        "python_lex_dfa.py",
        vec![
            ("class_count".to_string(), Value::int(class_count as i64)),
            ("class_map".to_string(), Value::Array(class_map)),
            ("regex_rules".to_string(), Value::Array(regex_rules)),
            ("identifier".to_string(), identifier),
            ("commit_rules".to_string(), Value::Array(commit_rules)),
            ("commit_aliases".to_string(), Value::Array(commit_aliases)),
        ],
    )))
}

/// 语义动作分支（LR / LL / DD 共用一套 `_apply_action`）。
fn py_action_cases(analysis: &AnalysisResult, translate_mode: &str) -> Result<String> {
    fn trim(text: &str) -> &str {
        text.trim_matches([' ', '\t', '\n', '\r', '\u{0b}', '\u{0c}'])
    }
    let mut cases: Vec<Value> = Vec::new();
    for production in &analysis.productions {
        if production.transform == "left_empty" {
            continue;
        }
        let action = trim(&production.action);
        let translated = if action.is_empty() {
            "result.value = None".to_string()
        } else {
            match translate_action(action, translate_mode, production.rhs.len() as i32, None, false, true, false, false, false) {
                Ok(text) => text,
                Err(mut error) => {
                    // 动作出错时补上 .gram 里的行号（翻译器手上只有动作原文）
                    if error.line == 0 && production.action_line != 0 {
                        error.line = production.action_line;
                    }
                    return Err(error);
                }
            }
        };
        // 动作正文按行拆开（空行丢掉），缩进由 python_action_cases.py 统一给
        let mut lines: Vec<Value> = Vec::new();
        for line in translated.split('\n') {
            let line = trim(line);
            if !line.is_empty() {
                lines.push(Value::str(line));
            }
        }
        // 标注这段动作来自 .gram 的哪一行：Python 没有 #line，只能用注释
        let marker_text = grammar_line_marker(production.action_line);
        let marker = trim(&marker_text).to_string();
        let has_marker = !marker.is_empty();
        cases.push(Value::Object(vec![
            ("id".to_string(), Value::int(production.id as i64)),
            ("has_marker".to_string(), Value::bool(has_marker)),
            ("marker".to_string(), Value::str(marker)),
            ("lines".to_string(), Value::Array(lines)),
        ]));
    }
    // 分支文本（`if/elif production == N:` 与 12 空格缩进）全在
    // python_action_cases.py 里
    Ok(render_template_internal(
        "python_action_cases.py",
        vec![("cases".to_string(), Value::Array(cases))],
    ))
}

/// 产生式展开分支（仅 LL(1) / LL(k)）。
fn py_expand_cases(
    analysis: &AnalysisResult,
    terminals: &[String],
    ids: &BTreeMap<&str, i32>,
) -> String {
    let terminal_set: BTreeSet<&str> =
        terminals.iter().map(|name| name.as_str()).collect();
    let make_call =
        |kind: &str, terminal: bool, name: &str, id: i32, slot: i32| -> Value {
            Value::Object(vec![
                ("kind".to_string(), Value::str(kind)),
                ("terminal".to_string(), Value::bool(terminal)),
                ("name".to_string(), Value::str(name)),
                ("id".to_string(), Value::int(id as i64)),
                ("slot".to_string(), Value::int(slot as i64)),
            ])
        };
    let push_symbol = |symbol: &str, slot: i32| -> Value {
        if terminal_set.contains(symbol) {
            return make_call("_ITEM_TERMINAL", true, symbol, 0, slot);
        }
        make_call("_ITEM_NONTERM", false, "", ids[symbol] , slot)
    };
    // 展开分支的文本全在 python_expand_cases.py 里，这里只摆数据
    let mut expand_prods: Vec<Value> = Vec::new();
    for production in &analysis.productions {
        let rhs = &production.rhs;
        let transform = production.transform.as_str();
        let mut pushes: Vec<Value> = Vec::new();
        let mut note = String::new();
        if transform == "left_base" {
            let base_length = production.base_rhs_length;
            pushes.push(make_call(
                "_ITEM_LEFT_LOOP",
                false,
                "",
                ids[rhs.last().expect("左递归右部非空").as_str()],
                0,
            ));
            pushes.push(make_call("_ITEM_ACTION_KEEP", false, "", production.id, 0));
            let mut index = base_length as usize;
            while index > 0 {
                index -= 1;
                pushes.push(push_symbol(&rhs[index], 1 + index as i32));
            }
        } else if transform == "left_continue" {
            pushes.push(make_call(
                "_ITEM_LEFT_LOOP",
                false,
                "",
                ids[rhs.last().expect("左递归右部非空").as_str()],
                0,
            ));
            pushes.push(make_call("_ITEM_ACTION_KEEP", false, "", production.id, 0));
            let mut index = rhs.len() - 1;
            while index > 0 {
                index -= 1;
                pushes.push(push_symbol(&rhs[index], 2 + index as i32));
            }
        } else if transform == "left_empty" {
            note = "# 空尾规则由 LeftLoop 直接完成".to_string();
        } else {
            pushes.push(make_call("_ITEM_ACTION", false, "", production.id, 0));
            let mut index = rhs.len();
            while index > 0 {
                index -= 1;
                pushes.push(push_symbol(&rhs[index], 1 + index as i32));
            }
        }
        expand_prods.push(Value::Object(vec![
            ("id".to_string(), Value::int(production.id as i64)),
            ("note".to_string(), Value::str(&note)),
            ("pushes".to_string(), Value::Array(pushes)),
        ]));
    }
    render_template_internal(
        "python_expand_cases.py",
        vec![("productions".to_string(), Value::Array(expand_prods))],
    )
}

/// 模式入口 `_run_loop`。
fn py_run_loop(mode: &str) -> String {
    let target = if is_dd_mode(mode) {
        "_run_dd_loop"
    } else if is_glr_mode(mode) {
        "_run_glr_loop"
    } else if is_lr_mode(mode) {
        "_run_lr_loop"
    } else {
        "_run_ll_loop"
    };
    render_template_internal(
        "python_run_loop_method.py",
        vec![("target".to_string(), Value::str(target))],
    )
}

/* ---------------- 组装 ---------------- */

/// 容量常量段。
fn py_constants(analysis: &AnalysisResult, mode: &str) -> String {
    let mut max_slots = 4usize;
    for production in &analysis.productions {
        max_slots = max_slots.max(production.rhs.len() + 3);
    }
    let ids = nonterm_ids(&analysis.nonterms);
    let start_id = ids
        .get(analysis.grammar.start.as_str())
        .copied()
        .unwrap_or(0);
    // `_EXPECTED` 的每一行：这一行期望哪些 Token（LR 与 LL 都要，放共用常量段）
    let mut expected_ids: BTreeMap<&str, i32> = BTreeMap::new();
    for (index, terminal) in analysis.terminals.iter().enumerate() {
        expected_ids.insert(terminal.as_str(), index as i32);
    }
    let mut expected_rows: Vec<Value> = Vec::new();
    for row in expected_tokens_by_row(analysis) {
        let token_ids: Vec<i64> = row
            .iter()
            .map(|token| expected_ids.get(token.as_str()).copied().unwrap_or(0) as i64)
            .collect();
        expected_rows.push(Value::Object(vec![(
            "cells".to_string(),
            Value::str(py_int_list(&token_ids, "", 16)),
        )]));
    }
    // 常量段的文本全在 python_constants.py 里，这里只摆数据
    render_template_internal(
        "python_constants.py",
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
            ("value_slots".to_string(), Value::int(max_slots as i64)),
            ("expected_rows".to_string(), Value::Array(expected_rows)),
            (
                "expected_fallback".to_string(),
                Value::str(py_string(expected_fallback_text(&analysis.mode))),
            ),
            ("glr".to_string(), Value::bool(is_glr_mode(mode))),
            ("dd".to_string(), Value::bool(is_dd_mode(mode))),
        ],
    )
}

/// Token 类型段（常量 + 名字表）。
fn py_token_types(
    terminals: &[String],
    aliases: &BTreeMap<String, String>,
) -> String {
    let mut tokens: Vec<Value> = Vec::new();
    let mut names: Vec<Value> = Vec::new();
    for (index, terminal) in terminals.iter().enumerate() {
        tokens.push(Value::Object(vec![
            ("name".to_string(), Value::str(terminal.clone())),
            ("value".to_string(), Value::int(index as i64)),
        ]));
        names.push(Value::str(py_string(terminal)));
    }
    let mut alias_rows: Vec<Value> = Vec::new();
    for entry in aliases.iter() {
        alias_rows.push(Value::Object(vec![
            ("name".to_string(), Value::str(py_string(entry.0))),
            ("alias".to_string(), Value::str(py_string(entry.1))),
        ]));
    }
    render_template_internal(
        "python_token_types.py",
        vec![
            ("tokens".to_string(), Value::Array(tokens)),
            ("invalid_id".to_string(), Value::int(terminals.len() as i64)),
            ("names".to_string(), Value::Array(names)),
            ("aliases".to_string(), Value::Array(alias_rows)),
        ],
    )
}

/// Python 产物不支持的 C 专属写法检查。
fn check_python_supported(request: &ProjectRequest<'_>) -> Result<()> {
    if request.value_type.is_some() {
        return Err(Error::new(
            "Python 产物不支持 %value_type：Python 的语义值是任意对象（词法器直接给出 str / int / float），不需要声明类型",
            0,
        ));
    }
    if request.union_body.is_some() {
        return Err(Error::new(
            "Python 产物不支持 %union / %token <成员>：Python 的语义值是任意对象，没有联合体成员这一层",
            0,
        ));
    }
    if !request.cpp_namespace.is_empty() {
        return Err(Error::new(
            "Python 产物不支持 %namespace / --namespace：Python 没有命名空间，改解析器类名请用 %class / --class",
            0,
        ));
    }
    Ok(())
}

/* ---------------- 词法器各段 ---------------- */

/// 词法器各段的替换表。
struct LexerBlocks {
    string_block: String,
    match_block: String,
    number_block: String,
    identifier_block: String,
}

/// 将 %postlex 正文缩进到 Python 类的方法内。
fn python_hook(body: &str) -> String {
    let mut result = String::new();
    for line in body.split_inclusive('\n') {
        result.push_str("        ");
        result.push_str(line);
    }
    result
}

/// 组装词法器各段（哪几段生效由文法声明的词法规则决定）。
fn build_lexer_blocks(request: &ProjectRequest<'_>) -> LexerBlocks {
    let empty_token_defs = BTreeMap::new();
    let token_defs = request.token_defs.unwrap_or(&empty_token_defs);
    let empty_lex = Default::default();
    let lex_spec = request.lex_spec.unwrap_or(&empty_lex);
    let overridden =
        |name: &str| token_defs.contains_key(name) || lex_spec.regex.contains_key(name);

    // 内建字符串：用户自己声明了 STRING 的词法规则时不生成
    let string_block = if !overridden("STRING") {
        load_template("python_lexer_string.py").as_str().to_string()
    } else {
        String::new()
    };
    let regex_loop = if !lex_spec.regex.is_empty() {
        load_template("python_lexer_regex_loop.py").as_str().to_string()
    } else {
        String::new()
    };
    let match_block = render_template_internal(
        "python_lexer_match.py",
        vec![("lex_regex_loop".to_string(), Value::str(&regex_loop))],
    );
    // 数字：用户自己声明了 NUMBER 的词法规则时不生成
    let number_block = if !overridden("NUMBER") {
        load_template("python_lexer_number.py").as_str().to_string()
    } else {
        String::new()
    };
    // 标识符：%identifier 的正则优先；用户自己声明了 VARIABLE 时两条都跳过
    let identifier_block = if lex_spec.identifier.is_some() {
        load_template("python_lexer_identifier_dfa.py")
            .as_str()
            .to_string()
    } else if !overridden("VARIABLE") {
        load_template("python_lexer_identifier.py").as_str().to_string()
    } else {
        String::new()
    };
    LexerBlocks {
        string_block,
        match_block,
        number_block,
        identifier_block,
    }
}

/// 同步 Token / error 伪 Token / 非终结符名表等杂项表。
fn py_misc_tables(request: &ProjectRequest<'_>, analysis: &AnalysisResult) -> String {
    let mut sync_tokens: Vec<Value> = Vec::new();
    if let Some(tokens) = request.sync_tokens {
        for token in tokens {
            if !analysis.terminals.contains(token) {
                continue;
            }
            sync_tokens.push(Value::str(token.clone()));
        }
    }
    let has_sync = !sync_tokens.is_empty();
    let mut error_token_id = 0usize;
    if request.uses_error {
        if let Some(found) = analysis.terminals.iter().position(|name| name == "error") {
            error_token_id = found;
        }
    }
    let nonterm_names: Vec<Value> = analysis
        .nonterms
        .iter()
        .map(|nonterm| Value::str(py_string(nonterm)))
        .collect();
    // 这一段的文本在 python_misc_tables.py 里，这里只摆数据
    render_template_internal(
        "python_misc_tables.py",
        vec![
            ("sync_tokens".to_string(), Value::Array(sync_tokens)),
            ("has_sync".to_string(), Value::bool(has_sync)),
            ("has_error".to_string(), Value::bool(request.uses_error)),
            ("error_token_id".to_string(), Value::int(error_token_id as i64)),
            ("nonterm_names".to_string(), Value::Array(nonterm_names)),
        ],
    )
}

/// 演示 main 里的 `%commit` 打印片段：行号 + 类型 + 原文。
fn py_demo_commit_print(request: &ProjectRequest<'_>, engine_expr: &str) -> String {
    let empty_lex = Default::default();
    let lex_spec = request.lex_spec.unwrap_or(&empty_lex);
    if lex_spec.commits.is_empty() {
        return String::new();
    }
    render_template_internal(
        "python_demo_commit_print.py",
        vec![("engine".to_string(), Value::str(engine_expr))],
    )
}

/// 绘图能力的产物片段（语法树绘图 / 语法图）。
///
/// 两套能力的白名单不同（见 `is_tree_draw_mode` / `is_glr_mode`）：语法树绘图
/// 只给 `lalr` / `lr1` / `ielr`，语法图只给 `glr`；不在白名单里时四个片段
/// 全是空串，产物与没有这个功能时逐字节相同。
struct PyDrawBlocks {
    common: String,
    tree: String,
    graph: String,
    demo: String,
}

/// 按模式渲染上面四个片段（不在白名单里就全给空串）。
fn py_draw_blocks(mode: &str, mode_label: &str) -> PyDrawBlocks {
    let tree_draw = is_tree_draw_mode(mode);
    let graph_draw = is_glr_mode(mode);
    if !tree_draw && !graph_draw {
        return PyDrawBlocks {
            common: String::new(),
            tree: String::new(),
            graph: String::new(),
            demo: String::new(),
        };
    }
    let common = render_template_internal(
        "python_draw_common.py",
        vec![("mode_label".to_string(), Value::str(mode_label))],
    );
    if tree_draw {
        let tree = render_template_internal(
            "python_draw_tree.py",
            vec![("mode_label".to_string(), Value::str(mode_label))],
        );
        // 这两段小片段也要过一遍模板引擎（模板头上有 `{# … #}` 说明）
        let demo = render_template_internal("python_draw_demo_tree.py", vec![]);
        PyDrawBlocks { common, tree, graph: String::new(), demo }
    } else {
        let graph = render_template_internal(
            "python_draw_graph.py",
            vec![("mode_label".to_string(), Value::str(mode_label))],
        );
        let demo = render_template_internal("python_draw_demo_graph.py", vec![]);
        PyDrawBlocks { common, tree: String::new(), graph, demo }
    }
}

/// 演示 main 的正文（没有写 %main 时用）。
fn py_demo_body(request: &ProjectRequest<'_>, mode: &str) -> String {
    if is_glr_mode(mode) {
        let print = if request.tree {
            "    for index in range(engine.glr_result_count()):\n        print(\"结果[%d] 语法树:\" % index)\n        tree = engine.glr_tree(index)\n        if tree is not None:\n            tree.print()\n"
        } else {
            "    for index in range(engine.glr_result_count()):\n        print(\"结果[%d]: %r\" % (index,\n                                 engine.glr_result(index)))\n"
        };
        return render_template_internal(
            "python_glr_demo_main.py",
            vec![
                (
                    "glr_run".to_string(),
                    Value::str(if request.tree {
                        "engine.run_glr_tree(input_text)"
                    } else {
                        "engine.run_glr(input_text)"
                    }),
                ),
                ("glr_print".to_string(), Value::str(print)),
                // 语法图：只有 glr 档有（--svg / --dot 才会多打行）
                ("draw".to_string(), Value::bool(is_glr_mode(mode))),
                (
                    "demo_drawings".to_string(),
                    Value::str(py_draw_blocks(mode, &mode_label_text(mode)).demo),
                ),
                (
                    "demo_commits".to_string(),
                    Value::str(py_demo_commit_print(request, "engine")),
                ),
            ],
        );
    }
    let tree_print = render_template_internal("python_demo_tree_print.py", vec![]);
    if is_dd_mode(mode) {
        // DD：与 LR 那套一样「读一行 → 解析 → 打结果 / 树」，只是多一句
        // 「只保留第 1 条匹配路径」的说明（回溯式不像 GLR 那样列全部解释）
        return render_template_internal(
            "python_dd_demo_main.py",
            vec![
                (
                    "demo_commits".to_string(),
                    Value::str(py_demo_commit_print(request, "engine")),
                ),
                (
                    "demo_tree".to_string(),
                    Value::str(if request.tree { tree_print } else { String::new() }),
                ),
            ],
        );
    }
    let draw = py_draw_blocks(mode, &mode_label_text(mode));
    render_template_internal(
        "python_demo_main.py",
        vec![
            (
                "demo_commits".to_string(),
                Value::str(py_demo_commit_print(request, "engine")),
            ),
            // 语法树绘图：只有 lalr / lr1 / ielr 这三档有（--svg / --dot）
            ("draw".to_string(), Value::bool(!draw.demo.is_empty())),
            ("demo_drawings".to_string(), Value::str(draw.demo)),
            (
                "demo_tree".to_string(),
                Value::str(if request.tree { tree_print } else { String::new() }),
            ),
        ],
    )
}

/// 解析器类名（%class / --class；空 = 缺省 `Parser`）。
pub fn class_name(request: &ProjectRequest<'_>) -> String {
    if request.python_class.is_empty() {
        "Parser".to_string()
    } else {
        request.python_class.clone()
    }
}

/// 「动作来自 .gram 第 N 行」的注释行；行号 0 返回空串。
pub fn grammar_line_marker(line_number: usize) -> String {
    if line_number == 0 {
        return String::new();
    }
    // 路径留在模板里当占位符：收尾时由 Project 换成真实的 .gram 路径（与 C 的 #line 同一套）。
    // 注意 C++ 这里用 renderValues（不收尾换行）：模板以换行收尾，注释行自己带 \n。
    crate::code_gen::render_template_internal(
        "python_grammar_line_marker.txt",
        vec![("line".to_string(), Value::int(line_number as i64))],
    )
}

/// %code / %main / %epilogue 正文的 Python 缩进归一化。
///
/// 去首尾空行、按最小公共缩进（tab 记 4 列）去缩进，行首剩余 tab 统一换成
/// 4 个空格；行首空白之外的字符一个都不动（多行字符串内容保持不变）。
pub fn normalize_user_code(code: &str) -> String {
    // 1. 切行（顺手吃掉行尾的 \r，文法文件可能是 CRLF）
    let mut lines: Vec<String> = Vec::new();
    for line in code.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        lines.push(line.to_string());
    }
    // split('x\n') 会在结尾多出一个空串（C++ 的写法在结尾换行后不再加空行）
    if lines.last().map(|line| line.is_empty()).unwrap_or(false) && code.ends_with('\n') {
        lines.pop();
    }
    let is_blank = |line: &str| line.chars().all(|ch| ch == ' ' || ch == '\t');
    // 2. 去掉首尾的空行
    let mut begin = 0usize;
    let mut end = lines.len();
    while begin < end && is_blank(&lines[begin]) {
        begin += 1;
    }
    while end > begin && is_blank(&lines[end - 1]) {
        end -= 1;
    }
    if begin == end {
        return String::new();
    }
    // 3. 所有非空行的最小前导空白宽度（tab 记 4 列）就是公共缩进
    let mut min_indent = 0usize;
    let mut saw_content = false;
    for line in &lines[begin..end] {
        if is_blank(line) {
            continue;
        }
        let mut width = 0usize;
        for ch in line.chars() {
            match ch {
                ' ' => width += 1,
                '\t' => width += 4,
                _ => break,
            }
        }
        if !saw_content || width < min_indent {
            min_indent = width;
            saw_content = true;
        }
    }
    // 4. 去掉公共缩进；剩下的前导 tab 统一换成 4 个空格
    let mut out = String::new();
    for line in &lines[begin..end] {
        if is_blank(line) {
            out.push('\n');
            continue;
        }
        let bytes = line.as_bytes();
        let mut cursor = 0usize;
        let mut width = 0usize;
        while cursor < bytes.len() && width < min_indent {
            match bytes[cursor] {
                b' ' => width += 1,
                b'\t' => width += 4,
                _ => break,
            }
            cursor += 1;
        }
        while cursor < bytes.len() && (bytes[cursor] == b' ' || bytes[cursor] == b'\t') {
            if bytes[cursor] == b'\t' {
                out.push_str("    ");
            } else {
                out.push(' ');
            }
            cursor += 1;
        }
        out.push_str(&line[cursor..]);
        out.push('\n');
    }
    out
}

/// 解析产物文件名。
pub fn parser_file_name() -> &'static str {
    "parser.py"
}

/// main 产物文件名。
pub fn main_file_name() -> &'static str {
    "main.py"
}

/// 词法表段（固定字面量规则表 + `%token regex` / `%identifier` 的正则表）。
///
/// 解析产物与词法模式共用这一段；写完就是「# ---------- 词法表 ----------」到
/// `py_lex_regexes` 结束，后面的分析表由调用方自己接着拼。
fn py_lex_tables(request: &ProjectRequest<'_>, out: &mut String) -> Result<()> {
    let empty_token_defs = BTreeMap::new();
    let token_defs = request.token_defs.unwrap_or(&empty_token_defs);
    let empty_lex = Default::default();
    let lex_spec = request.lex_spec.unwrap_or(&empty_lex);
    out.push_str(&py_lex_rules(token_defs, &lex_spec.token_lex_order));
    out.push_str(&py_skip_chars(request.space_chars));
    out.push_str(&py_keywords(token_defs));
    if request.lexer == "dfa" {
        if let Some(tables) = py_lex_dfa_tables(request)? {
            out.push_str(&tables);
            return Ok(());
        }
    }
    py_lex_regexes(
        &lex_spec.regex,
        lex_spec.identifier.as_deref(),
        &lex_spec.commits,
        &lex_spec.token_lex_order,
        out,
    );
    Ok(())
}

/// 词法模式的常量段：只需要 Token 个数（词法 DFA 用的表在词法表段里）。
fn py_lex_constants(terminals: &[String]) -> String {
    render_template_internal(
        "python_lex_constants.py",
        vec![("terminal_count".to_string(), Value::int(terminals.len() as i64))],
    )
}

/// python_lexer.py 模板的公共值（lex_skip_loop 那段注释两边一致）。
fn lexer_values(request: &ProjectRequest<'_>, blocks: &LexerBlocks) -> Vec<(String, Value)> {
    let empty_lex = Default::default();
    let lex_spec = request.lex_spec.unwrap_or(&empty_lex);
    vec![
        (
            "post_lex".to_string(),
            Value::str(python_hook(&lex_spec.post_lex)),
        ),
        (
            "lex_skip_loop".to_string(),
            Value::str(
                "        while _lex_is_skip_char(self._peek_char()):\n            # 空白也可能是 Token（%define NL \"\\n\" / %token SP \"\\b\"）：\n            # 命中以空白开头的字面量就停手，交给词法匹配\n            if _lex_blank_rule_hit(self._input, self._text_pos):\n                break\n            self._read_char()",
            ),
        ),
        ("lex_string_block".to_string(), Value::str(&blocks.string_block)),
        ("lex_match_block".to_string(), Value::str(&blocks.match_block)),
        ("lex_number_block".to_string(), Value::str(&blocks.number_block)),
        ("lex_identifier_block".to_string(), Value::str(&blocks.identifier_block)),
    ]
}

/// %code … %endcode 用户正文的归一化与行号标注（解析产物 / 词法产物共用）。
fn user_code_text(request: &ProjectRequest<'_>) -> String {
    let mut user_code = String::new();
    let via_lines = request
        .lines
        .as_ref()
        .map(|lines| !lines.user_blocks.is_empty())
        .unwrap_or(false);
    if via_lines {
        let lines = request.lines.as_ref().expect("上面刚判过 Some");
        for index in 0..lines.user_blocks.len() {
            let normalized = normalize_user_code(&lines.user_blocks[index]);
            if normalized.is_empty() {
                continue;
            }
            if !user_code.is_empty() {
                user_code.push('\n');
            }
            // 这块用户代码来自 .gram 的哪一行（%code … %endcode）
            if index < lines.user_block_lines.len() {
                user_code.push_str(&grammar_line_marker(lines.user_block_lines[index]));
            }
            user_code.push_str(&normalized);
        }
        user_code
    } else {
        normalize_user_code(&request.user_code)
    }
}

/// python_parser.py 的公共值（解析模式 / 词法模式共用）。
#[allow(clippy::too_many_arguments)]
fn parser_py_common_values(
    request: &ProjectRequest<'_>,
    mode_name: &str,
    constants: String,
    terminals: &[String],
    tables: String,
    engine: String,
    lex: bool,
    tree_draw: String,
    draw_common: String,
    tree_class: bool,
) -> Vec<(String, Value)> {
    let empty_aliases = BTreeMap::new();
    let aliases = request
        .lex_spec
        .map(|lex| &lex.token_aliases)
        .unwrap_or(&empty_aliases);
    let user_code = user_code_text(request);
    vec![
        ("mode_name".to_string(), Value::str(mode_name)),
        ("class".to_string(), Value::str(class_name(request))),
        (
            "user_code".to_string(),
            Value::str(if user_code.is_empty() {
                String::new()
            } else {
                render_template_internal(
                    "python_user_code_block.txt",
                    vec![("body".to_string(), Value::str(user_code))],
                )
            }),
        ),
        ("constants".to_string(), Value::str(constants)),
        ("token_types".to_string(), Value::str(py_token_types(terminals, aliases))),
        ("tables".to_string(), Value::str(tables)),
        ("engine".to_string(), Value::str(engine)),
        ("lex".to_string(), Value::bool(lex)),
        ("tree_draw".to_string(), Value::str(tree_draw)),
        ("draw_common".to_string(), Value::str(draw_common)),
        ("tree_class".to_string(), Value::bool(tree_class)),
    ]
}

/// 生成解析产物 parser.py 的正文（不含工程组装层的 %epilogue 收尾）。
pub fn parser_py(
    request: &ProjectRequest<'_>,
    mode: &str,
    analysis: &AnalysisResult,
) -> Result<String> {
    check_python_supported(request)?;
    let terminals = &analysis.terminals;
    // 表段（词法表在 py_lex_tables 里，分析表接着拼）
    let mut tables = String::new();
    py_lex_tables(request, &mut tables)?;
    // 分析表 / 语法树表两节的标题与前置空行都在各自的模板里
    if is_lr_mode(mode) {
        tables.push_str(&py_lr_tables(analysis));
        if is_glr_mode(mode) {
            tables.push_str(&py_glr_tables(analysis));
            if mode == "earley" || mode == "cyk" {
                tables.push_str(&py_chart_tables(analysis));
            }
        }
    } else {
        tables.push_str(&py_ll_tables(analysis));
    }
    if !is_lr_mode(mode) {
        tables.push_str(&py_tree_tables(analysis));
    }
    if is_dd_mode(mode) {
        tables.push_str(&py_dd_tables(analysis));
    }
    tables.push('\n');
    tables.push_str(&py_misc_tables(request, analysis));

    // 动作分支：LR 家族按「分析栈右部切片」取 $n，LL(1) 与 DD 按帧槽位取
    let action_cases = if is_lr_mode(mode) {
        py_action_cases(analysis, &analysis.mode)?
    } else if is_dd_mode(mode) {
        // DD 的 values 与 LL 的语义帧同一个约定（第 0 个槽位留空），但错误恢复
        // 那套 yyerrok / yyclearin 在递归下降里没有落点，所以翻译模式要传
        // "dd"（翻译器会给出明确报错，而不是静默生成一个不起作用的调用）
        py_action_cases(analysis, "dd")?
    } else {
        py_action_cases(analysis, "ll1")?
    };

    // 引擎
    let blocks = build_lexer_blocks(request);
    let lexer = render_template_internal("python_lexer.py", lexer_values(request, &blocks));

    let mut lr_text = render_template_internal(
        "python_lr_action.py",
        vec![
            ("lr_action_cases".to_string(), Value::str(&action_cases)),
            ("yy_helpers".to_string(), Value::bool(!is_dd_mode(mode))),
            (
                "slot_note".to_string(),
                Value::str(if is_dd_mode(mode) {
                    "``$1`` 就是 ``values[1]``，第 0 个槽位留空"
                } else {
                    "``$1`` 就是 ``values[0]``"
                }),
            ),
        ],
    );
    let mut ll_text = String::new();
    let dd_text;
    // 绘图（语法树 / 语法图）：白名单外的模式这四个片段都是空串
    let draw = py_draw_blocks(mode, &mode_label_text(mode));
    if is_dd_mode(mode) {
        // DD：动作分支 + 带回溯的递归下降驱动（不建表，直接照文法走）
        dd_text = render_template_internal("python_dd.py", vec![]);
        ll_text = String::new();
    } else if is_lr_mode(mode) {
        if is_glr_mode(mode) {
            // GLR：动作分支 + 图结构栈驱动（替代 LR 的分析栈驱动）
            lr_text.push_str(&render_template_internal(
                "python_glr.py",
                vec![
                    ("lr_name".to_string(), Value::str(mode_name_text(mode))),
                    (
                        "chart".to_string(),
                        Value::bool(mode == "earley" || mode == "cyk"),
                    ),
                ],
            ));
            if mode == "earley" || mode == "cyk" {
                lr_text.push_str(&render_template_internal(
                    "python_chart.py",
                    vec![("earley".to_string(), Value::bool(mode == "earley"))],
                ));
            }
        } else {
            lr_text.push_str(&render_template_internal(
                "python_lr.py",
                vec![("lr_name".to_string(), Value::str(mode_name_text(mode)))],
            ));
        }
        dd_text = String::new();
    } else {
        ll_text = render_template_internal(
            "python_ll.py",
            vec![(
                "ll_expand_cases".to_string(),
                Value::str(py_expand_cases(analysis, terminals, &nonterm_ids(&analysis.nonterms))),
            )],
        );
        dd_text = String::new();
    }

    let empty_lex = Default::default();
    let lex_spec = request.lex_spec.unwrap_or(&empty_lex);
    let engine = render_template_internal(
        "python_engine.py",
        vec![
            (
                "post_tokens".to_string(),
                Value::str(python_hook(&lex_spec.post_tokens)),
            ),
            ("class".to_string(), Value::str(class_name(request))),
            ("mode_name".to_string(), Value::str(mode_label_text(mode))),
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
            // 槽位个数由 py_constants 算好（模块常量 _VALUE_SLOTS）
            ("value_slots".to_string(), Value::str("_VALUE_SLOTS")),
            ("glr".to_string(), Value::bool(is_glr_mode(mode))),
            ("run_loop".to_string(), Value::str(py_run_loop(mode))),
            ("lexer".to_string(), Value::str(&lexer)),
            ("lr".to_string(), Value::str(&lr_text)),
            ("ll".to_string(), Value::str(&ll_text)),
            ("dd".to_string(), Value::str(&dd_text)),
            ("draw_graph".to_string(), Value::str(&draw.graph)),
        ],
    );

    let text = render_template_internal(
        "python_parser.py",
        parser_py_common_values(
            request,
            &mode_label_text(mode),
            py_constants(analysis, mode),
            terminals,
            tables,
            engine,
            false,
            draw.tree,
            draw.common,
            true,
        ),
    );
    let mut text = text;
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    Ok(text)
}

/// 生成 main.py 正文（%main 正文或内建 demo）。
pub fn main_py(request: &ProjectRequest<'_>, mode: &str, main_body: &str) -> String {
    let body = if !main_body.is_empty() {
        // %main：正文整段替换内建 demo（用户正文就是 main.py 的顶层代码）
        render_template_internal(
            "python_main_block.txt",
            vec![("body".to_string(), Value::str(normalize_user_code(main_body)))],
        )
    } else {
        py_demo_body(request, mode)
    };
    render_template_internal(
        "python_main.py",
        vec![
            ("mode_name".to_string(), Value::str(mode_label_text(mode))),
            ("class".to_string(), Value::str(class_name(request))),
            ("demo_body".to_string(), Value::str(body)),
        ],
    )
}

/// 生成词法模式产物 parser.py 正文。
pub fn lexer_py(request: &ProjectRequest<'_>, terminals: &[String]) -> Result<String> {
    check_python_supported(request)?;
    // 表段：词法模式的产物里只有词法表（没有分析表 / 语法树表）
    let mut tables = String::new();
    py_lex_tables(request, &mut tables)?;
    // 词法器：与解析产物同一份模板（顺序与 C / C++17 目标一致）
    let blocks = build_lexer_blocks(request);
    let lexer = render_template_internal("python_lexer.py", lexer_values(request, &blocks));
    // 引擎：词法模式只有词法器 + tokenize（没有驱动与语义动作）
    let engine = render_template_internal(
        "python_lex_engine.py",
        vec![
            ("class".to_string(), Value::str(class_name(request))),
            ("mode_name".to_string(), Value::str("LEX(词法模式)")),
            (
                "max_errors".to_string(),
                Value::str(request.max_errors.unwrap_or(8).to_string()),
            ),
            ("lexer".to_string(), Value::str(&lexer)),
        ],
    );
    let text = render_template_internal(
        "python_parser.py",
        parser_py_common_values(
            request,
            "LEX(词法模式)",
            py_lex_constants(terminals),
            terminals,
            tables,
            engine,
            true,
            String::new(),
            String::new(),
            false,
        ),
    );
    let mut text = text;
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    Ok(text)
}

/// 生成词法模式 main.py 正文。
pub fn lexer_main_py(request: &ProjectRequest<'_>, main_body: &str) -> String {
    let body = if !main_body.is_empty() {
        // %main：正文整段替换内建 demo（用户正文就是 main.py 的顶层代码）
        render_template_internal(
            "python_main_block.txt",
            vec![("body".to_string(), Value::str(normalize_user_code(main_body)))],
        )
    } else {
        render_template_internal(
            "python_lex_demo_main.py",
            vec![(
                "demo_commits".to_string(),
                Value::str(py_demo_commit_print(request, "lexer")),
            )],
        )
    };
    render_template_internal(
        "python_lex_main.py",
        vec![
            ("mode_name".to_string(), Value::str("LEX(词法模式)")),
            ("class".to_string(), Value::str(class_name(request))),
            ("demo_body".to_string(), Value::str(body)),
        ],
    )
}

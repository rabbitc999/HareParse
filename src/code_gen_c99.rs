//! C99 后端：parser.c / parser.h / parser_token.* / parser_table.c / main.c。
//!
//! 对应 C++ 的 `code_gen_c99.cpp`（`CodeGenC99` 静态方法）。与
//! [`crate::code_gen`]（共用部分）分开：这里放 C99 特有的词法器、LL / LR
//! 运行时、语法树、分析表与整段拼装。共用部分通过 [`crate::code_gen`] 调用
//! （`action_cases` / `destructor_symbol_groups` / `extract_section` /
//! `resolve_line_directives`）。
//!
//! C99 产物模板（`source/templates/c99_*.tmpl`）走 [`crate::template_engine`]：
//! 占位符 `{{ 变量 }}` 由这里摆「名字 -> 值」。

use crate::analysis::{
    expected_fallback_text, expected_tokens_by_row, lookahead_key_of, AnalysisResult,
};
use crate::analysis_mode::{is_dd_mode, is_lr_mode, mode_label_text, mode_name_text};
use crate::code_gen::{action_cases, destructor_symbol_groups, render_template_internal};
use crate::error::{Error, Result};
use crate::grammar_types::{
    literal_can_start_blank, literal_has_blank_wildcard, CommitSpec, Grammar, LexSpec,
    PriorityConfig,
};
use crate::regex_dfa;
use crate::regex_vm;
use crate::template_engine::Value;
use crate::utils::{load_template, var_c_string};
use std::collections::{BTreeMap, HashMap, HashSet};

// ---------------------------------------------------------------------------
//  小工具
// ---------------------------------------------------------------------------

/// 转义会提前结束 C 块注释的「星号 + 斜杠」序列。
fn comment_safe_text(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == b'*' && index + 1 < bytes.len() && bytes[index + 1] == b'/' {
            out.push_str("*\\/");
            index += 2;
            continue;
        }
        // 正则文本按字节抄写（UTF-8 字节序列原样保留）
        out.push(bytes[index] as char);
        index += 1;
    }
    out
}

/// 判断字面量是否像标识符。
fn is_identifier_literal(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.is_empty() {
        return false;
    }
    if !(bytes[0].is_ascii_alphabetic() || bytes[0] == b'_') {
        return false;
    }
    bytes[1..].iter().all(|ch| ch.is_ascii_alphanumeric() || *ch == b'_')
}

/// 按 UTF-8 统计字符个数。
fn utf8_length(text: &str) -> usize {
    text.chars().count()
}

/// 字符串数组 → 模板数组值。
fn text_array(items: Vec<String>) -> Value {
    Value::Array(items.into_iter().map(Value::Str).collect())
}

/// 拆多行文本（保留空行，包括结尾那个空行）；空串返回空数组。
fn split_lines(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut begin = 0usize;
    while begin <= text.len() {
        let found = text[begin..].find('\n').map(|offset| begin + offset);
        let end = match found {
            Some(at) => at,
            None => text.len(),
        };
        lines.push(text[begin..end].to_string());
        match found {
            None => break,
            Some(at) => begin = at + 1,
        }
    }
    if lines.len() == 1 && lines[0].is_empty() {
        lines.clear();
    }
    lines
}

// ---------------------------------------------------------------------------
//  关键字表
// ---------------------------------------------------------------------------

/// 生成关键字表与 Parser_TokenKeyword。
fn generator_keyword_c(
    token_defs: &BTreeMap<String, Vec<String>>,
    static_prefix: &str,
) -> String {
    let mut rows: Vec<Value> = Vec::new();
    for (token, literals) in token_defs {
        for literal in literals {
            if is_identifier_literal(literal) {
                rows.push(Value::Object(vec![
                    ("text".to_string(), Value::str(var_c_string(literal))),
                    ("token".to_string(), Value::str(token.clone())),
                ]));
            }
        }
    }
    // 表体与逗号整个在模板里：这里只把每行的两个字摆好
    let count = rows.len();
    render_template_internal(
        "c99_keyword_table.c",
        vec![
            ("keywords".to_string(), Value::Array(rows)),
            ("keyword_count".to_string(), Value::str(count.to_string())),
            ("static_prefix".to_string(), Value::str(static_prefix)),
        ],
    )
}

// ---------------------------------------------------------------------------
//  词法 DFA / VM 表
// ---------------------------------------------------------------------------

/// 生成扩展正则的有序程序、规则描述和元数据（返回要追加的表文本）。
fn generator_lex_vm_c(
    patterns: &[(String, String)],
    entries: &[(String, String)],
    has_identifier: bool,
    commits: &[CommitSpec],
    token_lex_order: &BTreeMap<String, i32>,
) -> Result<String> {
    let mut programs: Vec<Value> = Vec::new();
    let mut descriptors: Vec<String> = Vec::new();
    for (index, pattern) in patterns.iter().enumerate() {
        let program = regex_vm::compile(&pattern.1)?;
        let name = format!("s_ParserRegexVm{}", index);
        let mut rows: Vec<Value> = Vec::new();
        for instruction in &program.code {
            let mut row = format!(
                "{{ {}, {}, {}, {}, {{ ",
                instruction.op, instruction.next, instruction.other, instruction.value
            );
            for (byte, item) in instruction.bits.iter().enumerate() {
                if byte != 0 {
                    row.push_str(", ");
                }
                row.push_str(&item.to_string());
            }
            row.push_str(&format!(
                " }}, {}u, {}u }}",
                instruction.range_offset, instruction.range_count
            ));
            rows.push(Value::str(row));
        }
        let mut ranges: Vec<Value> = program
            .ranges
            .iter()
            .map(|point| Value::str(format!("{}u", point)))
            .collect();
        if ranges.is_empty() {
            ranges.push(Value::str("0u"));
        }
        // 指令表按「一条指令一行」保留结构，码点区间表按每行 25 项切行。
        programs.push(Value::Object(vec![
            ("name".to_string(), Value::str(name.clone())),
            ("rows".to_string(), Value::Array(rows)),
            (
                "ranges_lines".to_string(),
                Value::Array(chunk_c_array_lines(&ranges, 25)),
            ),
        ]));
        descriptors.push(format!(
            "{{ {}, {}u, {}u, {}u, {}Ranges, {} }}",
            name,
            program.code.len(),
            program.entry,
            program.groups,
            name,
            if program.unicode { "1" } else { "0" }
        ));
    }

    let mut regex_descriptors: Vec<Value> = Vec::new();
    let mut regex_types: Vec<Value> = Vec::new();
    let mut regex_orders: Vec<Value> = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        regex_descriptors.push(Value::str(descriptors[index].clone()));
        regex_types.push(Value::str(format!("TOKEN_{}", entry.0)));
        let order = match token_lex_order.get(&entry.0) {
            Some(found) => *found,
            None => index as i32,
        };
        regex_orders.push(Value::str(order.to_string()));
    }

    let commit_start = entries.len() + usize::from(has_identifier);
    let mut commit_descriptors: Vec<Value> = Vec::new();
    let mut commit_types: Vec<Value> = Vec::new();
    let mut commit_skips: Vec<Value> = Vec::new();
    let mut commit_orders: Vec<Value> = Vec::new();
    for (index, commit) in commits.iter().enumerate() {
        commit_descriptors.push(Value::str(descriptors[commit_start + index].clone()));
        commit_types.push(Value::str(var_c_string(&commit.kind)));
        commit_skips.push(Value::str(if commit.is_skip { "1u" } else { "0u" }));
        commit_orders.push(Value::str(commit.order.to_string()));
    }
    if commits.is_empty() {
        commit_descriptors.push(Value::str("{ NULL, 0u, 0u, 0u, NULL, 0 }"));
        commit_types.push(Value::str("NULL"));
        commit_skips.push(Value::str("0u"));
        commit_orders.push(Value::str("0"));
    }
    let commit_types_len = commit_types.len();

    let any_unicode = patterns.iter().any(|pattern| regex_vm::unicode_mode(&pattern.1));
    let unicode_data = if any_unicode {
        load_template("regex_unicode_data.h").as_str().to_string()
    } else {
        String::new()
    };
    let runtime = format!("{}{}", unicode_data, load_template("regex_vm_runtime.h").as_str());
    // 渲染 VM 表段：指令表逐条一行，一维区间与属性表每行 25 项。
    Ok(render_template_internal(
        "c99_lex_vm_tables.c",
        vec![
            ("runtime".to_string(), Value::str(runtime)),
            ("programs".to_string(), Value::Array(programs)),
            ("has_regex".to_string(), Value::Bool(!entries.is_empty())),
            ("has_identifier".to_string(), Value::Bool(has_identifier)),
            ("regex_descriptors".to_string(), Value::Array(regex_descriptors)),
            (
                "regex_types_lines".to_string(),
                Value::Array(chunk_c_array_lines(&regex_types, 25)),
            ),
            (
                "regex_orders_lines".to_string(),
                Value::Array(chunk_c_array_lines(&regex_orders, 25)),
            ),
            ("commit_descriptors".to_string(), Value::Array(commit_descriptors)),
            (
                "commit_types_lines".to_string(),
                Value::Array(chunk_c_array_lines(&commit_types, 25)),
            ),
            (
                "commit_skips_lines".to_string(),
                Value::Array(chunk_c_array_lines(&commit_skips, 25)),
            ),
            (
                "commit_orders_lines".to_string(),
                Value::Array(chunk_c_array_lines(&commit_orders, 25)),
            ),
            (
                "commit_slots".to_string(),
                Value::str(commit_types_len.to_string()),
            ),
            (
                "identifier_descriptor".to_string(),
                Value::str(if has_identifier {
                    descriptors[entries.len()].clone()
                } else {
                    String::new()
                }),
            ),
        ],
    ))
}

/// 把 C 一维数组元素按每行 `per_line` 项拼成带缩进的源码行，供模板逐行输出。
///
/// 模板引擎没有取模运算，因此长数组在生成期切行；C 数值字面量已由调用方带好
/// `u` 后缀，这里只负责逗号分隔与缩进，保持与 Rust 产物一致的 25 项换行风格。
///
/// # 参数
/// - `values`：已转成 C 字面量文本的数组元素；
/// - `per_line`：每行最多放几项（0 视为 1，避免无限循环）。
fn chunk_c_array_lines(values: &[Value], per_line: usize) -> Vec<Value> {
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

/// 生成 %token regex / %identifier 的 DFA 表与识别接口。
///
/// 先把所有正则（`%token regex`、`%identifier`、`%commit`）收集成统一模式
/// 表，需要 VM 时走正则虚拟机路径，否则编译成极小 DFA 并摊平字符类表、
/// 转移表和接受表。
/// 返回（声明段、表定义段）；正则语法有误返回 `Err`。
///
/// # Errors
/// 正则解析失败、DFA 编译失败或生成表缺少必要的字符类映射时返回 `Error`。
pub fn lex_dfa(
    token_defs: &BTreeMap<String, Vec<String>>,
    regex_defs: &BTreeMap<String, String>,
    identifier_pattern: Option<&str>,
    commits: &[CommitSpec],
    token_lex_order: &BTreeMap<String, i32>,
) -> Result<(String, String)> {
    let (identifier, has_identifier) = match identifier_pattern {
        Some(pattern) => (pattern, true),
        None => ("", false),
    };
    let entries: Vec<(String, String)> = regex_defs
        .iter()
        .map(|entry| (entry.0.clone(), entry.1.clone()))
        .collect();
    let mut patterns = entries.clone();
    if has_identifier {
        patterns.push(("__identifier__".to_string(), identifier.to_string()));
    }
    for (index, commit) in commits.iter().enumerate() {
        patterns.push((format!("__commit{}__", index), commit.pattern.clone()));
    }
    let mut has_vm = false;
    for pattern in &patterns {
        let ast = regex_dfa::parse(&pattern.1)?;
        has_vm = has_vm
            || regex_vm::required(Some(&ast))
            || pattern.1.bytes().any(|byte| byte >= 128);
    }
    // 关键字表先出来：它是独立的一段产物（在下面两份模板之外）
    let mut out_tables = generator_keyword_c(token_defs, "");

    let has_dfa = !patterns.is_empty();
    let has_regex = !entries.is_empty();
    let has_commits = !commits.is_empty();
    let commit_slots = if has_commits { commits.len() } else { 1 };

    let out_decls = render_template_internal(
        "c99_lex_dfa_decls.h",
        vec![
            (
                "regex_limits".to_string(),
                Value::str(load_template("regex_limits.h").as_str().to_string()),
            ),
            ("has_vm".to_string(), Value::Bool(has_vm)),
            ("has_dfa".to_string(), Value::Bool(has_dfa)),
            ("has_regex".to_string(), Value::Bool(has_regex)),
            ("has_identifier".to_string(), Value::Bool(has_identifier)),
            ("regex_count".to_string(), Value::str(entries.len().to_string())),
            (
                "commit_count".to_string(),
                Value::str(commits.len().to_string()),
            ),
            ("commit_slots".to_string(), Value::str(commit_slots.to_string())),
        ],
    );

    if !has_dfa {
        // 没有 %token regex / %identifier / %commit 时词法器走「固定字面量」
        // 那一段，不会引用任何 DFA / commit 表，这里什么都不用发。
        return Ok((out_decls, out_tables));
    }
    out_tables += load_template("c99_regex_config.c").as_str();
    if has_vm {
        out_tables += &generator_lex_vm_c(
            &patterns,
            &entries,
            has_identifier,
            commits,
            token_lex_order,
        )?;
        return Ok((out_decls, out_tables));
    }
    let compile_result = regex_dfa::compile_all(&patterns)?;
    let class_count = compile_result.cells.len();

    // 字符类划分（字节 -> 类编号）：一维 256 项，按每行 25 项切行交给模板。
    let mut class_map: Vec<Value> = Vec::with_capacity(256);
    for code in 0..256 {
        let class = match compile_result.byte_map.get(code) {
            Some(found) => *found,
            None => {
                return Err(Error::new(
                    format!("DFA 字节映射表缺少字节 {}", code),
                    0,
                ))
            }
        };
        class_map.push(Value::str(format!("{}u", class)));
    }
    let class_map_lines = chunk_c_array_lines(&class_map, 25);

    // 每个 DFA 的转移表 / 接受表 + 它的描述符。描述符按名字另存一份：
    // %identifier 与 %commit 各自还要单独发一张表。
    let mut dfas: Vec<Value> = Vec::new();
    let mut regex_dfas: Vec<Value> = Vec::new();
    let mut descriptor_by_name: BTreeMap<String, Value> = BTreeMap::new();
    for item in &compile_result.compiled {
        let identifier = item.name == "__identifier__";
        let prefix = if identifier {
            "s_ParserIdentifierDfa".to_string()
        } else {
            format!("s_ParserDfa{}", item.name)
        };
        let trans_name = format!("{}Trans", prefix);
        let accept_name = format!("{}Accept", prefix);
        let mut transitions: Vec<Value> = Vec::new();
        let mut accept: Vec<Value> = Vec::new();
        for state in 0..item.dfa.state_count {
            let mut row: Vec<Value> = Vec::with_capacity(class_count);
            for cls in 0..class_count as i32 {
                let target = item
                    .dfa
                    .transitions
                    .get(&state)
                    .and_then(|cells| cells.get(&cls))
                    .copied();
                let target = match target {
                    Some(found) => found,
                    None => {
                        return Err(Error::new(
                            format!("DFA 状态 {} 缺少字符类 {} 的转移", state, cls),
                            0,
                        ))
                    }
                };
                row.push(Value::Int(target as i64));
            }
            transitions.push(Value::Object(vec![("cells".to_string(), Value::Array(row))]));
            accept.push(Value::str(if item.dfa.accept.contains(&state) {
                "1u"
            } else {
                "0u"
            }));
        }
        let info = Value::Object(vec![
            ("label".to_string(), Value::str(if identifier { "标识符" } else { &item.name })),
            ("pattern".to_string(), Value::str(comment_safe_text(&item.pattern))),
            ("trans_name".to_string(), Value::str(trans_name.clone())),
            ("accept_name".to_string(), Value::str(accept_name.clone())),
            ("state_count".to_string(), Value::Int(item.dfa.state_count as i64)),
            ("class_count".to_string(), Value::Int(class_count as i64)),
            ("transitions".to_string(), Value::Array(transitions)),
            (
                "accept_lines".to_string(),
                Value::Array(chunk_c_array_lines(&accept, 25)),
            ),
        ]);
        let descriptor = Value::Object(vec![
            ("trans_name".to_string(), Value::str(trans_name)),
            ("accept_name".to_string(), Value::str(accept_name)),
            ("state_count".to_string(), Value::Int(item.dfa.state_count as i64)),
            ("start_state".to_string(), Value::Int(item.dfa.start as i64)),
            ("trap_state".to_string(), Value::Int(item.dfa.trap as i64)),
        ]);
        descriptor_by_name.insert(item.name.clone(), descriptor.clone());
        if !identifier {
            regex_dfas.push(descriptor);
        }
        dfas.push(info);
    }

    let identifier_dfa = if has_identifier {
        descriptor_by_name
            .get("__identifier__")
            .cloned()
            .unwrap_or(Value::Object(Vec::new()))
    } else {
        Value::Object(Vec::new())
    };

    let mut regex_types: Vec<Value> = Vec::new();
    let mut regex_orders: Vec<Value> = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        regex_types.push(Value::str(format!("TOKEN_{}", entry.0)));
        let order = match token_lex_order.get(&entry.0) {
            Some(found) => *found,
            None => index as i32,
        };
        regex_orders.push(Value::str(order.to_string()));
    }

    // %commit：模式与 Token 一起做最长匹配；匹配到就收进容器（skip 丢掉）
    let mut commit_dfas: Vec<Value> = Vec::new();
    let mut commit_types: Vec<Value> = Vec::new();
    let mut commit_skips: Vec<Value> = Vec::new();
    let mut commit_orders: Vec<Value> = Vec::new();
    for (index, commit) in commits.iter().enumerate() {
        let descriptor = descriptor_by_name
            .get(&format!("__commit{}__", index))
            .cloned()
            .unwrap_or(Value::Object(Vec::new()));
        commit_dfas.push(descriptor);
        commit_types.push(Value::str(var_c_string(&commit.kind)));
        commit_skips.push(Value::str(if commit.is_skip { "1u" } else { "0u" }));
        commit_orders.push(Value::str(commit.order.to_string()));
    }

    // 渲染 C99 DFA 表段：一维长数组统一每行 25 项，二维转移表按状态逐行输出。
    out_tables += &render_template_internal(
        "c99_lex_dfa_tables.c",
        vec![
            ("has_dfa".to_string(), Value::Bool(true)),
            ("has_regex".to_string(), Value::Bool(has_regex)),
            ("has_identifier".to_string(), Value::Bool(has_identifier)),
            ("has_commits".to_string(), Value::Bool(has_commits)),
            ("class_count".to_string(), Value::str(class_count.to_string())),
            ("class_map_lines".to_string(), Value::Array(class_map_lines)),
            ("dfas".to_string(), Value::Array(dfas)),
            ("regex_dfas".to_string(), Value::Array(regex_dfas)),
            (
                "regex_types_lines".to_string(),
                Value::Array(chunk_c_array_lines(&regex_types, 25)),
            ),
            (
                "regex_orders_lines".to_string(),
                Value::Array(chunk_c_array_lines(&regex_orders, 25)),
            ),
            ("identifier_dfa".to_string(), identifier_dfa),
            ("commit_dfas".to_string(), Value::Array(commit_dfas)),
            (
                "commit_types_lines".to_string(),
                Value::Array(chunk_c_array_lines(&commit_types, 25)),
            ),
            (
                "commit_skips_lines".to_string(),
                Value::Array(chunk_c_array_lines(&commit_skips, 25)),
            ),
            (
                "commit_orders_lines".to_string(),
                Value::Array(chunk_c_array_lines(&commit_orders, 25)),
            ),
            ("commit_slots".to_string(), Value::str(commit_slots.to_string())),
        ],
    );
    Ok((out_decls, out_tables))
}

// ---------------------------------------------------------------------------
//  固定字面量 Lexer 表
// ---------------------------------------------------------------------------

/// 生成按长度降序排列的固定字符串 Lexer 表。
fn generator_lex_rules(
    token_defs: &BTreeMap<String, Vec<String>>,
    token_lex_order: &BTreeMap<String, i32>,
) -> String {
    /// 词法规则收集项：字面量、token 名，以及产生式定义顺序与声明顺序。
    struct Rule {
        literal: String,
        token_name: String,
        order: i32,
        decl_order: i32,
    }
    let mut rules: Vec<Rule> = Vec::new();
    let mut definition_order: i32 = 0;
    for (token, literals) in token_defs {
        let decl_order = match token_lex_order.get(token) {
            Some(found) => *found,
            None => definition_order,
        };
        for literal in literals {
            rules.push(Rule {
                literal: literal.clone(),
                token_name: token.clone(),
                order: definition_order,
                decl_order,
            });
            definition_order += 1;
        }
    }
    // 按字面量长度降序：词法遵循“最长匹配”，短的排在前面会把长 token 切断；
    // 长度相同时用声明顺序打破平局，保证产物稳定。
    rules.sort_by(|left, right| {
        let left_len = utf8_length(&left.literal);
        let right_len = utf8_length(&right.literal);
        right_len.cmp(&left_len).then(left.order.cmp(&right.order))
    });
    // 表的每一行在片段模板里出：空表的占位那一句也在模板里。
    let rows: Vec<Value> = rules
        .iter()
        .map(|rule| {
            Value::Object(vec![
                ("text".to_string(), Value::str(var_c_string(&rule.literal))),
                // 产物里的 C 字符串按字节计数，所以这里用 len()（排序那边按字符数算“更长”）。
                ("length".to_string(), Value::str(rule.literal.len().to_string())),
                ("token".to_string(), Value::str(rule.token_name.clone())),
                (
                    "blank_first".to_string(),
                    Value::str(if literal_can_start_blank(&rule.literal) { "1u" } else { "0u" }),
                ),
                (
                    "blank_wildcard".to_string(),
                    Value::str(if literal_has_blank_wildcard(&rule.literal) { "1u" } else { "0u" }),
                ),
                ("decl_order".to_string(), Value::str(rule.decl_order.to_string())),
            ])
        })
        .collect();
    render_template_internal(
        "c99_lex_rules.c",
        vec![("lex_rules".to_string(), Value::Array(rows))],
    )
}

// ---------------------------------------------------------------------------
//  LL 展开分支 / %destructor 分派
// ---------------------------------------------------------------------------

/// 生成产生式展开分支（仅 LL）。
fn generator_expand_cases(
    analysis: &AnalysisResult,
    terminals: &[String],
    nonterm_ids: &BTreeMap<String, i32>,
) -> String {
    let terminal_set: HashSet<&String> = terminals.iter().collect();
    let push_item = |symbol: &str, slot: i64| -> Value {
        let (kind, symbol_id) = if terminal_set.contains(&symbol.to_string()) {
            ("PARSER_ITEM_TERMINAL", format!("TOKEN_{}", symbol))
        } else {
            (
                "PARSER_ITEM_NONTERM",
                format!("{}u", nonterm_ids.get(symbol).copied().unwrap_or(0)),
            )
        };
        Value::Object(vec![
            ("kind".to_string(), Value::str(kind)),
            ("symbol_id".to_string(), Value::str(symbol_id)),
            ("slot".to_string(), Value::Int(slot)),
        ])
    };
    let mut cases: Vec<Value> = Vec::new();
    for production in &analysis.productions {
        let rhs = &production.rhs;
        let transform = production.transform.as_str();
        let mut left_loop = false;
        let mut loop_symbol_id = String::new();
        let mut keep_action = false;
        let mut empty_tail = false;
        let mut plain_action = false;
        let symbols: Vec<String>;
        let start_slot: i64;
        if transform == "left_base" {
            left_loop = true;
            loop_symbol_id = format!(
                "{}u",
                nonterm_ids.get(rhs.last().map(String::as_str).unwrap_or("")).copied().unwrap_or(0)
            );
            keep_action = true;
            let take = production.base_rhs_length.max(0) as usize;
            symbols = rhs.iter().take(take.min(rhs.len())).cloned().collect();
            start_slot = 1;
        } else if transform == "left_continue" {
            let cut = rhs.len().saturating_sub(1);
            symbols = rhs[..cut].to_vec();
            left_loop = true;
            loop_symbol_id = format!(
                "{}u",
                nonterm_ids.get(rhs.last().map(String::as_str).unwrap_or("")).copied().unwrap_or(0)
            );
            keep_action = true;
            start_slot = 2;
        } else if transform == "left_empty" {
            symbols = Vec::new();
            empty_tail = true;
            start_slot = 1;
        } else {
            symbols = rhs.clone();
            plain_action = true;
            start_slot = 1;
        }
        let mut push_symbols: Vec<Value> = Vec::with_capacity(symbols.len());
        for index in (0..symbols.len()).rev() {
            push_symbols.push(push_item(
                &symbols[index],
                start_slot + index as i64,
            ));
        }
        cases.push(Value::Object(vec![
            ("id".to_string(), Value::str(production.id.to_string())),
            ("left_loop".to_string(), Value::Bool(left_loop)),
            ("loop_symbol_id".to_string(), Value::str(loop_symbol_id)),
            ("keep_action".to_string(), Value::Bool(keep_action)),
            ("empty_tail".to_string(), Value::Bool(empty_tail)),
            ("plain_action".to_string(), Value::Bool(plain_action)),
            ("symbols".to_string(), Value::Array(push_symbols)),
        ]));
    }
    render_template_internal(
        "c99_ll_expand_cases.c",
        vec![("cases".to_string(), Value::Array(cases))],
    )
}

/// 生成 %destructor 的按符号分派函数（C / C++17 产物共用）。
///
/// 返回分派函数文本；没写 %destructor（或没有任何符号绑到它们）时返回空串；
/// 清理片段非法时返回 `Err`。
fn generator_destructor_dispatch_c(
    analysis: &AnalysisResult,
    symbol_member: Option<&BTreeMap<String, String>>,
    destructors: Option<&BTreeMap<String, String>>,
) -> Result<String> {
    let cases = destructor_symbol_groups(analysis, symbol_member, destructors);
    let mut any_case = false;
    for slots in cases.values() {
        any_case = any_case || !slots.is_empty();
    }
    if !any_case {
        // %destructor 的成员没有任何符号绑定：产物维持原样，别多出一个永远
        // 返回 0 的函数。
        return Ok(String::new());
    }
    let destructor_table = match destructors {
        Some(table) => table,
        None => return Ok(String::new()),
    };
    let mut rows: Vec<Value> = Vec::new();
    for (member, slots) in &cases {
        let body = match destructor_table.get(member) {
            Some(text) => text,
            None => return Ok(String::new()),
        };
        let translated = crate::action_translator::translate_destructor_body(
            body,
            member,
            &format!("pValue->{}", member),
        )?;
        if slots.is_empty() {
            continue;
        }
        let mut names = String::new();
        let mut labels: Vec<Value> = Vec::new();
        for (index, (symbol, unified)) in slots.iter().enumerate() {
            if index != 0 {
                names.push('、');
            }
            names.push_str(symbol);
            labels.push(Value::str(unified.to_string()));
        }
        // 清理片段按行拆开交给模板：续行的 8 空格缩进由模板写
        let body = text_array(split_lines(&translated));
        rows.push(Value::Object(vec![
            ("member".to_string(), Value::str(member.clone())),
            ("names".to_string(), Value::str(names)),
            ("labels".to_string(), Value::Array(labels)),
            ("body".to_string(), body),
        ]));
    }
    Ok(render_template_internal(
        "c99_destructor_dispatch.c",
        vec![("cases".to_string(), Value::Array(rows))],
    ))
}

// ---------------------------------------------------------------------------
//  Lexer 各块
// ---------------------------------------------------------------------------

/// Lexer 里"固定字面量最长匹配"的代码。
fn generator_lexer_fixed_block_c(has_regex: bool, has_commits: bool) -> String {
    if has_regex || has_commits {
        return String::new();
    }
    load_template("c99_lexer_fixed_block.c").as_str().to_string()
}

/// Lexer 里 %token regex 与固定字面量一起最长匹配的代码。
fn generator_lexer_regex_block_c(
    has_regex: bool,
    has_commits: bool,
    regex_cases: Vec<Value>,
) -> String {
    if !has_regex && !has_commits {
        return String::new();
    }
    render_template_internal(
        "c99_lexer_regex_block.c",
        vec![
            ("has_regex".to_string(), Value::Bool(has_regex)),
            ("regex_cases".to_string(), Value::Array(regex_cases)),
        ],
    )
}

/// 内建双引号字符串规则。
fn generator_lexer_string_block_c(has_string_rule: bool, string_member: &str) -> String {
    if has_string_rule {
        return String::new();
    }
    render_template_internal(
        "c99_lexer_string_block.c",
        vec![("string_member".to_string(), Value::str(string_member))],
    )
}

/// 内建数字规则。
fn generator_lexer_number_block_c(
    has_number_rule: bool,
    number_member: &str,
    unioned: bool,
) -> String {
    if has_number_rule {
        return String::new();
    }
    render_template_internal(
        "c99_lexer_number_block.c",
        vec![
            ("number_member".to_string(), Value::str(number_member)),
            (
                "number_in_union".to_string(),
                Value::Bool(unioned && number_member.is_empty()),
            ),
        ],
    )
}

/// Lexer 里标识符识别的代码。
fn generator_lexer_identifier_block_c(
    has_identifier: bool,
    has_variable_rule: bool,
    variant_member: &str,
) -> String {
    if has_identifier {
        return render_template_internal(
            "c99_lexer_identifier_regex.c",
            vec![("variant_member".to_string(), Value::str(variant_member))],
        );
    }
    if has_variable_rule {
        return String::new();
    }
    render_template_internal(
        "c99_lexer_identifier_default.c",
        vec![("variant_member".to_string(), Value::str(variant_member))],
    )
}

/// 词法器的固定字面量命中判断 / 跳字符判断（C）。
fn generator_lexer_skip_helpers_c(space_chars: Option<&str>, has_blank_rule: bool) -> String {
    let has_skip_set = space_chars.is_some() || has_blank_rule;
    render_template_internal(
        "c99_lexer_skip_helpers.c",
        vec![
            ("has_skip_set".to_string(), Value::Bool(has_skip_set)),
            (
                "space_chars".to_string(),
                Value::str(match space_chars {
                    Some(chars) => var_c_string(chars),
                    None => String::new(),
                }),
            ),
        ],
    )
}

/// 取 Token 前的跳空白循环（C）。
fn generator_lexer_skip_loop_c(space_chars: Option<&str>, has_blank_rule: bool) -> String {
    let has_skip_set = space_chars.is_some() || has_blank_rule;
    render_template_internal(
        "c99_lexer_skip_loop.c",
        vec![
            ("has_skip_set".to_string(), Value::Bool(has_skip_set)),
            ("has_blank_rule".to_string(), Value::Bool(has_blank_rule)),
        ],
    )
}

/// 取符号绑定的 %union 成员名（没写 %union / 没绑时返回空串）。
fn lex_member_of(symbol_member: Option<&BTreeMap<String, String>>, symbol: &str) -> String {
    match symbol_member.and_then(|table| table.get(symbol)) {
        Some(member) => member.clone(),
        None => String::new(),
    }
}

/// 生成式 Lexer 与 Token 前移函数的 C 模板。
#[allow(clippy::too_many_arguments)]
fn generator_lexer_c(
    has_regex: bool,
    has_identifier: bool,
    has_commits: bool,
    token_defs: &BTreeMap<String, Vec<String>>,
    regex_defs: &BTreeMap<String, String>,
    space_chars: Option<&str>,
    post_lex: &str,
    post_tokens: &str,
    text_only: bool,
    symbol_member: Option<&BTreeMap<String, String>>,
) -> String {
    let overridden = |name: &str| token_defs.contains_key(name) || regex_defs.contains_key(name);
    let mut has_blank_rule = false;
    for literals in token_defs.values() {
        for literal in literals {
            has_blank_rule = has_blank_rule || literal_can_start_blank(literal);
        }
    }
    // %union：词素按 `%token <成员>` / `%identifier` 写进 Token 的语义值成员。
    let number_member = lex_member_of(symbol_member, "NUMBER");
    let string_member = lex_member_of(symbol_member, "STRING");
    let variant_member = lex_member_of(symbol_member, "VARIABLE");
    let mut regex_cases: Vec<Value> = Vec::new();
    for entry in regex_defs {
        let member = lex_member_of(symbol_member, entry.0);
        if !member.is_empty() {
            regex_cases.push(Value::Object(vec![
                ("token".to_string(), Value::str(entry.0.clone())),
                ("member".to_string(), Value::str(member)),
            ]));
        }
    }
    // 词法模式（%mode lex）只喂文本：上下文里没有 Token 数组字段，
    // 这一段「数组模式」分支连编译都过不去，直接不发
    render_template_internal(
        "c99_lexer.c",
        vec![
            ("array_mode".to_string(), Value::Bool(!text_only)),
            ("post_lex".to_string(), Value::str(post_lex)),
            ("post_tokens".to_string(), Value::str(post_tokens)),
            (
                "lex_skip_helpers".to_string(),
                Value::str(generator_lexer_skip_helpers_c(space_chars, has_blank_rule)),
            ),
            (
                "lex_skip_loop".to_string(),
                Value::str(generator_lexer_skip_loop_c(space_chars, has_blank_rule)),
            ),
            (
                "lex_string_block".to_string(),
                Value::str(generator_lexer_string_block_c(
                    overridden("STRING"),
                    &string_member,
                )),
            ),
            (
                "lex_regex_block".to_string(),
                Value::str(generator_lexer_regex_block_c(
                    has_regex,
                    has_commits,
                    regex_cases,
                )),
            ),
            (
                "lex_number_block".to_string(),
                Value::str(generator_lexer_number_block_c(
                    overridden("NUMBER"),
                    &number_member,
                    symbol_member.is_some(),
                )),
            ),
            (
                "lex_fixed_block".to_string(),
                Value::str(generator_lexer_fixed_block_c(has_regex, has_commits)),
            ),
            (
                "lex_identifier_block".to_string(),
                Value::str(generator_lexer_identifier_block_c(
                    has_identifier,
                    overridden("VARIABLE"),
                    &variant_member,
                )),
            ),
        ],
    )
}

// ---------------------------------------------------------------------------
//  分析表
// ---------------------------------------------------------------------------

/// 「每一行期望哪些 Token」的扁平表（语法错误时填 ParserError_T）。
fn generator_expected_tables_c(analysis: &AnalysisResult) -> String {
    let rows = expected_tokens_by_row(analysis);
    let mut ids: HashMap<&String, i32> = HashMap::new();
    for (index, terminal) in analysis.terminals.iter().enumerate() {
        ids.insert(terminal, index as i32);
    }
    // 两张表的骨架在模板里：这里只算数字——starts 是每行的起始下标（最后补
    // 一个总长度），data 是各行的 Token 号顺次拼起来。
    let mut starts: Vec<Value> = Vec::new();
    let mut data: Vec<Value> = Vec::new();
    let mut offset = 0usize;
    for row in &rows {
        starts.push(Value::str(format!("{}u", offset)));
        for token in row {
            let id = ids.get(token).copied().unwrap_or(0);
            data.push(Value::str(format!("{}u", id)));
            offset += 1;
        }
    }
    starts.push(Value::str(format!("{}u", offset)));
    render_template_internal(
        "c99_expected_tables.c",
        vec![
            ("start_count".to_string(), Value::str((rows.len() + 1).to_string())),
            ("starts".to_string(), Value::Array(starts)),
            ("data".to_string(), Value::Array(data)),
        ],
    )
}

/// LL(1) 的预测分析表与左递归空尾标记表。
///
/// 先按前瞻长度确定列轴，再把 `(非终结符, 前瞻键)` 映射压成扁平下标表；
/// 前瞻长度大于 1 时另发编码表供运行时二分查列，最后补左递归空尾标记。
fn generator_ll_tables_c(
    analysis: &AnalysisResult,
    terminal_count: usize,
    nonterm_count: usize,
) -> String {
    // 列轴：k = 1 还是「Token」（密表）；k = 0 只有一列；k >= 2 是「用到的
    // k 元组」，另发编码表让运行时二分查列。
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
    let column_count = if column_keys.is_empty() { 1usize } else { column_keys.len() };
    let mut nonterm_ids: HashMap<&String, i32> = HashMap::new();
    for (row, name) in analysis.nonterms.iter().enumerate() {
        nonterm_ids.insert(name, row as i32);
    }
    let mut column_ids: HashMap<&String, i32> = HashMap::new();
    for (column, key) in column_keys.iter().enumerate() {
        column_ids.insert(key, column as i32);
    }
    let mut table_by_key: HashMap<i64, i32> = HashMap::new();
    for (lhs, column, value) in analysis
        .table
        .iter()
        .map(|(key, value)| (&key.0, &key.1, *value))
    {
        let row = match nonterm_ids.get(lhs) {
            Some(found) => *found,
            None => continue,
        };
        let column = match column_ids.get(column) {
            Some(found) => *found,
            None => continue,
        };
        let key = row as i64 * column_count as i64 + column as i64;
        table_by_key.insert(key, value);
    }
    let mut table: Vec<Value> = Vec::with_capacity(analysis.nonterms.len());
    for row in 0..analysis.nonterms.len() {
        let cells: Vec<Value> = (0..column_keys.len())
            .map(|column| {
                let key = row as i64 * column_count as i64 + column as i64;
                match table_by_key.get(&key) {
                    Some(value) => Value::str(value.to_string()),
                    None => Value::str("-1"),
                }
            })
            .collect();
        table.push(Value::Object(vec![("cells".to_string(), Value::Array(cells))]));
    }
    let left_empty: Vec<Value> = analysis
        .productions
        .iter()
        .map(|production| {
            Value::str(if production.transform == "left_empty" { "1u" } else { "0u" })
        })
        .collect();
    let has_lookahead = k >= 2;
    let mut codes: Vec<Value> = Vec::new();
    let mut columns: Vec<Value> = Vec::new();
    if has_lookahead {
        let mut terminal_ids: HashMap<&String, i32> = HashMap::new();
        for (index, terminal) in analysis.terminals.iter().enumerate() {
            terminal_ids.insert(terminal, index as i32);
        }
        let base = analysis.terminals.len() as i64;
        let mut sorted_codes: Vec<(i64, usize)> = Vec::with_capacity(column_keys.len());
        for (column, symbols) in analysis.lookahead_columns.iter().enumerate() {
            let mut code: i64 = 0;
            let mut scale: i64 = 1;
            for symbol in symbols {
                let id = terminal_ids.get(symbol).copied().unwrap_or(0);
                code += id as i64 * scale;
                scale *= base;
            }
            sorted_codes.push((code, column));
        }
        sorted_codes.sort();
        for (code, column) in sorted_codes {
            codes.push(Value::str(code.to_string()));
            columns.push(Value::str(format!("{}u", column)));
        }
    }
    // FOLLOW 集：LL(1) / LL(k) 的错误恢复要用。LL(0) 没有「当前 Token 属于谁」
    // 的信息，恢复了也用不上，不发。
    let has_follow = k >= 1;
    let mut follow: Vec<Value> = Vec::new();
    if has_follow {
        // 先把 FOLLOW 集合摊成按终结符下标的位图，单元格只做 O(1) 查表。
        let mut follow_masks: Vec<Vec<u8>> = Vec::with_capacity(analysis.nonterms.len());
        for name in &analysis.nonterms {
            let mut mask = vec![0u8; analysis.terminals.len()];
            if let Some(set) = analysis.follow.get(name) {
                for token in set {
                    if let Some(position) = analysis.terminals.iter().position(|t| t == token) {
                        mask[position] = 1;
                    }
                }
            }
            follow_masks.push(mask);
        }
        for mask in &follow_masks {
            let cells: Vec<Value> = mask
                .iter()
                .map(|cell| Value::str(if *cell != 0 { "1u" } else { "0u" }))
                .collect();
            follow.push(Value::Object(vec![("cells".to_string(), Value::Array(cells))]));
        }
    }
    render_template_internal(
        "c99_ll_tables.c",
        vec![
            ("nonterm_count".to_string(), Value::str(nonterm_count.to_string())),
            (
                "column_count".to_string(),
                Value::str(if column_keys.is_empty() { 1usize } else { column_keys.len() }.to_string()),
            ),
            ("terminal_count".to_string(), Value::str(terminal_count.to_string())),
            ("table".to_string(), Value::Array(table)),
            ("has_lookahead".to_string(), Value::Bool(has_lookahead)),
            ("code_count".to_string(), Value::str(codes.len().to_string())),
            ("codes".to_string(), Value::Array(codes)),
            ("columns".to_string(), Value::Array(columns)),
            ("has_follow".to_string(), Value::Bool(has_follow)),
            ("follow".to_string(), Value::Array(follow)),
            (
                "expected_tables".to_string(),
                Value::str(generator_expected_tables_c(analysis)),
            ),
            ("left_empty".to_string(), Value::Array(left_empty)),
        ],
    )
}

/// 生成 SLR(1) / LALR(1) 的 ACTION / GOTO 表与产生式元数据表。
///
/// 把 `(状态, 终结符)` / `(状态, 非终结符)` 两类键压成扁平下标后查表填格，
/// 再补产生式长度、左部与右部符号，以及多符号前瞻的归约表与编码表。
fn generator_lr_tables_c(analysis: &AnalysisResult) -> String {
    use crate::analysis::{LrAction, LrActionKind};

    let state_count = analysis.state_count();
    let term_count = analysis.terminals.len();
    let nonterm_count = analysis.nonterms.len();
    let mut terminal_id: HashMap<&String, i32> = HashMap::with_capacity(term_count);
    for (index, terminal) in analysis.terminals.iter().enumerate() {
        terminal_id.insert(terminal, index as i32);
    }
    let mut action_by_id: HashMap<i64, LrAction> = HashMap::with_capacity(analysis.action.len());
    for ((state, token), value) in &analysis.action {
        let column = match terminal_id.get(token) {
            Some(found) => *found,
            None => continue,
        };
        let key = *state as i64 * term_count as i64 + column as i64;
        action_by_id.insert(key, *value);
    }
    let mut goto_by_id: HashMap<i64, i32> = HashMap::with_capacity(analysis.goto_table.len());
    for ((state, nonterm), value) in &analysis.goto_table {
        let key = *state as i64 * nonterm_count as i64 + *nonterm as i64;
        goto_by_id.insert(key, *value);
    }
    let mut action: Vec<Value> = Vec::with_capacity(state_count);
    for state_id in 0..state_count {
        let cells: Vec<Value> = (0..term_count)
            .map(|index| {
                let key = state_id as i64 * term_count as i64 + index as i64;
                match action_by_id.get(&key) {
                    None => Value::str("0"),
                    Some(value) => match value.kind {
                        LrActionKind::Shift => Value::str((value.value + 1).to_string()),
                        LrActionKind::Reduce => Value::str((-value.value - 1).to_string()),
                        LrActionKind::Accept => Value::str("INT32_MAX"),
                    },
                }
            })
            .collect();
        action.push(Value::Object(vec![("cells".to_string(), Value::Array(cells))]));
    }
    let mut goto_rows: Vec<Value> = Vec::with_capacity(state_count);
    for state_id in 0..state_count {
        let cells: Vec<Value> = (0..nonterm_count)
            .map(|index| {
                let key = state_id as i64 * nonterm_count as i64 + index as i64;
                match goto_by_id.get(&key) {
                    Some(value) => Value::str(value.to_string()),
                    None => Value::str("UINT16_MAX"),
                }
            })
            .collect();
        goto_rows.push(Value::Object(vec![("cells".to_string(), Value::Array(cells))]));
    }
    let mut nonterm_ids: HashMap<&String, i32> = HashMap::new();
    for (index, name) in analysis.nonterms.iter().enumerate() {
        nonterm_ids.insert(name, index as i32);
    }
    let mut lengths: Vec<Value> = Vec::with_capacity(analysis.productions.len());
    let mut lhs_ids: Vec<Value> = Vec::with_capacity(analysis.productions.len());
    for production in &analysis.productions {
        lengths.push(Value::str(format!("{}u", production.rhs.len())));
        let lhs = nonterm_ids.get(&production.lhs).copied().unwrap_or(0);
        lhs_ids.push(Value::str(format!("{}u", lhs)));
    }
    // LR(k) / LALR(k)：ACTION 分两层。第一层（s_ParserAction）只放移进；
    // 归约/接受按 k 元组展望符建列，放在 s_ParserReduce 里。
    let has_lookahead = analysis.lookahead_k > 1;
    let mut reduce: Vec<Value> = Vec::new();
    let mut keys: Vec<Value> = Vec::new();
    let mut codes: Vec<Value> = Vec::new();
    let mut columns: Vec<Value> = Vec::new();
    if has_lookahead {
        let column_count = analysis.lookahead_columns.len();
        let k = analysis.lookahead_k as usize;
        let mut terminal_ids: HashMap<&String, i32> = HashMap::new();
        for (index, terminal) in analysis.terminals.iter().enumerate() {
            terminal_ids.insert(terminal, index as i32);
        }
        // 列文本只依赖列号，预计算后按状态复用。
        let lookahead_keys: Vec<String> = analysis
            .lookahead_columns
            .iter()
            .map(|column| lookahead_key_of(column))
            .collect();
        for state_id in 0..state_count {
            let cells: Vec<Value> = (0..column_count)
                .map(|column| match analysis.action.get(&(state_id as i32, lookahead_keys[column].clone())) {
                    Some(value) if value.kind == LrActionKind::Reduce => {
                        Value::str((-value.value - 1).to_string())
                    }
                    Some(value) if value.kind == LrActionKind::Accept => Value::str("INT32_MAX"),
                    _ => Value::str("0"),
                })
                .collect();
            reduce.push(Value::Object(vec![("cells".to_string(), Value::Array(cells))]));
        }
        // 编码 = Σ Token号 × 终结符个数^i（低位是窗口头）；按编码升序排列
        // 好让运行时二分
        let base = analysis.terminals.len() as i64;
        let mut sorted_codes: Vec<(i64, usize)> = Vec::with_capacity(column_count);
        for (column, symbols) in analysis.lookahead_columns.iter().enumerate() {
            let mut code: i64 = 0;
            let mut scale: i64 = 1;
            let mut cells: Vec<Value> = Vec::with_capacity(k);
            for symbol in symbols.iter().take(k) {
                let id = terminal_ids.get(symbol).copied().unwrap_or(0);
                cells.push(Value::str(format!("{}u", id)));
                code += id as i64 * scale;
                scale *= base;
            }
            keys.push(Value::Object(vec![("cells".to_string(), Value::Array(cells))]));
            sorted_codes.push((code, column));
        }
        sorted_codes.sort();
        for (code, column) in sorted_codes {
            codes.push(Value::str(code.to_string()));
            columns.push(Value::str(format!("{}u", column)));
        }
    }
    render_template_internal(
        "c99_lr_tables.c",
        vec![
            ("state_count".to_string(), Value::str(state_count.to_string())),
            (
                "terminal_count".to_string(),
                Value::str(analysis.terminals.len().to_string()),
            ),
            (
                "nonterm_count".to_string(),
                Value::str(analysis.nonterms.len().to_string()),
            ),
            ("action".to_string(), Value::Array(action)),
            ("goto_rows".to_string(), Value::Array(goto_rows)),
            ("lengths".to_string(), Value::Array(lengths)),
            ("lhs_ids".to_string(), Value::Array(lhs_ids)),
            ("has_lookahead".to_string(), Value::Bool(has_lookahead)),
            (
                "lookahead_k".to_string(),
                Value::str(analysis.lookahead_k.to_string()),
            ),
            (
                "column_count".to_string(),
                Value::str(analysis.lookahead_columns.len().to_string()),
            ),
            ("reduce".to_string(), Value::Array(reduce)),
            ("keys".to_string(), Value::Array(keys)),
            ("codes".to_string(), Value::Array(codes)),
            ("columns".to_string(), Value::Array(columns)),
            (
                "expected_tables".to_string(),
                Value::str(generator_expected_tables_c(analysis)),
            ),
        ],
    )
}

// ---------------------------------------------------------------------------
//  语法树 / %sync / DD 运行时 / custom 运行时
// ---------------------------------------------------------------------------

/// 演示 main 里的 `%commit` + location 打印片段（C99）。
fn custom_demo_commit_print_c(commits: bool) -> String {
    if !commits {
        return String::new();
    }
    load_template("c99_demo_commit_print.c").as_str().to_string()
}

/// Token 名称表：每个 Token 的 C 字符串字面量（末尾补 "INVALID"）。
fn generator_token_names_c(terminals: &[String]) -> Vec<Value> {
    let mut names: Vec<Value> = terminals
        .iter()
        .map(|terminal| Value::str(var_c_string(terminal)))
        .collect();
    names.push(Value::str(var_c_string("INVALID")));
    names
}

/// 判断文本里是否含有非空白字符（对应 Python 的 str.strip()）。
fn has_visible_text(text: &str) -> bool {
    !text.trim_matches([' ', '\t', '\n', '\r', '\u{0b}', '\u{0c}']).is_empty()
}

/// 判断是否需要生成 parser_user.h。
fn has_custom_user_header(user_code: &str, union_body: &str, value_type: &str) -> bool {
    has_visible_text(user_code) || !union_body.is_empty() || !value_type.is_empty()
}

/// 由 %union 生成语义值类型定义。
fn union_typedef_c(union_body: &str) -> String {
    let mut text = String::from("/* 语义值类型：由文法的 %union 生成，成员声明原样来自文法 */\n");
    text.push_str("typedef union {");
    text.push_str(union_body);
    if !union_body.is_empty() && !union_body.ends_with('\n') {
        text.push('\n');
    }
    text.push_str("} ParserValue_T;\n");
    text
}

/// 由 %value_type 生成语义值类型定义。
fn value_type_typedef_c(value_type: &str) -> String {
    format!(
        "/* 语义值类型：由文法的 %value_type 生成 */\ntypedef {} ParserValue_T;\n",
        value_type
    )
}

/// 生成 custom 模式的内部结构定义（LL 语义帧 / LR 语义栈）。
fn generator_custom_item_types_c(
    mode: &str,
    mode_label: &str,
    tree: bool,
    destructors: bool,
    terminal_count: usize,
) -> String {
    let ll_tree_fields = if tree {
        "    ParserTree_T *pTreeRoot;\n    uint16_t pTreeDepth;\n    ParserTree_T *pTreePath[PARSER_MAX_STACK_DEPTH];\n"
    } else {
        ""
    };
    if is_lr_mode(mode) {
        return render_template_internal(
            "c99_custom_lr_item_types.c",
            vec![
                ("lr_label".to_string(), Value::str(mode_label)),
                ("terminal_count".to_string(), Value::str(terminal_count.to_string())),
                (
                    "custom_lr_node_field".to_string(),
                    Value::str(if tree {
                        "    ParserTree_T *nodes[PARSER_MAX_STACK_DEPTH];\n"
                    } else {
                        ""
                    }),
                ),
            ],
        );
    }
    if is_dd_mode(mode) {
        // DD 不用 LL 的分析栈与语义帧，只多一组「回溯快照」字段
        return render_template_internal(
            "c99_dd_item_types.c",
            vec![("tree".to_string(), Value::Bool(tree))],
        );
    }
    // %destructor：丢弃语义帧时要按槽位查「这个值绑的是哪个成员」
    render_template_internal(
        "c99_custom_ll_item_types.c",
        vec![
            (
                "custom_ll_frame_symbols".to_string(),
                Value::str(if destructors {
                    "    uint16_t symbols[PARSER_VALUE_SLOTS];\n    uint16_t resultSymbol;\n    uint8_t resultDone;\n"
                } else {
                    ""
                }),
            ),
            ("custom_ll_tree_fields".to_string(), Value::str(ll_tree_fields)),
        ],
    )
}

/// 生成 custom 模式在分析运行时之前发射的语法树片段。
fn generator_custom_tree_helpers_c(mode: &str, analysis: &AnalysisResult, tree: bool) -> String {
    if !tree {
        return String::new();
    }
    let lr = is_lr_mode(mode);
    let mut text = String::new();
    if lr {
        let nonterm_names: Vec<Value> = analysis
            .nonterms
            .iter()
            .map(|name| Value::str(var_c_string(name)))
            .collect();
        text += &render_template_internal(
            "c99_lr_tree_header.c",
            vec![("tree_nonterm_names".to_string(), Value::Array(nonterm_names))],
        );
    }
    text += load_template("c99_custom_tree_helpers.c").as_str();
    if lr {
        text += load_template("c99_custom_lr_tree_body.c").as_str();
    }
    text
}

/// 生成 custom 模式在分析运行时之后发射的语法树入口。
fn generator_custom_tree_entry_c(mode: &str, analysis: &AnalysisResult, tree: bool) -> String {
    if !tree {
        return String::new();
    }
    if is_lr_mode(mode) {
        return load_template("c99_custom_lr_tree_api.c").as_str().to_string();
    }
    if is_dd_mode(mode) {
        // DD 的建树回环在 c99_dd_tree_entry.c 里，签名与 LL(1) 那一份一致
        let mut dd_ids: BTreeMap<String, i32> = BTreeMap::new();
        for (index, name) in analysis.nonterms.iter().enumerate() {
            dd_ids.insert(name.clone(), index as i32);
        }
        let start_id = dd_ids.get(&analysis.grammar.start).copied().unwrap_or(0);
        return render_template_internal(
            "c99_dd_tree_entry.c",
            vec![("start_id".to_string(), Value::str(start_id.to_string()))],
        );
    }
    let terminal_set: HashSet<&String> = analysis.terminals.iter().collect();
    let mut nonterm_ids: BTreeMap<String, i32> = BTreeMap::new();
    for (index, name) in analysis.nonterms.iter().enumerate() {
        nonterm_ids.insert(name.clone(), index as i32);
    }
    let term_count = analysis.terminals.len();
    let mut prod_starts: Vec<i64> = Vec::new();
    let mut prod_lengths: Vec<i64> = Vec::new();
    let mut prod_symbols: Vec<i64> = Vec::new();
    for production in &analysis.productions {
        prod_starts.push(prod_symbols.len() as i64);
        prod_lengths.push(production.rhs.len() as i64);
        for symbol in &production.rhs {
            if terminal_set.contains(symbol) {
                let position = analysis
                    .terminals
                    .iter()
                    .position(|item| item == symbol)
                    .unwrap_or(0);
                prod_symbols.push(position as i64);
            } else {
                let id = nonterm_ids.get(symbol).copied().unwrap_or(0);
                prod_symbols.push(term_count as i64 + id as i64);
            }
        }
    }
    if prod_symbols.is_empty() {
        prod_symbols.push(0);
    }
    let int_rows = |values: &[i64]| -> Value {
        Value::Array(values.iter().map(|value| Value::str(value.to_string())).collect())
    };
    let nonterm_names: Vec<Value> = analysis
        .nonterms
        .iter()
        .map(|name| Value::str(var_c_string(name)))
        .collect();
    let start_id = nonterm_ids.get(&analysis.grammar.start).copied().unwrap_or(0);
    render_template_internal(
        "c99_custom_tree_ll1.c",
        vec![
            ("tree_nonterm_names".to_string(), Value::Array(nonterm_names)),
            ("tree_prod_starts".to_string(), int_rows(&prod_starts)),
            ("tree_prod_lengths".to_string(), int_rows(&prod_lengths)),
            ("tree_prod_symbols".to_string(), int_rows(&prod_symbols)),
            (
                "terminal_count".to_string(),
                Value::str(analysis.terminals.len().to_string()),
            ),
            (
                "nonterm_count".to_string(),
                Value::str(analysis.nonterms.len().to_string()),
            ),
            ("start_id".to_string(), Value::str(start_id.to_string())),
        ],
    )
}

/// 生成 %sync 的同步 Token 判定函数（没写 %sync 时返回空串）。
fn sync_predicate_c(
    mode: &str,
    terminals: &[String],
    sync_tokens: Option<&[String]>,
) -> String {
    let declared = match sync_tokens {
        Some(tokens) if !tokens.is_empty() => tokens,
        _ => return String::new(),
    };
    // 只留真的出现在终结符表里的同步 Token；一个都没有就整段不发
    let tokens: Vec<String> = declared
        .iter()
        .filter(|token| terminals.contains(token))
        .cloned()
        .collect();
    if tokens.is_empty() {
        return String::new();
    }
    render_template_internal(
        "c99_sync_predicate.c",
        vec![
            ("tokens".to_string(), text_array(tokens)),
            ("lr_mode".to_string(), Value::Bool(is_lr_mode(mode))),
            (
                "terminal_count".to_string(),
                Value::str(terminals.len().to_string()),
            ),
        ],
    )
}

/// DD 的自成一档运行时：不建表、按产生式声明顺序回溯。
fn generator_dd_runtime_c(
    analysis: &AnalysisResult,
    tree: bool,
    symbol_member: Option<&BTreeMap<String, String>>,
) -> Result<String> {
    let action_cases = action_cases(analysis, "dd", symbol_member)?;
    // 右部符号表与 %tree 的非终结符名表也在这一份里发（DD 不走 LL 的建树模板）
    let mut nonterm_ids: BTreeMap<String, i32> = BTreeMap::new();
    for (index, name) in analysis.nonterms.iter().enumerate() {
        nonterm_ids.insert(name.clone(), index as i32);
    }
    let term_count = analysis.terminals.len();
    let mut prod_starts: Vec<Value> = Vec::new();
    let mut prod_lengths: Vec<Value> = Vec::new();
    let mut prod_symbols: Vec<Value> = Vec::new();
    for production in &analysis.productions {
        prod_starts.push(Value::str(prod_symbols.len().to_string()));
        prod_lengths.push(Value::str(production.rhs.len().to_string()));
        for symbol in &production.rhs {
            if let Some(position) = analysis.terminals.iter().position(|item| item == symbol) {
                prod_symbols.push(Value::str(position.to_string()));
            } else {
                let id = nonterm_ids.get(symbol).copied().unwrap_or(0);
                prod_symbols.push(Value::str((term_count + id as usize).to_string()));
            }
        }
    }
    if prod_symbols.is_empty() {
        prod_symbols.push(Value::str("0"));
    }
    // 每个非终结符的产生式区间
    let mut dd_starts: Vec<Value> = Vec::new();
    let mut dd_counts: Vec<Value> = Vec::new();
    let total = analysis.productions.len();
    for nonterm in &analysis.nonterms {
        let mut first = total;
        let mut count = 0usize;
        for (index, production) in analysis.productions.iter().enumerate() {
            if production.lhs != *nonterm {
                continue;
            }
            if first == total {
                first = index;
            }
            count += 1;
        }
        dd_starts.push(Value::str(if first == total { 0usize } else { first }.to_string()));
        dd_counts.push(Value::str(count.to_string()));
    }
    let nonterm_names: Vec<Value> = analysis
        .nonterms
        .iter()
        .map(|name| Value::str(var_c_string(name)))
        .collect();
    let start_id = nonterm_ids.get(&analysis.grammar.start).copied().unwrap_or(0);
    Ok(render_template_internal(
        "c99_dd_runtime.c",
        vec![
            ("action_cases".to_string(), Value::str(action_cases)),
            ("tree".to_string(), Value::Bool(tree)),
            (
                "terminal_count".to_string(),
                Value::str(analysis.terminals.len().to_string()),
            ),
            ("start_id".to_string(), Value::str(start_id.to_string())),
            ("prod_starts".to_string(), Value::Array(prod_starts)),
            ("prod_lengths".to_string(), Value::Array(prod_lengths)),
            ("prod_symbols".to_string(), Value::Array(prod_symbols)),
            ("tree_nonterm_names".to_string(), Value::Array(nonterm_names)),
            ("prod_dd_starts".to_string(), Value::Array(dd_starts)),
            ("prod_dd_counts".to_string(), Value::Array(dd_counts)),
        ],
    ))
}

/// 生成 custom 模式的分析运行时（动作翻译成普通 C 表达式）。
#[allow(clippy::too_many_arguments)]
fn generator_custom_runtime_c(
    mode: &str,
    analysis: &AnalysisResult,
    mode_label: &str,
    mode_name: &str,
    tree: bool,
    symbol_member: Option<&BTreeMap<String, String>>,
    discard_dispatch: &str,
    sync_tokens: Option<&[String]>,
) -> Result<String> {
    let has_destructors = !discard_dispatch.is_empty();
    if is_dd_mode(mode) {
        // DD 的自成一档：%destructor 在生成期就被拒了，没有丢弃分派可发
        return generator_dd_runtime_c(analysis, tree, symbol_member);
    }
    if is_lr_mode(mode) {
        let action_cases = action_cases(analysis, &analysis.mode, symbol_member)?;
        let has_discard_stack = tree || has_destructors;
        let text = render_template_internal(
            "c99_custom_lr_runtime.c",
            vec![
                (
                    "custom_sync_predicate".to_string(),
                    Value::str(sync_predicate_c(mode, &analysis.terminals, sync_tokens)),
                ),
                ("lr_label".to_string(), Value::str(mode_label)),
                ("lr_name".to_string(), Value::str(mode_name)),
                ("lr_action_cases".to_string(), Value::str(action_cases)),
                (
                    "terminal_count".to_string(),
                    Value::str(analysis.terminals.len().to_string()),
                ),
                (
                    "lr_state_count".to_string(),
                    Value::str(analysis.state_count().to_string()),
                ),
                ("has_destructors".to_string(), Value::Bool(has_destructors)),
                ("has_discard_stack".to_string(), Value::Bool(has_discard_stack)),
                ("has_union".to_string(), Value::Bool(symbol_member.is_some())),
                ("tree".to_string(), Value::Bool(tree)),
            ],
        );
        return Ok(format!("{}{}", discard_dispatch, text));
    }
    let mut nonterm_ids: BTreeMap<String, i32> = BTreeMap::new();
    for (index, name) in analysis.nonterms.iter().enumerate() {
        nonterm_ids.insert(name.clone(), index as i32);
    }
    let expand_cases = generator_expand_cases(analysis, &analysis.terminals, &nonterm_ids);
    let action_cases = action_cases(analysis, "ll1", symbol_member)?;
    let start_id = nonterm_ids
        .get(&analysis.grammar.start)
        .copied()
        .unwrap_or(0);
    let terminal_count = analysis.terminals.len().to_string();
    let nonterm_count = analysis.nonterms.len().to_string();
    let terminal_count_copy = terminal_count.clone();
    let runtime = render_template_internal(
        "c99_custom_ll_runtime.c",
        vec![
            ("expand_cases".to_string(), Value::str(expand_cases)),
            ("action_cases".to_string(), Value::str(action_cases)),
            ("terminal_count".to_string(), Value::str(terminal_count_copy)),
            ("has_destructors".to_string(), Value::Bool(has_destructors)),
            ("has_union".to_string(), Value::Bool(symbol_member.is_some())),
        ],
    );
    let loop_text = render_template_internal(
        "c99_custom_ll_loop.c",
        vec![
            (
                "custom_sync_predicate".to_string(),
                Value::str(sync_predicate_c(mode, &analysis.terminals, sync_tokens)),
            ),
            ("start_id".to_string(), Value::str(start_id.to_string())),
            ("terminal_count".to_string(), Value::str(terminal_count)),
            ("nonterm_count".to_string(), Value::str(nonterm_count)),
            ("has_destructors".to_string(), Value::Bool(has_destructors)),
        ],
    );
    Ok(format!("{}{}{}", discard_dispatch, runtime, loop_text))
}

// ---------------------------------------------------------------------------
//  对外入口
// ---------------------------------------------------------------------------

/// LR / LL 共用的 ACTION / GOTO（或预测）表声明段。
pub fn table_decls(mode: &str, analysis: &AnalysisResult) -> String {
    let lr_mode = is_lr_mode(mode);
    // 「这里期望哪些 Token」表：LR 按状态、LL 按非终结符，行数取两者之一
    let expected_rows = if lr_mode {
        analysis.state_count()
    } else {
        analysis.nonterms.len()
    };
    // LR(k) 归约表的列数（没算过 k 元组列时占 1 列）
    let reduce_columns = if analysis.lookahead_columns.is_empty() {
        1usize
    } else {
        analysis.lookahead_columns.len()
    };
    // 预测分析表的列数：k = 1 用终结符数，否则用 k 元组列数（至少 1 列）
    let ll_columns = if analysis.lookahead_k == 1 {
        analysis.terminals.len()
    } else {
        analysis.lookahead_columns.len().max(1)
    };
    render_template_internal(
        "c99_table_decls.h",
        vec![
            ("lr_mode".to_string(), Value::Bool(lr_mode)),
            (
                "state_count".to_string(),
                Value::str(analysis.state_count().to_string()),
            ),
            (
                "terminal_count".to_string(),
                Value::str(analysis.terminals.len().to_string()),
            ),
            (
                "nonterm_count".to_string(),
                Value::str(analysis.nonterms.len().to_string()),
            ),
            ("expected_rows".to_string(), Value::str(expected_rows.to_string())),
            (
                "expected_start_count".to_string(),
                Value::str((expected_rows + 1).to_string()),
            ),
            (
                "production_count".to_string(),
                Value::str(analysis.productions.len().to_string()),
            ),
            (
                "expected_fallback".to_string(),
                Value::str(expected_fallback_text(mode)),
            ),
            ("lr_reduce".to_string(), Value::Bool(analysis.lookahead_k > 1)),
            ("reduce_columns".to_string(), Value::str(reduce_columns.to_string())),
            ("ll_columns".to_string(), Value::str(ll_columns.to_string())),
            ("ll_lookahead".to_string(), Value::Bool(analysis.lookahead_k >= 2)),
            ("ll_follow".to_string(), Value::Bool(analysis.lookahead_k >= 1)),
        ],
    )
}

/// Token 名称表片段。
pub fn token_names(terminals: &[String]) -> String {
    render_template_internal(
        "c99_token_names.c",
        vec![(
            "names".to_string(),
            Value::Array(generator_token_names_c(terminals)),
        )],
    )
}

/// 生成 C 版 LR 分析表代码；`analysis` 为文法分析结果，返回 C 源码字符串。
pub fn lr_tables(analysis: &AnalysisResult) -> String {
    generator_lr_tables_c(analysis)
}

/// 生成 C 版 LL 分析表代码；后两个参数为终结符与非终结符的个数。
pub fn ll_tables(analysis: &AnalysisResult, terminal_count: usize, nonterm_count: usize) -> String {
    generator_ll_tables_c(analysis, terminal_count, nonterm_count)
}

/// parser.c / lexer.c 里的 parser_user.h include 行（没写用户内容时为空串）。
pub fn custom_user_include(user_code: &str, union_body: &str, value_type: &str) -> String {
    if !has_custom_user_header(user_code, union_body, value_type) {
        return String::new();
    }
    "#include \"parser_user.h\"\n\n#define PARSER_USER_HEADER_INCLUDED 1\n".to_string()
}

/// 生成 parser_user.h 内容；不需要时返回 `None`。
pub fn custom_user_header(user_code: &str, union_body: &str, value_type: &str) -> Option<String> {
    let has_union = !union_body.is_empty();
    let has_value_type = !value_type.is_empty();
    if !has_union && !has_value_type {
        if !has_visible_text(user_code) {
            return None;
        }
        return Some(user_code.to_string());
    }
    // 写了 %union / %value_type：用户代码排在前面，语义值类型追加在后面
    let mut text = user_code.to_string();
    if has_visible_text(&text) {
        if !text.ends_with('\n') {
            text.push('\n');
        }
        text.push('\n');
    }
    Some(text + &if has_union {
        union_typedef_c(union_body)
    } else {
        value_type_typedef_c(value_type)
    })
}

/// parser.h（custom 模式）。
pub fn custom_parser_h(
    defines: &str,
    error_type: &str,
    user_code: &str,
    union_body: &str,
    value_type: &str,
    tree: bool,
    mode_label: &str,
) -> String {
    let user_header = has_custom_user_header(user_code, union_body, value_type);
    let mut include = String::new();
    if user_header {
        include.push_str("#ifndef PARSER_USER_HEADER_INCLUDED\n");
        if !union_body.is_empty() {
            // 写了 %union 时 parser_token.h 也会包含 parser_user.h：
            // 两边都定义守卫宏，谁先展开谁生效，避免重复定义 ParserValue_T
            include.push_str("#define PARSER_USER_HEADER_INCLUDED 1\n");
        }
        include.push_str("#include \"parser_user.h\"\n#endif\n");
    }
    let mut all_defines = defines.to_string();
    if !user_header {
        // 没有 %code ... %endcode 也没有 %union 时给一个默认标量语义值类型
        all_defines = format!("typedef int ParserValue_T;\n\n{}", defines);
    }
    render_template_internal(
        "c99_parser_h_custom.h",
        vec![
            ("mode_name".to_string(), Value::str(mode_label)),
            (
                "regex_status".to_string(),
                Value::str(load_template("c99_regex_status.c").as_str().to_string()),
            ),
            ("user_include".to_string(), Value::str(include)),
            ("defines".to_string(), Value::str(all_defines)),
            ("error_type".to_string(), Value::str(error_type)),
            (
                "tree_api".to_string(),
                Value::str(if tree {
                    load_template("c99_custom_tree_api.h").as_str().to_string()
                } else {
                    String::new()
                }),
            ),
        ],
    )
}

/// lexer.h（%mode lex）。
pub fn lexer_only_h(
    defines: &str,
    error_type: &str,
    user_code: &str,
    union_body: &str,
    value_type: &str,
) -> String {
    let user_header = has_custom_user_header(user_code, union_body, value_type);
    let mut include = String::new();
    if user_header {
        include.push_str("#ifndef PARSER_USER_HEADER_INCLUDED\n");
        if !union_body.is_empty() {
            include.push_str("#define PARSER_USER_HEADER_INCLUDED 1\n");
        }
        include.push_str("#include \"parser_user.h\"\n#endif\n");
    }
    let mut all_defines = defines.to_string();
    if !user_header {
        all_defines = format!("typedef int ParserValue_T;\n\n{}", defines);
    }
    render_template_internal(
        "c99_lexer_h_custom.h",
        vec![
            ("mode_name".to_string(), Value::str("LEX")),
            (
                "regex_status".to_string(),
                Value::str(load_template("c99_regex_status.c").as_str().to_string()),
            ),
            ("user_include".to_string(), Value::str(include)),
            ("defines".to_string(), Value::str(all_defines)),
            ("error_type".to_string(), Value::str(error_type)),
        ],
    )
}

/// lexer.c（%mode lex）。
pub fn lexer_only_c(
    token_defs: &BTreeMap<String, Vec<String>>,
    lex_spec: &LexSpec,
    space_chars: Option<&str>,
    user_code: &str,
    union_body: &str,
    value_type: &str,
    symbol_member: Option<&BTreeMap<String, String>>,
) -> String {
    let lexer = generator_lexer_c(
        !lex_spec.regex.is_empty(),
        lex_spec.identifier.is_some(),
        !lex_spec.commits.is_empty(),
        token_defs,
        &lex_spec.regex,
        space_chars,
        &lex_spec.post_lex,
        "",
        true,
        symbol_member,
    );
    render_template_internal(
        "c99_lexer_c_custom.c",
        vec![
            ("mode_name".to_string(), Value::str("LEX")),
            (
                "regex_status".to_string(),
                Value::str(load_template("c99_regex_status.c").as_str().to_string()),
            ),
            (
                "user_include".to_string(),
                Value::str(custom_user_include(user_code, union_body, value_type)),
            ),
            (
                "lex_rules".to_string(),
                Value::str(generator_lex_rules(token_defs, &lex_spec.token_lex_order)),
            ),
            ("lexer".to_string(), Value::str(lexer)),
        ],
    )
}

/// parser_token.h（custom 模式）。
pub fn custom_parser_token_h(token_types: &str, lex_decls: &str, mode_label: &str) -> String {
    let lex_block = if lex_decls.is_empty() {
        String::new()
    } else {
        format!("\n{}", lex_decls)
    };
    render_template_internal(
        "c99_parser_token_h_custom.h",
        vec![
            ("mode_name".to_string(), Value::str(mode_label)),
            ("token_types".to_string(), Value::str(token_types)),
            ("lex_decls".to_string(), Value::str(lex_block)),
        ],
    )
}

/// parser_token.c（custom 模式）。
pub fn custom_parser_token_c(
    token_names: &str,
    lex_decls: &str,
    lex_tables: &str,
    mode_label: &str,
) -> String {
    let body = render_template_internal(
        "c99_token_impl_custom.c",
        vec![
            ("token_names".to_string(), Value::str(token_names)),
            ("lex_dfa_decls".to_string(), Value::str(lex_decls)),
        ],
    );
    render_template_internal(
        "c99_parser_token.c",
        vec![
            ("mode_name".to_string(), Value::str(mode_label)),
            ("token_impl".to_string(), Value::str(format!("{}{}", body, lex_tables))),
        ],
    )
}

/// 演示 main（custom 模式）。
pub fn custom_main(tree: bool, commits: bool, mode_label: &str) -> String {
    let demo_tree_fallback = if tree {
        "    {\n        ParserTree_T *pTree = Parser_ParseTreeText(pInput);\n        if (pTree != NULL) {\n            printf(\"语法树:\\n\");\n            Parser_TreePrint(pTree);\n            Parser_TreeFree(pTree);\n        }\n    }\n"
    } else {
        ""
    };
    let demo = render_template_internal(
        "c99_demo_main_custom.c",
        vec![
            ("demo_tree_decl".to_string(), Value::str("")),
            ("demo_tree_fallback".to_string(), Value::str(demo_tree_fallback)),
            (
                "demo_commits".to_string(),
                Value::str(custom_demo_commit_print_c(commits)),
            ),
        ],
    );
    render_template_internal(
        "c99_main_custom.c",
        vec![
            ("mode_name".to_string(), Value::str(mode_label)),
            ("main_from_grammar".to_string(), Value::Bool(false)),
            ("demo_main".to_string(), Value::str(demo)),
        ],
    )
}

/// 用户自己的 main（%main 正文）。
pub fn custom_main_with_body(body: &str, mode_label: &str) -> String {
    render_template_internal(
        "c99_main_custom.c",
        vec![
            ("mode_name".to_string(), Value::str(mode_label)),
            ("main_from_grammar".to_string(), Value::Bool(true)),
            ("demo_main".to_string(), Value::str(format!("\n\n{}\n", body))),
        ],
    )
}

/// 生成 parser.c（custom 模式）整段。
///
/// 调用方已算过分析表就直接复用（`precomputed`），避免同一份文法反复分析。
#[allow(clippy::too_many_arguments)]
pub fn custom_parser(
    grammar: &Grammar,
    tokens: &[String],
    token_defs: &BTreeMap<String, Vec<String>>,
    mode: &str,
    tree: bool,
    priority: Option<&PriorityConfig>,
    lex_spec: &LexSpec,
    space_chars: Option<&str>,
    teach: bool,
    user_code: &str,
    union_body: &str,
    value_type: &str,
    symbol_member: Option<&BTreeMap<String, String>>,
    destructors: Option<&BTreeMap<String, String>>,
    sync_tokens: Option<&[String]>,
    precomputed: Option<&AnalysisResult>,
) -> Result<String> {
    let analysis = match precomputed {
        Some(result) => result.clone(),
        None => crate::analysis::analyze(grammar, tokens, mode, priority, teach, 1)?,
    };
    let mode_label = mode_label_text(mode);
    let mode_name = mode_name_text(mode);
    let lexer = generator_lexer_c(
        !lex_spec.regex.is_empty(),
        lex_spec.identifier.is_some(),
        !lex_spec.commits.is_empty(),
        token_defs,
        &lex_spec.regex,
        space_chars,
        &lex_spec.post_lex,
        &lex_spec.post_tokens,
        false,
        symbol_member,
    );
    // %destructor：统一符号号 -> %union 成员 -> 清理片段的分派函数（LR / LL 共用）
    let discard_dispatch =
        generator_destructor_dispatch_c(&analysis, symbol_member, destructors)?;
    let custom_runtime = generator_custom_runtime_c(
        mode,
        &analysis,
        &mode_label,
        &mode_name,
        tree,
        symbol_member,
        &discard_dispatch,
        sync_tokens,
    )?;
    Ok(render_template_internal(
        "c99_parser_c_custom.c",
        vec![
            ("post_tokens".to_string(), Value::str(&lex_spec.post_tokens)),
            ("mode_name".to_string(), Value::str(mode_label.clone())),
            (
                "regex_status".to_string(),
                Value::str(load_template("c99_regex_status.c").as_str().to_string()),
            ),
            (
                "user_include".to_string(),
                Value::str(custom_user_include(user_code, union_body, value_type)),
            ),
            (
                "table_decls".to_string(),
                Value::str(table_decls(mode, &analysis)),
            ),
            (
                "custom_item_types".to_string(),
                Value::str(generator_custom_item_types_c(
                    mode,
                    &mode_label,
                    tree,
                    !discard_dispatch.is_empty(),
                    analysis.terminals.len(),
                )),
            ),
            (
                "custom_tree_helpers".to_string(),
                Value::str(generator_custom_tree_helpers_c(mode, &analysis, tree)),
            ),
            (
                "custom_tree_entry".to_string(),
                Value::str(generator_custom_tree_entry_c(mode, &analysis, tree)),
            ),
            (
                "lex_rules".to_string(),
                Value::str(generator_lex_rules(token_defs, &lex_spec.token_lex_order)),
            ),
            ("lexer".to_string(), Value::str(lexer)),
            ("custom_runtime".to_string(), Value::str(custom_runtime)),
        ],
    ))
}

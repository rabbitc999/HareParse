//! C++17 语言后端：parser.hpp / parser.cpp / main.cpp / lexer.hpp / lexer.cpp
//! 与 parser_user.h（对应 C++ `code_gen_cpp17.cpp`）。
//!
//! 分析表仍复用生成期算好的结果，只重新排版成 C++17 写法（`inline constexpr`
//! 数组、`std::uint16_t`、无 `#define`）；运行时骨架全部来自
//! `templates/cpp17_*.tmpl`，本模块只负责「算数据 + 摆值」。

use std::collections::{BTreeMap, BTreeSet};

use crate::action_translator::translate_destructor_body;
use crate::analysis::chart_grammar::build_chart_grammar;
use crate::analysis::{
    expected_fallback_text, expected_tokens_by_row, lookahead_key_of, AnalysisResult, LrActionKind,
};
use crate::analysis_mode::{
    is_dd_mode, is_glr_mode, is_lex_mode, is_lr_mode, mode_label_text, mode_name_text,
};
use crate::code_gen::{action_cases, destructor_symbol_groups, render_template_internal};
use crate::error::{Error, Result};
use crate::grammar_types::{literal_can_start_blank, literal_has_blank_wildcard, LexSpec};
use crate::project::ProjectRequest;
use crate::regex_check::cpp_dfa_compatible;
use crate::regex_dfa::{compile_all, DfaProgram};
use crate::regex_vm;
use crate::template_engine::Value;
use crate::utils::{load_template, var_c_string};

/// 按模板名渲染（占位符名字用 `&str` 摆，内部转成 `String`）。
fn render(name: &str, values: Vec<(&str, Value)>) -> String {
    render_template_internal(
        name,
        values
            .into_iter()
            .map(|(key, value)| (key.to_string(), value))
            .collect(),
    )
}

/// 摆一个对象值（模板里按 `row.field` 取）。
fn obj(pairs: Vec<(&str, Value)>) -> Value {
    Value::Object(pairs.into_iter().map(|(key, value)| (key.to_string(), value)).collect())
}

/// 摆一串字符串值。
fn strings(items: &[String]) -> Value {
    Value::Array(items.iter().map(Value::str).collect())
}

/// 按 UTF-8 统计字符个数（词法规则按「看得见的长度」排序）。
fn utf8_length(text: &str) -> usize {
    text.bytes().filter(|raw| (raw & 0xC0) != 0x80).count()
}

/// 判断文本里是否有非空白字符。
fn has_visible_text(text: &str) -> bool {
    text.chars().any(|ch| !" \t\n\r\u{b}\u{c}".contains(ch))
}

/// 全大写（头文件保护宏用）。
fn upper_case(text: &str) -> String {
    text.to_ascii_uppercase()
}

/// 头文件保护宏名：产物文件名全大写、`.` 换成 `_`。
fn guard_name_of(file_name: &str) -> String {
    upper_case(&file_name.replace('.', "_"))
}

/// 字面量是不是「标识符形状」（关键字表只收这种）。
fn is_identifier_literal(text: &str) -> bool {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => {
            if !(first.is_ascii_alphabetic() || first == '_') {
                return false;
            }
        }
        None => return false,
    }
    chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

/// 取 %union 里某个符号绑定的成员名。
fn lex_member_of(
    symbol_member: Option<&BTreeMap<String, String>>,
    symbol: &str,
) -> String {
    match symbol_member {
        Some(table) => table.get(symbol).cloned().unwrap_or_default(),
        None => String::new(),
    }
}

/// 取 %union 的成员列表对应的名字（没有成员时返回空串）。
fn member_or_empty(
    symbol_member: Option<&BTreeMap<String, String>>,
    symbol: &str,
) -> String {
    lex_member_of(symbol_member, symbol)
}

/// 语义值模型：没用 %union 时 Token.value 是 int32，用了就是联合体本身。
fn union_mode(request: &ProjectRequest<'_>) -> bool {
    request.symbol_value_member.is_some()
}

/* ---------------- 词法表 ---------------- */

/// 关键字表与 keywordType()（C++17 版）。
fn generator_keyword_cpp17(token_defs: &BTreeMap<String, Vec<String>>) -> String {
    let mut keywords: Vec<Value> = Vec::new();
    for (name, literals) in token_defs {
        for literal in literals {
            if !is_identifier_literal(literal) {
                continue;
            }
            keywords.push(obj(vec![
                ("text", Value::str(var_c_string(literal))),
                ("token", Value::str(format!("TOKEN_{name}"))),
            ]));
        }
    }
    // 有没有关键字决定生成哪套 keywordType()，那两条分支在模板里
    render(
        "cpp17_keyword.cpp",
        vec![
            ("has_keywords", Value::bool(!keywords.is_empty())),
            ("keywords", Value::Array(keywords)),
        ],
    )
}

/// 固定字面量词法规则表（按字面量长度降序）。
fn generator_lex_rules_cpp17(
    token_defs: &BTreeMap<String, Vec<String>>,
    token_lex_order: &BTreeMap<String, i32>,
) -> String {
    struct Rule {
        literal: String,
        token_name: String,
        order: i32,
        decl_order: i32,
    }
    let mut rules: Vec<Rule> = Vec::new();
    let mut definition_order = 0i32;
    for (name, literals) in token_defs {
        let decl_order = match token_lex_order.get(name) {
            Some(found) => *found,
            None => definition_order,
        };
        for literal in literals {
            rules.push(Rule {
                literal: literal.clone(),
                token_name: name.clone(),
                order: definition_order,
                decl_order,
            });
            definition_order += 1;
        }
    }
    rules.sort_by(|left, right| {
        let left_len = utf8_length(&left.literal);
        let right_len = utf8_length(&right.literal);
        if left_len != right_len {
            return right_len.cmp(&left_len);
        }
        left.order.cmp(&right.order)
    });
    // 一行一行摆数据；`cpp17_lex_rules.cpp.tmpl` 负责排版与分隔符
    let mut rows: Vec<Value> = Vec::new();
    for rule in &rules {
        rows.push(obj(vec![
            ("text", Value::str(var_c_string(&rule.literal))),
            ("length", Value::str(rule.literal.len().to_string())),
            ("token", Value::str(format!("TOKEN_{}", rule.token_name))),
            (
                "blankFirst",
                Value::str(if literal_can_start_blank(&rule.literal) { "true" } else { "false" }),
            ),
            (
                "wildcard",
                Value::str(if literal_has_blank_wildcard(&rule.literal) { "true" } else { "false" }),
            ),
            ("order", Value::str(rule.decl_order.to_string())),
        ]));
    }
    // 表尾哨兵：遍历到它时 text 为空，长度匹配自然失败
    rows.push(obj(vec![
        ("text", Value::str("nullptr")),
        ("length", Value::str("0")),
        ("token", Value::str("TokenType::TOKEN_END")),
        ("blankFirst", Value::str("false")),
        ("wildcard", Value::str("false")),
        ("order", Value::str("0")),
    ]));
    render("cpp17_lex_rules.cpp", vec![("rules", Value::Array(rows))])
}

/// 当前配置能否对全部正则执行预算（显式 vm 或全 Unicode 正则）。
fn regex_budget_supported_cpp17(request: &ProjectRequest<'_>) -> bool {
    if request.cpp_lexer == "vm" {
        return true;
    }
    let Some(lex_spec) = request.lex_spec else {
        return false;
    };
    let mut patterns: Vec<&str> = Vec::new();
    for rule in &lex_spec.regex {
        patterns.push(rule.1.as_str());
    }
    if let Some(identifier) = &lex_spec.identifier {
        patterns.push(identifier.as_str());
    }
    for rule in &lex_spec.commits {
        patterns.push(rule.pattern.as_str());
    }
    !patterns.is_empty() && patterns.iter().all(|pattern| regex_vm::unicode_mode(pattern))
}

/// 生成共享有序程序的不可变数据表。
fn generator_unicode_regex_cpp17(
    patterns: &[String],
    force_vm: bool,
) -> Result<(String, bool)> {
    let mut out = String::new();
    let mut programs: Vec<Value> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for pattern in patterns {
        if (!force_vm && !regex_vm::unicode_mode(pattern)) || !seen.insert(pattern.clone()) {
            continue;
        }
        let program = regex_vm::compile(pattern).map_err(|cause| {
            Error::new(format!("无法编译 C++ 共享正则：{}", cause.message), cause.line)
        })?;
        let mut rows: Vec<String> = Vec::new();
        for instruction in &program.code {
            let mut row = format!(
                "{{ {}, {}, {}, {}, {{ ",
                instruction.op, instruction.next, instruction.other, instruction.value
            );
            for (index, bits) in instruction.bits.iter().enumerate() {
                if index > 0 {
                    row.push_str(", ");
                }
                row.push_str(&bits.to_string());
            }
            rows.push(format!(
                " }}, {}u, {}u }}",
                instruction.range_offset, instruction.range_count
            ));
            let last = rows.len() - 1;
            rows[last] = format!("{}{}", row, rows[last]);
        }
        let mut ranges: Vec<String> = program
            .ranges
            .iter()
            .map(|point| format!("{point}u"))
            .collect();
        if ranges.is_empty() {
            ranges.push("0u".to_string());
        }
        programs.push(obj(vec![
            (
                "name",
                Value::str(format!("s_cppUnicodeRegex{}", programs.len())),
            ),
            ("pattern", Value::str(var_c_string(pattern))),
            ("count", Value::str(program.code.len().to_string())),
            ("entry", Value::str(program.entry.to_string())),
            ("groups", Value::str(program.groups.to_string())),
            ("unicode", Value::str(if program.unicode { "1" } else { "0" })),
            ("rows", strings(&rows)),
            ("ranges", strings(&ranges)),
        ]));
    }
    if programs.is_empty() {
        return Ok((out, false));
    }
    let runtime = if patterns.iter().any(|pattern| regex_vm::unicode_mode(pattern)) {
        load_template("regex_unicode_data.h").as_str().to_string()
    } else {
        String::new()
    } + load_template("regex_vm_runtime.h").as_str();
    out.push_str(&render(
        "cpp17_lex_unicode.cpp",
        vec![
            ("runtime", Value::str(runtime)),
            ("programs", Value::Array(programs)),
        ],
    ));
    Ok((out, true))
}

/// 生成 %token regex / %identifier / %commit 的**正则表**（C++17 版）。
fn generator_lex_regex_cpp17(
    regex_defs: &BTreeMap<String, String>,
    identifier_pattern: Option<&String>,
    commits: &[crate::grammar_types::CommitSpec],
    token_lex_order: &BTreeMap<String, i32>,
    out_tables: &mut String,
    force_vm: bool,
) -> Result<()> {
    let mut patterns: Vec<String> = regex_defs.values().cloned().collect();
    if let Some(identifier) = identifier_pattern {
        patterns.push(identifier.clone());
    }
    for commit in commits {
        patterns.push(commit.pattern.clone());
    }
    let (unicode_text, has_unicode) = generator_unicode_regex_cpp17(&patterns, force_vm)?;
    out_tables.push_str(&unicode_text);
    let has_identifier = identifier_pattern.is_some();
    let entries: Vec<(String, String)> = regex_defs
        .iter()
        .map(|(name, pattern)| (name.clone(), pattern.clone()))
        .collect();
    // 这里不再自己校验正则：文法加载时（readRegexPattern）已经用自带编译器验过
    // 一遍，认不下的由 main.cpp 按目标语言分流——C99 是硬错误（它要编 DFA 表），
    // 其余档打警告后照常生成（见 GrammarConfig::regexDiagnostics）。
    // 表的排版与两个匹配函数都在 `cpp17_lex_regex.cpp.tmpl` 里；这里只摆数据
    let mut regex_entries: Vec<Value> = Vec::new();
    for (index, (name, pattern)) in entries.iter().enumerate() {
        let order = match token_lex_order.get(name) {
            Some(found) => *found,
            None => index as i32,
        };
        regex_entries.push(obj(vec![
            ("pattern", Value::str(var_c_string(pattern))),
            ("token", Value::str(name)),
            ("order", Value::str(order.to_string())),
        ]));
    }
    let mut commit_entries: Vec<Value> = Vec::new();
    for commit in commits {
        commit_entries.push(obj(vec![
            ("placeholder", Value::bool(false)),
            ("pattern", Value::str(var_c_string(&commit.pattern))),
            ("type", Value::str(var_c_string(&commit.kind))),
            ("alias", Value::str(var_c_string(&commit.alias))),
            ("skip", Value::str(if commit.is_skip { "1u" } else { "0u" })),
            ("order", Value::str(commit.order.to_string())),
        ]));
    }
    if commit_entries.is_empty() {
        // 占位：kCommitCount 是 0，循环不会读到它（std::regex 没有「空指针」态）
        commit_entries.push(obj(vec![
            ("placeholder", Value::bool(true)),
            ("pattern", Value::str("")),
            ("type", Value::str("nullptr")),
            ("alias", Value::str("nullptr")),
            ("skip", Value::str("0u")),
            ("order", Value::str("0")),
        ]));
    }
    out_tables.push_str(&render(
        "cpp17_lex_regex.cpp",
        vec![
            ("has_unicode", Value::bool(has_unicode)),
            ("has_regex", Value::bool(!regex_entries.is_empty())),
            ("regex_count", Value::str(entries.len().to_string())),
            ("regex_entries", Value::Array(regex_entries)),
            ("commit_count", Value::str(commits.len().to_string())),
            ("commit_entries", Value::Array(commit_entries)),
            ("has_identifier", Value::bool(has_identifier)),
            (
                "identifier_pattern",
                Value::str(match identifier_pattern {
                    Some(pattern) => var_c_string(pattern),
                    None => String::new(),
                }),
            ),
        ],
    ));
    Ok(())
}

/* ---------------- 可选 DFA 词法器（%cpp_lexer dfa） ---------------- */

/// 可选 DFA 词法器的全部数据（表段 + 词法块要用的几段文本）。
#[derive(Default)]
struct CppLexDfaData {
    /// 是否走 DFA 词法器
    enabled: bool,
    /// 有没有 %token regex（决定正则循环用不用）
    has_regex: bool,
    /// 表段正文（模板渲染结果）
    body: String,
    /// 跳空白 / 识别码点的辅助函数
    skip_helpers: String,
    /// 词法器里的 %token regex 循环
    regex_loop: String,
    /// 词法器里的 %commit 循环
    commit_loop: String,
}

/// 判断一个码点是否落在区间列表里（区间已排序）。
fn ranges_hold(ranges: &[(u32, u32)], point: u32) -> bool {
    for (first, second) in ranges {
        if point < *first {
            return false;
        }
        if point <= *second {
            return true;
        }
    }
    false
}

/// 计算「码点 → 字符类」的两级压缩表。
#[allow(clippy::needless_range_loop)]
fn build_class_pages(
    cells: &[crate::regex_dfa::RegexCell],
    page_index: &mut Vec<String>,
    page_data: &mut Vec<String>,
) {    let page_count = 0x110000usize / 256;
    page_index.clear();
    page_index.resize(page_count + 1, "0u".to_string());
    page_data.clear();
    // 内容相同的段共用一张表
    let mut dedup: BTreeMap<String, i32> = BTreeMap::new();
    for page in 0..page_count {
        let base = (page * 256) as u32;
        let mut contents = [0i32; 256];
        let mut useful = false;
        for offset in 0..256usize {
            let point = base + offset as u32;
            for (index, cell) in cells.iter().enumerate() {
                if ranges_hold(&cell.ranges, point) {
                    contents[offset] = index as i32;
                    useful = true;
                    break;
                }
            }
        }
        if !useful {
            continue;
        }
        let mut key = String::new();
        for slot in contents {
            key.push_str(&slot.to_string());
            key.push(',');
        }
        let table = match dedup.get(&key) {
            Some(found) => *found,
            None => {
                let table = dedup.len() as i32;
                dedup.insert(key, table);
                for slot in contents {
                    page_data.push(format!("{slot}u"));
                }
                table
            }
        };
        page_index[page + 1] = format!("{}u", table + 1);
    }
}

/// 把一条 DFA 摊平成「状态 × 字符类」的转移表与接受表。
fn fill_dfa_row(dfa: &DfaProgram, class_count: i32, row: &mut (String, Vec<String>, Vec<String>)) {
    row.0 = dfa.state_count.to_string();
    for state in 0..dfa.state_count {
        for class in 0..class_count {
            let target = dfa
                .transitions
                .get(&state)
                .and_then(|line| line.get(&class))
                .copied()
                .unwrap_or(0);
            row.1.push(format!("{target}u"));
        }
        row.2.push(if dfa.accept.contains(&state) { "1u".to_string() } else { "0u".to_string() });
    }
}

/// 有没有以空白 / \b 通配开头的固定字面量。
fn lexer_has_blank_rule(token_defs: Option<&BTreeMap<String, Vec<String>>>) -> bool {
    let Some(token_defs) = token_defs else {
        return false;
    };
    token_defs
        .values()
        .any(|literals| literals.iter().any(|literal| literal_can_start_blank(literal)))
}

/// 组装 DFA 词法器的跳空白 / 解码辅助函数段。
fn render_dfa_skip_helpers(has_dfa: bool) -> String {
    render(
        "cpp17_lex_dfa_scan.cpp",
        vec![("has_dfa", Value::bool(has_dfa))],
    )
}

/// 组装可选 DFA 词法器的全部数据（`%cpp_lexer dfa`）。
fn build_cpp_lex_dfa(request: &ProjectRequest<'_>) -> Result<CppLexDfaData> {
    let empty_lex = LexSpec::default();
    let lex_spec = request.lex_spec.unwrap_or(&empty_lex);
    let mut data = CppLexDfaData::default();

    let entries: Vec<(String, String)> = lex_spec
        .regex
        .iter()
        .map(|(name, pattern)| (name.clone(), pattern.clone()))
        .collect();
    let mut patterns = entries.clone();
    if let Some(identifier) = &lex_spec.identifier {
        patterns.push(("__identifier__".to_string(), identifier.clone()));
    }
    for (index, commit) in lex_spec.commits.iter().enumerate() {
        patterns.push((format!("__commit{index}__"), commit.pattern.clone()));
    }

    for pattern in &patterns {
        if !cpp_dfa_compatible(&pattern.1) {
            // 整份词法器使用同一后端，Token、标识符和注释的行为保持一致。
            data.enabled = false;
            return Ok(data);
        }
    }
    data.enabled = true;
    data.has_regex = !entries.is_empty();
    if patterns.is_empty() {
        // 没有正则规则：词法器退化成「固定字面量 + 数字 + 标识符」，不需要
        // 任何 DFA 表，只需要跳空白那段（要能跳过 UTF-8 的续字节）。
        data.body = render(
            "cpp17_lex_dfa_tables.cpp",
            vec![("has_dfa", Value::bool(false))],
        );
        data.skip_helpers = render_dfa_skip_helpers(false);
        return Ok(data);
    }

    let compiled = compile_all(&patterns)?;
    let class_count = compiled.cells.len() as i32;

    // 非 ASCII 的「码点 -> 类」压缩表（两级），类号与转移表同源。
    let mut page_index: Vec<String> = Vec::new();
    let mut page_data: Vec<String> = Vec::new();
    build_class_pages(&compiled.cells, &mut page_index, &mut page_data);

    // 0..255 的快速表：单字节码点查这张就够，不再解 UTF-8。
    let mut class_map: Vec<String> = Vec::with_capacity(256);
    for code in 0..256usize {
        class_map.push(format!("{}u", compiled.byte_map[code]));
    }

    let mut rows: Vec<Value> = Vec::new();
    let mut regex_slot = 0i32;
    let mut commit_index = 0i32;
    for item in &compiled.compiled {
        let identifier = item.name == "__identifier__";
        let commit = item.name.starts_with("__commit");
        let (kind, label, slot, order, trans_name, accept_name);
        if identifier {
            kind = "Identifier";
            label = "标识符".to_string();
            slot = "0".to_string();
            order = "0".to_string();
            trans_name = "s_lexIdentifierDfaTrans".to_string();
            accept_name = "s_lexIdentifierDfaAccept".to_string();
        } else if commit {
            // %commit / %trivia 可能有好几条：每条一张表，按出现序编号。
            let index = commit_index.to_string();
            commit_index += 1;
            kind = "Commit";
            label = format!("commit #{index}");
            slot = index.clone();
            order = "0".to_string();
            trans_name = format!("s_lexCommitDfaTrans{index}");
            accept_name = format!("s_lexCommitDfaAccept{index}");
        } else {
            let index = regex_slot.to_string();
            kind = "Regex";
            label = item.name.clone();
            slot = index.clone();
            order = match lex_spec.token_lex_order.get(&item.name) {
                Some(found) => found.to_string(),
                None => regex_slot.to_string(),
            };
            trans_name = format!("s_lexTokenDfaTrans{index}");
            accept_name = format!("s_lexTokenDfaAccept{index}");
            regex_slot += 1;
        }
        let pattern = var_c_string(&item.pattern);
        // 只是注释，别让正则里的 `*/` 把注释提前掐断
        let mut comment = String::new();
        let raw = pattern.as_bytes();
        let mut pos = 0usize;
        while pos < raw.len() {
            if raw[pos] == b'*' && pos + 1 < raw.len() && raw[pos + 1] == b'/' {
                comment.push_str("* /");
                pos += 2;
                continue;
            }
            // 逐字节搬：正则字面量里都是合法 UTF-8，按字符搬更安全
            let ch = pattern[pos..].chars().next();
            match ch {
                Some(ch) => {
                    comment.push(ch);
                    pos += ch.len_utf8();
                }
                None => break,
            }
        }
        let mut row = (String::new(), Vec::new(), Vec::new());
        fill_dfa_row(&item.dfa, class_count, &mut row);
        rows.push(obj(vec![
            ("kind", Value::str(kind)),
            ("label", Value::str(label)),
            ("pattern", Value::str(comment)),
            ("slot", Value::str(slot)),
            ("order", Value::str(order)),
            ("trans_name", Value::str(trans_name)),
            ("accept_name", Value::str(accept_name)),
            ("state_count", Value::str(row.0)),
            ("is_regex", Value::bool(kind == "Regex")),
            ("is_commit", Value::bool(kind == "Commit")),
            ("is_identifier", Value::bool(kind == "Identifier")),
            ("trans", strings(&row.1)),
            ("accept", strings(&row.2)),
        ]));
    }

    // %token regex 的元信息：DFA 只给「能匹配多长」，Token 类型与声明序靠这几张表
    let mut regex_entries: Vec<Value> = Vec::new();
    for (index, (name, pattern)) in entries.iter().enumerate() {
        let order = match lex_spec.token_lex_order.get(name) {
            Some(found) => *found,
            None => index as i32,
        };
        regex_entries.push(obj(vec![
            ("pattern", Value::str(var_c_string(pattern))),
            ("token", Value::str(name)),
            ("order", Value::str(order.to_string())),
        ]));
    }

    // %commit 的元信息（类型 / 别名 / skip / 声明序）：DFA 表只回答「这条规则
    // 能匹配多长」，具体是什么还得靠这几张表。
    let mut commit_entries: Vec<Value> = Vec::new();
    for commit in &lex_spec.commits {
        commit_entries.push(obj(vec![
            ("placeholder", Value::bool(false)),
            ("pattern", Value::str(var_c_string(&commit.pattern))),
            ("type", Value::str(var_c_string(&commit.kind))),
            ("alias", Value::str(var_c_string(&commit.alias))),
            ("skip", Value::str(if commit.is_skip { "1u" } else { "0u" })),
            ("order", Value::str(commit.order.to_string())),
        ]));
    }
    if commit_entries.is_empty() {
        commit_entries.push(obj(vec![
            ("placeholder", Value::bool(true)),
            ("pattern", Value::str("")),
            ("type", Value::str("nullptr")),
            ("alias", Value::str("nullptr")),
            ("skip", Value::str("0u")),
            ("order", Value::str("0")),
        ]));
    }

    data.body = render(
        "cpp17_lex_dfa_tables.cpp",
        vec![
            ("has_dfa", Value::bool(true)),
            ("class_count", Value::str(class_count.to_string())),
            ("class_map", strings(&class_map)),
            ("page_index", strings(&page_index)),
            ("page_data", strings(&page_data)),
            ("has_regex", Value::bool(data.has_regex)),
            ("regex_count", Value::str(lex_spec.regex.len().to_string())),
            ("regex_entries", Value::Array(regex_entries)),
            ("has_commit", Value::bool(!lex_spec.commits.is_empty())),
            ("commit_count", Value::str(lex_spec.commits.len().to_string())),
            ("commit_entries", Value::Array(commit_entries)),
            ("dfas", Value::Array(rows)),
        ],
    );
    data.skip_helpers = render_dfa_skip_helpers(true);
    if data.has_regex {
        data.regex_loop = load_template("cpp17_lexer_regex_loop_dfa.cpp").as_str().to_string();
    }
    if !lex_spec.commits.is_empty() {
        data.commit_loop = load_template("cpp17_lexer_commit_loop_dfa.cpp").as_str().to_string();
    }
    Ok(data)
}

/* ---------------- 分析表 ---------------- */

/// Token 名称表（与枚举同序，末尾补 INVALID）。
fn generator_token_names_cpp17(
    terminals: &[String],
    aliases: &BTreeMap<String, String>,
) -> String {
    // 表怎么排版由 `cpp17_token_names.cpp.tmpl` 说了算；这里只摆每行的两个词
    let mut names: Vec<Value> = Vec::new();
    for index in 0..=terminals.len() {
        let invalid = index == terminals.len();
        let name = if invalid {
            "INVALID".to_string()
        } else {
            terminals[index].clone()
        };
        let alias = if invalid {
            String::new()
        } else {
            aliases.get(&name).cloned().unwrap_or_default()
        };
        names.push(obj(vec![
            ("name", Value::str(var_c_string(&name))),
            ("alias", Value::str(var_c_string(&alias))),
        ]));
    }
    render("cpp17_token_names.cpp", vec![("names", Value::Array(names))])
}

/// SLR / LALR / LR(1) / IELR 的 ACTION / GOTO 与产生式元数据表。
#[allow(clippy::needless_range_loop)]
fn generator_lr_tables_cpp17(analysis: &AnalysisResult) -> String {
    let state_count = analysis.state_count();
    let term_count = analysis.terminals.len();
    let nonterm_count = analysis.nonterms.len();
    // 单层 ACTION / GOTO 改为整数键查表；输出顺序仍按 terminals / nonterms 原序。
    let mut action_rows: Vec<Value> = Vec::new();
    for state_id in 0..state_count {
        let mut cells: Vec<String> = Vec::new();
        for token in analysis.terminals.iter() {
            match analysis.action.get(&(state_id as i32, token.clone())) {
                None => cells.push("0".to_string()),
                Some(action) => match action.kind {
                    LrActionKind::Shift => cells.push((action.value + 1).to_string()),
                    LrActionKind::Reduce => cells.push((-action.value - 1).to_string()),
                    LrActionKind::Accept => cells.push("INT32_MAX".to_string()),
                },
            }
        }
        action_rows.push(strings(&cells));
    }
    let mut goto_rows: Vec<Value> = Vec::new();
    for state_id in 0..state_count {
        let mut cells: Vec<String> = Vec::new();
        for index in 0..nonterm_count {
            match analysis.goto_table.get(&(state_id as i32, index as i32)) {
                Some(target) => cells.push(target.to_string()),
                None => cells.push("0xFFFFu".to_string()),
            }
        }
        goto_rows.push(strings(&cells));
    }
    let mut production_lengths: Vec<String> = Vec::new();
    let mut production_lhs: Vec<String> = Vec::new();
    let mut nonterm_ids: BTreeMap<&str, i32> = BTreeMap::new();
    for (index, name) in analysis.nonterms.iter().enumerate() {
        nonterm_ids.insert(name.as_str(), index as i32);
    }
    for production in &analysis.productions {
        production_lengths.push(format!("{}u", production.rhs.len()));
        let lhs = nonterm_ids
            .get(production.lhs.as_str())
            .copied()
            .unwrap_or(0);
        production_lhs.push(format!("{lhs}u"));
    }
    // LR(k) / LALR(k)：第二层 ACTION（按 k 元组展望符建列的归约/接受）。
    // k = 1 时这一层不用（kLookaheadK = 1 会走单层查表），但仍要发出
    // 合法的最小表，免得模板里引用不到符号。
    let column_count = analysis.lookahead_columns.len().max(1);
    let k = std::cmp::max(1, analysis.lookahead_k) as usize;
    let mut terminal_ids: BTreeMap<&str, i32> = BTreeMap::new();
    for (index, name) in analysis.terminals.iter().enumerate() {
        terminal_ids.insert(name.as_str(), index as i32);
    }
    // 展望符列文本只依赖列号，预先算一次，避免按状态重复拼接字符串。
    let mut lookahead_keys: Vec<String> = vec![String::new(); column_count];
    for column in 0..column_count {
        if column < analysis.lookahead_columns.len() {
            lookahead_keys[column] = lookahead_key_of(&analysis.lookahead_columns[column]);
        }
    }
    let mut reduce_rows: Vec<Value> = Vec::new();
    for state_id in 0..state_count {
        let mut cells: Vec<String> = Vec::new();
        for column in 0..column_count {
            if column >= analysis.lookahead_columns.len() {
                cells.push("0".to_string());
                continue;
            }
            let key = &lookahead_keys[column];
            match analysis.action.get(&(state_id as i32, key.clone())) {
                None => cells.push("0".to_string()),
                Some(action) => match action.kind {
                    LrActionKind::Reduce => cells.push((-action.value - 1).to_string()),
                    LrActionKind::Accept => cells.push("INT32_MAX".to_string()),
                    LrActionKind::Shift => cells.push("0".to_string()),
                },
            }
        }
        reduce_rows.push(strings(&cells));
    }
    let base = analysis.terminals.len() as i64;
    let mut codes: Vec<(i64, usize)> = Vec::new();
    let mut key_rows: Vec<Value> = Vec::new();
    for column in 0..column_count {
        let mut cells: Vec<String> = Vec::new();
        let mut code = 0i64;
        let mut scale = 1i64;
        for index in 0..k {
            let mut id = 0i32;
            if column < analysis.lookahead_columns.len()
                && index < analysis.lookahead_columns[column].len()
            {
                let symbol = &analysis.lookahead_columns[column][index];
                id = terminal_ids.get(symbol.as_str()).copied().unwrap_or(0);
            }
            cells.push(format!("{id}u"));
            code += i64::from(id) * scale;
            scale *= base;
        }
        key_rows.push(strings(&cells));
        codes.push((code, column));
    }
    codes.sort();
    let mut code_list: Vec<String> = Vec::new();
    let mut column_list: Vec<String> = Vec::new();
    for (code, column) in &codes {
        code_list.push(code.to_string());
        column_list.push(format!("{column}u"));
    }
    // 排版全在 `cpp17_lr_tables.cpp.tmpl` 里；这里只摆数据
    render(
        "cpp17_lr_tables.cpp",
        vec![
            ("state_count", Value::str(state_count.to_string())),
            ("terminal_count", Value::str(term_count.to_string())),
            ("nonterm_count", Value::str(nonterm_count.to_string())),
            ("column_count", Value::str(column_count.to_string())),
            ("lookahead_k", Value::str(k.to_string())),
            ("action_rows", Value::Array(action_rows)),
            ("goto_rows", Value::Array(goto_rows)),
            ("reduce_rows", Value::Array(reduce_rows)),
            ("key_rows", Value::Array(key_rows)),
            ("code_list", strings(&code_list)),
            ("column_list", strings(&column_list)),
            ("production_lengths", strings(&production_lengths)),
            ("production_lhs", strings(&production_lhs)),
        ],
    )
}

/// LL(0) / LL(1) / LL(k) 的预测分析表与 FOLLOW 位图。
fn generator_ll_tables_cpp17(analysis: &AnalysisResult) -> String {
    // 列轴与 C 后端一致：k = 1 是 Token（密表）、k = 0 只有一列、
    // k >= 2 是「用到的 k 元组」并另发编码表
    let k = analysis.lookahead_k;
    let mut column_keys: Vec<String> = Vec::new();
    if k == 0 {
        column_keys.push(String::new());
    } else if k == 1 {
        column_keys = analysis.terminals.clone();
    } else {
        for column in &analysis.lookahead_columns {
            column_keys.push(lookahead_key_of(column));
        }
    }
    let mut table_rows: Vec<Value> = Vec::new();
    let column_count = if column_keys.is_empty() {
        1
    } else {
        column_keys.len()
    };
    let mut nonterm_ids: BTreeMap<&str, usize> = BTreeMap::new();
    for (row, name) in analysis.nonterms.iter().enumerate() {
        nonterm_ids.insert(name.as_str(), row);
    }
    let mut column_ids: BTreeMap<&str, usize> = BTreeMap::new();
    for (column, key) in column_keys.iter().enumerate() {
        column_ids.insert(key.as_str(), column);
    }
    let mut table_by_key: BTreeMap<(usize, usize), i32> = BTreeMap::new();
    for ((nonterm, column_key), value) in &analysis.table {
        let row = nonterm_ids.get(nonterm.as_str()).copied();
        let column = column_ids.get(column_key.as_str()).copied();
        let (Some(row), Some(column)) = (row, column) else {
            continue;
        };
        table_by_key.insert((row, column), *value);
    }
    for row in 0..analysis.nonterms.len() {
        let mut cells: Vec<String> = Vec::new();
        for column in 0..column_keys.len() {
            match table_by_key.get(&(row, column)) {
                Some(value) => cells.push(value.to_string()),
                None => cells.push("-1".to_string()),
            }
        }
        table_rows.push(strings(&cells));
    }
    let mut left_empty: Vec<String> = Vec::new();
    for production in &analysis.productions {
        left_empty.push(if production.transform == "left_empty" {
            "1u".to_string()
        } else {
            "0u".to_string()
        });
    }
    let mut terminal_ids: BTreeMap<&str, i64> = BTreeMap::new();
    for (index, name) in analysis.terminals.iter().enumerate() {
        terminal_ids.insert(name.as_str(), index as i64);
    }
    let base = analysis.terminals.len() as i64;
    let mut codes: Vec<(i64, usize)> = Vec::new();
    if k >= 2 {
        for (column, symbols) in analysis.lookahead_columns.iter().enumerate() {
            let mut code = 0i64;
            let mut scale = 1i64;
            for symbol in symbols {
                code += terminal_ids
                    .get(symbol.as_str())
                    .copied()
                    .unwrap_or(0)
                    * scale;
                scale *= base;
            }
            codes.push((code, column));
        }
    }
    codes.sort();
    let mut code_list: Vec<String> = Vec::new();
    let mut column_list: Vec<String> = Vec::new();
    for (code, column) in &codes {
        code_list.push(code.to_string());
        column_list.push(format!("{column}u"));
    }
    // k <= 1 时这两张表用不到（列号直接由 Token 号 / 常数 0 给出），但
    // 模板里的 llTableColumn 会引用它们，所以留一个占位元素保证可编译
    if code_list.is_empty() {
        code_list.push("0".to_string());
        column_list.push("0u".to_string());
    }
    let mut follow_rows: Vec<Value> = Vec::new();
    if k != 0 {
        // 先把 FOLLOW 集合摊成按终结符下标的位图，单元格只做 O(1) 查表。
        let mut follow_masks: Vec<Vec<bool>> =
            vec![vec![false; analysis.terminals.len()]; analysis.nonterms.len()];
        for (row, nonterm) in analysis.nonterms.iter().enumerate() {
            if let Some(follow) = analysis.follow.get(nonterm) {
                for token in follow {
                    if let Some(index) = analysis
                        .terminals
                        .iter()
                        .position(|name| name == token)
                    {
                        follow_masks[row][index] = true;
                    }
                }
            }
        }
        for mask in &follow_masks {
            let cells: Vec<String> = mask
                .iter()
                .map(|hit| if *hit { "true" } else { "false" }.to_string())
                .collect();
            follow_rows.push(strings(&cells));
        }
    }
    // 表本身的排版（行 / 单元 / 分隔符、LL(0) 与其它情形两条分支）都在模板里
    render(
        "cpp17_ll_tables.cpp",
        vec![
            (
                "nonterm_count",
                Value::str(analysis.nonterms.len().to_string()),
            ),
            (
                "terminal_count",
                Value::str(analysis.terminals.len().to_string()),
            ),
            ("column_count", Value::str(column_count.to_string())),
            ("lookahead_count", Value::str(code_list.len().to_string())),
            ("ll0", Value::bool(k == 0)),
            ("table_rows", Value::Array(table_rows)),
            ("follow_rows", Value::Array(follow_rows)),
            ("code_list", strings(&code_list)),
            ("column_list", strings(&column_list)),
            ("left_empty", strings(&left_empty)),
        ],
    )
}

/// GLR 的冲突候选动作表与起始符号。
fn generator_glr_tables_cpp17(analysis: &AnalysisResult) -> String {
    let state_count = analysis.state_count();
    let term_count = analysis.terminals.len();
    let cell_count = if state_count == 0 || term_count == 0 {
        1
    } else {
        state_count * term_count
    };
    let mut term_index: BTreeMap<&str, usize> = BTreeMap::new();
    for (index, name) in analysis.terminals.iter().enumerate() {
        term_index.insert(name.as_str(), index);
    }
    let mut starts: Vec<i32> = vec![0; cell_count];
    let mut counts: Vec<i32> = vec![0; cell_count];
    let mut data: Vec<String> = Vec::new();
    for ((state, token), actions) in &analysis.glr_alternatives {
        let column = term_index.get(token.as_str()).copied();
        let (Some(column), true) = (column, state_count != 0) else {
            continue;
        };
        let cell = *state as usize * term_count + column;
        if cell >= cell_count {
            continue;
        }
        let mut extras: Vec<String> = Vec::new();
        for action in actions.iter().skip(1) {
            match action.kind {
                LrActionKind::Shift => extras.push((action.value + 1).to_string()),
                LrActionKind::Reduce => extras.push((-action.value - 1).to_string()),
                LrActionKind::Accept => extras.push("2147483647".to_string()),
            }
        }
        if extras.is_empty() {
            continue;
        }
        starts[cell] = data.len() as i32;
        counts[cell] = extras.len() as i32;
        for value in extras {
            data.push(value);
        }
    }
    let start_rows = || -> String {
        let mut text = String::new();
        for state_id in 0..state_count {
            if state_id != 0 {
                text.push_str(",\n");
            }
            text.push_str("    { ");
            for index in 0..term_count {
                if index != 0 {
                    text.push_str(", ");
                }
                let cell = state_id * term_count + index;
                if counts[cell] > 0 {
                    text.push_str(&starts[cell].to_string());
                } else {
                    text.push_str("0xFFFF");
                }
            }
            text.push_str(" }");
        }
        text
    };
    let count_rows = || -> String {
        let mut text = String::new();
        for state_id in 0..state_count {
            if state_id != 0 {
                text.push_str(",\n");
            }
            text.push_str("    { ");
            for index in 0..term_count {
                if index != 0 {
                    text.push_str(", ");
                }
                let cell = state_id * term_count + index;
                text.push_str(&format!("{}u", counts[cell]));
            }
            text.push_str(" }");
        }
        text
    };
    let data_text = if data.is_empty() {
        "0".to_string()
    } else {
        data.join(", ")
    };
    // 接受状态由增广产生式 S' -> S . 触发；进入该状态的边符号是用户起始符号 S。
    let mut start_symbol = analysis.grammar.start.clone();
    if let Some(rules) = analysis.grammar.rules.get(&analysis.grammar.start) {
        if let Some(first) = rules.first() {
            if let Some(symbol) = first.rhs.first() {
                start_symbol = symbol.clone();
            }
        }
    }
    let mut start_id = 0usize;
    for (index, name) in analysis.nonterms.iter().enumerate() {
        if *name == start_symbol {
            start_id = index;
            break;
        }
    }
    let rows_state = if state_count == 0 { 1 } else { state_count };
    let rows_term = if term_count == 0 { 1 } else { term_count };
    let (rows, count_text) = if state_count == 0 || term_count == 0 {
        ("    { 0 }".to_string(), "    { 0 }".to_string())
    } else {
        (start_rows(), count_rows())
    };
    render(
        "cpp17_glr_tables.cpp",
        vec![
            ("start_symbol", Value::int((term_count + start_id) as i64)),
            ("rows_state", Value::int(rows_state as i64)),
            ("rows_term", Value::int(rows_term as i64)),
            ("rows", Value::str(rows)),
            ("count_rows", Value::str(count_text)),
            ("data", Value::str(data_text)),
        ],
    )
}

/// 递归下降的表：非终结符 -> 产生式区间 + 语义槽位个数。
fn generator_dd_tables_cpp17(analysis: &AnalysisResult) -> String {
    let total = analysis.productions.len();
    let mut nonterm_ids: BTreeMap<&str, usize> = BTreeMap::new();
    for (index, name) in analysis.nonterms.iter().enumerate() {
        nonterm_ids.insert(name.as_str(), index);
    }
    let mut firsts: Vec<usize> = vec![total; analysis.nonterms.len()];
    let mut counts: Vec<usize> = vec![0; analysis.nonterms.len()];
    let mut max_rhs_list: Vec<usize> = vec![0; analysis.nonterms.len()];
    for (index, production) in analysis.productions.iter().enumerate() {
        let Some(row) = nonterm_ids.get(production.lhs.as_str()).copied() else {
            continue;
        };
        if firsts[row] == total {
            firsts[row] = index;
        }
        counts[row] += 1;
        max_rhs_list[row] = max_rhs_list[row].max(production.rhs.len());
    }
    let mut prod_starts: Vec<String> = Vec::new();
    let mut prod_counts: Vec<String> = Vec::new();
    let mut prod_slots: Vec<String> = Vec::new();
    for row in 0..analysis.nonterms.len() {
        prod_starts.push(if firsts[row] == total {
            "0".to_string()
        } else {
            firsts[row].to_string()
        });
        prod_counts.push(counts[row].to_string());
        // 语义槽位：第 0 个留空，所以是「最长的右部 + 1」
        prod_slots.push((max_rhs_list[row] + 1).to_string());
    }
    // 排版（`Nu` 与分隔符）在 `cpp17_dd_tables.cpp.tmpl` 里
    render(
        "cpp17_dd_tables.cpp",
        vec![
            ("prod_starts", strings(&prod_starts)),
            ("prod_counts", strings(&prod_counts)),
            ("prod_slots", strings(&prod_slots)),
        ],
    )
}

/// 语法树元数据：产生式右部符号表（LL(1) 建树用）。
fn generator_tree_tables_cpp17(analysis: &AnalysisResult) -> String {
    let mut terminal_ids: BTreeMap<&str, usize> = BTreeMap::new();
    for (index, name) in analysis.terminals.iter().enumerate() {
        terminal_ids.insert(name.as_str(), index);
    }
    let mut nonterm_ids: BTreeMap<&str, usize> = BTreeMap::new();
    for (index, name) in analysis.nonterms.iter().enumerate() {
        nonterm_ids.insert(name.as_str(), index);
    }
    let term_count = analysis.terminals.len();
    let mut prod_starts: Vec<String> = Vec::new();
    let mut prod_lengths: Vec<String> = Vec::new();
    let mut prod_symbols: Vec<String> = Vec::new();
    for production in &analysis.productions {
        prod_starts.push(prod_symbols.len().to_string());
        prod_lengths.push(production.rhs.len().to_string());
        for symbol in &production.rhs {
            match terminal_ids.get(symbol.as_str()) {
                Some(index) => prod_symbols.push(index.to_string()),
                None => {
                    let index = nonterm_ids.get(symbol.as_str()).copied().unwrap_or(0);
                    prod_symbols.push((term_count + index).to_string());
                }
            }
        }
    }
    if prod_symbols.is_empty() {
        prod_symbols.push("0".to_string());
    }
    // 三张表一行一项；排版（`Nu` 与分隔符）在 `cpp17_tree_tables.cpp.tmpl` 里
    render(
        "cpp17_tree_tables.cpp",
        vec![
            ("prod_starts", strings(&prod_starts)),
            ("prod_lengths", strings(&prod_lengths)),
            ("prod_symbols", strings(&prod_symbols)),
        ],
    )
}

/// Earley / CYK 用的图表文法表。
fn generator_chart_tables_cpp17(analysis: &AnalysisResult) -> String {
    let chart = build_chart_grammar(analysis);
    let encode_ints = |values: &[i32]| -> Value {
        let mut items: Vec<i64> = values.iter().map(|value| i64::from(*value)).collect();
        if items.is_empty() {
            items.push(0);
        }
        Value::Array(items.into_iter().map(Value::int).collect())
    };
    let mut unary_lhs: Vec<i32> = Vec::new();
    let mut unary_token: Vec<i32> = Vec::new();
    let mut binary_lhs: Vec<i32> = Vec::new();
    let mut binary_left: Vec<i32> = Vec::new();
    let mut binary_right: Vec<i32> = Vec::new();
    for rule in &chart.terminal_rules {
        unary_lhs.push(rule.lhs);
        unary_token.push(rule.token);
    }
    for rule in &chart.binary_rules {
        binary_lhs.push(rule.lhs);
        binary_left.push(rule.left);
        binary_right.push(rule.right);
    }
    render(
        "cpp17_chart_tables.cpp",
        vec![
            ("start", Value::int(i64::from(chart.start_nonterm))),
            ("terminal_count", Value::int(i64::from(chart.terminal_count))),
            ("nonterm_count", Value::int(i64::from(chart.nonterm_count))),
            ("production_count", Value::int(chart.lhs.len() as i64)),
            ("unary_count", Value::int(unary_lhs.len() as i64)),
            ("binary_count", Value::int(binary_lhs.len() as i64)),
            ("accepts_empty", Value::bool(chart.accepts_empty)),
            ("lhs", encode_ints(&chart.lhs)),
            ("rhs_start", encode_ints(&chart.rhs_start)),
            ("rhs_length", encode_ints(&chart.rhs_length)),
            ("rhs_symbols", encode_ints(&chart.rhs_symbols)),
            ("unary_lhs", encode_ints(&unary_lhs)),
            ("unary_token", encode_ints(&unary_token)),
            ("binary_lhs", encode_ints(&binary_lhs)),
            ("binary_left", encode_ints(&binary_left)),
            ("binary_right", encode_ints(&binary_right)),
        ],
    )
}

/// 生成产生式展开分支（仅 LL(1)）。
fn generator_expand_cases_cpp17(
    analysis: &AnalysisResult,
    terminals: &[String],
    nonterm_ids: &BTreeMap<String, i32>,
) -> String {
    let terminal_set: BTreeSet<&str> = terminals.iter().map(String::as_str).collect();
    let mut cases: Vec<Value> = Vec::new();
    for production in &analysis.productions {
        let rhs = &production.rhs;
        let transform = production.transform.as_str();
        let mut items: Vec<Value> = Vec::new();
        fn push(items: &mut Vec<Value>, kind: &str, symbol: String, terminal: bool, slot: i32) {
            items.push(obj(vec![
                ("note", Value::bool(false)),
                ("terminal", Value::bool(terminal)),
                ("kind", Value::str(kind)),
                ("symbol", Value::str(symbol)),
                ("slot", Value::str(slot.to_string())),
            ]));
        }
        let tail_id = |symbol: Option<&String>| -> i32 {
            match symbol {
                Some(symbol) => nonterm_ids.get(symbol.as_str()).copied().unwrap_or(0),
                None => 0,
            }
        };
        let mut symbols: Vec<String> = Vec::new();
        let mut start_slot = 1i32;
        if transform == "left_base" {
            let base_length = production.base_rhs_length.max(0) as usize;
            push(&mut items, "ItemKind::LeftLoop", tail_id(rhs.last()).to_string(), false, 0);
            push(
                &mut items,
                "ItemKind::ActionKeep",
                production.id.to_string(),
                false,
                0,
            );
            symbols.extend(rhs.iter().take(base_length).cloned());
        } else if transform == "left_continue" {
            symbols.extend(rhs.iter().take(rhs.len().saturating_sub(1)).cloned());
            push(&mut items, "ItemKind::LeftLoop", tail_id(rhs.last()).to_string(), false, 0);
            push(
                &mut items,
                "ItemKind::ActionKeep",
                production.id.to_string(),
                false,
                0,
            );
            start_slot = 2;
        } else if transform == "left_empty" {
            items.push(obj(vec![
                ("note", Value::bool(true)),
                ("terminal", Value::bool(false)),
                ("kind", Value::str("")),
                ("symbol", Value::str("")),
                ("slot", Value::str("")),
            ]));
        } else {
            symbols = rhs.clone();
            push(&mut items, "ItemKind::Action", production.id.to_string(), false, 0);
        }
        for index in (0..symbols.len()).rev() {
            let symbol = &symbols[index];
            let slot = start_slot + index as i32;
            if terminal_set.contains(symbol.as_str()) {
                push(&mut items, "ItemKind::Terminal", symbol.clone(), true, slot);
            } else {
                push(
                    &mut items,
                    "ItemKind::Nonterm",
                    tail_id(Some(symbol)).to_string(),
                    false,
                    slot,
                );
            }
        }
        cases.push(obj(vec![
            ("id", Value::str(production.id.to_string())),
            ("items", Value::Array(items)),
        ]));
    }
    render("cpp17_expand_cases.cpp", vec![("cases", Value::Array(cases))])
}

/// 生成 %sync 的同步 Token 判定分支（没写 %sync 时返回空串）。
fn generator_sync_cases_cpp17(terminals: &[String], sync_tokens: Option<&[String]>) -> String {
    let Some(sync_tokens) = sync_tokens else {
        return String::new();
    };
    // 只挑真的声明成终结符的那些（`cpp17_sync_cases.cpp.tmpl` 管排版）
    let tokens: Vec<String> = sync_tokens
        .iter()
        .filter(|token| terminals.iter().any(|name| name == *token))
        .cloned()
        .collect();
    // 每个分支都要 return true：只写 case 标签会直接落到 default 的
    // return false，%sync 就永远不生效（C 目标的生成器有这一句）
    render("cpp17_sync_cases.cpp", vec![("tokens", strings(&tokens))])
}

/// 把文本按换行切开（**保留**末尾的空段：缩进时才能与原来逐字节一致）。
fn split_lines(text: &str) -> Vec<String> {
    text.split('\n').map(str::to_string).collect()
}

/// 生成 %destructor 的按符号分派函数（C++17 产物）。
fn generator_destructor_dispatch_cpp17(
    analysis: &AnalysisResult,
    symbol_member: Option<&BTreeMap<String, String>>,
    destructors: Option<&BTreeMap<String, String>>,
) -> String {
    // 分组算表在这儿；产物长什么样由 `cpp17_destructor_dispatch.cpp.tmpl` 说了算
    // （注释行、`case Nu:` 列表、片段正文的缩进都在模板里）。
    let groups = destructor_symbol_groups(analysis, symbol_member, destructors);
    let mut bound: Vec<Value> = Vec::new();
    for (member, slots) in &groups {
        if slots.is_empty() {
            continue;
        }
        let body = destructors.and_then(|table| table.get(member));
        let Some(body) = body else {
            return String::new();
        };
        let translated = match translate_destructor_body(
            body,
            member,
            &format!("pValue->{member}"),
        ) {
            Ok(text) => text,
            Err(_) => return String::new(),
        };
        let mut symbols: Vec<String> = Vec::new();
        let mut case_labels: Vec<String> = Vec::new();
        for (name, label) in slots {
            symbols.push(name.clone());
            case_labels.push(format!("{label}u"));
        }
        // 空片段在产物里一行都不出（原实现是 if (!indented.empty())）
        let body_lines: Vec<String> = if translated.is_empty() {
            Vec::new()
        } else {
            split_lines(&translated)
        };
        bound.push(obj(vec![
            ("member", Value::str(member)),
            ("symbols", strings(&symbols)),
            ("case_labels", strings(&case_labels)),
            ("body_lines", strings(&body_lines)),
        ]));
    }
    if bound.is_empty() {
        return String::new();
    }
    render(
        "cpp17_destructor_dispatch.cpp",
        vec![("groups", Value::Array(bound))],
    )
}

/* ---------------- 词法块 ---------------- */

/// 词法器各段的替换表。
#[derive(Default)]
struct LexerBlocks {
    /// 内建双引号字符串
    string_block: String,
    /// 固定字面量 + 正则最长匹配
    match_block: String,
    /// 数字
    number_block: String,
    /// 标识符
    identifier_block: String,
}

/// 词法器的固定字面量命中判断 / 跳字符判断（C++17）。
fn cpp17_lexer_skip_helpers(space_chars: Option<&str>, has_blank_rule: bool) -> String {
    // 生成哪些辅助函数、函数体长什么样都在模板里
    // （`cpp17_lexer_skip_helpers.cpp.tmpl` 的 `{% if %}` 自己决定）；
    // 这里只把「有没有 %space」「有没有以空白开头的字面量」摆成值。
    let has_skip_char = space_chars.is_some() || has_blank_rule;
    let mut skip_char_body = String::new();
    if has_skip_char {
        skip_char_body = render(
            "cpp17_lexer_skip_char.cpp",
            vec![
                ("has_space_chars", Value::bool(space_chars.is_some())),
                (
                    "space_chars",
                    Value::str(match space_chars {
                        Some(chars) => var_c_string(chars),
                        None => String::new(),
                    }),
                ),
            ],
        );
    }
    render(
        "cpp17_lexer_skip_helpers.cpp",
        vec![
            ("has_skip_char", Value::bool(has_skip_char)),
            ("has_blank_rule", Value::bool(has_blank_rule)),
            ("skip_char_body", Value::str(skip_char_body)),
        ],
    )
}

/// 取 Token 前的跳空白循环（C++17）。
fn cpp17_lexer_skip_loop(space_chars: Option<&str>, has_blank_rule: bool) -> String {
    // 缺省那支（既没写 %space、也没有以空白开头的字面量）是纯静态片段，原样取出；
    // 另一支里「命中空白字面量就停手」那几句由模板的 `{% if has_blank_rule %}` 决定。
    if space_chars.is_none() && !has_blank_rule {
        return load_template("cpp17_lexer_skip_loop_plain.cpp")
            .as_str()
            .to_string();
    }
    render(
        "cpp17_lexer_skip_loop.cpp",
        vec![("has_blank_rule", Value::bool(has_blank_rule))],
    )
}

/// 组装词法器各段（含 %union 的语义值写入）。
fn build_lexer_blocks(request: &ProjectRequest<'_>, dfa: Option<&CppLexDfaData>) -> LexerBlocks {
    let empty_defs: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let token_defs = request.token_defs.unwrap_or(&empty_defs);
    let empty_lex = LexSpec::default();
    let lex_spec = request.lex_spec.unwrap_or(&empty_lex);
    let symbol_member = request.symbol_value_member;
    let unioned = union_mode(request);
    let overridden = |name: &str| token_defs.contains_key(name) || lex_spec.regex.contains_key(name);
    let mut blocks = LexerBlocks::default();

    // 内建字符串：用户自己声明了 STRING 的词法规则时不生成
    if !overridden("STRING") {
        blocks.string_block = render(
            "cpp17_lexer_string.cpp",
            vec![(
                "union_member",
                Value::str(if unioned {
                    member_or_empty(symbol_member, "STRING")
                } else {
                    String::new()
                }),
            )],
        );
    }

    // 固定字面量与 %token regex 一起做最长匹配；%union 时命中的词素要写进
    // 对应成员的语义值，那份 switch 在 `cpp17_lexer_match.cpp.tmpl` 里
    let mut regex_loop = String::new();
    let mut regex_members: Vec<Value> = Vec::new();
    if !lex_spec.regex.is_empty() {
        regex_loop = match dfa {
            Some(data) => data.regex_loop.clone(),
            None => load_template("cpp17_lexer_regex_loop.cpp")
                .as_str()
                .to_string(),
        };
        if unioned {
            for name in lex_spec.regex.keys() {
                let member = member_or_empty(symbol_member, name);
                if member.is_empty() {
                    continue;
                }
                regex_members.push(obj(vec![
                    ("token", Value::str(name)),
                    ("member", Value::str(member)),
                ]));
            }
        }
    }
    let commit_loop = match dfa {
        Some(data) => data.commit_loop.clone(),
        None => load_template("cpp17_lexer_commit_loop.cpp")
            .as_str()
            .to_string(),
    };
    blocks.match_block = render(
        "cpp17_lexer_match.cpp",
        vec![
            ("lex_regex_loop", Value::str(regex_loop.clone())),
            ("lex_commit_loop", Value::str(commit_loop)),
            ("has_regex_loop", Value::bool(!regex_loop.is_empty())),
            ("has_regex_members", Value::bool(!regex_members.is_empty())),
            ("regex_members", Value::Array(regex_members)),
        ],
    );

    // 数字：用户自己声明了 NUMBER 的词法规则时不生成。
    // 「%union 绑了成员 / 写了 %union 但没绑 / 不是 %union」三种写法在模板里。
    if !overridden("NUMBER") {
        let number_member = if unioned {
            member_or_empty(symbol_member, "NUMBER")
        } else {
            String::new()
        };
        blocks.number_block = render(
            "cpp17_lexer_number.cpp",
            vec![
                ("union_number", Value::bool(unioned)),
                ("number_member", Value::str(number_member)),
            ],
        );
    }

    // 标识符：%identifier 的 DFA 优先；用户自己声明了 VARIABLE 时两条都跳过
    let variable_member = if unioned {
        member_or_empty(symbol_member, "VARIABLE")
    } else {
        String::new()
    };
    if lex_spec.identifier.is_some() {
        blocks.identifier_block = render(
            if dfa.is_some() {
                "cpp17_lexer_identifier_dfa_scan.cpp"
            } else {
                "cpp17_lexer_identifier_dfa.cpp"
            },
            vec![("union_member", Value::str(variable_member))],
        );
    } else if !overridden("VARIABLE") {
        blocks.identifier_block = render(
            "cpp17_lexer_identifier.cpp",
            vec![("union_member", Value::str(variable_member))],
        );
    }
    blocks
}

/// 词法表段（Token 名表 + 固定字面量规则 + 正则表）。
fn build_lex_tables(
    request: &ProjectRequest<'_>,
    terminals: &[String],
    out: &mut String,
    dfa: Option<&CppLexDfaData>,
) -> Result<()> {
    let empty_defs: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let token_defs = request.token_defs.unwrap_or(&empty_defs);
    let empty_lex = LexSpec::default();
    let lex_spec = request.lex_spec.unwrap_or(&empty_lex);
    out.push_str(&generator_token_names_cpp17(
        terminals,
        &lex_spec.token_aliases,
    ));
    out.push_str(&render(
        "cpp17_lex_rule_decl.cpp",
        vec![(
            "lex_rules",
            Value::str(generator_lex_rules_cpp17(
                token_defs,
                &lex_spec.token_lex_order,
            )),
        )],
    ));
    out.push_str(&generator_keyword_cpp17(token_defs));
    if let Some(data) = dfa {
        out.push_str(&data.body);
        return Ok(());
    }
    generator_lex_regex_cpp17(
        &lex_spec.regex,
        lex_spec.identifier.as_ref(),
        &lex_spec.commits,
        &lex_spec.token_lex_order,
        out,
        request.cpp_lexer == "vm",
    )
}

/// 把三段表填进 cpp17_tables.cpp 模板。
fn wrap_tables(
    lex_tables: &str,
    analysis_tables: &str,
    tree_tables: &str,
    mode_tables: &str,
) -> String {
    render(
        "cpp17_tables.cpp",
        vec![
            ("lex_tables", Value::str(lex_tables)),
            ("analysis_tables", Value::str(analysis_tables)),
            ("tree_tables", Value::str(tree_tables)),
            // 「某个模式专属的表」：GLR 是冲突候选、DD 是递归下降的产生式区间，
            // 两者不会同时出现
            ("mode_tables", Value::str(mode_tables)),
        ],
    )
}

/// 组装 parser.cpp 里未命名命名空间的表段。
fn build_tables(
    request: &ProjectRequest<'_>,
    mode: &str,
    analysis: &AnalysisResult,
    dfa: Option<&CppLexDfaData>,
) -> Result<String> {
    let mut lex_tables = String::new();
    build_lex_tables(request, &analysis.terminals, &mut lex_tables, dfa)?;
    let mut analysis_tables = "/* ---------- 分析表 ---------- */\n".to_string();
    if is_lr_mode(mode) {
        analysis_tables.push_str(&generator_lr_tables_cpp17(analysis));
    } else {
        analysis_tables.push_str(&generator_ll_tables_cpp17(analysis));
    }
    // 语法树表：只有 LL(1) 按右部符号表建树
    let mut tree_tables = String::new();
    if !is_lr_mode(mode) {
        tree_tables = "/* ---------- 语法树表 ---------- */\n".to_string();
        tree_tables.push_str(&generator_tree_tables_cpp17(analysis));
    }
    let mut mode_tables = String::new();
    if is_glr_mode(mode) {
        mode_tables = "/* ---------- GLR 冲突候选 ---------- */\n".to_string();
        mode_tables.push_str(&generator_glr_tables_cpp17(analysis));
        if mode == "earley" || mode == "cyk" {
            mode_tables.push_str(&generator_chart_tables_cpp17(analysis));
        }
    } else if is_dd_mode(mode) {
        mode_tables = "/* ---------- 递归下降表 ---------- */\n".to_string();
        mode_tables.push_str(&generator_dd_tables_cpp17(analysis));
    }
    Ok(wrap_tables(
        &lex_tables,
        &analysis_tables,
        &tree_tables,
        &mode_tables,
    ))
}

/* ---------------- 公开接口 ---------------- */

/// 命名空间名（空串按 `Parser` 处理）。
pub fn namespace_name(request: &ProjectRequest<'_>) -> String {
    if request.cpp_namespace.is_empty() {
        // 没写 %namespace 时产物的默认命名空间：与文档 / 兼容层一致（Parser_Xxx、
        // ParserValue_T 这些名字都在这个命名空间里）。不要改成项目名。
        return "Parser".to_string();
    }
    request.cpp_namespace.clone()
}

/// 产物文件名前缀（`%namespace` / `--namespace` 的名字 + `_`）。
pub fn file_prefix(request: &ProjectRequest<'_>) -> String {
    if request.cpp_namespace.is_empty() {
        // 默认**不加**文件名前缀：产物就是 parser.hpp / parser.cpp / main.cpp /
        // parser_user.h，生成的 Makefile / CMakeLists 与 RESULT.md 也都按这套
        // 名字写。只有显式写了 %namespace 才加 `<namespace>_` 前缀。
        return String::new();
    }
    format!("{}_", request.cpp_namespace)
}

/// parser.hpp 的产物文件名（含前缀）。
pub fn hpp_name(request: &ProjectRequest<'_>) -> String {
    format!("{}parser.hpp", file_prefix(request))
}

/// parser.cpp 的产物文件名（含前缀）。
pub fn parser_source_name(request: &ProjectRequest<'_>) -> String {
    format!("{}parser.cpp", file_prefix(request))
}

/// main.cpp 的产物文件名（含前缀）。
pub fn main_source_name(request: &ProjectRequest<'_>) -> String {
    format!("{}main.cpp", file_prefix(request))
}

/// 词法模式产物头文件名（`lexer.hpp`，带 %namespace 前缀）。
pub fn lexer_hpp_name(request: &ProjectRequest<'_>) -> String {
    format!("{}lexer.hpp", file_prefix(request))
}

/// 词法模式产物源文件名（`lexer.cpp`，带 %namespace 前缀）。
pub fn lexer_source_name(request: &ProjectRequest<'_>) -> String {
    format!("{}lexer.cpp", file_prefix(request))
}

/// parser_user.h 的产物文件名（含前缀）。
pub fn user_header_name(request: &ProjectRequest<'_>) -> String {
    format!("{}parser_user.h", file_prefix(request))
}

/// 生成 parser_user.h 的正文（只有用户代码）。
pub fn user_header(
    request: &ProjectRequest<'_>,
    user_code_with_lines: &str,
) -> Option<String> {
    if !has_visible_text(user_code_with_lines) {
        return None;
    }
    let mut text = render(
        "cpp17_user_header.cpp",
        vec![("user_code", Value::str(user_code_with_lines))],
    );
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    let _ = request;
    Some(text)
}

/// 语义值类型 + Token 枚举的声明段（解析产物与词法产物共用）。
fn value_decls(
    request: &ProjectRequest<'_>,
    union_body_with_lines: &str,
) -> (String, String) {
    let unioned = union_mode(request);
    if unioned {
        // %union 正文的 #line 指向 .gram（收尾时由 resolveLineDirectives 落地）
        let union_body = if union_body_with_lines.is_empty() {
            request.union_body.unwrap_or("").to_string()
        } else {
            union_body_with_lines.to_string()
        };
        let value_type_decl = render(
            "cpp17_value_type_decl.hpp",
            vec![
                ("union_mode", Value::bool(true)),
                ("snake_case", Value::bool(request.snake_case)),
                ("union_body", Value::str(union_body)),
                ("value_type", Value::str("")),
            ],
        );
        let token_value_decl = render(
            "cpp17_token_value_decl.hpp",
            vec![("union_mode", Value::bool(true))],
        );
        return (value_type_decl, token_value_decl);
    }
    let token_value_decl = render(
        "cpp17_token_value_decl.hpp",
        vec![("union_mode", Value::bool(false))],
    );
    if let Some(value_type) = request.value_type {
        if has_visible_text(value_type) {
            let value_type_decl = render(
                "cpp17_value_type_decl.hpp",
                vec![
                    ("union_mode", Value::bool(false)),
                    ("union_body", Value::str("")),
                    ("value_type", Value::str(value_type)),
                ],
            );
            return (value_type_decl, token_value_decl);
        }
    }
    if has_visible_text(&request.user_code) {
        // 写了 %code 又没写 %value_type / %union：ParserValue_T 由用户在
        // parser_user.h 里自己给。parser.hpp 在打开命名空间之前包含
        // parser_user.h，所以命名空间里**不能**再补一个默认 typedef。
        return (String::new(), token_value_decl);
    }
    let value_type_decl = render(
        "cpp17_value_type_decl.hpp",
        vec![
            ("union_mode", Value::bool(false)),
            ("union_body", Value::str("")),
            ("value_type", Value::str("int")),
        ],
    );
    (value_type_decl, token_value_decl)
}

/// Token 枚举声明段。
fn token_types(
    value_type_decl: &str,
    terminals: &[String],
) -> String {
    let mut token_names: Vec<String> = terminals
        .iter()
        .map(|terminal| format!("TOKEN_{terminal}"))
        .collect();
    token_names.push("TOKEN_INVALID".to_string());
    render(
        "cpp17_token_types.hpp",
        vec![
            ("value_type_decl", Value::str(value_type_decl)),
            ("tokens", strings(&token_names)),
            (
                "token_name_count",
                Value::str((terminals.len() + 1).to_string()),
            ),
        ],
    )
}

/// 生成 parser.hpp（公开接口）。
pub fn parser_hpp(
    request: &ProjectRequest<'_>,
    mode: &str,
    analysis: &AnalysisResult,
    union_body_with_lines: &str,
) -> Result<String> {
    let name_space = namespace_name(request);
    let terminals = &analysis.terminals;

    // 用户头文件：只有写了 %code ... %endcode 时才生成 / 包含
    let mut user_include = String::new();
    if has_visible_text(&request.user_code) {
        user_include = render(
            "cpp17_user_include.hpp",
            vec![("header_name", Value::str(user_header_name(request)))],
        );
    }

    // 容量常量（%max_stack_depth / %max_errors / %error_recovery_tokens）
    let max_stack_depth = request.max_stack_depth.unwrap_or(0) as usize;
    let max_errors = request.max_errors.unwrap_or(8) as usize;
    let recovery_tokens = request.error_recovery_tokens.unwrap_or(3) as usize;
    let mut max_slots = 4usize;
    for production in &analysis.productions {
        max_slots = max_slots.max(production.rhs.len() + 3);
    }
    let constants = render(
        "cpp17_constants.hpp",
        vec![
            ("lex", Value::bool(false)),
            ("value_slots", Value::str(max_slots.to_string())),
            ("max_stack_depth", Value::str(max_stack_depth.to_string())),
            ("max_errors", Value::str(max_errors.to_string())),
            ("recovery_tokens", Value::str(recovery_tokens.to_string())),
        ],
    );

    // 语义值类型 + Token 类型枚举：三套写法都在模板里，这里只决定用哪一套
    let (value_type_decl, token_value_decl) = value_decls(request, union_body_with_lines);
    let token_types_text = token_types(&value_type_decl, terminals);

    // 语法树接口：写了 %tree 才有 Engine::parseTree 的声明
    let engine_tree_api = if request.tree {
        load_template("cpp17_engine_tree_api.hpp").as_str().to_string()
    } else {
        String::new()
    };

    // 数据摆成「名字 -> 值」交给 cpp17_parser.hpp.tmpl 排版；`tree_api` /
    // `compat_api` 是整份片段模板，模板里各占一整行，所以照样按值传进去。
    let lr_incremental_mode = is_lr_mode(mode) && !is_glr_mode(mode);
    let incremental_mode = lr_incremental_mode
        || is_dd_mode(mode)
        || (!is_lr_mode(mode) && !is_lex_mode(mode));
    let engine_parse_api = render(
        "cpp17_engine_parse_api.hpp",
        vec![("incremental", Value::bool(incremental_mode))],
    );
    let engine_glr_resolver = if is_glr_mode(mode) {
        render(
            "cpp17_glr_resolver.hpp",
            vec![("value_type", Value::str("ParserValue_T"))],
        )
    } else {
        String::new()
    };
    let engine_glr_api = if is_glr_mode(mode) {
        render(
            "cpp17_glr_api.hpp",
            vec![("value_type", Value::str("ParserValue_T"))],
        )
    } else {
        String::new()
    };

    let mut text = render(
        "cpp17_parser.hpp",
        vec![
            (
                "regex_limits",
                Value::str(load_template("regex_limits.h").as_str()),
            ),
            (
                "regex_bounded",
                Value::bool(regex_budget_supported_cpp17(request)),
            ),
            ("mode_name", Value::str(mode_label_text(mode))),
            ("ns", Value::str(&name_space)),
            ("guard", Value::str(guard_name_of(&hpp_name(request)))),
            ("user_include", Value::str(user_include)),
            ("constants", Value::str(constants)),
            ("token_types", Value::str(token_types_text)),
            ("token_value_decl", Value::str(token_value_decl)),
            (
                "tree_api",
                Value::str(load_template("cpp17_tree_api.hpp").as_str()),
            ),
            ("engine_parse_api", Value::str(engine_parse_api)),
            ("engine_tree_api", Value::str(engine_tree_api)),
            ("engine_glr_resolver", Value::str(engine_glr_resolver)),
            ("engine_glr_api", Value::str(engine_glr_api)),
            (
                "compat_api",
                Value::str(load_template("cpp17_compat.hpp").as_str()),
            ),
            ("dd", Value::bool(is_dd_mode(mode))),
            ("incremental", Value::bool(incremental_mode)),
            ("lr_incremental", Value::bool(lr_incremental_mode)),
            ("glr", Value::bool(is_glr_mode(mode))),
            ("lex", Value::bool(false)),
        ],
    );
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    Ok(text)
}

/// 生成 parser.cpp（运行时实现）。
pub fn parser_cpp(
    request: &ProjectRequest<'_>,
    mode: &str,
    analysis: &AnalysisResult,
) -> Result<String> {
    let name_space = namespace_name(request);
    let terminals = &analysis.terminals;
    let nonterms = &analysis.nonterms;
    let lr = is_lr_mode(mode);
    let unioned = union_mode(request);
    // %destructor：统一符号号 → %union 成员 → 清理片段的分派函数（LR / LL
    // 共用；没写 %destructor、或没有符号绑到那些成员时是空串）
    let destructor_dispatch = generator_destructor_dispatch_cpp17(
        analysis,
        request.symbol_value_member,
        request.destructors,
    );
    let has_destructors = !destructor_dispatch.is_empty();

    // 可选 DFA 词法器：%cpp_lexer dfa / --cpp-lexer dfa 时把 %token regex /
    // %identifier / %commit 的等价子集在生成期编译成 DFA 表，其余回退标准库。
    let dfa_data = if request.cpp_lexer == "dfa" {
        build_cpp_lex_dfa(request)?
    } else {
        CppLexDfaData::default()
    };
    let dfa = if dfa_data.enabled {
        Some(&dfa_data)
    } else {
        None
    };

    let tables = build_tables(request, mode, analysis, dfa)?;

    // 未命名命名空间里的辅助函数：名字表逐行交给 `cpp17_helpers.cpp.tmpl`
    let mut tree_nonterm_names: Vec<String> = Vec::new();
    for nonterm in nonterms {
        tree_nonterm_names.push(var_c_string(nonterm));
    }
    let sync_cases = generator_sync_cases_cpp17(terminals, request.sync_tokens);
    let has_sync = !sync_cases.is_empty();
    let has_error_token = request.uses_error;
    let mut error_token_id = "0".to_string();
    if has_error_token {
        if let Some(index) = terminals.iter().position(|name| name == "error") {
            error_token_id = index.to_string();
        }
    }
    let mut nonterm_ids: BTreeMap<String, i32> = BTreeMap::new();
    for (index, name) in nonterms.iter().enumerate() {
        nonterm_ids.insert(name.clone(), index as i32);
    }
    let start_found = nonterm_ids.get(&analysis.grammar.start).copied();
    // 期望集合表：LR 按状态、LL 按非终结符（与 C 目标同一套 expectedTokensByRow）
    let expected_rows = expected_tokens_by_row(analysis);
    let expected_table_text = {
        let mut expected_ids: BTreeMap<&str, i32> = BTreeMap::new();
        for (index, name) in analysis.terminals.iter().enumerate() {
            expected_ids.insert(name.as_str(), index as i32);
        }
        let mut expected_start: Vec<String> = Vec::new();
        let mut expected_data: Vec<String> = Vec::new();
        let mut offset = 0usize;
        for row in &expected_rows {
            expected_start.push(format!("{offset}u"));
            for token in row {
                let id = expected_ids.get(token.as_str()).copied().unwrap_or(0);
                expected_data.push(format!("{id}u"));
                offset += 1;
            }
        }
        // 表尾那一项是总长度；数据表为空时补一个 0u（与从前一致）
        expected_start.push(format!("{offset}u"));
        if expected_data.is_empty() {
            expected_data.push("0u".to_string());
        }
        render(
            "cpp17_expected_tables.cpp",
            vec![
                (
                    "expected_row_count",
                    Value::str((expected_rows.len() + 1).to_string()),
                ),
                ("expected_start", strings(&expected_start)),
                ("expected_data", strings(&expected_data)),
            ],
        )
    };
    // helpers 是解析产物与词法产物共用的模板：这里把解析产物才算得出来的
    // 值摆齐，词法产物在 lexer_cpp 里另摆一套（那边没有 error / %sync）。
    let helpers = render(
        "cpp17_helpers.cpp",
        vec![
            ("has_error_token", Value::bool(has_error_token)),
            ("error_token_id", Value::str(error_token_id)),
            ("has_sync_tokens", Value::bool(has_sync)),
            ("sync_cases", Value::str(sync_cases)),
            ("terminal_count", Value::str(terminals.len().to_string())),
            ("nonterm_count", Value::str(nonterms.len().to_string())),
            (
                "start_id",
                Value::str(start_found.unwrap_or(0).to_string()),
            ),
            (
                "lr_state_count",
                Value::str(if lr {
                    analysis.state_count().to_string()
                } else {
                    "0".to_string()
                }),
            ),
            (
                "lookahead_k",
                // LL(0) 就是 k = 0（不看 lookahead），不能夹到 1
                Value::str(std::cmp::max(0, request.lookahead_k).to_string()),
            ),
            (
                "lookahead_column_count",
                // LR(k) 的归约列与 LL(k) 的分析表列都用这个数；k <= 1 时是 0
                Value::str(analysis.lookahead_columns.len().to_string()),
            ),
            ("has_tree_nonterms", Value::bool(!tree_nonterm_names.is_empty())),
            ("tree_nonterm_indent", Value::bool(true)),
            ("tree_nonterm_names", strings(&tree_nonterm_names)),
            (
                "token_value_fallback",
                Value::str(if unioned {
                    "token.value"
                } else {
                    "ParserValue_T{}"
                }),
            ),
            ("max_expected", Value::str("8")),
            (
                "expected_row_count",
                Value::str(expected_rows.len().to_string()),
            ),
            (
                "expected_fallback",
                Value::str(var_c_string(expected_fallback_text(&analysis.mode))),
            ),
            ("expected_tables", Value::str(expected_table_text)),
        ],
    );

    // 词法器
    let blocks = build_lexer_blocks(request, dfa);
    let blank_rule = lexer_has_blank_rule(request.token_defs);
    let mut skip_helpers_text = String::new();
    if let Some(data) = dfa {
        skip_helpers_text.push_str(&data.skip_helpers);
    }
    skip_helpers_text.push_str(&cpp17_lexer_skip_helpers(request.space_chars, blank_rule));
    let (post_tokens, post_lex) = match request.lex_spec {
        Some(lex_spec) => (lex_spec.post_tokens.clone(), lex_spec.post_lex.clone()),
        None => (String::new(), String::new()),
    };
    let lexer = render(
        "cpp17_lexer.cpp",
        vec![
            ("post_tokens", Value::str(post_tokens.clone())),
            ("post_lex", Value::str(post_lex)),
            ("lex_skip_helpers", Value::str(skip_helpers_text)),
            (
                "lex_skip_loop",
                Value::str(cpp17_lexer_skip_loop(request.space_chars, blank_rule)),
            ),
            ("lex_string_block", Value::str(blocks.string_block)),
            ("lex_match_block", Value::str(blocks.match_block)),
            ("lex_number_block", Value::str(blocks.number_block)),
            ("lex_identifier_block", Value::str(blocks.identifier_block)),
        ],
    );

    // 分析驱动（诊断文本里的模式名用短名，与 C 目标的 __LR_NAME__ 对齐）
    let lr_name = mode_name_text(mode);
    let mut lr_stack = String::new();
    let mut lr_loop = String::new();
    let mut ll_driver = String::new();
    let mut dd_driver = String::new();
    if lr {
        let action_cases_text = action_cases(
            analysis,
            &analysis.mode,
            request.symbol_value_member,
            true,
        )?;
        // GLR 也要这一份：它提供 LrStack 与 applyActionCode（动作分派），
        // 只是不用里面的 LR 主循环
        lr_stack = render(
            "cpp17_lr_stack.cpp",
            vec![
                ("lr_action_cases", Value::str(action_cases_text)),
                ("has_destructors", Value::bool(has_destructors)),
            ],
        );
        // GLR 有自己的图结构栈驱动（runLoop 在 cpp17_glr.cpp 里），别和 LR 主循环撞名
        if !is_glr_mode(mode) {
            // 失败退出（任何 return）都由这个守卫清栈；接受时置 keep 保住结果
            lr_loop = render(
                "cpp17_lr_loop.cpp",
                vec![
                    ("lr_name", Value::str(lr_name)),
                    ("has_destructors", Value::bool(has_destructors)),
                    ("lr_incremental", Value::bool(true)),
                ],
            );
        }
    } else if is_dd_mode(mode) {
        // DD 的语义动作：`$n` 读 `values[n]`（与 LL 的帧同一个 1 起约定），
        // 但 yyerrok / yyclearin 在递归下降里没有落点，翻译模式传 "dd"
        let dd_actions = action_cases(analysis, "dd", request.symbol_value_member, true)?;
        dd_driver = render(
            "cpp17_dd.cpp",
            vec![("dd_action_cases", Value::str(dd_actions))],
        );
    } else {
        let ll_actions = action_cases(analysis, "ll1", request.symbol_value_member, true)?;
        // %destructor：语义帧按槽位记符号（只记真的写过值的槽位），丢弃时查表
        ll_driver = render(
            "cpp17_ll.cpp",
            vec![
                (
                    "ll_expand_cases",
                    Value::str(generator_expand_cases_cpp17(analysis, terminals, &nonterm_ids)),
                ),
                ("ll_action_cases", Value::str(ll_actions)),
                ("has_destructors", Value::bool(has_destructors)),
            ],
        );
    }

    // 公开 API：Tree / Error / Engine 的定义。
    let lr_incremental_mode = is_lr_mode(mode) && !is_glr_mode(mode);
    let incremental_mode = lr_incremental_mode
        || is_dd_mode(mode)
        || (!is_lr_mode(mode) && !is_lex_mode(mode));
    let has_post_tokens = request
        .lex_spec
        .map(|lex_spec| !lex_spec.post_tokens.is_empty())
        .unwrap_or(false);
    let engine_parse_impl = render(
        "cpp17_engine_parse_impl.cpp",
        vec![
            ("incremental", Value::bool(incremental_mode)),
            ("post_tokens", Value::bool(has_post_tokens)),
        ],
    );
    let glr_impl = if is_glr_mode(mode) {
        render(
            "cpp17_glr_impl.cpp",
            vec![
                ("value_type", Value::str("ParserValue_T")),
                ("post_tokens", Value::bool(has_post_tokens)),
            ],
        )
    } else {
        String::new()
    };
    let public_text = render(
        "cpp17_public.cpp",
        vec![
            ("engine_parse_impl", Value::str(engine_parse_impl)),
            ("glr_impl", Value::str(glr_impl)),
            ("parse_tree", Value::bool(request.tree)),
            ("tree_class", Value::bool(true)),
        ],
    );

    let core = render(
        "cpp17_core.cpp",
        vec![
            ("post_tokens", Value::str(post_tokens.clone())),
            (
                "core_syntax_error",
                Value::str(load_template("cpp17_core_syntax_error.cpp").as_str()),
            ),
            (
                "core_parse_entry",
                Value::str(load_template("cpp17_core_parse_entry.cpp").as_str()),
            ),
            ("glr", Value::bool(is_glr_mode(mode))),
            ("value_type", Value::str("ParserValue_T")),
        ],
    );
    let glr_driver = if is_glr_mode(mode) {
        let chart = mode == "earley" || mode == "cyk";
        let chart_driver = if chart {
            render(
                "cpp17_chart.cpp",
                vec![("earley", Value::bool(mode == "earley"))],
            )
        } else {
            String::new()
        };
        render(
            "cpp17_glr.cpp",
            vec![
                ("lr_name", Value::str(mode_name_text(mode))),
                ("mode_name", Value::str(mode_label_text(mode))),
                ("chart", Value::bool(chart)),
                ("chart_driver", Value::str(chart_driver)),
            ],
        )
    } else {
        String::new()
    };
    let mut text = render(
        "cpp17_parser.cpp",
        vec![
            ("mode_name", Value::str(mode_label_text(mode))),
            ("hpp_name", Value::str(hpp_name(request))),
            ("ns", Value::str(&name_space)),
            ("tables", Value::str(tables)),
            ("helpers", Value::str(helpers)),
            (
                "tree_helpers",
                Value::str(load_template("cpp17_tree.cpp").as_str()),
            ),
            ("core", Value::str(core)),
            ("lexer", Value::str(lexer)),
            ("lr_stack", Value::str(lr_stack)),
            ("lr_loop", Value::str(lr_loop)),
            ("glr_driver", Value::str(glr_driver)),
            ("ll_driver", Value::str(ll_driver)),
            ("dd_driver", Value::str(dd_driver)),
            ("destructor_dispatch", Value::str(destructor_dispatch)),
            ("public_api", Value::str(public_text)),
            ("lex", Value::bool(false)),
        ],
    );
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    Ok(text)
}

/// 演示 main 里的 `%commit` 打印片段：行号 + 类型 + 原文。
fn cpp17_demo_commit_print(request: &ProjectRequest<'_>) -> String {
    let empty_lex = LexSpec::default();
    let lex_spec = request.lex_spec.unwrap_or(&empty_lex);
    if lex_spec.commits.is_empty() {
        return String::new();
    }
    // 纯静态片段：一个字都不改地取出来
    load_template("cpp17_demo_commit_print.cpp").as_str().to_string()
}

/// 生成 main.cpp。
pub fn main_cpp(request: &ProjectRequest<'_>, mode: &str, main_body: &str) -> String {
    let name_space = namespace_name(request);
    let demo = if has_visible_text(main_body) {
        // %main：正文前面补一行 using namespace，生成器自己的名字直接可用
        render(
            "cpp17_user_main.cpp",
            vec![
                ("ns", Value::str(&name_space)),
                ("main_body", Value::str(main_body)),
            ],
        )
    } else if is_glr_mode(mode) {
        // GLR：读一行 → 跑 GLR → 打印全部结果（歧义路径数 + 每个结果 / 语法树）；
        // 打印那两段是独立模板（%tree 与否二选一）。
        // 这两份片段模板带 `{# ... #}` 说明块，必须过一遍引擎才会把注释吃掉
        let print = render(
            if request.tree {
                "cpp17_glr_demo_result_tree.cpp"
            } else {
                "cpp17_glr_demo_result_value.cpp"
            },
            vec![],
        );
        render(
            "cpp17_glr_demo_main.cpp",
            vec![
                ("ns", Value::str(&name_space)),
                (
                    "glr_run",
                    Value::str(if request.tree {
                        "engine.runGlrTree(input)"
                    } else {
                        "engine.runGlr(input)"
                    }),
                ),
                ("glr_print", Value::str(print)),
                (
                    "demo_commits",
                    Value::str(cpp17_demo_commit_print(request)),
                ),
            ],
        )
    } else {
        // %tree 的演示段在模板里（没有 %tree 时整段不出现）
        let demo_tree = if request.tree {
            load_template("cpp17_demo_tree.cpp").as_str().to_string()
        } else {
            String::new()
        };
        render(
            "cpp17_demo_main.cpp",
            vec![
                ("ns", Value::str(&name_space)),
                (
                    "demo_commits",
                    Value::str(cpp17_demo_commit_print(request)),
                ),
                ("demo_tree", Value::str(demo_tree)),
            ],
        )
    };
    render(
        "cpp17_main.cpp",
        vec![
            ("mode_name", Value::str(mode_label_text(mode))),
            ("hpp_name", Value::str(hpp_name(request))),
            ("ns", Value::str(&name_space)),
            ("demo_main", Value::str(demo)),
        ],
    )
}

/// 生成词法模式（`%mode lex`）的 lexer.hpp。
pub fn lexer_hpp(
    request: &ProjectRequest<'_>,
    terminals: &[String],
    union_body_with_lines: &str,
) -> Result<String> {
    let name_space = namespace_name(request);
    let mut user_include = String::new();
    if has_visible_text(&request.user_code) {
        user_include = render(
            "cpp17_user_include.hpp",
            vec![("header_name", Value::str(user_header_name(request)))],
        );
    }
    // 容量常量：词法模式只用得上 kMaxErrors，其余保留同一套名字（值给缺省）
    let constants = render(
        "cpp17_constants.hpp",
        vec![
            ("lex", Value::bool(true)),
            ("value_slots", Value::str("4")),
            (
                "max_stack_depth",
                Value::str((request.max_stack_depth.unwrap_or(0) as usize).to_string()),
            ),
            (
                "max_errors",
                Value::str((request.max_errors.unwrap_or(8) as usize).to_string()),
            ),
            (
                "recovery_tokens",
                Value::str((request.error_recovery_tokens.unwrap_or(3) as usize).to_string()),
            ),
        ],
    );
    // 语义值类型 + Token 枚举（与解析产物同一套写法；三套写法都在模板里）
    let (value_type_decl, token_value_decl) = value_decls(request, union_body_with_lines);
    let token_types_text = token_types(&value_type_decl, terminals);

    // 词法产物：没有语法树 / 兼容层，Engine 入口换成 tokenize
    let mut text = render(
        "cpp17_parser.hpp",
        vec![
            (
                "regex_limits",
                Value::str(load_template("regex_limits.h").as_str()),
            ),
            (
                "regex_bounded",
                Value::bool(regex_budget_supported_cpp17(request)),
            ),
            ("mode_name", Value::str("LEX(词法模式)")),
            ("ns", Value::str(&name_space)),
            ("guard", Value::str("LEXER_HPP")),
            ("user_include", Value::str(user_include)),
            ("constants", Value::str(constants)),
            ("token_types", Value::str(token_types_text)),
            ("token_value_decl", Value::str(token_value_decl)),
            ("tree_api", Value::str("")),
            (
                "engine_parse_api",
                Value::str(load_template("cpp17_engine_lex_api.hpp").as_str()),
            ),
            ("engine_tree_api", Value::str("")),
            ("compat_api", Value::str("")),
            ("lex", Value::bool(true)),
        ],
    );
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    Ok(text)
}

/// 生成词法模式（`%mode lex`）的 lexer.cpp：只有词法器与 tokenize。
pub fn lexer_cpp(
    request: &ProjectRequest<'_>,
    terminals: &[String],
    union_body_with_lines: &str,
) -> Result<String> {
    // %union 正文只在 lexer.hpp 里落地（ParserValue_T 的定义在头文件里）
    let _ = union_body_with_lines;
    let name_space = namespace_name(request);
    let unioned = union_mode(request);
    // 可选 DFA 词法器（与解析产物同一套开关）
    let dfa_data = if request.cpp_lexer == "dfa" {
        build_cpp_lex_dfa(request)?
    } else {
        CppLexDfaData::default()
    };
    let dfa = if dfa_data.enabled {
        Some(&dfa_data)
    } else {
        None
    };
    // 词法表（词法模式没有分析表 / 语法树表）
    let mut lex_tables = String::new();
    build_lex_tables(request, terminals, &mut lex_tables, dfa)?;
    let tables = wrap_tables(&lex_tables, "", "", "");
    // helpers：与解析产物同一份模板，词法模式下没有 error / %sync /
    // 期望表（几个计数值都给 0 或 1）
    let helpers = render(
        "cpp17_helpers.cpp",
        vec![
            ("has_error_token", Value::bool(false)),
            ("error_token_id", Value::str("0")),
            ("has_sync_tokens", Value::bool(false)),
            ("sync_cases", Value::str("")),
            ("terminal_count", Value::str(terminals.len().to_string())),
            ("nonterm_count", Value::str("0")),
            ("start_id", Value::str("0")),
            ("lr_state_count", Value::str("0")),
            ("lookahead_k", Value::str("1")),
            ("lookahead_column_count", Value::str("0")),
            ("has_tree_nonterms", Value::bool(false)),
            ("tree_nonterm_indent", Value::bool(false)),
            ("tree_nonterm_names", Value::Array(Vec::new())),
            ("expected_tables", Value::str("")),
            (
                "token_value_fallback",
                Value::str(if unioned {
                    "token.value"
                } else {
                    "ParserValue_T{}"
                }),
            ),
            ("max_expected", Value::str("0")),
            ("expected_row_count", Value::str("0")),
            (
                "expected_fallback",
                Value::str(var_c_string(expected_fallback_text("lex"))),
            ),
        ],
    );
    // 词法器 + tokenize 驱动
    let blank_rule = lexer_has_blank_rule(request.token_defs);
    let blocks = build_lexer_blocks(request, dfa);
    let mut skip_helpers_text = String::new();
    if let Some(data) = dfa {
        skip_helpers_text.push_str(&data.skip_helpers);
    }
    skip_helpers_text.push_str(&cpp17_lexer_skip_helpers(request.space_chars, blank_rule));
    let post_lex = match request.lex_spec {
        Some(lex_spec) => lex_spec.post_lex.clone(),
        None => String::new(),
    };
    let mut lexer = render(
        "cpp17_lexer.cpp",
        vec![
            ("post_lex", Value::str(post_lex)),
            ("lex_skip_helpers", Value::str(skip_helpers_text)),
            (
                "lex_skip_loop",
                Value::str(cpp17_lexer_skip_loop(request.space_chars, blank_rule)),
            ),
            ("lex_string_block", Value::str(blocks.string_block)),
            ("lex_match_block", Value::str(blocks.match_block)),
            ("lex_number_block", Value::str(blocks.number_block)),
            ("lex_identifier_block", Value::str(blocks.identifier_block)),
        ],
    );
    // 词法模式入口（stableToken / tokenize）整段在模板里
    lexer.push_str(load_template("cpp17_lexer_tokenize.cpp").as_str());
    // core：去掉「语法错误（期望表）」与解析入口
    let core = render(
        "cpp17_core.cpp",
        vec![
            ("core_syntax_error", Value::str("")),
            ("core_parse_entry", Value::str("")),
        ],
    );
    // 公开 API：词法产物没有语法树——Tree 的定义与 Engine::parseTree 都不出现，
    // Engine 入口换成 tokenize。
    let public_text = render(
        "cpp17_public.cpp",
        vec![
            (
                "engine_parse_impl",
                Value::str(load_template("cpp17_engine_lex_impl.cpp").as_str()),
            ),
            ("parse_tree", Value::bool(false)),
            ("tree_class", Value::bool(false)),
        ],
    );
    let mut text = render(
        "cpp17_parser.cpp",
        vec![
            ("mode_name", Value::str("LEX(词法模式)")),
            ("hpp_name", Value::str(lexer_hpp_name(request))),
            ("ns", Value::str(&name_space)),
            ("tables", Value::str(tables)),
            ("helpers", Value::str(helpers)),
            ("tree_helpers", Value::str("")),
            ("core", Value::str(core)),
            ("lexer", Value::str(lexer)),
            ("lr_stack", Value::str("")),
            ("lr_loop", Value::str("")),
            ("ll_driver", Value::str("")),
            ("destructor_dispatch", Value::str("")),
            ("public_api", Value::str(public_text)),
            ("lex", Value::bool(true)),
        ],
    );
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    Ok(text)
}

/// 生成词法模式（`%mode lex`）的 main.cpp。
pub fn lexer_main_cpp(request: &ProjectRequest<'_>, main_body: &str) -> String {
    let name_space = namespace_name(request);
    let demo = if has_visible_text(main_body) {
        render(
            "cpp17_user_main.cpp",
            vec![
                ("ns", Value::str(&name_space)),
                ("main_body", Value::str(main_body)),
            ],
        )
    } else {
        render(
            "cpp17_lex_demo_main.cpp",
            vec![
                ("ns", Value::str(&name_space)),
                (
                    "demo_commits",
                    Value::str(cpp17_demo_commit_print(request)),
                ),
            ],
        )
    };
    render(
        "cpp17_lex_main.cpp",
        vec![
            ("mode_name", Value::str("LEX(词法模式)")),
            ("hpp_name", Value::str(lexer_hpp_name(request))),
            ("ns", Value::str(&name_space)),
            ("demo_main", Value::str(demo)),
        ],
    )
}

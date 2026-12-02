//! Lepus LL / LR / GLR / DD / Earley / CYK / lex 代码生成后端。
//!
//! 对应 C++ `code_gen_lepus.cpp`：单文件产物 `parser.lep` + 手拼的 `RESULT.md`。
//!
//! 移植说明：C++ 用 `std::regex`（ECMAScript 方言）做「正则有效 + 不能匹配
//! 空串」两道校验；Rust 没有标准库正则，改用生成器自带的共享规范编译器
//! （[`crate::regex_dfa::parse`] + [`crate::regex_vm::nullable`]），语义
//! 对绝大多数文法词法规则一致；个别 ECMA 方言专属构造（如后向引用）在
//! C++ 里放行、这里拒绝，属于已知取舍。

use crate::analysis::{build_chart_grammar, AnalysisResult, LrAction, LrActionKind};
use crate::code_gen::render_template_internal;
use crate::error::{expect_internal, Error, Result};
use crate::grammar_types::{blank_chars, BLANK_WILDCARD_CHAR};
use crate::project::ProjectRequest;
use crate::regex_dfa;
use crate::regex_vm;
use crate::template_engine::Value;
use crate::analysis_mode;
use std::collections::{BTreeMap, BTreeSet};

/// 编码 Lepus 字符串。
fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{0b}' => out.push_str("\\v"),
            '\u{0c}' => out.push_str("\\f"),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

/// 编码整数列表。
fn numbers(values: &[i32]) -> String {
    values
        .iter()
        .map(|value| value.to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

/// 查找符号编号。
fn index_of(names: &[String], name: &str) -> i32 {
    names
        .iter()
        .position(|item| item == name)
        .map(|index| index as i32)
        .unwrap_or(-1)
}

/// 展开动作中的值引用，保留字符串与注释。
///
/// `count` 是右部长度；`$$` → `result`，`$n` → `values[n-1]`。
fn translate_action(source: &str, count: i32) -> Result<String> {
    let mut out = String::new();
    let bytes: Vec<char> = source.chars().collect();
    let mut i = 0usize;
    while i < bytes.len() {
        let ch = bytes[i];
        if ch == '"' || ch == '\'' {
            let delimiter = ch;
            out.push(bytes[i]);
            i += 1;
            while i < bytes.len() {
                let c = bytes[i];
                i += 1;
                out.push(c);
                if c == '\\' && i < bytes.len() {
                    out.push(bytes[i]);
                    i += 1;
                } else if c == delimiter {
                    break;
                }
            }
        } else if ch == '/' && i + 1 < bytes.len() && (bytes[i + 1] == '/' || bytes[i + 1] == '*') {
            let line = bytes[i + 1] == '/';
            // 注释原样复制；找到注释终点（行注释到换行、块注释到 */）。
            let start = i;
            let mut end = bytes.len();
            if line {
                let mut j = i + 2;
                while j < bytes.len() {
                    if bytes[j] == '\n' {
                        end = j + 1;
                        break;
                    }
                    j += 1;
                }
                if j >= bytes.len() {
                    end = bytes.len();
                }
            } else {
                let mut j = i + 2;
                let mut found = false;
                while j + 1 < bytes.len() {
                    if bytes[j] == '*' && bytes[j + 1] == '/' {
                        end = j + 2;
                        found = true;
                        break;
                    }
                    j += 1;
                }
                if !found {
                    end = bytes.len();
                }
            }
            for k in bytes[start..end].iter() {
                out.push(*k);
            }
            i = end;
        } else if ch == '$' {
            i += 1;
            if i < bytes.len() && bytes[i] == '$' {
                out.push_str("result");
                i += 1;
            } else {
                let begin = i;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                if begin == i || i - begin > 8 {
                    return Err(Error::new("Lepus 动作只支持 $$ 与 $n 值引用", 0));
                }
                let digits: String = bytes[begin..i].iter().collect();
                let n: i32 = digits.parse().unwrap_or(i32::MAX);
                if n < 1 || n > count {
                    return Err(Error::new("Lepus 动作的 $n 超出产生式右部范围", 0));
                }
                out.push_str(&format!("values[{}]", n - 1));
            }
        } else {
            out.push(ch);
            i += 1;
        }
    }
    Ok(out)
}

/// 将 LR 动作编码为移进、归约或接受命令。
fn command_of(action: &LrAction) -> i32 {
    if action.kind == LrActionKind::Accept {
        return 2147483647;
    }
    if action.kind == LrActionKind::Shift {
        action.value + 1
    } else {
        -action.value - 1
    }
}

/// 检测可在不消费终结符时回到自身的归约环。
fn has_zero_width_cycle(analysis: &AnalysisResult) -> bool {
    let mut nullable: BTreeSet<&str> = BTreeSet::new();
    let is_nullable =
        |nullable: &BTreeSet<&str>, symbol: &str| nullable.contains(symbol);
    loop {
        let previous = nullable.len();
        for production in &analysis.productions {
            if production.rhs.iter().all(|symbol| is_nullable(&nullable, symbol)) {
                nullable.insert(production.lhs.as_str());
            }
        }
        if nullable.len() == previous {
            break;
        }
    }

    let nonterm_count = analysis.nonterms.len();
    let mut edges: Vec<Vec<i32>> = vec![Vec::new(); nonterm_count];
    let mut indegree = vec![0i32; nonterm_count];
    for production in &analysis.productions {
        let lhs = index_of(&analysis.nonterms, &production.lhs);
        if lhs < 0 {
            continue;
        }
        let rhs = &production.rhs;
        for it in 0..rhs.len() {
            let target = index_of(&analysis.nonterms, &rhs[it]);
            if target >= 0
                && rhs[..it].iter().all(|symbol| is_nullable(&nullable, symbol))
                && rhs[it + 1..].iter().all(|symbol| is_nullable(&nullable, symbol))
            {
                edges[lhs as usize].push(target);
                indegree[target as usize] += 1;
            }
        }
    }
    let mut ready: Vec<i32> = Vec::new();
    for (index, degree) in indegree.iter().enumerate() {
        if *degree == 0 {
            ready.push(index as i32);
        }
    }
    let mut cursor = 0usize;
    while cursor < ready.len() {
        let current = ready[cursor] as usize;
        cursor += 1;
        for next in &edges[current] {
            indegree[*next as usize] -= 1;
            if indegree[*next as usize] == 0 {
                ready.push(*next);
            }
        }
    }
    ready.len() != indegree.len()
}

/// lepus 支持的分析模式。
pub fn supports_lepus_mode(mode: &str) -> bool {
    matches!(
        mode,
        "ll0" | "ll1"
            | "llk"
            | "lr0"
            | "slr"
            | "slrk"
            | "lalr"
            | "lalrk"
            | "lr1"
            | "ielr"
            | "lrk"
            | "glr"
            | "dd"
            | "earley"
            | "cyk"
            | "lex"
    )
}

/// 词法规则收集器：校验 + 拼串（失败先记下，收集完统一报最后一条）。
struct RuleCollector {
    patterns: String,
    types: String,
    orders: String,
    valid: bool,
    error_message: String,
}

impl RuleCollector {
    fn new() -> Self {
        RuleCollector {
            patterns: String::new(),
            types: String::new(),
            orders: String::new(),
            valid: true,
            error_message: String::new(),
        }
    }

    fn fail(&mut self, message: String) {
        self.valid = false;
        self.error_message = message;
    }

    fn add(&mut self, pattern: &str, kind: i32, order: i32) {
        let wrapped = format!("^(?:{})", pattern);
        match regex_dfa::parse(&wrapped) {
            Ok(node) => {
                if regex_vm::nullable(Some(node.as_ref())) {
                    self.fail(format!("Lepus 词法规则不能匹配空串：{}", pattern));
                }
            }
            Err(_) => {
                self.fail(format!("Lepus ECMAScript 正则无效：{}", pattern));
            }
        }
        if !self.patterns.is_empty() {
            self.patterns.push_str(", ");
            self.types.push_str(", ");
            self.orders.push_str(", ");
        }
        self.patterns.push_str(&quote(&wrapped));
        self.types.push_str(&kind.to_string());
        self.orders.push_str(&order.to_string());
    }
}

/// 生成 Lepus 工程：文件名 -> 内容。
pub fn generate_lepus_project(
    request: &ProjectRequest<'_>,
    a: &AnalysisResult,
) -> Result<BTreeMap<String, String>> {
    let mode = request.mode.as_str();
    if !supports_lepus_mode(mode) {
        return Err(Error::new(format!("--lang lepus 的模式无效：{}", mode), 0));
    }
    let lex_mode = mode == "lex";
    let ll_mode = mode == "ll0" || mode == "ll1" || mode == "llk";
    let dd_mode = mode == "dd";
    let chart_mode = mode == "earley" || mode == "cyk";
    let glr_mode = mode == "glr" || chart_mode;
    if glr_mode && has_zero_width_cycle(a) {
        return Err(Error::new(
            "Lepus 多路径结果重建不支持不消耗 Token 的归约环",
            0,
        ));
    }
    if request.union_body.is_some()
        || request.symbol_value_member.is_some()
        || request.destructors.map(|map| !map.is_empty()).unwrap_or(false)
        || request.uses_error
        || request.sync_tokens.map(|tokens| !tokens.is_empty()).unwrap_or(false)
        || request.class_body.map(|body| !body.is_empty()).unwrap_or(false)
        || !request.package_name.is_empty()
        || request.imports.map(|imports| !imports.is_empty()).unwrap_or(false)
        || request.copies.map(|copies| !copies.is_empty()).unwrap_or(false)
    {
        return Err(Error::new(
            "Lepus 后端暂不支持 %union、成员标注、%destructor、error、%sync、%class_body、%package、%import 或 %copy",
            0,
        ));
    }
    let terminals = a.terminals.len() as i32;
    let nonterms = a.nonterms.len() as i32;
    let states = a.state_count() as i32;
    let mut lhs: Vec<i32> = Vec::new();
    let mut starts: Vec<i32> = Vec::new();
    let mut lengths: Vec<i32> = Vec::new();
    let mut rhs: Vec<i32> = Vec::new();
    let mut reductions = String::new();
    for p in 0..a.productions.len() {
        let production = &a.productions[p];
        if !production.transform.is_empty() {
            return Err(Error::new(
                "Lepus LL 暂不支持自动左递归改写，请提供直接满足所选模式的文法",
                0,
            ));
        }
        lhs.push(index_of(&a.nonterms, &production.lhs));
        starts.push(rhs.len() as i32);
        lengths.push(production.rhs.len() as i32);
        for symbol in &production.rhs {
            let token = index_of(&a.terminals, symbol);
            rhs.push(if token >= 0 {
                token
            } else {
                terminals + index_of(&a.nonterms, symbol)
            });
        }
        let body = translate_action(&production.action, lengths.last().copied().unwrap_or(0))?;
        reductions.push_str(&format!(
            "    if (production == {}) {{\n{}\n    }}\n",
            p, body
        ));
    }
    let wide = a.lookahead_k > 1;
    let width: i32 = if mode == "ll0" {
        1
    } else if wide {
        a.lookahead_columns.len() as i32
    } else {
        terminals
    };
    let mut keys: Vec<i32> = Vec::new();
    let mut reductions_by_window: Vec<i32> =
        if wide && !ll_mode { vec![0; (states * width) as usize] } else { Vec::new() };
    let mut ll: Vec<i32> = if ll_mode { vec![-1; (nonterms * width) as usize] } else { Vec::new() };
    let mut actions: Vec<i32> = if !ll_mode && !glr_mode {
        vec![0; (states * terminals) as usize]
    } else {
        Vec::new()
    };
    let mut gotos = vec![-1i32; (states * nonterms) as usize];
    let mut glr_offsets: Vec<i32> = Vec::new();
    let mut glr_commands: Vec<i32> = Vec::new();
    if wide {
        for column in &a.lookahead_columns {
            for i in 0..a.lookahead_k {
                let name = if (i as usize) < column.len() {
                    column[i as usize].as_str()
                } else {
                    "END"
                };
                keys.push(index_of(&a.terminals, name));
            }
        }
    }
    if ll_mode {
        for entry in &a.table {
            let row = index_of(&a.nonterms, &entry.0 .0);
            let col = if mode == "ll0" {
                0
            } else if wide {
                expect_internal(
                    a.lookahead_column_index.get(&entry.0 .1).copied(),
                    "LL(k) 展望符列缺列号（生成器自身问题）",
                )
            } else {
                index_of(&a.terminals, &entry.0 .1)
            };
            let index = (row * width + col) as usize;
            if index < ll.len() {
                ll[index] = *entry.1;
            }
        }
    }
    if glr_mode {
        for state in 0..states {
            for terminal in &a.terminals {
                glr_offsets.push(glr_commands.len() as i32);
                let key = (state, terminal.clone());
                if let Some(alternatives) = a.glr_alternatives.get(&key) {
                    for candidate in alternatives {
                        glr_commands.push(command_of(candidate));
                    }
                } else if let Some(single) = a.action.get(&key) {
                    glr_commands.push(command_of(single));
                }
            }
        }
        glr_offsets.push(glr_commands.len() as i32);
    } else {
        for entry in &a.action {
            let state = entry.0 .0;
            let token = index_of(&a.terminals, &entry.0 .1);
            if token >= 0 && !actions.is_empty() {
                let index = (state * terminals + token) as usize;
                if index < actions.len() {
                    actions[index] = command_of(entry.1);
                }
            } else if wide && !reductions_by_window.is_empty() {
                let column = expect_internal(
                    a.lookahead_column_index.get(&entry.0 .1).copied(),
                    "LR(k) 展望符列缺列号（生成器自身问题）",
                );
                let index = (state * width + column) as usize;
                if index < reductions_by_window.len() {
                    reductions_by_window[index] = command_of(entry.1);
                }
            }
        }
    }
    for entry in &a.goto_table {
        let index = (entry.0 .0 * nonterms + entry.0 .1) as usize;
        if index < gotos.len() {
            gotos[index] = *entry.1;
        }
    }
    let mut collector = RuleCollector::new();
    let empty_lex = Default::default();
    let lex = request.lex_spec.unwrap_or(&empty_lex);
    let order_of = |name: &str| -> i32 {
        lex.token_lex_order
            .get(name)
            .copied()
            .unwrap_or(100000)
    };
    if let Some(token_defs) = request.token_defs {
        for entry in token_defs.iter() {
            for text in entry.1 {
                let mut pattern = String::new();
                for c in text.chars() {
                    if c == BLANK_WILDCARD_CHAR {
                        pattern.push_str("[ \t\r\n\u{0b}\u{0c}]");
                        continue;
                    }
                    if "\\.^$|()[]{}*+?".contains(c) {
                        pattern.push('\\');
                    }
                    pattern.push(c);
                }
                collector.add(&pattern, index_of(&a.terminals, entry.0), order_of(entry.0));
            }
        }
    }
    for entry in lex.regex.iter() {
        collector.add(entry.1, index_of(&a.terminals, entry.0), order_of(entry.0));
    }
    for entry in &lex.commits {
        if !entry.is_skip && entry.kind != "comment" {
            return Err(Error::new("Lepus 后端只支持跳过规则和注释保留", 0));
        }
        collector.add(
            &entry.pattern,
            if entry.is_skip { -2 } else { -3 },
            entry.order,
        );
    }
    let is_placeholder = |name: &str| -> bool {
        request
            .token_defs
            .and_then(|defs| defs.get(name))
            .map(|rule| rule.is_empty())
            .unwrap_or(false)
    };
    let number = index_of(&a.terminals, "NUMBER");
    if number >= 0
        && !lex.regex.contains_key("NUMBER")
        && !is_placeholder("NUMBER")
    {
        collector.add(
            "[0-9]+(?:\\.[0-9]+)?(?:[eE][+-]?[0-9]+)?",
            number,
            100001,
        );
    }
    let variable = index_of(&a.terminals, "VARIABLE");
    if variable >= 0
        && !lex.regex.contains_key("VARIABLE")
        && !is_placeholder("VARIABLE")
    {
        collector.add(
            lex.identifier.as_deref().unwrap_or("[A-Za-z_][A-Za-z0-9_]*"),
            variable,
            100002,
        );
    }
    let string_token = index_of(&a.terminals, "STRING");
    if string_token >= 0
        && !lex.regex.contains_key("STRING")
        && !is_placeholder("STRING")
    {
        collector.add("\"(?:[^\"\\\\]|\\\\.)*\"", string_token, 100003);
    }
    if !collector.valid {
        return Err(Error::new(collector.error_message, 0));
    }
    let names = a
        .terminals
        .iter()
        .map(|name| quote(name))
        .collect::<Vec<_>>()
        .join(", ");
    let nonterm_names = a
        .nonterms
        .iter()
        .map(|name| quote(name))
        .collect::<Vec<_>>()
        .join(", ");
    let mut main = String::new();
    if let Some(blocks) = request.main_blocks {
        for block in blocks {
            main.push_str(block);
            main.push('\n');
        }
    }
    let value_type = request.value_type.unwrap_or("float64");
    let derivation_runtime = if glr_mode || dd_mode {
        render_template_internal(
            "lepus_derivation.lep",
            vec![("value_type".to_string(), Value::str(value_type))],
        )
    } else {
        String::new()
    };
    let dd_runtime = if dd_mode {
        render_template_internal(
            "lepus_dd.lep",
            vec![
                ("terminal_count".to_string(), Value::int(terminals as i64)),
                ("end".to_string(), Value::int(index_of(&a.terminals, "END") as i64)),
                (
                    "start".to_string(),
                    Value::int(index_of(&a.nonterms, &a.grammar.start) as i64),
                ),
                (
                    "max_depth".to_string(),
                    Value::int(request.max_stack_depth.unwrap_or(0) as i64),
                ),
            ],
        )
    } else {
        String::new()
    };
    let mut chart_runtime = String::new();
    if chart_mode {
        let chart = build_chart_grammar(a);
        let mut unary: Vec<i32> = Vec::new();
        let mut binary: Vec<i32> = Vec::new();
        for rule in &chart.terminal_rules {
            unary.push(rule.lhs);
            unary.push(rule.token);
        }
        for rule in &chart.binary_rules {
            binary.push(rule.lhs);
            binary.push(rule.left);
            binary.push(rule.right);
        }
        chart_runtime = render_template_internal(
            "lepus_chart.lep",
            vec![
                ("earley".to_string(), Value::bool(mode == "earley")),
                ("start".to_string(), Value::int(chart.start_nonterm as i64)),
                ("terminal_count".to_string(), Value::int(terminals as i64)),
                ("nonterm_count".to_string(), Value::int(chart.nonterm_count as i64)),
                ("accepts_empty".to_string(), Value::bool(chart.accepts_empty)),
                ("unary".to_string(), Value::str(numbers(&unary))),
                ("binary".to_string(), Value::str(numbers(&binary))),
            ],
        );
    }
    let glr_runtime = if glr_mode {
        render_template_internal(
            "lepus_glr.lep",
            vec![
                ("value_type".to_string(), Value::str(value_type)),
                ("terminal_count".to_string(), Value::int(terminals as i64)),
                ("nonterm_count".to_string(), Value::int(nonterms as i64)),
                ("end".to_string(), Value::int(index_of(&a.terminals, "END") as i64)),
                (
                    "max_depth".to_string(),
                    Value::int(request.max_stack_depth.unwrap_or(0) as i64),
                ),
            ],
        )
    } else {
        String::new()
    };
    let parser_lep = render_template_internal(
        "lepus_parser.lep",
        vec![
            ("glr_runtime".to_string(), Value::str(&glr_runtime)),
            ("dd_runtime".to_string(), Value::str(&dd_runtime)),
            ("derivation_runtime".to_string(), Value::str(&derivation_runtime)),
            ("chart_runtime".to_string(), Value::str(&chart_runtime)),
            ("lex".to_string(), Value::bool(lex_mode)),
            ("ll0".to_string(), Value::bool(mode == "ll0")),
            ("dd".to_string(), Value::bool(dd_mode)),
            ("derivations".to_string(), Value::bool(glr_mode || dd_mode)),
            ("chart".to_string(), Value::bool(chart_mode)),
            ("earley".to_string(), Value::bool(mode == "earley")),
            ("post_lex".to_string(), Value::str(&lex.post_lex)),
            ("post_tokens".to_string(), Value::str(&lex.post_tokens)),
            ("ll".to_string(), Value::bool(ll_mode)),
            ("glr".to_string(), Value::bool(glr_mode)),
            ("tree".to_string(), Value::bool(request.tree)),
            ("wide".to_string(), Value::bool(wide)),
            ("k".to_string(), Value::int(a.lookahead_k as i64)),
            ("width".to_string(), Value::int(width as i64)),
            ("keys".to_string(), Value::str(numbers(&keys))),
            (
                "window_actions".to_string(),
                Value::str(numbers(&reductions_by_window)),
            ),
            ("glr_offsets".to_string(), Value::str(numbers(&glr_offsets))),
            ("glr_commands".to_string(), Value::str(numbers(&glr_commands))),
            ("value_type".to_string(), Value::str(value_type)),
            (
                "numeric".to_string(),
                Value::bool(value_type == "float64"),
            ),
            ("terminal_count".to_string(), Value::int(terminals as i64)),
            ("nonterm_count".to_string(), Value::int(nonterms as i64)),
            (
                "start".to_string(),
                Value::int(index_of(&a.nonterms, &a.grammar.start) as i64),
            ),
            ("end".to_string(), Value::int(index_of(&a.terminals, "END") as i64)),
            ("number".to_string(), Value::int(number as i64)),
            (
                "max_depth".to_string(),
                Value::int(request.max_stack_depth.unwrap_or(0) as i64),
            ),
            ("lhs".to_string(), Value::str(numbers(&lhs))),
            ("starts".to_string(), Value::str(numbers(&starts))),
            ("lengths".to_string(), Value::str(numbers(&lengths))),
            ("rhs".to_string(), Value::str(numbers(&rhs))),
            ("ll_table".to_string(), Value::str(numbers(&ll))),
            ("actions".to_string(), Value::str(numbers(&actions))),
            ("gotos".to_string(), Value::str(numbers(&gotos))),
            ("reductions".to_string(), Value::str(&reductions)),
            ("patterns".to_string(), Value::str(&collector.patterns)),
            ("types".to_string(), Value::str(&collector.types)),
            ("orders".to_string(), Value::str(&collector.orders)),
            ("names".to_string(), Value::str(&names)),
            ("nonterm_names".to_string(), Value::str(&nonterm_names)),
            (
                "space".to_string(),
                Value::str(quote(request.space_chars.unwrap_or(blank_chars()))),
            ),
            ("user_code".to_string(), Value::str(&request.user_code)),
            (
                "epilogue".to_string(),
                Value::str(request.epilogue.unwrap_or("")),
            ),
            ("main".to_string(), Value::str(&main)),
            ("custom_main".to_string(), Value::bool(!main.is_empty())),
        ],
    );
    let mut result_md = format!(
        "# Lepus 解析器\n\n模式：{}。自包含源码：`parser.lep`。\n\n运行：`lepus run parser.lep`，默认入口从标准输入读取一行。\n构建：`lepus build parser.lep --out parser`。\n\nAPI：`Parser::runText(String)` 返回 `ParserResult`（ok / value / tree / message / offset）；`Parser::runTokens(List<ParserToken>)` 接受以 END 结尾的 Token 序列。Token 含 kind / text / offset / value。offset 为字节偏移。\n\n默认语义值 float64；NUMBER 自动转换。自定义 %value_type 时由 runTokens 调用者提供 Token 值。支持 $$ / $n、%code、%main、%epilogue、%tree、%space、%trivia、原生 ECMAScript 正则。无错误恢复或增量 API。\n",
        analysis_mode::mode_label_text(mode)
    );
    if wide {
        result_md += &format!("\n展望符窗口：{} 个 Token。\n", a.lookahead_k);
    }
    if glr_mode {
        result_md += "\nGLR 结果通过 alternatives 返回；truncated 表示有路径超过栈深度限制。\n";
    }
    if lex_mode {
        result_md = "# Lepus 词法器\n\n`Parser::tokenize(String)` 返回 `ParserLexResult`，包含 Token、保留注释及词法错误位置。成功时 Token 序列以 END 结尾。\n".to_string();
    }
    if request.full_report {
        result_md += &format!("\n{}", request.report_text);
    }
    let mut out = BTreeMap::new();
    out.insert("parser.lep".to_string(), parser_lep);
    out.insert("RESULT.md".to_string(), result_md);
    Ok(out)
}

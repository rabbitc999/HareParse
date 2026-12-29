//! 状态机图（Mermaid）生成（对应 C++ `mermaid.cpp`）。
//!
//! 由 `%mermaid` / `--mermaid` 开关控制，与教学模式（`%teach`）无关：教学模式
//! 只决定报告里要不要多印教学提示。图的种类：
//!
//! * 文法 LR 自动机：状态是 LR 项集，边是 GOTO 转移（终结符 = 移进，
//!   非终结符 = GOTO），状态按「冲突 / 接受 / 归约 / 移进」上色；
//! * 词法 DFA：`%token regex` 与 `%identifier` 各一张，状态是 DFA 状态，
//!   边是字符类（`a-z` 这样压缩过的可读区间）。
//!
//! 生成的都是 Mermaid 的 `flowchart LR` 源码，标签里的 `[`、`(`、`"` 等换成
//! Mermaid 自己的 `#nn;` 转义，换行用 `<br/>`。产物文本一律走模板。

use std::collections::{BTreeMap, BTreeSet};

use crate::analysis::{AnalysisResult, LrActionKind, LrItem};
use crate::analysis_mode::{is_lr_mode, mode_label_text};
use crate::code_gen::render_template_internal;
use crate::error::Result;
use crate::grammar_types::LexSpec;
use crate::regex_dfa::{self, CompiledRegex, DfaProgram, RegexCell};
use crate::regex_vm;
use crate::template_engine::Value;
use crate::utils::load_template;

/// 单个状态最多画多少行项，超出只报总数（避免图大到没法看）。
const MAX_ITEM_LINES: usize = 60;

/// 字符类最多逐个列出多少个字符，超出按区段截断。
const MAX_CELL_CHARS: usize = 16;

/// 一张图最多画多少个状态。
///
/// Mermaid 自己也有上限（默认 `maxEdges` = 500、`maxTextSize` = 50000），
/// 而且真画出来浏览器也扛不住：真实文法的 LALR 自动机可能有 340 个状态、
/// 3117 条转移。与其生成一个打不开的页面，不如在图上写清楚它有多大。
const MAX_DIAGRAM_STATES: usize = 150;
/// 一张图最多画多少条边。
const MAX_DIAGRAM_EDGES: usize = 400;
/// 一张图最多多少字节源码。
const MAX_SOURCE_BYTES: usize = 120000;

/// 标识符正则在 DFA 里的内部名字（与代码生成保持一致）。
const IDENTIFIER_TOKEN: &str = "__identifier__";

/// 一张 Mermaid 图：标题 + 说明 + 源码。
#[derive(Clone, Debug, Default)]
pub struct MermaidDiagram {
    /// 图标题（同时用作页面小节标题）
    pub title: String,
    /// 图说明（HTML 片段，可为空）
    pub note: String,
    /// Mermaid 源码（`flowchart LR` 开头）
    pub source: String,
}

/// 文法自动机图里的一个状态节点（`mermaid_grammar.mmd`）。
#[derive(Clone, Debug, Default)]
struct StateNode {
    /// 状态号（十进制文本）
    id: String,
    /// 是不是初态
    is_start: bool,
    /// 是不是接受状态
    is_accept: bool,
    /// 框里列的 LR 项（已转义、已截断）
    items: Vec<String>,
    /// 被截断掉的项数
    hidden_items: i64,
    /// ACTION 摘要（已转义；空串 = 没有）
    actions: String,
    /// classDef 名（shiftState / …）
    klass: String,
}

/// Mermaid 图里的一条边。
#[derive(Clone, Debug, Default)]
struct GraphEdge {
    /// 起点编号（文本）
    from: String,
    /// 终点编号（文本）
    to: String,
    /// 边标签（已转义）
    label: String,
}

/// DFA 图里的一个状态。
#[derive(Clone, Debug, Default)]
struct DfaState {
    /// 状态号（十进制文本）
    id: String,
    /// 双圆（接受状态）
    is_accept: bool,
}

/// DFA 图里的一个 classDef 指派。
#[derive(Clone, Debug, Default)]
struct DfaClass {
    /// 状态号（十进制文本）
    id: String,
    /// startState / acceptState / dfaState
    klass: String,
}

/// ACTION 摘要里的一句话。
#[derive(Clone, Debug, Default)]
struct ActionPart {
    /// 移进 / 归约 / 接受 / 冲突
    word: String,
    /// 这句话里跟的值（没有就是空数组）
    values: Vec<String>,
}

/// 词法页表格里的一行。
#[derive(Clone, Debug, Default)]
struct LexerRow {
    /// Token 名（已转义）
    name: String,
    /// 正则正文（已转义）
    pattern: String,
    /// 状态数
    states: String,
    /// 接受状态清单（已转义）
    accepts: String,
}

/// 字符类表里的一行。
#[derive(Clone, Debug, Default)]
struct CellRow {
    /// 编码
    index: String,
    /// 字符集合（已转义）
    text: String,
}

/// 页面里的一条链接。
#[derive(Clone, Debug, Default)]
struct PageLink {
    /// 链接地址（也当显示文本）
    href: String,
    /// 说明
    desc: String,
}

/// 页面里内嵌的一张图。
#[derive(Clone, Debug, Default)]
struct PageDiagram {
    /// 图标题（已转义）
    title: String,
    /// 图下面的说明（HTML 片段）
    note: String,
    /// Mermaid 源码（原样嵌进 div.mermaid）
    source: String,
    /// 源码的 HTML 转义版（折叠框里用）
    source_escaped: String,
    /// 要不要发 `<h2>`（单图页面且标题相同时不发）
    show_title: bool,
}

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

/// HTML 文本转义（只用于页面本身的文字，不用于 Mermaid 源码）。
fn html_escape(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    for value in text.chars() {
        match value {
            '&' => result.push_str("&amp;"),
            '<' => result.push_str("&lt;"),
            '>' => result.push_str("&gt;"),
            '"' => result.push_str("&quot;"),
            other => result.push(other),
        }
    }
    result
}

/// 判断模式的状态存的是 LALR 风格项集（core -> lookahead）。
fn uses_lalr_states(mode: &str) -> bool {
    matches!(mode, "lalr" | "lr1" | "ielr" | "lrk" | "lalrk")
}

/// 取某状态下的项清单（一项一行）。
fn state_items(analysis: &AnalysisResult, state_id: i32) -> Vec<String> {
    let index = state_id.max(0) as usize;
    let mut items: Vec<String> = Vec::new();
    if uses_lalr_states(&analysis.mode) {
        let Some(state) = analysis.lalr_states.get(index) else {
            return items;
        };
        for (core, lookaheads) in &state.items {
            for token in lookaheads {
                items.push(render_item(analysis, core, token));
            }
        }
    } else {
        let Some(state) = analysis.slr_states.get(index) else {
            return items;
        };
        for item in &state.items {
            items.push(render_item(analysis, item, ""));
        }
    }
    items
}

/// 把单个 LR 项渲染成 `[A -> a . b, x]` 这样的文本。
fn render_item(analysis: &AnalysisResult, item: &LrItem, lookahead: &str) -> String {
    let mut rhs: Vec<String> = analysis
        .grammar
        .rules
        .get(&item.lhs)
        .and_then(|productions| usize::try_from(item.prod).ok().and_then(|p| productions.get(p)))
        .map(|production| production.rhs.clone())
        .unwrap_or_default();
    let position = usize::try_from(item.dot).unwrap_or(0).min(rhs.len());
    rhs.insert(position, ".".to_string());
    let joined = rhs.join(" ");
    if lookahead.is_empty() {
        format!("[{} -> {}]", item.lhs, joined)
    } else {
        format!("[{} -> {}, {}]", item.lhs, joined, lookahead)
    }
}

/// 统计 DFA 画出来之后有多少条边（同一个目标状态合并成一条）。
fn dfa_edge_count(dfa: &DfaProgram) -> usize {
    let mut count = 0usize;
    for state in 0..dfa.state_count {
        if state == dfa.trap {
            continue;
        }
        let mut targets: BTreeSet<i32> = BTreeSet::new();
        if let Some(row) = dfa.transitions.get(&state) {
            for target in row.values() {
                if *target != dfa.trap {
                    targets.insert(*target);
                }
            }
        }
        count += targets.len();
    }
    count
}

/// 把接受状态清单拼成 `s0、s3` 这样的文本。
fn accept_state_text(accept: &BTreeSet<i32>) -> String {
    let mut text = String::new();
    for state in accept {
        if !text.is_empty() {
            text.push('、');
        }
        text.push_str(&format!("s{state}"));
    }
    text
}

/// 图太大时用的占位源码（只写一句说明）。
fn oversize_source(what: &str, states: usize, edges: usize) -> String {
    let detail = format!(
        "{states} 个状态、{edges} 条边，超过绘图上限（{MAX_DIAGRAM_STATES} 状态 / \
         {MAX_DIAGRAM_EDGES} 条边 / {MAX_SOURCE_BYTES} 字节），完整内容看分析报告与 \
         --dump-lr-automaton 的输出。"
    );
    render(
        "mermaid_oversize.mmd",
        vec![
            ("what", Value::str(Mermaid::escape_label(what))),
            ("detail", Value::str(Mermaid::escape_label(&detail))),
        ],
    )
}

/// 超过绘图上限就把图换成一句说明。
fn limit_source(source: String, what: &str, states: usize, edges: usize) -> String {
    if states > MAX_DIAGRAM_STATES || edges > MAX_DIAGRAM_EDGES || source.len() > MAX_SOURCE_BYTES
    {
        return oversize_source(what, states, edges);
    }
    source
}

/// 取某状态的 ACTION 动作摘要（移进 / 归约 / 接受 / 冲突）。
fn state_actions(analysis: &AnalysisResult, state_id: i32) -> String {
    let mut shifts: Vec<String> = Vec::new();
    let mut reduces: Vec<String> = Vec::new();
    for token in &analysis.terminals {
        let Some(action) = analysis.action.get(&(state_id, token.clone())) else {
            continue;
        };
        match action.kind {
            LrActionKind::Shift => shifts.push(token.clone()),
            LrActionKind::Reduce => reduces.push(format!("P{}", action.value)),
            LrActionKind::Accept => {}
        }
    }
    shifts.sort();
    shifts.dedup();
    reduces.dedup();

    let conflicts: Vec<String> = analysis
        .unresolved
        .iter()
        .filter(|conflict| conflict.state == state_id)
        .map(|conflict| conflict.token.clone())
        .collect();
    let accept = analysis
        .action
        .get(&(state_id, "END".to_string()))
        .map(|action| action.kind == LrActionKind::Accept)
        .unwrap_or(false);

    // 一句话 = 一个词 + 一串值；分隔符与空格拼接都在模板里
    let mut parts: Vec<ActionPart> = Vec::new();
    if !shifts.is_empty() {
        parts.push(ActionPart { word: "移进".to_string(), values: shifts });
    }
    if !reduces.is_empty() {
        parts.push(ActionPart { word: "归约".to_string(), values: reduces });
    }
    if accept {
        parts.push(ActionPart {
            word: "接受".to_string(),
            values: vec!["END".to_string()],
        });
    }
    if !conflicts.is_empty() {
        parts.push(ActionPart { word: "冲突".to_string(), values: conflicts });
    }
    let encoded: Vec<Value> = parts
        .iter()
        .map(|part| {
            obj(vec![
                ("word", Value::str(part.word.clone())),
                ("values", strings(&part.values)),
            ])
        })
        .collect();
    render(
        "mermaid_state_actions.txt",
        vec![("parts", Value::Array(encoded))],
    )
}

/// 找初态：含 `S' -> . S` 的那个状态。
fn initial_state(analysis: &AnalysisResult) -> i32 {
    let start = analysis.grammar.start.clone();
    for state_id in 0..analysis.state_count() {
        let id = state_id as i32;
        if uses_lalr_states(&analysis.mode) {
            let Some(state) = analysis.lalr_states.get(state_id) else {
                continue;
            };
            for core in state.items.keys() {
                if core.lhs == start && core.prod == 0 && core.dot == 0 {
                    return id;
                }
            }
        } else {
            let wanted = LrItem { lhs: start.clone(), prod: 0, dot: 0 };
            let Some(state) = analysis.slr_states.get(state_id) else {
                continue;
            };
            if state.items.contains(&wanted) {
                return id;
            }
        }
    }
    0
}

/// 取某状态在状态机图里的配色类别。
fn state_class(analysis: &AnalysisResult, state_id: i32, conflict: bool, accept: bool) -> String {
    if conflict {
        return "conflictState".to_string();
    }
    if accept {
        return "acceptState".to_string();
    }
    let mut shift = false;
    for token in &analysis.terminals {
        let Some(action) = analysis.action.get(&(state_id, token.clone())) else {
            continue;
        };
        match action.kind {
            LrActionKind::Reduce => return "reduceState".to_string(),
            LrActionKind::Shift => shift = true,
            LrActionKind::Accept => {}
        }
    }
    if shift {
        "shiftState".to_string()
    } else {
        "plainState".to_string()
    }
}

/// 生成文法 LR 自动机的 Mermaid 源码。
fn grammar_source(analysis: &AnalysisResult) -> String {
    let start_state = initial_state(analysis);
    let state_count = analysis.state_count();
    let conflict_states: BTreeSet<i32> =
        analysis.unresolved.iter().map(|conflict| conflict.state).collect();
    let mut accept_states: BTreeSet<i32> = BTreeSet::new();
    for (key, action) in &analysis.action {
        if action.kind == LrActionKind::Accept {
            accept_states.insert(key.0);
        }
    }
    let terminal_set: BTreeSet<&String> = analysis.terminals.iter().collect();

    let mut states: Vec<Value> = Vec::with_capacity(state_count);
    for state_id in 0..state_count {
        let id = state_id as i32;
        let items = state_items(analysis, id);
        let drawn = items.len().min(MAX_ITEM_LINES);
        let drawn_items: Vec<String> = items[..drawn]
            .iter()
            .map(|item| Mermaid::escape_label(item))
            .collect();
        let node = StateNode {
            id: id.to_string(),
            is_start: id == start_state,
            is_accept: accept_states.contains(&id),
            items: drawn_items,
            hidden_items: (items.len() - drawn) as i64,
            actions: Mermaid::escape_label(&state_actions(analysis, id)),
            klass: state_class(
                analysis,
                id,
                conflict_states.contains(&id),
                accept_states.contains(&id),
            ),
        };
        states.push(state_node_value(&node));
    }
    let accepts: Vec<String> = accept_states.iter().map(|id| id.to_string()).collect();

    let mut transitions: Vec<Value> = Vec::with_capacity(analysis.transitions.len());
    for ((from, symbol), to) in &analysis.transitions {
        let mut text = symbol.clone();
        if !terminal_set.contains(symbol) {
            text.push_str(" (GOTO)");
        }
        let edge = GraphEdge {
            from: from.to_string(),
            to: to.to_string(),
            label: Mermaid::escape_label(&text),
        };
        transitions.push(graph_edge_value(&edge));
    }
    render(
        "mermaid_grammar.mmd",
        vec![
            ("start_state", Value::str(start_state.to_string())),
            ("states", Value::Array(states)),
            ("accepts", strings(&accepts)),
            ("transitions", Value::Array(transitions)),
        ],
    )
}

/// 状态节点 -> 模板值。
fn state_node_value(node: &StateNode) -> Value {
    obj(vec![
        ("id", Value::str(node.id.clone())),
        ("is_start", Value::bool(node.is_start)),
        ("is_accept", Value::bool(node.is_accept)),
        ("items", strings(&node.items)),
        ("hidden_items", Value::int(node.hidden_items)),
        ("actions", Value::str(node.actions.clone())),
        ("klass", Value::str(node.klass.clone())),
    ])
}

/// 边 -> 模板值。
fn graph_edge_value(edge: &GraphEdge) -> Value {
    obj(vec![
        ("from", Value::str(edge.from.clone())),
        ("to", Value::str(edge.to.clone())),
        ("label", Value::str(edge.label.clone())),
    ])
}

/// 把一个码点渲染成字符类标签里的样子。
///
/// 空格写成「空格」，控制字符写成 `\xNN`，非 ASCII 写成 `\u{…}`。
fn char_text(value: u32) -> String {
    if value == 0x20 {
        return render(
            "mermaid_char_text.txt",
            vec![("is_space", Value::bool(true)), ("text", Value::str(""))],
        );
    }
    let mut text = String::new();
    match value {
        0x09 => text.push('\t'),
        0x0A => text.push('\n'),
        0x0D => text.push('\r'),
        _ => {}
    }
    if text.is_empty() {
        if value < 0x20 || (0x7F..0xA0).contains(&value) {
            text = format!("\\x{value:02X}");
        } else if value < 0x80 {
            text = char::from_u32(value).map(String::from).unwrap_or_default();
        } else {
            text = format!("\\u{{{value}}}");
        }
    }
    render(
        "mermaid_char_text.txt",
        vec![("is_space", Value::bool(false)), ("text", Value::str(text))],
    )
}

/// 把一列码点区间按连续区段压缩成 `a-z 0-9 _` 这样的文本。
///
/// 返回（片段列表，覆盖的码点总数）。
fn encode_ranges(ranges: &[(u32, u32)], limit: usize) -> (Vec<String>, usize) {
    let mut pieces: Vec<String> = Vec::new();
    let mut total = 0usize;
    let mut drawn = 0usize;
    for (first, last) in ranges {
        total += (last.saturating_sub(*first) as usize) + 1;
        if drawn >= limit {
            continue;
        }
        drawn += 1;
        if first == last {
            pieces.push(char_text(*first));
        } else {
            pieces.push(format!("{}-{}", char_text(*first), char_text(*last)));
        }
    }
    (pieces, total)
}

/// 把一个字符类渲染成边标签。
fn cell_text(cell: &RegexCell) -> String {
    let empty = cell.ranges.is_empty();
    let (pieces, total) = if empty {
        (Vec::new(), 0usize)
    } else {
        encode_ranges(&cell.ranges, MAX_CELL_CHARS)
    };
    let truncated = !empty && pieces.len() > MAX_CELL_CHARS;
    render(
        "mermaid_char_class.txt",
        vec![
            ("empty", Value::bool(empty)),
            ("pieces", strings(&pieces)),
            ("truncated", Value::bool(truncated)),
            ("total", Value::int(total as i64)),
        ],
    )
}

/// 生成一条正则 DFA 的 Mermaid 源码。
fn dfa_source(item: &CompiledRegex, cells: &[RegexCell], label: &str) -> String {
    let dfa = &item.dfa;
    let mut states: Vec<Value> = Vec::new();
    for state in 0..dfa.state_count {
        if state == dfa.trap {
            continue;
        }
        let node = DfaState {
            id: state.to_string(),
            is_accept: dfa.accept.contains(&state),
        };
        states.push(obj(vec![
            ("id", Value::str(node.id)),
            ("is_accept", Value::bool(node.is_accept)),
        ]));
    }
    let mut edges: Vec<Value> = Vec::new();
    for state in 0..dfa.state_count {
        if state == dfa.trap {
            continue;
        }
        // 同一个目标状态上的多个字符类合并成一条边，图才看得清
        let mut merged: BTreeMap<i32, String> = BTreeMap::new();
        if let Some(row) = dfa.transitions.get(&state) {
            for (cell, target) in row {
                if *target == dfa.trap {
                    continue;
                }
                let text = match usize::try_from(*cell).ok().and_then(|c| cells.get(c)) {
                    Some(cell_value) => cell_text(cell_value),
                    None => String::new(),
                };
                let merged_label = merged.entry(*target).or_default();
                if !merged_label.is_empty() {
                    merged_label.push(' ');
                }
                merged_label.push_str(&text);
            }
        }
        for (target, label_text) in merged {
            let edge = GraphEdge {
                from: state.to_string(),
                to: target.to_string(),
                label: Mermaid::escape_label(&label_text),
            };
            edges.push(graph_edge_value(&edge));
        }
    }
    let mut classes: Vec<Value> = Vec::new();
    for state in 0..dfa.state_count {
        if state == dfa.trap {
            continue;
        }
        let item_class = DfaClass {
            id: state.to_string(),
            klass: if state == dfa.start {
                "startState".to_string()
            } else if dfa.accept.contains(&state) {
                "acceptState".to_string()
            } else {
                "dfaState".to_string()
            },
        };
        classes.push(obj(vec![
            ("id", Value::str(item_class.id)),
            ("klass", Value::str(item_class.klass)),
        ]));
    }
    render(
        "mermaid_dfa.mmd",
        vec![
            ("label", Value::str(label)),
            ("pattern", Value::str(Mermaid::escape_label(&item.pattern))),
            ("state_count", Value::str(dfa.state_count.to_string())),
            ("trap", Value::str(dfa.trap.to_string())),
            ("start", Value::str(dfa.start.to_string())),
            ("states", Value::Array(states)),
            ("edges", Value::Array(edges)),
            ("classes", Value::Array(classes)),
        ],
    )
}

/// 拼出 DFA 状态图里用到的正则列表（正则 Token + 标识符）。
///
/// 上下文断言和反向引用没有等价的普通 DFA，不能把它们画成空串边。
fn regex_patterns(lex_spec: &LexSpec) -> Vec<(String, String)> {
    let mut patterns: Vec<(String, String)> = lex_spec
        .regex
        .iter()
        .map(|(name, pattern)| (name.clone(), pattern.clone()))
        .collect();
    if let Some(identifier) = &lex_spec.identifier {
        patterns.push((IDENTIFIER_TOKEN.to_string(), identifier.clone()));
    }
    patterns.retain(|(_, pattern)| match regex_dfa::parse(pattern) {
        Ok(node) => !regex_vm::context_required(Some(&node)),
        Err(_) => true,
    });
    patterns
}

/// Mermaid 状态机图生成器（教学模式用）。
pub struct Mermaid;

impl Mermaid {
    /// 转义 Mermaid 标签里的特殊字符（`[` -> `#91;` 等）。
    ///
    /// 这些 `#nn;` 形式由 Mermaid 自己解码，写进 HTML 时不会和 HTML 实体混淆。
    pub fn escape_label(text: &str) -> String {
        let mut result = String::with_capacity(text.len());
        for value in text.chars() {
            match value {
                '#' => result.push_str("#35;"),
                '&' => result.push_str("#amp;"),
                '<' => result.push_str("#lt;"),
                '[' => result.push_str("#91;"),
                ']' => result.push_str("#93;"),
                '(' => result.push_str("#40;"),
                ')' => result.push_str("#41;"),
                '{' => result.push_str("#123;"),
                '}' => result.push_str("#125;"),
                '"' => result.push_str("#quot;"),
                '|' => result.push_str("#124;"),
                other => result.push(other),
            }
        }
        result
    }

    /// 生成文法自动机（LR 状态机）的 Mermaid 图。
    ///
    /// 不是 LR 家族模式（如 LL(1)）时返回空列表。
    pub fn grammar_diagrams(analysis: &AnalysisResult) -> Vec<MermaidDiagram> {
        let mut diagrams: Vec<MermaidDiagram> = Vec::new();
        // 只有 LR 家族手里有 LR 状态机；LL(1) 的预测分析表不是状态机，画不了
        if !is_lr_mode(&analysis.mode) {
            return diagrams;
        }
        let label = mode_label_text(&analysis.mode);
        let state_count = analysis.state_count();
        let edges = analysis.transitions.len();
        let mut diagram = MermaidDiagram {
            title: render(
                "mermaid_grammar_title.txt",
                vec![("mode_label", Value::str(label.clone()))],
            ),
            note: render(
                "mermaid_grammar_note.html",
                vec![
                    ("state_count", Value::int(state_count as i64)),
                    ("edge_count", Value::int(edges as i64)),
                    ("mode_label", Value::str(html_escape(&label))),
                    ("start_state", Value::str(initial_state(analysis).to_string())),
                ],
            ),
            source: String::new(),
        };
        if analysis.grammar.start.starts_with("__") {
            diagram.note.push_str(&render(
                "mermaid_note_virtual_start.html",
                vec![
                    ("start_symbol", Value::str(html_escape(&analysis.grammar.start))),
                    (
                        "start_symbol_tail",
                        Value::str(html_escape(&analysis.grammar.start[2..])),
                    ),
                ],
            ));
        }
        diagram.source = limit_source(grammar_source(analysis), &diagram.title, state_count, edges);
        diagrams.push(diagram);
        diagrams
    }

    /// 生成词法 DFA 的 Mermaid 图（每个 `%token regex` / `%identifier` 一张）。
    ///
    /// 没有正则 Token 时返回空列表；正则编译失败返回 `Err`。
    pub fn lexer_diagrams(lex_spec: &LexSpec) -> Result<Vec<MermaidDiagram>> {
        let mut diagrams: Vec<MermaidDiagram> = Vec::new();
        let patterns = regex_patterns(lex_spec);
        if patterns.is_empty() {
            return Ok(diagrams);
        }
        let compiled = regex_dfa::compile_all(&patterns)?;
        for item in &compiled.compiled {
            let identifier = item.name == IDENTIFIER_TOKEN;
            let label = if identifier { "标识符".to_string() } else { item.name.clone() };
            let mut diagram = MermaidDiagram {
                title: render(
                    "mermaid_dfa_title.txt",
                    vec![("label", Value::str(label.clone()))],
                ),
                note: render(
                    "mermaid_dfa_note.html",
                    vec![
                        ("pattern", Value::str(html_escape(&item.pattern))),
                        ("state_count", Value::str(item.dfa.state_count.to_string())),
                        (
                            "accept_list",
                            Value::str(html_escape(&accept_state_text(&item.dfa.accept))),
                        ),
                        ("trap", Value::str(item.dfa.trap.to_string())),
                    ],
                ),
                source: String::new(),
            };
            diagram.source = limit_source(
                dfa_source(item, &compiled.cells, &label),
                &diagram.title,
                item.dfa.state_count.max(0) as usize,
                dfa_edge_count(&item.dfa),
            );
            diagrams.push(diagram);
        }
        Ok(diagrams)
    }

    /// 生成词法页面的说明（Token 表 + 共享字符类划分表）。
    ///
    /// 正则编译失败返回 `Err`。
    fn lexer_intro(
        lex_spec: &LexSpec,
        token_defs: &BTreeMap<String, Vec<String>>,
    ) -> Result<String> {
        let patterns = regex_patterns(lex_spec);
        let original_count =
            lex_spec.regex.len() + usize::from(lex_spec.identifier.is_some());
        let runtime_note = if patterns.len() < original_count {
            load_template("mermaid_lexer_intro_runtime.html").as_str().to_string()
        } else {
            String::new()
        };
        if patterns.is_empty() {
            if !runtime_note.is_empty() {
                return Ok(runtime_note);
            }
            return Ok(render("mermaid_lexer_intro_empty.html", Vec::new()));
        }
        let compiled = regex_dfa::compile_all(&patterns)?;
        let literal_tokens: Vec<String> =
            token_defs.keys().map(|name| html_escape(name)).collect();
        let mut rows: Vec<Value> = Vec::with_capacity(compiled.compiled.len());
        for item in &compiled.compiled {
            let identifier = item.name == IDENTIFIER_TOKEN;
            let row = LexerRow {
                name: html_escape(if identifier { "标识符" } else { &item.name }),
                pattern: html_escape(&item.pattern),
                states: item.dfa.state_count.to_string(),
                accepts: html_escape(&accept_state_text(&item.dfa.accept)),
            };
            rows.push(obj(vec![
                ("name", Value::str(row.name)),
                ("pattern", Value::str(row.pattern)),
                ("states", Value::str(row.states)),
                ("accepts", Value::str(row.accepts)),
            ]));
        }
        let mut cells: Vec<Value> = Vec::with_capacity(compiled.cells.len());
        for (index, cell) in compiled.cells.iter().enumerate() {
            let row = CellRow {
                index: index.to_string(),
                text: html_escape(&cell_text(cell)),
            };
            cells.push(obj(vec![
                ("index", Value::str(row.index)),
                ("text", Value::str(row.text)),
            ]));
        }
        let mut intro = runtime_note;
        intro.push_str(&render(
            "mermaid_lexer_intro.html",
            vec![
                ("literal_tokens", strings(&literal_tokens)),
                ("rows", Value::Array(rows)),
                ("cells", Value::Array(cells)),
            ],
        ));
        Ok(intro)
    }

    /// 把若干张图拼成一个独立 HTML 页面（自带 CSS，从 CDN 加载 Mermaid）。
    pub fn html_page(
        title: &str,
        intro: &str,
        diagrams: &[MermaidDiagram],
        links: &[(String, String)],
    ) -> String {
        // 单图页面的 <h1> 就是图标题，不再重复一次 <h2>
        let title_is_diagram =
            diagrams.len() == 1 && diagrams.first().map(|d| d.title == title).unwrap_or(false);
        let link_rows: Vec<Value> = links
            .iter()
            .map(|(href, desc)| {
                let row = PageLink {
                    href: html_escape(href),
                    desc: desc.clone(),
                };
                obj(vec![
                    ("href", Value::str(row.href)),
                    ("desc", Value::str(row.desc)),
                ])
            })
            .collect();
        let pages: Vec<Value> = diagrams
            .iter()
            .map(|diagram| {
                let page = PageDiagram {
                    title: html_escape(&diagram.title),
                    note: diagram.note.clone(),
                    source: diagram.source.clone(),
                    source_escaped: html_escape(&diagram.source),
                    show_title: !title_is_diagram,
                };
                obj(vec![
                    ("title", Value::str(page.title)),
                    ("note", Value::str(page.note)),
                    ("source", Value::str(page.source)),
                    ("source_escaped", Value::str(page.source_escaped)),
                    ("show_title", Value::bool(page.show_title)),
                ])
            })
            .collect();
        render(
            "mermaid_page.html",
            vec![
                ("title_escaped", Value::str(html_escape(title))),
                ("intro", Value::str(intro.to_string())),
                (
                    "page_style",
                    Value::str(render("mermaid_page_style.txt", Vec::new())),
                ),
                ("links", Value::Array(link_rows)),
                ("diagrams", Value::Array(pages)),
            ],
        )
    }

    /// 把若干张图拼成 `.mmd` 源码（多张图之间用 `%% ====` 分隔）。
    pub fn join_sources(diagrams: &[MermaidDiagram]) -> String {
        render("mermaid_sources.mmd", vec![("diagrams", sources_value(diagrams))])
    }

    /// 把若干张图按 Markdown 围栏格式打印用文本（`--dump-mermaid` 用）。
    pub fn markdown_fences(diagrams: &[MermaidDiagram]) -> String {
        render("mermaid_fences.md", vec![("diagrams", sources_value(diagrams))])
    }

    /// 生成要写进产物的 `mermaid/` 文件。
    ///
    /// 返回（相对路径，文件内容）列表，顺序固定；开关关闭或无图可画时为空。
    /// 词法正则编译失败返回 `Err`。
    pub fn project_files(
        analysis: &AnalysisResult,
        lex_spec: &LexSpec,
        token_defs: &BTreeMap<String, Vec<String>>,
        enabled: bool,
    ) -> Result<Vec<(String, String)>> {
        let mut files: Vec<(String, String)> = Vec::new();
        if !enabled {
            return Ok(files);
        }
        let grammar = Self::grammar_diagrams(analysis);
        let lexer = Self::lexer_diagrams(lex_spec)?;
        if grammar.is_empty() && lexer.is_empty() {
            return Ok(files);
        }
        if let Some(first) = grammar.first() {
            files.push((
                "mermaid/grammar.html".to_string(),
                Self::html_page(&first.title, "", &grammar, &[]),
            ));
            files.push(("mermaid/grammar.mmd".to_string(), Self::join_sources(&grammar)));
        }
        if !lexer.is_empty() {
            let page_title = render(
                "mermaid_lexer_page_title.txt",
                vec![("count", Value::int(lexer.len() as i64))],
            );
            let intro = Self::lexer_intro(lex_spec, token_defs)?;
            files.push((
                "mermaid/lexer.html".to_string(),
                Self::html_page(&page_title, &intro, &lexer, &[]),
            ));
            files.push(("mermaid/lexer.mmd".to_string(), Self::join_sources(&lexer)));
        }
        let mut links: Vec<(String, String)> = Vec::new();
        if !grammar.is_empty() {
            links.push((
                "grammar.html".to_string(),
                format!("文法 {} 自动机（LR 状态机）", mode_label_text(&analysis.mode)),
            ));
        }
        if !lexer.is_empty() {
            links.push(("lexer.html".to_string(), "词法 DFA（每个正则 Token 一张）".to_string()));
        }
        links.push((
            "grammar.mmd".to_string(),
            "文法图的 Mermaid 源码（可复制到 Markdown 等）".to_string(),
        ));
        if !lexer.is_empty() {
            links.push(("lexer.mmd".to_string(), "词法图的 Mermaid 源码".to_string()));
        }
        let mut all = grammar;
        all.extend(lexer);
        let intro = render(
            "mermaid_index_intro.html",
            vec![("mode_label", Value::str(html_escape(&mode_label_text(&analysis.mode))))],
        );
        let index_title = render("mermaid_index_title.txt", Vec::new());
        files.push((
            "mermaid/index.html".to_string(),
            Self::html_page(&index_title, &intro, &all, &links),
        ));
        Ok(files)
    }
}

/// 若干张图 -> `{title, source}` 数组（`.mmd` 与 Markdown 围栏共用）。
fn sources_value(diagrams: &[MermaidDiagram]) -> Value {
    Value::Array(
        diagrams
            .iter()
            .map(|diagram| {
                obj(vec![
                    ("title", Value::str(diagram.title.clone())),
                    ("source", Value::str(diagram.source.clone())),
                ])
            })
            .collect(),
    )
}

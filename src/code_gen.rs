//! 产物生成的**共用**部分：语义动作分支、分段抽取、#line 回填。
//!
//! 对应 C++ 的 `code_gen.cpp`（`CodeGen` 静态方法）。C99 后端自己那一套
//! （parser.c / parser.h / parser_token.* / parser_table.c / main.c 的片段
//! 生成）在 [`crate::code_gen_c99`]。这里留的是各档后端都要用的：
//! [`action_cases`]（C99 / C++17 / Python 共用）、[`destructor_symbol_groups`]
//! （C99 / C++17）、[`section_marker`] / [`extract_section`] 与
//! [`resolve_line_directives`]（产物拼装完统一回填 #line）。
//!
//! 这里生成的 C 片段与「一条 #line 指令怎么拼」都在模板里
//! （`source/templates/code_gen_*.tmpl`），走 [`crate::template_engine`]。

use crate::action_translator::{translate_action, UnionValueSpec};
use crate::analysis::AnalysisResult;
use crate::error::{fatal_internal, Result};
use crate::template_engine::{render_values, Value};
use crate::utils::load_template;
use std::collections::BTreeMap;

/// #line 里 .gram 路径的占位符（拼装时先留它，收尾时再落地真实路径）。
pub const GRAMMAR_FILE_PLACEHOLDER: &str = "@@SE_GRAMMAR_FILE@@";

/// 恢复行 #line 的占位符（拼装时不知道生成文件里的实际行号，回填时才算）。
pub const LINE_BACK_PLACEHOLDER: &str = "@@SE_LINE_BACK@@";

/// 动作体在 `case` 块里的缩进（12 空格）。
///
/// 单独拎出来是因为 `code_gen_action_cases.cpp.tmpl` 里那条"只有缩进"的续行
/// 也用它——模板里写死 12 个空格就成了一行纯空白，编辑器 / 钩子容易把它清掉。
const ACTION_INDENT: &str = "            ";

/// 渲染一段「当值用」的模板。
///
/// 与块级模板的区别：模板文件按仓库惯例以换行收尾，而这里的结果是要**插进
/// 别的产物里当值**的（比如一条 `#line` 指令、一个分段标记），多带一个换行
/// 就是产物里多出来的一行，所以取完把结尾的换行收掉。
pub(crate) fn render_value_template(name: &str, values: Vec<(String, Value)>) -> String {
    let text = render_template_internal(name, values);
    let mut text = text;
    while text.ends_with('\n') || text.ends_with('\r') {
        text.pop();
    }
    text
}

/// 按内联模板名渲染；模板都来自生成器自己的内联表，渲染失败按内部错误兜底。
pub(crate) fn render_template_internal(name: &str, values: Vec<(String, Value)>) -> String {
    match render_values(load_template(name).as_str(), values) {
        Ok(text) => text,
        Err(message) => fatal_internal(&format!("模板 {} 渲染失败：{}", name, message)),
    }
}

/// 把字符串里的全部 needle 替换成 replacement。
fn replace_all(text: &str, needle: &str, replacement: &str) -> String {
    if needle.is_empty() {
        return text.to_string();
    }
    text.replace(needle, replacement)
}

/// 生成每条最终产生式对应的语义动作分支（LL / LR 共用）。
///
/// * `translate_mode`：传给动作翻译器的模式。
/// * `symbol_member`：符号到 %union 成员名的映射；没写 %union 时传 `None`。
///
/// 动作非法时返回 `Err`（错误里带 .gram 行号）。
///
/// 每条动作前后各插一行 #line 的事在模板里：前面那行指回 .gram 的动作起始行
/// （路径先写占位符，收尾时再落地），后面那行把行号还给 parser.c，行号本身
/// 也先留占位符，由 [`resolve_line_directives`] 按最终产物回填。
pub fn action_cases(
    analysis: &AnalysisResult,
    translate_mode: &str,
    symbol_member: Option<&BTreeMap<String, String>>,
    cpp17: bool,
) -> Result<String> {
    let mut cases: Vec<Value> = Vec::new();
    for production in &analysis.productions {
        if production.transform == "left_empty" {
            continue;
        }
        let full_action = production.action.as_str();
        // 去掉动作两端空白（与 C++ find_first/last_not_of 同一套字符）
        let action = full_action.trim_matches([' ', '\t', '\n', '\r', '\u{0b}', '\u{0c}']);

        // %union 下 $n / $$ 要按符号绑定的成员名补上「.成员」
        let mut union_spec = UnionValueSpec::default();
        let union_arg = if let Some(member) = symbol_member {
            union_spec.symbol_member = Some(member);
            union_spec.lhs_symbol = production.lhs.clone();
            union_spec.slot_symbols = production.rhs.clone();
            union_spec.production_id = production.id;
            if (production.transform == "left_continue") && !production.owner.is_empty() {
                // LL 的左递归消除：左递归那一步被搬进了 LEFT_LOOP，$1 是累加
                // 值（符号是左部非终结符），$2 起才对应改写后的右部符号
                union_spec.lhs_symbol = production.owner.clone();
                let mut slots = vec![production.owner.clone()];
                slots.extend(production.rhs.iter().cloned());
                union_spec.slot_symbols = slots;
            }
            Some(&union_spec)
        } else {
            None
        };

        let mut translated = String::new();
        if !action.is_empty() {
            // 右部符号个数统一传进去：LR 拿它算槽位，所有模式拿它校验 $n
            // 有没有越界（越界时成员后缀会缺一段，最后变成一句看不懂的 C 错误）
            let translated_ok = translate_action(
                action,
                translate_mode,
                production.rhs.len() as i32,
                union_arg,
                cpp17,
                false,
                false,
                false,
                false,
            );
            match translated_ok {
                Ok(text) => translated = text,
                Err(mut error) => {
                    // 动作出错时把出错行补上：翻译器只知道动作原文，产物这边才
                    // 知道它在 .gram 里的行号（用户按行号回头改最省事）
                    if (error.line == 0) && (production.action_line != 0) {
                        error.line = production.action_line;
                    }
                    return Err(error);
                }
            }
        }

        // 没有动作（含增广起始产生式）时走模板里的默认语句：C 用 memset 整体
        // 清零（语义值可能是结构体或联合体，对任何 POD 都成立），C++17 的
        // 语义值可能是联合体，值初始化比 memset 更直接。
        let empty = action.is_empty();
        let has_line = production.action_line != 0;
        // 动作体按 ACTION_INDENT 缩进；多行动作的后续行也带这份缩进
        // （那条"只有缩进"的续行由模板的 {{ indent }} 出，模板里不留行尾空白）
        let indented = replace_all(&translated, "\n", &format!("\n{}", ACTION_INDENT));

        cases.push(Value::Object(vec![
            ("id".to_string(), Value::Int(production.id as i64)),
            ("has_line".to_string(), Value::Bool(has_line)),
            ("line".to_string(), Value::Int(production.action_line as i64)),
            ("empty".to_string(), Value::Bool(empty)),
            ("action".to_string(), Value::Str(indented)),
        ]));
    }

    let result = render_template_internal(
        "code_gen_action_cases.cpp",
        vec![
            ("cases".to_string(), Value::Array(cases)),
            ("cpp17".to_string(), Value::Bool(cpp17)),
            ("indent".to_string(), Value::str(ACTION_INDENT)),
        ],
    );

    // 模板每轮以换行收尾（它就是两条 case 之间的分隔），末尾那个要收掉：
    // 这个返回值是插进别的模板当值用的，原实现的结尾也不带换行。
    let mut result = result;
    if result.ends_with('\n') {
        result.pop();
    }
    Ok(result)
}

/// 按 %union 成员给带 %destructor 的符号分组（C99 / C++17 共用）。
///
/// 返回"成员名 → [(符号名, 统一编号)]"：键是**成员名**（%destructor 表的键），
/// 每个成员底下按 终结符 → 非终结符 的顺序收集绑定了该成员的符号及其统一
/// 编号（产物里就是 `values[i]` 的下标）。
///
/// 没写 %destructor 或没写 %union 时返回空表。
pub fn destructor_symbol_groups(
    analysis: &AnalysisResult,
    symbol_member: Option<&BTreeMap<String, String>>,
    destructors: Option<&BTreeMap<String, String>>,
) -> BTreeMap<String, Vec<(String, usize)>> {
    let mut groups: BTreeMap<String, Vec<(String, usize)>> = BTreeMap::new();
    let (member_map, destructor_map) = match (symbol_member, destructors) {
        (Some(member), Some(destructors)) if !destructors.is_empty() => (member, destructors),
        _ => return groups,
    };
    for name in destructor_map.keys() {
        groups.insert(name.clone(), Vec::new());
    }

    let collect = |groups: &mut BTreeMap<String, Vec<(String, usize)>>,
                   symbol: &str,
                   unified: usize| {
        let member = match member_map.get(symbol) {
            Some(name) => name,
            None => return,
        };
        if let Some(slots) = groups.get_mut(member) {
            slots.push((symbol.to_string(), unified));
        }
    };

    let terminal_count = analysis.terminals.len();
    for (index, symbol) in analysis.terminals.iter().enumerate() {
        collect(&mut groups, symbol, index);
    }
    for (index, symbol) in analysis.nonterms.iter().enumerate() {
        collect(&mut groups, symbol, terminal_count + index);
    }
    groups
}

/// 分段标记：`__SEC_{name}_{edge}__`（文本来自模板，渲染后收掉结尾换行）。
pub fn section_marker(name: &str, edge: &str) -> String {
    render_value_template(
        "code_gen_section_marker.txt",
        vec![
            ("name".to_string(), Value::str(name)),
            ("edge".to_string(), Value::str(edge)),
        ],
    )
}

/// 从拼装好的产物文本里抽出一对分段标记之间的正文。
///
/// 标记缺失是生成器自身组装的问题（内联片段忘了写标记），按内部错误兜底。
pub fn extract_section(text: &str, name: &str) -> String {
    let begin = section_marker(name, "BEGIN");
    let end = section_marker(name, "END");
    let start = match text.find(&begin) {
        Some(at) => at,
        None => crate::error::fatal_internal(&format!("缺少分段起始标记：{}", begin)),
    };
    let body_start = start + begin.len();
    let stop = match text[body_start..].find(&end) {
        Some(at) => body_start + at,
        None => crate::error::fatal_internal(&format!("缺少分段结束标记：{}", end)),
    };
    text[body_start..stop].to_string()
}

/// 产物拼装完统一回填 #line：占位符落地成真实路径与行号。
///
/// * `.gram` 路径按用户给的形式保留（相对就相对），只把 C 字符串里的特殊
///   字符转义；没写路径时用 `<default_grammar.gram>` 兜底（产物里的 #line
///   总得指向一个存在的文件）。
/// * `@@SE_LINE_BACK@@` 是"恢复行"：行号 = 这条指令的下一行，文件名换成
///   该产物自己的名字（`file_name`）。
pub fn resolve_line_directives(text: &str, grammar_path: &str, file_name: &str) -> String {
    let path = if grammar_path.is_empty() {
        "<default_grammar.gram>"
    } else {
        grammar_path
    };
    let mut escaped_path = String::new();
    for ch in path.chars() {
        if ch == '\\' || ch == '"' {
            escaped_path.push('\\');
        }
        escaped_path.push(ch);
    }

    let grammar_marker = GRAMMAR_FILE_PLACEHOLDER;
    let back_marker = LINE_BACK_PLACEHOLDER;

    let mut result = String::new();
    let mut begin = 0usize;
    let mut line_number = 1usize;
    while begin <= text.len() {
        let found = text[begin..].find('\n').map(|offset| begin + offset);
        let end = match found {
            Some(at) => at,
            None => text.len(),
        };
        let mut line = text[begin..end].to_string();
        if line.contains(grammar_marker) {
            line = replace_all(&line, grammar_marker, &escaped_path);
        }
        if line.contains(back_marker) {
            // 恢复行：行号 = 这条指令的下一行；文件名换成该产物自己的名字
            line = render_value_template(
                "code_gen_line_back.txt",
                vec![
                    ("line".to_string(), Value::str((line_number + 1).to_string())),
                    ("file".to_string(), Value::str(file_name)),
                ],
            );
        }
        result.push_str(&line);
        match found {
            None => break,
            Some(at) => {
                result.push('\n');
                begin = at + 1;
                line_number += 1;
            }
        }
    }
    result
}

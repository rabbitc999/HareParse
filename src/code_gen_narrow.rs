//! Java / TypeScript 的 DD、Earley 与 CYK 后端共用数据准备。
//!
//! 对应 C++ `code_gen_narrow.cpp` / `code_gen_narrow.hpp`。

use crate::analysis::AnalysisResult;
use crate::error::{expect_internal, Error, Result};
use crate::project::ProjectRequest;
use std::collections::BTreeMap;

/// Java / TypeScript（JS）窄后端（DD / Earley / CYK）共用数据模型。
#[derive(Debug, Clone, Default)]
pub struct NarrowBackendData {
    pub mode: String,
    pub mode_label: String,
    pub source_name: String,
    pub example_shell: String,
    pub tree: bool,
    pub chart: bool,
    pub cyk: bool,
    pub terminal_count: i64,
    pub start_nonterm: i64,
    pub end_token: i64,
    pub number_token: i64,
    pub string_token: i64,
    pub variable_token: i64,
    pub max_depth: i64,
    pub token_names: String,
    pub nonterm_names: String,
    pub production_lhs: String,
    pub production_rhs_start: String,
    pub production_rhs_length: String,
    pub production_rhs_symbols: String,
    pub dd_production_start: String,
    pub dd_production_count: String,
    pub cyk_nonterm_count: i64,
    pub cyk_accepts_empty: bool,
    pub cyk_terminal_lhs: String,
    pub cyk_terminal_token: String,
    pub cyk_binary_lhs: String,
    pub cyk_binary_left: String,
    pub cyk_binary_right: String,
    pub literal_texts: String,
    pub literal_types: String,
    pub literal_orders: String,
    pub regex_texts: String,
    pub regex_types: String,
    pub regex_orders: String,
    pub identifier_pattern: String,
    pub skip_chars: String,
}

/// 编码字符串字面量（\b / \f 与 < 0x20 控制字符走 \u00XX，十六进制大写）。
/// 与 C++ 一致按字节遍历：>= 0x20 的字节（含多字节 UTF-8 序列）原样保留。
fn quote(text: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out: Vec<u8> = Vec::with_capacity(text.len() + 2);
    out.push(b'"');
    for &ch in text.as_bytes() {
        match ch {
            b'\\' => out.extend_from_slice(b"\\\\"),
            b'"' => out.extend_from_slice(b"\\\""),
            b'\n' => out.extend_from_slice(b"\\n"),
            b'\r' => out.extend_from_slice(b"\\r"),
            b'\t' => out.extend_from_slice(b"\\t"),
            0x08 => out.extend_from_slice(b"\\b"),
            0x0c => out.extend_from_slice(b"\\f"),
            _ => {
                if ch < 0x20 {
                    out.extend_from_slice(b"\\u00");
                    out.push(HEX[((ch >> 4) & 0x0f) as usize]);
                    out.push(HEX[(ch & 0x0f) as usize]);
                } else {
                    out.push(ch);
                }
            }
        }
    }
    out.push(b'"');
    String::from_utf8(out).expect("quote 输出保持合法 UTF-8（除转义外字节原样保留）")
}

/// 单引号 shell 字面量。
fn shell_quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('\'');
    for ch in text.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

/// 整数列表（", " 分隔）。
fn number_list(values: &[i64]) -> String {
    values
        .iter()
        .map(|value| value.to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

/// 字符串列表（", " 分隔，逐项 quote）。
fn string_list(values: &[String]) -> String {
    values
        .iter()
        .map(|value| quote(value))
        .collect::<Vec<_>>()
        .join(", ")
}

/// 查找符号编号；找不到返回 -1。
fn symbol_index(symbols: &[String], name: &str) -> i64 {
    match symbols.iter().position(|item| item == name) {
        Some(index) => index as i64,
        None => -1,
    }
}

/// 全是空白（或为空）视为「没有文本」。
fn has_text(text: &str) -> bool {
    text.chars().any(|ch| !ch.is_whitespace())
}

/// 一条词法规则行（先收集，再排序）。
struct LexRow {
    text: String,
    kind: i64,
    order: i64,
}

/// 窄后端不支持的输入一律在这里拒绝（错误信息与 C++ 逐字一致）。
fn reject_unsupported(
    request: &ProjectRequest<'_>,
    analysis: &AnalysisResult,
    language: &str,
) -> Result<()> {
    if request.mode != "dd" && request.mode != "earley" && request.mode != "cyk" {
        return Err(Error::new(format!(
            "--lang {} 当前只支持 --mode dd / earley / cyk，实际模式是 {}",
            language, request.mode
        ), 0));
    }
    for production in &analysis.productions {
        if has_text(&production.action) {
            return Err(Error::new(format!(
                "--lang {} 的 DD / Earley / CYK 后端暂不支持语义动作；请删除产生式动作或改用已有完整后端",
                language
            ), 0));
        }
    }
    if request.value_type.is_some() || request.union_body.is_some() || request.symbol_value_member.is_some() {
        return Err(Error::new(format!(
            "--lang {} 暂不支持 %value_type / %union / %token <成员>",
            language
        ), 0));
    }
    if !request.user_code.is_empty()
        || request.has_epilogue
        || request.main_blocks.map(|blocks| !blocks.is_empty()).unwrap_or(false)
        || request.class_body.map(has_text).unwrap_or(false)
        || !request.package_name.is_empty()
        || request.imports.map(|imports| !imports.is_empty()).unwrap_or(false)
    {
        return Err(Error::new(format!(
            "--lang {} 的窄后端暂不支持用户代码、%main、%epilogue、%package、%import 或 %class_body",
            language
        ), 0));
    }
    if request.destructors.map(|map| !map.is_empty()).unwrap_or(false) {
        return Err(Error::new(format!(
            "--lang {} 不支持 %destructor（运行时负责对象回收）",
            language
        ), 0));
    }
    if request.sync_tokens.map(|tokens| !tokens.is_empty()).unwrap_or(false) {
        return Err(Error::new(format!(
            "--lang {} 的 DD / Earley / CYK 窄后端暂不支持 %sync",
            language
        ), 0));
    }
    if let Some(lex) = request.lex_spec {
        for rule in &lex.commits {
            if !rule.is_skip && rule.kind != "comment" {
                return Err(Error::new(format!(
                    "--lang {} 只支持跳过规则和注释保留",
                    language
                ), 0));
            }
        }
    }
    if request.copies.map(|copies| !copies.is_empty()).unwrap_or(false) {
        return Err(Error::new(format!(
            "--lang {} 的 DD / Earley / CYK 窄后端暂不支持 %copy",
            language
        ), 0));
    }
    Ok(())
}

/// 组装窄后端（Java / JS 共用）的全部模板值。
///
/// `language` 只出现在错误信息里（"java" / "js"）。
#[allow(clippy::field_reassign_with_default)]
pub fn build_narrow_backend_data(
    request: &ProjectRequest<'_>,
    analysis: &AnalysisResult,
    language: &str,
) -> Result<NarrowBackendData> {
    reject_unsupported(request, analysis, language)?;

    // 与 C++ 一致的逐字段赋值（先用缺省值再填，不展开成巨型字面量）。
    let mut out = NarrowBackendData::default();
    out.mode = request.mode.clone();
    out.mode_label = if request.mode == "dd" {
        "DD（递归下降）".to_string()
    } else if request.mode == "earley" {
        "Earley".to_string()
    } else {
        "CYK".to_string()
    };
    out.chart = request.mode != "dd";
    out.cyk = request.mode == "cyk";
    out.source_name = if request.source_name.is_empty() {
        "<default_grammar.gram>".to_string()
    } else {
        request.source_name.clone()
    };
    out.example_shell = shell_quote(
        request
            .example_input
            .as_deref()
            .unwrap_or("<符合文法的语言>"),
    );
    out.tree = request.tree;
    out.terminal_count = analysis.terminals.len() as i64;
    out.start_nonterm = symbol_index(&analysis.nonterms, &analysis.grammar.start);
    out.end_token = symbol_index(&analysis.terminals, "END");
    let builtin_token = |name: &str| -> i64 {
        if let Some(token_defs) = request.token_defs {
            if let Some(rule) = token_defs.get(name) {
                if rule.is_empty() {
                    return -1; // 显式占位 Token 不启用内建匹配。
                }
            }
        }
        symbol_index(&analysis.terminals, name)
    };
    out.number_token = builtin_token("NUMBER");
    out.string_token = builtin_token("STRING");
    out.variable_token = builtin_token("VARIABLE");
    out.max_depth = request.max_stack_depth.unwrap_or(0) as i64;
    out.token_names = string_list(&analysis.terminals);
    out.nonterm_names = string_list(&analysis.nonterms);

    let mut lhs: Vec<i64> = Vec::new();
    let mut rhs_start: Vec<i64> = Vec::new();
    let mut rhs_length: Vec<i64> = Vec::new();
    let mut rhs_symbols: Vec<i64> = Vec::new();
    if request.mode == "earley" || request.mode == "cyk" {
        let chart = crate::analysis::build_chart_grammar(analysis);
        lhs = chart.lhs.iter().map(|&v| v as i64).collect();
        rhs_start = chart.rhs_start.iter().map(|&v| v as i64).collect();
        rhs_length = chart.rhs_length.iter().map(|&v| v as i64).collect();
        rhs_symbols = chart.rhs_symbols.iter().map(|&v| v as i64).collect();
        out.start_nonterm = chart.start_nonterm as i64;
        if request.mode == "cyk" {
            let mut terminal_lhs: Vec<i64> = Vec::new();
            let mut terminal_token: Vec<i64> = Vec::new();
            let mut binary_lhs: Vec<i64> = Vec::new();
            let mut binary_left: Vec<i64> = Vec::new();
            let mut binary_right: Vec<i64> = Vec::new();
            for rule in &chart.terminal_rules {
                terminal_lhs.push(rule.lhs as i64);
                terminal_token.push(rule.token as i64);
            }
            for rule in &chart.binary_rules {
                binary_lhs.push(rule.lhs as i64);
                binary_left.push(rule.left as i64);
                binary_right.push(rule.right as i64);
            }
            out.cyk_nonterm_count = chart.nonterm_count as i64;
            out.cyk_accepts_empty = chart.accepts_empty;
            out.cyk_terminal_lhs = number_list(&terminal_lhs);
            out.cyk_terminal_token = number_list(&terminal_token);
            out.cyk_binary_lhs = number_list(&binary_lhs);
            out.cyk_binary_left = number_list(&binary_left);
            out.cyk_binary_right = number_list(&binary_right);
        }
    } else {
        let mut nonterm_ids: BTreeMap<&str, i32> = BTreeMap::new();
        for (index, nonterm) in analysis.nonterms.iter().enumerate() {
            nonterm_ids.insert(nonterm.as_str(), index as i32);
        }
        for nonterm in 0..analysis.nonterms.len() {
            for production in &analysis.productions {
                if production.lhs != analysis.nonterms[nonterm] {
                    continue;
                }
                lhs.push(nonterm as i64);
                rhs_start.push(rhs_symbols.len() as i64);
                rhs_length.push(production.rhs.len() as i64);
                for symbol in &production.rhs {
                    let terminal = symbol_index(&analysis.terminals, symbol);
                    rhs_symbols.push(if terminal >= 0 {
                        terminal
                    } else {
                        analysis.terminals.len() as i64
                            + expect_internal(
                                nonterm_ids.get(symbol.as_str()).copied(),
                                "非终结符编号表缺少该符号（生成器自身问题）",
                            ) as i64
                    });
                }
            }
        }
    }
    out.production_lhs = number_list(&lhs);
    out.production_rhs_start = number_list(&rhs_start);
    out.production_rhs_length = number_list(&rhs_length);
    out.production_rhs_symbols = number_list(&rhs_symbols);

    let mut dd_start = vec![0i64; analysis.nonterms.len()];
    let mut dd_count = vec![0i64; analysis.nonterms.len()];
    for nonterm in 0..analysis.nonterms.len() {
        let mut first = true;
        for (production, lhs_value) in lhs.iter().enumerate() {
            if *lhs_value != nonterm as i64 {
                continue;
            }
            if first {
                dd_start[nonterm] = production as i64;
                first = false;
            }
            dd_count[nonterm] += 1;
        }
    }
    out.dd_production_start = number_list(&dd_start);
    out.dd_production_count = number_list(&dd_count);

    let mut literals: Vec<LexRow> = Vec::new();
    if let Some(token_defs) = request.token_defs {
        let mut fallback_order: i64 = 0;
        for entry in token_defs.iter() {
            let kind = symbol_index(&analysis.terminals, entry.0);
            if kind < 0 {
                continue;
            }
            let mut declared = fallback_order;
            if let Some(lex) = request.lex_spec {
                if let Some(found) = lex.token_lex_order.get(entry.0) {
                    declared = *found as i64;
                }
            }
            for literal in entry.1 {
                literals.push(LexRow { text: literal.clone(), kind, order: declared });
            }
            fallback_order += 1;
        }
    }
    literals.sort_by(|left, right| {
        // 字面量按字节长度降序，同长度按声明序升序（与 C++ stable_sort 一致）。
        right
            .text
            .len()
            .cmp(&left.text.len())
            .then_with(|| left.order.cmp(&right.order))
    });
    out.literal_texts = string_list(
        &literals.iter().map(|row| row.text.clone()).collect::<Vec<_>>(),
    );
    out.literal_types = number_list(
        &literals.iter().map(|row| row.kind).collect::<Vec<_>>(),
    );
    out.literal_orders = number_list(
        &literals.iter().map(|row| row.order).collect::<Vec<_>>(),
    );

    let mut regexes: Vec<LexRow> = Vec::new();
    if let Some(lex) = request.lex_spec {
        let mut fallback_order: i64 = 100000;
        for entry in lex.regex.iter() {
            let kind = symbol_index(&analysis.terminals, entry.0);
            if kind < 0 {
                continue;
            }
            let order = match lex.token_lex_order.get(entry.0) {
                Some(found) => *found as i64,
                None => {
                    let order = fallback_order;
                    fallback_order += 1;
                    order
                }
            };
            regexes.push(LexRow { text: entry.1.clone(), kind, order });
        }
        for rule in &lex.commits {
            regexes.push(LexRow {
                text: rule.pattern.clone(),
                kind: if rule.is_skip { -1 } else { -2 },
                order: rule.order as i64,
            });
        }
    }
    out.regex_texts = string_list(
        &regexes.iter().map(|row| row.text.clone()).collect::<Vec<_>>(),
    );
    out.regex_types = number_list(
        &regexes.iter().map(|row| row.kind).collect::<Vec<_>>(),
    );
    out.regex_orders = number_list(
        &regexes.iter().map(|row| row.order).collect::<Vec<_>>(),
    );
    out.identifier_pattern = quote(
        request
            .lex_spec
            .and_then(|lex| lex.identifier.as_deref())
            .unwrap_or("[A-Za-z_][A-Za-z0-9_]*"),
    );
    out.skip_chars = quote(
        request
            .space_chars
            .unwrap_or(" \t\n\r\u{0b}\u{0c}"),
    );
    Ok(out)
}

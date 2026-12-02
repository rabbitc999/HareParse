//! 显式词法正则的引擎选择、语义兼容性和预算能力报告。
//!
//! 对应 C++ `regex_compatibility.cpp`。这里不做任何目标编译器调用，也不执行
//! 原生正则库：只按「实际生成路径」给每条显式规则标注引擎、字符域、用到的
//! 正则能力与兼容程度，供 `--strict-regex` 校验与 `RESULT.md` 报告共用。

use crate::error::{Error, Result};
use crate::grammar_types::LexSpec;
use crate::regex_check::cpp_dfa_compatible;
use crate::regex_dfa::{self, NodeKind, RegexNode};
use crate::regex_vm;
use std::collections::BTreeSet;

/// 与共享正则规范的兼容程度；原生不等于已确认等价。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RegexCompatibilityKind {
    /// 共享实现，或已确认的保守 ASCII 等价子集。
    Shared,
    /// 交给原生库，未证明与共享规范完全一致。
    #[default]
    Native,
    /// 已知目标后端不能表达此规则。
    Unsupported,
    /// 文法导出，不执行正则。
    NotApplicable,
}

/// 一条显式正则规则的执行信息。
#[derive(Debug, Clone, Default)]
pub struct RegexRuleCompatibility {
    /// Token 名、VARIABLE 或 commit 类型。
    pub name: String,
    /// token、identifier、commit 或 trivia。
    pub category: String,
    /// 未经过目标语言字符串编码的正则文本。
    pub pattern: String,
    /// 实际引擎标识。
    pub engine: String,
    /// 字节、共享 Unicode 17.0 或原生字符域。
    pub character_mode: String,
    /// 捕获、断言、反向引用等使用能力。
    pub features: Vec<String>,
    /// 选择引擎或不能确认语义的原因。
    pub reason: String,
    /// 兼容程度。
    pub compatibility: RegexCompatibilityKind,
    /// 该规则是否具有共享的默认执行预算。
    pub default_budget: bool,
}

/// 一份词法规则集的兼容性报告。
#[derive(Debug, Clone, Default)]
pub struct RegexCompatibilityReport {
    /// 目标语言。
    pub language: String,
    /// C++ 请求引擎，其他语言为空。
    pub cpp_lexer: String,
    /// 包含标识符和注释在内的显式规则。
    pub rules: Vec<RegexRuleCompatibility>,
    /// 是否能对全部显式规则配置共享预算。
    pub configurable_budgets: bool,
}

/// AST 及原文中可确认的能力，原文扫描不把转义后的反斜线当成操作符。
#[derive(Default)]
struct Traits {
    /// 码点 / Unicode 模式
    unicode: bool,
    /// 忽略大小写
    ignore_case: bool,
    /// 前瞻
    look_ahead: bool,
    /// 后顾
    look_behind: bool,
    /// 反向引用
    backref: bool,
    /// Unicode 属性转义
    properties: bool,
    /// 用到的能力名（排序去重，与 C++ 的 `std::set` 一致）
    names: BTreeSet<String>,
}

/// 收集 AST 能力。
fn visit(node: Option<&RegexNode>, traits: &mut Traits) {
    let Some(node) = node else { return };
    traits.unicode = traits.unicode || node.unicode;
    traits.ignore_case = traits.ignore_case || node.ignore_case;
    if node.lazy {
        traits.names.insert("非贪婪".to_string());
    }
    match node.kind {
        NodeKind::Group => {
            traits.names.insert("捕获".to_string());
        }
        NodeKind::LookAhead => {
            traits.look_ahead = true;
            traits.names.insert("前瞻".to_string());
        }
        NodeKind::NegativeLookAhead => {
            traits.look_ahead = true;
            traits.names.insert("负前瞻".to_string());
        }
        NodeKind::Backref => {
            traits.backref = true;
            traits.names.insert("反向引用".to_string());
        }
        NodeKind::WordBoundary | NodeKind::NotWordBoundary => {
            traits.names.insert("词边界".to_string());
        }
        NodeKind::Assertion => {
            traits.names.insert("锚点".to_string());
        }
        NodeKind::Alt => {
            traits.names.insert("分支".to_string());
        }
        NodeKind::Star | NodeKind::Plus | NodeKind::Opt | NodeKind::Repeat => {
            traits.names.insert("重复".to_string());
        }
        _ => {}
    }
    visit(node.left.as_deref(), traits);
    visit(node.right.as_deref(), traits);
}

/// 补充 AST 不支持的后顾、属性转义及预定义类信息。
fn scan(pattern: &str, traits: &mut Traits, parsed: bool) {
    let bytes = pattern.as_bytes();
    let mut in_class = false;
    traits.unicode = regex_vm::unicode_mode(pattern);
    let mut index = 0usize;
    while index < bytes.len() {
        let ch = bytes[index];
        if ch == b'\\' && index + 1 < bytes.len() {
            index += 1;
            let escaped = bytes[index];
            if !parsed && !in_class && (b'1'..=b'9').contains(&escaped) {
                traits.backref = true;
                traits.names.insert("反向引用".to_string());
            }
            if escaped == b'p' || escaped == b'P' {
                traits.properties = true;
                traits.names.insert("Unicode 属性".to_string());
            }
            if b"dDsSwW".contains(&escaped) {
                traits.names.insert("预定义字符类".to_string());
            }
            index += 1;
            continue;
        }
        if ch == b'[' {
            in_class = true;
            traits.names.insert("字符类".to_string());
        } else if ch == b']' {
            in_class = false;
        } else if !parsed && !in_class && (bytes[index..].starts_with(b"(?<=") ||
                                             bytes[index..].starts_with(b"(?<!"))
        {
            traits.look_behind = true;
            traits.names.insert("后顾".to_string());
        } else if !parsed && !in_class && (bytes[index..].starts_with(b"(?=") ||
                                            bytes[index..].starts_with(b"(?!"))
        {
            traits.look_ahead = true;
            traits.names.insert(
                if bytes[index + 2] == b'=' { "前瞻" } else { "负前瞻" }.to_string(),
            );
        }
        index += 1;
    }
    // 即使其它原生扩展使 AST 校验失败，也保留全局前缀能力。
    let mut start = 0usize;
    while pattern.get(start..).is_some_and(|rest| rest.starts_with("(?")) {
        let Some(offset) = pattern[start + 2..].find(')') else { break };
        let end = start + 2 + offset;
        let flags = &pattern[start + 2..end];
        if flags.is_empty() || flags.chars().any(|ch| !"imsuxU-".contains(ch)) {
            break;
        }
        traits.ignore_case = traits.ignore_case || flags.contains('i');
        start = end + 1;
        if start >= pattern.len() {
            break;
        }
    }
    if traits.unicode {
        traits.names.insert("Unicode 模式".to_string());
    }
    if traits.ignore_case {
        traits.names.insert("忽略大小写".to_string());
    }
}

/// 限制跨原生库的等价证明范围，未知转义和原生特性不冒充已验证。
fn portable_ascii(pattern: &str) -> bool {
    cpp_dfa_compatible(pattern) && !pattern.contains('\\')
}

/// 原生引擎名称。
fn native_engine(language: &str) -> &'static str {
    match language {
        "cpp17" => "std::regex",
        "python" => "re",
        "csharp" => "System.Text.RegularExpressions.Regex",
        "rust" => "regex",
        "go" => "regexp",
        "java" => "java.util.regex.Pattern",
        "js" => "RegExp",
        "lepus" => "std::regex::Regex (ECMAScript)",
        _ => "unknown",
    }
}

/// 转义 Markdown 表格及 HTML/内联标记，保留原始模式的可读显示。
fn cell(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '|' => out.push_str("&#124;"),
            '`' => out.push_str("&#96;"),
            '\\' => out.push_str("&#92;"),
            '[' => out.push_str("&#91;"),
            ']' => out.push_str("&#93;"),
            '*' => out.push_str("&#42;"),
            '_' => out.push_str("&#95;"),
            '\n' => out.push_str("<br>"),
            '\r' => out.push_str("&#13;"),
            _ => out.push(ch),
        }
    }
    out
}

/// 按实际生成路径分析逐规则语义。
///
/// 返回执行引擎、兼容程度与预算能力；内建数字、字符串或固定字面量不列出。
pub fn analyze(lex: &LexSpec, language: &str, cpp_lexer: &str) -> RegexCompatibilityReport {
    let mut report = RegexCompatibilityReport {
        language: language.to_string(),
        cpp_lexer: if language == "cpp17" { cpp_lexer.to_string() } else { String::new() },
        ..RegexCompatibilityReport::default()
    };
    for (name, pattern) in &lex.regex {
        report.rules.push(RegexRuleCompatibility {
            name: name.clone(),
            category: "token".to_string(),
            pattern: pattern.clone(),
            ..RegexRuleCompatibility::default()
        });
    }
    if let Some(identifier) = &lex.identifier {
        report.rules.push(RegexRuleCompatibility {
            name: "VARIABLE".to_string(),
            category: "identifier".to_string(),
            pattern: identifier.clone(),
            ..RegexRuleCompatibility::default()
        });
    }
    for rule in &lex.commits {
        report.rules.push(RegexRuleCompatibility {
            name: rule.kind.clone(),
            category: if rule.is_skip { "trivia" } else { "commit" }.to_string(),
            pattern: rule.pattern.clone(),
            ..RegexRuleCompatibility::default()
        });
    }
    let mut asts: Vec<Option<Box<RegexNode>>> = Vec::with_capacity(report.rules.len());
    let mut errors: Vec<Option<Error>> = Vec::with_capacity(report.rules.len());
    let mut traits: Vec<Traits> = Vec::with_capacity(report.rules.len());
    for rule in &report.rules {
        let parsed = regex_dfa::parse(&rule.pattern);
        let mut ability = Traits::default();
        let failure = match &parsed {
            Ok(node) => {
                visit(Some(node), &mut ability);
                None
            }
            Err(error) => Some(error.clone()),
        };
        scan(&rule.pattern, &mut ability, failure.is_none());
        asts.push(parsed.ok());
        errors.push(failure);
        traits.push(ability);
    }
    let mut c_vm_trigger = String::new();
    let mut cpp_fallback = String::new();
    let mut all_unicode = !report.rules.is_empty();
    for (index, rule) in report.rules.iter().enumerate() {
        all_unicode = all_unicode && traits[index].unicode;
        let non_ascii = rule.pattern.bytes().any(|byte| byte >= 128);
        if c_vm_trigger.is_empty() && (regex_vm::required(asts[index].as_deref()) || non_ascii) {
            c_vm_trigger = rule.name.clone();
        }
        if cpp_fallback.is_empty() && !cpp_dfa_compatible(&rule.pattern) {
            cpp_fallback = rule.name.clone();
        }
    }
    report.configurable_budgets = (language == "c" && !report.rules.is_empty()) ||
        (language == "cpp17" && (cpp_lexer == "vm" || all_unicode));
    for index in 0..report.rules.len() {
        let ability = &traits[index];
        let failure = &errors[index];
        let shared_vm = if language == "c" {
            !c_vm_trigger.is_empty()
        } else {
            language == "cpp17" && (cpp_lexer == "vm" || ability.unicode)
        };
        let shared_dfa = if language == "c" {
            !shared_vm
        } else {
            language == "cpp17" && cpp_lexer == "dfa" && cpp_fallback.is_empty()
        };
        let rule = &mut report.rules[index];
        rule.features = ability.names.iter().cloned().collect();
        if failure.is_some() {
            rule.features.push("生成器未识别全部语法".to_string());
        }
        if language == "gram" {
            rule.engine = "none".to_string();
            rule.character_mode = "原文保留".to_string();
            rule.compatibility = RegexCompatibilityKind::NotApplicable;
            rule.reason = "文法导出不执行正则".to_string();
            continue;
        }
        rule.engine = if shared_vm {
            "ordered-vm".to_string()
        } else if shared_dfa {
            (if language == "c" { "c-dfa" } else { "cpp-dfa" }).to_string()
        } else {
            native_engine(language).to_string()
        };
        rule.default_budget = shared_vm || (language == "c" && shared_dfa);
        rule.character_mode = if ability.unicode && shared_vm {
            "Unicode 17.0 / UTF-8".to_string()
        } else if language == "c" || language == "cpp17" {
            "字节 / ASCII 字符类".to_string()
        } else {
            "原生字符域 / 目标库版本".to_string()
        };
        if shared_vm || shared_dfa {
            rule.compatibility = if failure.is_none() {
                RegexCompatibilityKind::Shared
            } else {
                RegexCompatibilityKind::Unsupported
            };
            match (failure, shared_vm, ability.unicode, language) {
                (Some(error), _, _, _) => rule.reason = error.message.clone(),
                (None, true, true, _) => {
                    rule.reason = "显式 Unicode 模式使用固定的 Unicode 17.0 共享实现".to_string();
                }
                (None, true, false, "c") => {
                    rule.reason = format!(
                        "规则集合中的 {} 需要有序/字节程序，整份 C 词法器使用共享运行时",
                        c_vm_trigger
                    );
                }
                (None, true, false, _) => {
                    rule.reason = "显式选择 vm，全部规则使用可配置预算的有序运行时".to_string();
                }
                (None, false, _, _) => {
                    rule.reason =
                        "使用生成期 DFA；该路径保留共享规则的前缀匹配语义".to_string();
                }
            }
            continue;
        }
        rule.compatibility = if failure.is_none() && portable_ascii(&rule.pattern) {
            RegexCompatibilityKind::Shared
        } else {
            RegexCompatibilityKind::Native
        };
        if language == "cpp17" && cpp_lexer == "dfa" {
            rule.reason = format!(
                "整个规则集回退到标准库：{} 不属于等价 ASCII 快速子集",
                cpp_fallback
            );
        } else {
            rule.reason = "由目标原生正则库执行".to_string();
        }
        match failure {
            Some(error) => {
                rule.reason.push_str("；生成器未能完整校验：");
                rule.reason.push_str(&error.message);
            }
            None => {
                if rule.compatibility == RegexCompatibilityKind::Native {
                    rule.reason.push_str("；未证明与共享字节/Unicode 17.0 规范完全等价");
                } else {
                    rule.reason.push_str("；处于已确认的保守 ASCII 等价子集");
                }
            }
        }
        let unsupported = if (language == "rust" || language == "go") &&
            (ability.look_ahead || ability.look_behind || ability.backref)
        {
            Some(format!(
                "当前 {} 后端不支持前瞻、后顾或反向引用",
                native_engine(language)
            ))
        } else if (language == "cpp17" || language == "lepus") && ability.look_behind {
            Some("std::regex 的 ECMAScript 路径不支持后顾断言".to_string())
        } else if language == "lepus" &&
            (ability.unicode || ability.ignore_case || ability.properties)
        {
            Some(
                "Lepus 原生 ECMAScript 正则不支持共享 Unicode 属性或 (?i)/(?u) 前缀"
                    .to_string(),
            )
        } else if (language == "js" && (ability.ignore_case || ability.unicode)) ||
            ((language == "csharp" || language == "go") && ability.unicode)
        {
            Some("当前后端原样传递正则，未转换该全局 (?i)/(?u) 前缀".to_string())
        } else if (language == "python" || language == "js") && ability.properties {
            Some("当前后端的原生正则配置不支持共享 Unicode 属性转义".to_string())
        } else {
            None
        };
        if let Some(unsupported) = unsupported {
            rule.compatibility = RegexCompatibilityKind::Unsupported;
            rule.reason = unsupported;
        }
    }
    report
}

/// 校验已知能力与可选严格语义要求。
///
/// 严格模式下「原生，未完全确认」的规则也会被保守拒绝。
pub fn validate(report: &RegexCompatibilityReport, strict: bool) -> Result<()> {
    for rule in &report.rules {
        if rule.compatibility == RegexCompatibilityKind::Unsupported {
            return Err(Error::new(
                format!(
                    "正则规则 {}/{} 不受目标 {} 支持：{}",
                    rule.category, rule.name, report.language, rule.reason
                ),
                0,
            ));
        }
        if strict && rule.compatibility == RegexCompatibilityKind::Native {
            return Err(Error::new(
                format!(
                    "严格正则校验未通过：{}/{} 的原生语义尚未证明与共享规范等价；{}",
                    rule.category, rule.name, rule.reason
                ),
                0,
            ));
        }
    }
    Ok(())
}

/// 渲染可追加到 `RESULT.md` 或直接打印的 Markdown 报告。
pub fn markdown(report: &RegexCompatibilityReport) -> String {
    let mut out = String::new();
    out.push_str("\n## 正则兼容性与执行引擎\n\n目标：<code>");
    out.push_str(&cell(&report.language));
    out.push_str("</code>");
    if !report.cpp_lexer.is_empty() {
        out.push_str("；请求引擎：<code>");
        out.push_str(&cell(&report.cpp_lexer));
        out.push_str("</code>");
    }
    out.push_str("；全部显式规则可配置共享预算：");
    out.push_str(if report.configurable_budgets { "是" } else { "否" });
    out.push_str("。\n\n");
    out.push_str("仅分析显式 token/identifier/commit/trivia 正则，不替代目标编译器或原生库的语法检查。\n\n");
    if report.rules.is_empty() {
        out.push_str("未声明显式正则规则。\n");
        return out;
    }
    out.push_str("| 规则 | 正则 | 字符模式 | 实际引擎 | 使用能力 | 兼容性 | 默认预算 | 原因 |\n");
    out.push_str("| --- | --- | --- | --- | --- | --- | --- | --- |\n");
    for rule in &report.rules {
        let compatibility = match rule.compatibility {
            RegexCompatibilityKind::Shared => "已确认/共享",
            RegexCompatibilityKind::Unsupported => "不支持",
            RegexCompatibilityKind::NotApplicable => "不执行",
            RegexCompatibilityKind::Native => "原生，未完全确认",
        };
        let features = rule.features.join("、");
        out.push_str("| ");
        out.push_str(&cell(&format!("{}/{}", rule.category, rule.name)));
        out.push_str(" | <code>");
        out.push_str(&cell(&rule.pattern));
        out.push_str("</code> | ");
        out.push_str(&cell(&rule.character_mode));
        out.push_str(" | <code>");
        out.push_str(&cell(&rule.engine));
        out.push_str("</code> | ");
        out.push_str(&cell(if features.is_empty() { "普通匹配" } else { &features }));
        out.push_str(" | ");
        out.push_str(compatibility);
        out.push_str(" | ");
        out.push_str(if rule.default_budget { "有" } else { "无" });
        out.push_str(" | ");
        out.push_str(&cell(&rule.reason));
        out.push_str(" |\n");
    }
    out.push_str("\n“原生，未完全确认”不表示语法错误；--strict-regex（或 --strict）会保守拒绝这类规则。\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gram_export_skips_execution() {
        let mut lex = LexSpec::default();
        lex.regex.insert("NUM".to_string(), "[0-9]+".to_string());
        let report = analyze(&lex, "gram", "std");
        assert_eq!(report.rules.len(), 1);
        assert_eq!(report.rules[0].compatibility, RegexCompatibilityKind::NotApplicable);
        assert_eq!(report.rules[0].engine, "none");
        assert!(!report.configurable_budgets);
    }

    #[test]
    fn c_uses_shared_dfa_and_budget() {
        let mut lex = LexSpec::default();
        lex.regex.insert("NUM".to_string(), "[0-9]+".to_string());
        let report = analyze(&lex, "c", "std");
        assert_eq!(report.rules[0].engine, "c-dfa");
        assert!(report.rules[0].default_budget);
        assert_eq!(report.rules[0].compatibility, RegexCompatibilityKind::Shared);
        assert!(report.configurable_budgets);
    }

    #[test]
    fn rust_rejects_lookahead() {
        let mut lex = LexSpec::default();
        lex.regex.insert("A".to_string(), "a(?=b)".to_string());
        let report = analyze(&lex, "rust", "std");
        assert_eq!(report.rules[0].compatibility, RegexCompatibilityKind::Unsupported);
        assert!(validate(&report, false).is_err());
    }

    #[test]
    fn strict_rejects_native() {
        let mut lex = LexSpec::default();
        lex.regex.insert("A".to_string(), "\\w+".to_string());
        let report = analyze(&lex, "python", "std");
        assert_eq!(report.rules[0].compatibility, RegexCompatibilityKind::Native);
        assert!(validate(&report, false).is_ok());
        assert!(validate(&report, true).is_err());
    }

    #[test]
    fn markdown_lists_rules_and_escapes() {
        let mut lex = LexSpec::default();
        lex.regex.insert("PIPE".to_string(), "a|b".to_string());
        let text = markdown(&analyze(&lex, "go", "std"));
        assert!(text.contains("## 正则兼容性与执行引擎"));
        assert!(text.contains("<code>a&#124;b</code>"));
        assert!(text.contains("token/PIPE"));
    }

    #[test]
    fn empty_report_says_none() {
        let report = analyze(&LexSpec::default(), "cpp17", "dfa");
        assert!(report.rules.is_empty());
        assert!(markdown(&report).contains("未声明显式正则规则。"));
    }
}

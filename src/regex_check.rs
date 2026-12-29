//! 加载期的正则检查（对应 C++ 版 grammar_loader.cpp 的 readRegexPattern 检查段）。
//!
//! 自带编译器认不下一条正则时**不在检查点报错**：记成诊断，由 main 按目标
//! 语言分流（C99 要拿它编 DFA 表，那边是硬错误；其余各档只警告）。本模块
//! 只做判定，不产生诊断文本。

use crate::regex_dfa;
use crate::regex_vm;

/// 一条正则的检查结论。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RegexCheckResult {
    /// 正则解析失败；`is_unicode` 为 true 时按 Unicode 模式正则报错（硬错误），
    /// 否则记诊断（由目标语言的正则库接手）。
    ParseFailed {
        /// 解析错误说明
        message: String,
        /// 是否是 `(?u)` 开头的 Unicode 模式
        is_unicode: bool,
    },
    /// 必须走有序运行时且可能零宽匹配（与引擎无关，Lexer 无法前进，硬错误）。
    ZeroWidth,
    /// 必须走有序运行时（非贪婪 / 大小写折叠 / 上下文语法），DFA 检查跳过。
    Required,
    /// DFA 编译失败（记诊断，由目标语言的正则库接手）。
    DfaFailed {
        /// 编译错误说明
        message: String,
    },
    /// DFA 能匹配空串（与引擎无关，Lexer 无法前进，硬错误）。
    DfaAcceptsEmpty,
    /// 通过检查。
    Ok,
}

/// 对一条已反转义的正则文本做加载期检查（对应 C++ 版 readRegexPattern 里
/// 的判定序列：parse → required/nullable → charClasses → buildDfa → 空串）。
pub fn check_regex_pattern(pattern: &str) -> RegexCheckResult {
    let ast = match regex_dfa::parse(pattern) {
        Ok(ast) => ast,
        Err(error) => {
            return RegexCheckResult::ParseFailed {
                message: error.message,
                is_unicode: regex_vm::unicode_mode(pattern),
            };
        }
    };
    if regex_vm::required(Some(ast.as_ref())) {
        if regex_vm::nullable(Some(ast.as_ref())) {
            return RegexCheckResult::ZeroWidth;
        }
        return RegexCheckResult::Required;
    }
    let mut class_sets = Vec::new();
    regex_dfa::collect_class_sets(&ast, &mut class_sets);
    let (cells, _) = regex_dfa::char_classes(&class_sets);
    let dfa = match regex_dfa::build_dfa(pattern, &cells) {
        Ok(dfa) => dfa,
        Err(error) => return RegexCheckResult::DfaFailed { message: error.message },
    };
    if dfa.accept.contains(&dfa.start) {
        // 「能匹配空串」与用哪个引擎无关：哪个语言的 Lexer 都没法前进
        return RegexCheckResult::DfaAcceptsEmpty;
    }
    RegexCheckResult::Ok
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 检查结论分类() {
        assert!(matches!(
            check_regex_pattern("[0-9]+"),
            RegexCheckResult::Ok
        ));
        assert!(matches!(
            check_regex_pattern("a*"),
            RegexCheckResult::DfaAcceptsEmpty
        ));
        assert!(matches!(
            check_regex_pattern("\\bword"),
            RegexCheckResult::Required
        ));
        assert!(matches!(
            check_regex_pattern("(?i)abc"),
            RegexCheckResult::Required
        ));
        assert!(matches!(
            check_regex_pattern("(?u)\\p{L}+"),
            RegexCheckResult::Required
        ));
        assert!(matches!(
            check_regex_pattern("[0-9"),
            RegexCheckResult::ParseFailed { is_unicode: false, .. }
        ));
    }
}

/// C++17 / Rust 共用的「DFA 等价 ASCII 子集」判断。
pub fn cpp_dfa_compatible(pattern: &str) -> bool {
    let bytes = pattern.as_bytes();
    let mut atom = false;
    let mut index = 0usize;
    while index < bytes.len() {
        let ch = bytes[index];
        if ch == 0 || ch >= 128 {
            return false;
        }
        if ch == b'\\' {
            index += 1;
            if index == bytes.len() {
                return false;
            }
            if !b"nrtfv\\.[](){}*+?^$|-/".contains(&bytes[index]) {
                return false;
            }
            atom = true;
        } else if ch == b'[' {
            index += 1;
            let start = index;
            if index == bytes.len() || bytes[index] == b'^' {
                return false;
            }
            while index < bytes.len() && bytes[index] != b']' {
                let member = bytes[index];
                if member == 0 || member >= 128 || member == b'[' || member == b'\\' {
                    return false;
                }
                index += 1;
            }
            if index == bytes.len() || index == start {
                return false;
            }
            atom = true;
        } else if ch == b'*' || ch == b'+' || ch == b'?' {
            return atom && index + 1 == bytes.len();
        } else if b".|(){}^$]".contains(&ch) {
            return false;
        } else {
            atom = true;
        }
        index += 1;
    }
    true
}

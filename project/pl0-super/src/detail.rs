//! pl0-super 的内部小工具：关键字表、字符分类、报错格式与浮点打印。
//!
//! 对应原先 `pl0super_detail.hpp` 的职责，只被词法器、语法分析器、简化器与代码生成器使用。

use crate::ast::{Expr, ExprKind};

/// 判断一个词素是不是本语言的关键字。
///
/// 词法器与语法分析器共用这一张表，避免两处对关键字的认定不一致。
pub fn is_keyword(text: &str) -> bool {
    matches!(
        text,
        "program"
            | "const"
            | "var"
            | "array"
            | "str"
            | "struct"
            | "ref"
            | "procedure"
            | "begin"
            | "end"
            | "if"
            | "then"
            | "else"
            | "while"
            | "do"
            | "for"
            | "to"
            | "downto"
            | "call"
            | "write"
            | "goto"
            | "label"
            | "and"
            | "or"
            | "not"
            | "int"
            | "float"
    )
}

/// 字符能不能当标识符的开头。
pub fn ident_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

/// 字符能不能出现在标识符里。
pub fn ident_part(c: char) -> bool {
    ident_start(c) || c.is_ascii_digit()
}

/// 报错统一带行号。
pub fn line_error(line: i32, what: &str) -> String {
    format!("第 {} 行：{}", line, what)
}

/// 浮点的打印形式：最多 6 位有效数字，去掉多余的 0 与末尾小数点。
///
/// 与 C++ `std::setprecision(6)` 的默认浮点格式保持一致：
/// `2.500000` → `2.5`，`3.000000` → `3`，`0.333333` → `0.333333`。
pub fn format_float(value: f64) -> String {
    if !value.is_finite() {
        return format!("{}", value);
    }
    let abs = value.abs();
    if abs != 0.0 && (abs >= 1e6 || abs < 1e-4) {
        // 科学计数法：保留 6 位有效数字，去掉尾随 0，指数补成至少两位。
        let raw = format!("{:.5e}", value);
        let mut parts = raw.splitn(2, 'e');
        let mantissa = parts.next().unwrap_or("0");
        let exponent = parts.next().unwrap_or("0");
        let mut head = mantissa.to_string();
        while head.ends_with('0') {
            head.pop();
        }
        if head.ends_with('.') {
            head.pop();
        }
        let exp_num: i32 = exponent.parse().unwrap_or(0);
        let sign = if exp_num < 0 { '-' } else { '+' };
        return format!("{}e{}{:02}", head, sign, exp_num.abs());
    }
    let mut text = format!("{:.6}", value);
    if text.contains('.') {
        while text.ends_with('0') {
            text.pop();
        }
        if text.ends_with('.') {
            text.pop();
        }
    }
    if text.is_empty() {
        "0".to_string()
    } else {
        text
    }
}

/// 造一个整数常量表达式。
pub fn make_number(value: i64, line: i32) -> Expr {
    Expr {
        kind: ExprKind::Number,
        number: value,
        line,
        ..Expr::default()
    }
}

/// 造一个浮点常量表达式。
pub fn make_float(value: f64, line: i32) -> Expr {
    Expr {
        kind: ExprKind::Float,
        real: value,
        is_float: true,
        line,
        ..Expr::default()
    }
}

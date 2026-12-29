//! LL(1) 前端的词法分析器：源码 → 记号流。
//!
//! 对应原先 `ll1/lexer.cpp`，识别标识符、整数、浮点、字符串、关键字与符号，
//! 并把 `{ … }`、`(* … *)`、`//` 到行尾当作注释跳过。

use crate::ast::{Token, TokKind};
use crate::detail::{ident_part, ident_start, is_keyword, line_error};

/// 词法分析：把源码切成记号流。
///
/// 认：标识符 / 整数 / 浮点（`3.14`、`.5`、`1e3`）/ `"字符串"`（支持 `\" \\ \n \t` 转义）/
/// 关键字 / 符号；`{ … }`、`(* … *)` 与 `//` 到行尾都是注释。
///
/// # Errors
///
/// 注释未闭合、字符串未闭合、非法转义或认不出的字符时返回 `Err(中文说明)`；
/// 成功时记号流末尾恒有一个 `TokKind::End`。
pub fn tokenize(source: &str) -> Result<Vec<Token>, String> {
    let chars: Vec<char> = source.chars().collect();
    let mut tokens: Vec<Token> = Vec::new();
    let mut i = 0usize;
    let mut line: i32 = 1;
    while i < chars.len() {
        let c = chars[i];
        if c == '\n' {
            line += 1;
            i += 1;
            continue;
        }
        if c == ' ' || c == '\t' || c == '\r' {
            i += 1;
            continue;
        }
        if c == '{' {
            // 花括号注释：一直吃到 } 或文件尾。
            i += 1;
            while i < chars.len() && chars[i] != '}' {
                if chars[i] == '\n' {
                    line += 1;
                }
                i += 1;
            }
            if i >= chars.len() {
                return Err(line_error(line, "注释 { 没有闭合"));
            }
            i += 1;
            continue;
        }
        if c == '(' && chars.get(i + 1) == Some(&'*') {
            // (* ... *) 注释：一直吃到 *) 或文件尾。
            i += 2;
            let mut closed = false;
            while i + 1 < chars.len() {
                if chars[i] == '*' && chars[i + 1] == ')' {
                    closed = true;
                    break;
                }
                if chars[i] == '\n' {
                    line += 1;
                }
                i += 1;
            }
            if !closed {
                return Err(line_error(line, "注释 (* 没有闭合"));
            }
            i += 2;
            continue;
        }
        if c == '/' && chars.get(i + 1) == Some(&'/') {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if ident_start(c) {
            let start = i;
            while i < chars.len() && ident_part(chars[i]) {
                i += 1;
            }
            let text: String = chars[start..i].iter().collect();
            tokens.push(Token {
                kind: if is_keyword(&text) {
                    TokKind::Keyword
                } else {
                    TokKind::Ident
                },
                text,
                line,
                ..Token::default()
            });
            continue;
        }
        if c.is_ascii_digit() || (c == '.' && chars.get(i + 1).is_some_and(char::is_ascii_digit)) {
            let start = i;
            let mut is_float = false;
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            if chars.get(i) == Some(&'.') {
                is_float = true;
                i += 1;
                while i < chars.len() && chars[i].is_ascii_digit() {
                    i += 1;
                }
            }
            if matches!(chars.get(i), Some('e') | Some('E')) {
                let mut j = i + 1;
                if matches!(chars.get(j), Some('+') | Some('-')) {
                    j += 1;
                }
                if chars.get(j).is_some_and(char::is_ascii_digit) {
                    is_float = true;
                    i = j;
                    while i < chars.len() && chars[i].is_ascii_digit() {
                        i += 1;
                    }
                }
            }
            let text: String = chars[start..i].iter().collect();
            let real = if is_float {
                text.parse::<f64>().unwrap_or(0.0)
            } else {
                0.0
            };
            let number = if is_float {
                real as i64
            } else {
                text.parse::<i64>().unwrap_or(0)
            };
            tokens.push(Token {
                kind: TokKind::Number,
                text,
                number,
                real,
                is_float,
                line,
            });
            continue;
        }
        if c == '"' {
            i += 1;
            let mut text = String::new();
            let mut closed = false;
            while i < chars.len() {
                let ch = chars[i];
                if ch == '"' {
                    closed = true;
                    i += 1;
                    break;
                }
                if ch == '\n' {
                    break;
                }
                if ch == '\\' {
                    if let Some(next) = chars.get(i + 1) {
                        match next {
                            'n' => text.push('\n'),
                            't' => text.push('\t'),
                            '"' => text.push('"'),
                            '\\' => text.push('\\'),
                            _ => return Err(line_error(line, &format!("字符串里不认的转义：\\{}", next))),
                        }
                        i += 2;
                        continue;
                    }
                }
                text.push(ch);
                i += 1;
            }
            if !closed {
                return Err(line_error(line, "字符串字面量没有闭合"));
            }
            tokens.push(Token {
                kind: TokKind::Text,
                text,
                line,
                ..Token::default()
            });
            continue;
        }
        let two: String = chars[i..].iter().take(2).collect();
        if matches!(two.as_str(), ":=" | "<=" | ">=" | "<>") {
            tokens.push(Token {
                kind: TokKind::Symbol,
                text: two,
                line,
                ..Token::default()
            });
            i += 2;
            continue;
        }
        if "+-*/%=<>()[];:.,".contains(c) {
            tokens.push(Token {
                kind: TokKind::Symbol,
                text: c.to_string(),
                line,
                ..Token::default()
            });
            i += 1;
            continue;
        }
        return Err(line_error(line, &format!("认不出的字符：{}", c)));
    }
    tokens.push(Token {
        kind: TokKind::End,
        line,
        ..Token::default()
    });
    Ok(tokens)
}

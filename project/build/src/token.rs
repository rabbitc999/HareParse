//! token.rs —— Token 类型与词法单元（Rust 产物）
//!
//! 由 HareParse 自动生成，请勿手工修改。
//!
//! 目标语言是 Rust（只用标准库，没有第三方依赖）：
//!   - Token 类型是一组 `i32` 常量（`TOKEN_<名字>`），`TOKEN_NAMES` 是名字表；
//!   - `value` 的类型由文法的 `%value_type` / `%union` 决定；两者都没写时是
//!     `i64`（词法器给出数字，其它 Token 给 0）；
//!   - 语义值**按值拷贝**，所以语义值类型要满足 `Copy + Default + Debug`
//!     （`i64` / `f64` / `bool` 这类标量天然满足；`%union` 生成的
//!     `ParserValue` 会 `#[derive(Clone, Copy, Default, Debug)]`）；
//!   - 与 Java / C# 产物逐项对齐：类型名用 PascalCase（Token / Parser /
//!     ParserError / Tree），方法名沿用同一套写法（`token_name` 等按 Rust
//!     的 snake_case 习惯）。


#![allow(dead_code, non_snake_case, unused_variables, unused_mut)]
#![allow(unused_imports, unused_assignments, unused_parens)]
#![allow(non_upper_case_globals)]

/// `STRING` 对应的 Token 类型编号。
pub const TOKEN_STRING: i32 = 0;
/// `NUMBER` 对应的 Token 类型编号。
pub const TOKEN_NUMBER: i32 = 1;
/// `VARIABLE` 对应的 Token 类型编号。
pub const TOKEN_VARIABLE: i32 = 2;
/// `CONST` 对应的 Token 类型编号。
pub const TOKEN_CONST: i32 = 3;
/// `VAR` 对应的 Token 类型编号。
pub const TOKEN_VAR: i32 = 4;
/// `PROCEDURE` 对应的 Token 类型编号。
pub const TOKEN_PROCEDURE: i32 = 5;
/// `BEGIN` 对应的 Token 类型编号。
pub const TOKEN_BEGIN: i32 = 6;
/// `END` 对应的 Token 类型编号。
pub const TOKEN_END: i32 = 7;
/// `IF` 对应的 Token 类型编号。
pub const TOKEN_IF: i32 = 8;
/// `THEN` 对应的 Token 类型编号。
pub const TOKEN_THEN: i32 = 9;
/// `WHILE` 对应的 Token 类型编号。
pub const TOKEN_WHILE: i32 = 10;
/// `DO` 对应的 Token 类型编号。
pub const TOKEN_DO: i32 = 11;
/// `CALL` 对应的 Token 类型编号。
pub const TOKEN_CALL: i32 = 12;
/// `READ` 对应的 Token 类型编号。
pub const TOKEN_READ: i32 = 13;
/// `WRITE` 对应的 Token 类型编号。
pub const TOKEN_WRITE: i32 = 14;
/// `READ2` 对应的 Token 类型编号。
pub const TOKEN_READ2: i32 = 15;
/// `WRITE2` 对应的 Token 类型编号。
pub const TOKEN_WRITE2: i32 = 16;
/// `ODD` 对应的 Token 类型编号。
pub const TOKEN_ODD: i32 = 17;
/// `ASSIGN` 对应的 Token 类型编号。
pub const TOKEN_ASSIGN: i32 = 18;
/// `EQ` 对应的 Token 类型编号。
pub const TOKEN_EQ: i32 = 19;
/// `NEQ` 对应的 Token 类型编号。
pub const TOKEN_NEQ: i32 = 20;
/// `NEQ2` 对应的 Token 类型编号。
pub const TOKEN_NEQ2: i32 = 21;
/// `LE` 对应的 Token 类型编号。
pub const TOKEN_LE: i32 = 22;
/// `GE` 对应的 Token 类型编号。
pub const TOKEN_GE: i32 = 23;
/// `LT` 对应的 Token 类型编号。
pub const TOKEN_LT: i32 = 24;
/// `GT` 对应的 Token 类型编号。
pub const TOKEN_GT: i32 = 25;
/// `PLUS` 对应的 Token 类型编号。
pub const TOKEN_PLUS: i32 = 26;
/// `MINUS` 对应的 Token 类型编号。
pub const TOKEN_MINUS: i32 = 27;
/// `STAR` 对应的 Token 类型编号。
pub const TOKEN_STAR: i32 = 28;
/// `SLASH` 对应的 Token 类型编号。
pub const TOKEN_SLASH: i32 = 29;
/// `LPAREN` 对应的 Token 类型编号。
pub const TOKEN_LPAREN: i32 = 30;
/// `RPAREN` 对应的 Token 类型编号。
pub const TOKEN_RPAREN: i32 = 31;
/// `COMMA` 对应的 Token 类型编号。
pub const TOKEN_COMMA: i32 = 32;
/// `SEMI` 对应的 Token 类型编号。
pub const TOKEN_SEMI: i32 = 33;
/// `DOT` 对应的 Token 类型编号。
pub const TOKEN_DOT: i32 = 34;
/// 无效 / 未知 Token 的类型编号。
pub const TOKEN_INVALID: i32 = 35;

/// Token 名称表：下标就是 Token 类型的值（末尾多一个 INVALID）。
pub const TOKEN_NAMES: [&str; 36] = [
    "STRING",
    "NUMBER",
    "VARIABLE",
    "CONST",
    "VAR",
    "PROCEDURE",
    "BEGIN",
    "END",
    "IF",
    "THEN",
    "WHILE",
    "DO",
    "CALL",
    "READ",
    "WRITE",
    "READ2",
    "WRITE2",
    "ODD",
    "ASSIGN",
    "EQ",
    "NEQ",
    "NEQ2",
    "LE",
    "GE",
    "LT",
    "GT",
    "PLUS",
    "MINUS",
    "STAR",
    "SLASH",
    "LPAREN",
    "RPAREN",
    "COMMA",
    "SEMI",
    "DOT",
    "INVALID",
];
/// 返回 Token 名称到别名的映射（用于错误提示与调试输出）。
pub fn token_aliases() -> std::collections::HashMap<&'static str, &'static str> {
    std::collections::HashMap::from([
    ])
}


/// 词法单元：类型 + 词素 + 语义值 + 行列号。
#[derive(Clone, Debug)]
pub struct Token
{
    /// Token 类型（`TOKEN_*` 常量）。
    pub kind: i32,
    /// Token 词素。
    pub text: String,
    /// Token 语义值（`%value_type` / `%union` 决定类型；没写时是 `i64`）。
    pub value: i64,
    /// 词素起始行号（1 起）。
    pub line: u32,
    /// 词素起始列号（1 起）。
    pub column: u32,
    /// 词素起点的 UTF-8 字节偏移（0 起）。
    pub offset: u32,
}

impl Token
{
    /// 建一个空 Token（类型 `TOKEN_INVALID`、词素空串、位置 1:1）。
    pub fn new() -> Token
    {
        Token {
            kind: TOKEN_INVALID,
            text: String::new(),
            value: Default::default(),
            line: 1,
            column: 1,
            offset: 0,
        }
    }

    /// 建一个只带类型的 Token。
    pub fn with_kind(kind: i32) -> Token
    {
        let mut item = Token::new();
        item.kind = kind;
        item
    }

    /// 建一个带类型 / 词素 / 位置的 Token。
    pub fn at(kind: i32, text: &str, line: u32, column: u32) -> Token
    {
        Token {
            kind,
            text: text.to_string(),
            value: Default::default(),
            line,
            column,
            offset: 0,
        }
    }

    /// 取 Token 类型名；越界返回 `"INVALID"`。
    pub fn token_name(kind: i32) -> &'static str
    {
        // 1) 负数或超出名字表范围的类型值统一用 .get() 转成 Option，绝不裸下标。
        match TOKEN_NAMES.get(kind as usize)
        {
            Some(&name) => name,
            None => "INVALID",
        }
    }

    /// 取 Token 的显示文本：优先词素，没有词素时退回类型名。
    pub fn token_text(item: &Token) -> String
    {
        // 1) 词素非空优先展示原文；否则展示类型名，保证返回可读文本。
        if !item.text.is_empty()
        {
            return item.text.clone();
        }
        Token::token_name(item.kind).to_string()
    }
}

impl Default for Token
{
    fn default() -> Token
    {
        Token::new()
    }
}

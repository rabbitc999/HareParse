//! parser.rs —— LEX(词法模式) 解析器（Rust 产物）
//!
//! 由 HareParse 自动生成，请勿手工修改。
//!
//! 目标语言是 Rust（计算全用标准库；词法正则用官方的 `regex` crate）：
//!   - 语义动作按 Rust 表达式翻译：`$$` 写 `result.value`，`$1` 读
//!     `values[0]`（LR 归约）/ `values[1]`（LL 展开），与 Python / Java / C#
//!     目标的展开方式一致；
//!   - 语义值类型由 `%value_type` 决定（原样填进产物）、`%union` 会生成一个
//!     带成员字段的结构体 `ParserValue`；两者都没写时是 `i64`。语义值**按值
//!     拷贝**，所以它要满足 `Copy + Default + Debug`；
//!   - `%code … %endcode` 的正文插在本文件 `use` 之后（文件级）；
//!   - `%class_body` … `%endbody` 的正文插成一段 `impl Parser { ... }`（放辅助
//!     方法 / 关联函数）；`%epilogue` 贴到本文件末尾；`%main` 替换 main.rs 的
//!     演示体；
//!   - 没有 `%destructor`（Rust 的语义值按值拷贝、由所有权回收）；
//!   - 词法 / 语法表都是生成期算好的常量，运行时只做查表。
//!
//! 典型用法（公开 API 返回 `ParseResult`，失败携带 `ParserFailure`）：
//!
//!     let mut engine = Parser::new();
//!     match engine.run_text("1+2*3") {
//!         Ok(()) => println!("{:?}", engine.result()),
//!         Err(failure) => println!("{}", failure),
//!     }
//!
//! ``%tree`` 文法（只做语法分析并生成具体语法树）：
//!
//!     if let Ok(tree) = Parser::new().parse_tree("1+2*3") { tree.print(); }


#![allow(dead_code, non_snake_case, unused_variables, unused_mut)]
#![allow(unused_imports, unused_assignments, unused_parens)]
#![allow(non_upper_case_globals)]

// 词法用生成期 DFA 表，产物不依赖 `regex` crate。
use crate::token::*;




// ============================================================
// 状态码 / 容量常量（数值与其它目标一致）
// ============================================================

pub const STATUS_OK: i32 = 0;
pub const STATUS_ERR_LEXER: i32 = -22;
pub const STATUS_ERR_LEX_UNTERMINATED: i32 = -28;
pub const STATUS_ERR_LEX_CHAR: i32 = -29;

/// 一次词法分析最多记录多少条错误（`%max_errors`）。
const MAX_ERRORS: usize = 8;

/// Token 个数（含 END）：与解析产物一致。
const _TERMINAL_COUNT: usize = 6;


/// 固定字面量词法规则（按长度降序；第 4 张表说明该字面量以
/// 空白 / \b 通配开头，跳空白时要先看它能不能命中）。
static _LEX_RULES_TEXT: &[&str] = &[
    ];
static _LEX_RULES_TYPE: &[i32] = &[
    ];
static _LEX_RULES_LENGTH: &[i32] = &[
    ];
static _LEX_RULES_BLANK: &[i32] = &[
    ];
/// 词法声明序（%commit 与 Token 同长度时比较「谁先声明」）。
static _LEX_RULES_ORDER: &[i32] = &[
    ];
/// 取 Token 前跳过的空白字符（%space；空串表示一个都不跳过）。
static _LEX_SKIP_CHARS: &str = " \t\n\u{b}\u{c}\r";

/// 字符类个数（所有正则合起来的划分，转移表按它展平）。
const _LEX_CLASS_COUNT: usize = 15;

/// 0..255 的字节 → 字符类（DFA 模式只编译 ASCII 等价子集，按字节直接查表）。
static _LEX_CLASS_MAP: &[u16] = &[
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    1,
    1,
    2,
    2,
    3,
    4,
    4,
    4,
    4,
    4,
    4,
    4,
    4,
    4,
    4,
    4,
    4,
    4,
    4,
    4,
    4,
    4,
    4,
    5,
    6,
    6,
    6,
    6,
    6,
    6,
    6,
    6,
    6,
    6,
    6,
    6,
    6,
    6,
    6,
    7,
    7,
    7,
    7,
    7,
    7,
    7,
    7,
    7,
    7,
    8,
    8,
    8,
    8,
    8,
    8,
    8,
    9,
    9,
    9,
    9,
    9,
    9,
    9,
    9,
    9,
    9,
    9,
    9,
    9,
    9,
    9,
    9,
    9,
    9,
    9,
    9,
    9,
    9,
    9,
    9,
    9,
    9,
    10,
    10,
    10,
    10,
    11,
    12,
    13,
    13,
    13,
    13,
    13,
    13,
    13,
    13,
    13,
    13,
    13,
    13,
    13,
    13,
    13,
    13,
    13,
    13,
    13,
    13,
    13,
    13,
    13,
    13,
    13,
    13,
    14,
    14,
    14,
    14,
    14,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    14,
    14,
    14,
    14,
    14,
    14,
    14,
    14,
    14,
    14,
    14,
    14,
    14,
    14,
    14,
    14,
    14,
    14,
    14,
    14,
    14,
    14,
    14,
    14,
    14,
    14,
    14,
    14,
    14,
    14,
    0,
    14,
    14,
    14,
    14,
    14,
    14,
    14,
    14,
    14,
    14,
    14,
    14,
    14,
    14,
    14,
    0,
    14,
    14,
    14,
    14,
    0,
    0,
    0,
    0,
    14,
    14,
    14,
    14,
    0,
    0,
    0,
];

/// %token regex 的元信息：Token 类型 / 声明序。
const _REGEX_COUNT: usize = 2;
static _REGEX_TYPES: &[i32] = &[
    TOKEN_ID,
    TOKEN_NUM,
];
static _REGEX_ORDERS: &[i32] = &[
    1,
    0,
];
/// %commit / %trivia：类型 / 别名 / skip / 声明序。
static _COMMIT_TYPES: &[&str] = &[
    "skip",
];
static _COMMIT_ALIASES: &[&str] = &[
    "",
];
static _COMMIT_SKIPS: &[bool] = &[
    true,
];
static _COMMIT_ORDERS: &[i32] = &[
    2,
];
const _COMMIT_COUNT: usize = 1;
/// Regex · ID：slot 0
static S_LEX_TOKEN0_TRANS: &[u16] = &[
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    2,
    1,
    2,
    1,
    2,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    2,
    1,
    2,
    1,
    2,
    1,
    2,
    1,
];
static S_LEX_TOKEN0_ACCEPT: &[u8] = &[
    0,
    0,
    1,
];

/// Regex · NUM：slot 1
static S_LEX_TOKEN1_TRANS: &[u16] = &[
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    2,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    2,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
];
static S_LEX_TOKEN1_ACCEPT: &[u8] = &[
    0,
    0,
    1,
];

/// Identifier · 标识符：slot 0
static S_LEX_IDENTIFIER_TRANS: &[u16] = &[
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    2,
    1,
    2,
    1,
    2,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    2,
    1,
    2,
    1,
    2,
    1,
    2,
    1,
];
static S_LEX_IDENTIFIER_ACCEPT: &[u8] = &[
    0,
    0,
    1,
];

/// Commit · commit #0：slot 0
static S_LEX_COMMIT0_TRANS: &[u16] = &[
    1,
    2,
    1,
    2,
    1,
    2,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    2,
    1,
    2,
    1,
    2,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
    1,
];
static S_LEX_COMMIT0_ACCEPT: &[u8] = &[
    0,
    0,
    1,
];

/// 按 (规则种类, 规则号) 取一张 DFA 的转移表与接受表。
/// kind：0 = %token regex，1 = %identifier，2 = %commit。
fn _lex_dfa_table(kind: u8, index: usize) -> (&'static [u16], &'static [u8])
{
    match (kind, index)
    {
        (0, 0) => (S_LEX_TOKEN0_TRANS, S_LEX_TOKEN0_ACCEPT),
        (0, 1) => (S_LEX_TOKEN1_TRANS, S_LEX_TOKEN1_ACCEPT),
        (1, 0) => (S_LEX_IDENTIFIER_TRANS, S_LEX_IDENTIFIER_ACCEPT),
        (2, 0) => (S_LEX_COMMIT0_TRANS, S_LEX_COMMIT0_ACCEPT),
        _ => (&[], &[]),
    }
}


/// 取状态码的名字（如 `"Ok"` / `"ErrLexer"`）。
pub fn status_name(status: i32) -> &'static str
{
    match status
    {
        STATUS_OK => "Ok",
        STATUS_ERR_LEXER => "ErrLexer",
        STATUS_ERR_LEX_UNTERMINATED => "ErrLexUnterminated",
        STATUS_ERR_LEX_CHAR => "ErrLexChar",
        _ => "Unknown",
    }
}

/// 一条词法错误。
#[derive(Clone, Debug)]
pub struct ParserError
{
    pub code: i32,
    pub line: u32,
    pub column: u32,
    pub message: String,
}

impl ParserError
{
    fn new(code: i32, line: u32, column: u32, message: &str) -> ParserError
    {
        ParserError {
            code,
            line,
            column,
            message: message.to_string(),
        }
    }
}

impl std::fmt::Display for ParserError
{
    fn fmt(&self, out: &mut std::fmt::Formatter) -> std::fmt::Result
    {
        write!(
            out,
            "第 {} 行第 {} 列：{}",
            self.line, self.column, self.message
        )
    }
}

/// 一次词法分析失败：主状态码 + 本次累积的全部错误。
#[derive(Clone, Debug)]
pub struct ParserFailure
{
    /// 主状态码（`STATUS_ERR_*`）。
    pub status: i32,
    /// 本次词法分析累积的错误。
    pub errors: Vec<ParserError>,
}

impl ParserFailure
{
    /// 首条错误（通常最有代表性）；没有记录时返回 `None`。
    pub fn first(&self) -> Option<&ParserError>
    {
        self.errors.first()
    }
}

impl std::fmt::Display for ParserFailure
{
    fn fmt(&self, out: &mut std::fmt::Formatter) -> std::fmt::Result
    {
        match self.first()
        {
            Some(error) => write!(out, "{}", error),
            None => write!(out, "词法分析失败：{}", status_name(self.status)),
        }
    }
}

impl std::error::Error for ParserFailure {}

/// 词法分析结果类型：成功 `Ok(Vec<Token>)`，失败 `Err(ParserFailure)`。
pub type ParseResult<T> = Result<T, ParserFailure>;

/// `%commit` 收集到的一条片段：行号 + 类型 + 原文。
#[derive(Clone, Debug)]
pub struct ParserCommit
{
    /// 片段起始行号（1 起）。
    pub line: i32,
    /// `%commit` 的类型名（缺省 `"default"`）。
    pub kind: String,
    /// 匹配到的原文（含字面量本身）。
    pub text: String,
    /// 片段起始列（1 起）。
    pub column: u32,
    /// UTF-8 字节偏移（0 起）。
    pub offset: u32,
}

/// 输入里的一个位置：行 / 列（1 起）+ UTF-8 字节偏移（0 起）。
#[derive(Clone, Copy, Debug, Default)]
pub struct ParserLocation
{
    /// 行号（1 起）。
    pub line: i32,
    /// 列号（1 起）。
    pub column: i32,
    /// UTF-8 字节偏移（0 起）。
    pub offset: i32,
}

/// 自定义错误提示：参数为错误码、行号、列号、默认文案，返回替换文案。
pub type ErrorFormatter = Box<dyn FnMut(i32, u32, u32, &str) -> String>;

/// `%mode lex` 的词法器：只有词法，没有分析表 / 分析栈 / 解析入口。
pub struct Parser
{
    errors: Vec<ParserError>,
    error_formatter: Option<ErrorFormatter>,
    input: Vec<char>,
    /// 原始输入文本：词法正则走官方的 `regex`（以**字节**定位），
    /// 表里存的是字符，所以这里再留一份原文给 `lex_regex_match` 用。
    text: String,
    text_pos: usize,
    line: u32,
    column: u32,
    byte_pos: usize,
    lexeme: String,
    commits: Vec<ParserCommit>,
}

impl Parser
{
    /// 建一个词法器。
    pub fn new() -> Parser
    {
        Parser {
            errors: Vec::new(),
            error_formatter: None,
            input: Vec::new(),
            text: String::new(),
            text_pos: 0,
            line: 1,
            column: 1,
            byte_pos: 0,
            lexeme: String::new(),
            commits: Vec::new(),
        }
    }

    /// 本次词法分析累积的错误。
    pub fn errors(&self) -> &Vec<ParserError>
    {
        &self.errors
    }

    /// 最近一条错误；没有错误时返回 `None`。
    pub fn last_error(&self) -> Option<&ParserError>
    {
        self.errors.last()
    }

    /// `%commit` 收集到的片段（按出现顺序；没写 `%commit` 时恒为空）。
    pub fn commits(&self) -> &Vec<ParserCommit>
    {
        &self.commits
    }

    /// 当前词法位置：行 / 列 1 起 + UTF-8 字节偏移（0 起）。
    pub fn current_location(&self) -> ParserLocation
    {
        ParserLocation {
            line: self.line as i32,
            column: self.column as i32,
            offset: self.byte_pos as i32,
        }
    }

    /// 设置错误提示函数；None 恢复默认，配置跨解析保留。
    ///
    /// 参数 formatter 可捕获应用上下文；不得重入当前解析器。
    pub fn set_error_formatter(&mut self, formatter: Option<ErrorFormatter>)
    {
        self.error_formatter = formatter;
    }

    fn append_error(&mut self, mut item: ParserError)
    {
        if let Some(formatter) = self.error_formatter.as_mut() {
            item.message = formatter(item.code, item.line, item.column, &item.message);
        }
        self.errors.push(item);
    }

    fn set_error(&mut self, code: i32, line: u32, column: u32, message: &str)
    {
        if self.errors.len() >= MAX_ERRORS
        {
            return;
        }
        self.append_error(ParserError::new(code, line, column, message));
    }

    /// 把 `text` 切成 Token 列表（末尾带一个 `TOKEN_END`）。
    ///
    /// 成功返回 `Ok(Token 列表)`；失败返回 `Err(ParserFailure)`（详见 `errors()`）。
    pub fn tokenize(&mut self, text: &str) -> ParseResult<Vec<Token>>
    {
        self.errors.clear();
        self.input = text.chars().collect();
        self.text = text.to_string();
        self.text_pos = 0;
        self.line = 1;
        self.column = 1;
        self.byte_pos = 0;
        self.commits.clear();
        self.lexeme.clear();
        let mut tokens: Vec<Token> = Vec::new();
        loop
        {
            let mut item = Token::at(TOKEN_INVALID, "", self.line, self.column);
            let status = self.lex_next(&mut item);
            if status != STATUS_OK
            {
                let why = if status == STATUS_ERR_LEX_UNTERMINATED
                {
                    "字符串没有闭合"
                }
                else if status == STATUS_ERR_LEX_CHAR
                {
                    "认不出来的字符"
                }
                else
                {
                    "词法解析失败"
                };
                let code = if (status == STATUS_ERR_LEX_UNTERMINATED)
                    || (status == STATUS_ERR_LEX_CHAR)
                {
                    status
                }
                else
                {
                    STATUS_ERR_LEXER
                };
                let (line, column) = (item.line, item.column);
                self.set_error(code, line, column, why);
                return Err(ParserFailure {
                    status,
                    errors: self.errors.clone(),
                });
            }
            let done = item.kind == TOKEN_END;
            tokens.push(item);
            if done
            {
                break;
            }
        }
        Ok(tokens)
    }

    fn peek(&self, offset: usize) -> Option<char>
    {
        let index = self.text_pos.checked_add(offset)?;
        self.input.get(index).copied()
    }

    fn read_char(&mut self) -> char
    {
        let ch = self.input[self.text_pos];
        self.text_pos += 1;
        // UTF-8 字节偏移（与其它目标对齐）
        self.byte_pos += ch.len_utf8();
        if ch == '\n'
        {
            self.line += 1;
            self.column = 1;
        }
        else
        {
            self.column += 1;
        }
        ch
    }

    /// 取下一个词法单元。
    ///
    /// 顺序与 C 目标一致：跳过空白（`%space`）→ 双引号字符串 → `%token regex`
    /// 与固定字面量一起做最长匹配（字面量优先）→ 数字 → 标识符。
    fn lex_next(&mut self, item: &mut Token) -> i32
    {
        // %commit 命中时是「吃掉这段原文（收进容器或丢掉）再继续取 Token」，
        // 不是 Token，所以整段套一个循环。
        loop
        {
        while lex_is_skip_char(self.peek(0))
        {
            // 空白也可能是 Token（%token NL "\n" / %token SP "\b"）：
            // 命中以空白开头的字面量就停手，交给词法匹配
            if lex_blank_rule_hit(&self.input, self.text_pos)
            {
                break;
            }
            self.read_char();
        }
        // 位置在跳完空白之后再定（与其它目标的列号一致）
        item.line = self.line;
        item.column = self.column;
        item.offset = self.byte_pos as u32;
        if self.peek(0).is_none()
        {
            item.kind = TOKEN_END;
            return STATUS_OK;
        }

        // 内建双引号字符串：词法阶段完成反转义，结果就是语义值。
        if self.peek(0) == Some('"')
        {
            self.lexeme.clear();
            self.read_char();
            while (self.peek(0).is_some()) && (self.peek(0) != Some('"'))
            {
                let mut ch = self.read_char();
                if ch == '\\'
                {
                    let escaped = self.read_char();
                    ch = match escaped
                    {
                        'n' => '\n',
                        'r' => '\r',
                        't' => '\t',
                        '\\' => '\\',
                        '"' => '"',
                        _ => return STATUS_ERR_LEXER,
                    };
                }
                self.lexeme.push(ch);
            }
            if self.peek(0) != Some('"')
            {
                return STATUS_ERR_LEX_UNTERMINATED;
            }
            self.read_char();
            item.kind = TOKEN_STRING;
            item.text = self.lexeme.clone();
            item.value = value_from_text(TOKEN_STRING, &self.lexeme);
            return STATUS_OK;
        }


        // 固定字面量与 %token regex 一起做最长匹配，字面量优先。
        let mut best_length = 0usize;
        let mut best_kind = TOKEN_INVALID;
        let mut best_from_regex = false;
        let mut best_wildcard = false;
        let mut best_text = String::new();
        let mut best_order = 0i32;
        let match_start = self.text_pos;
        for (rule_index, rule_text) in _LEX_RULES_TEXT.iter().enumerate()
        {
            let rule_length = _LEX_RULES_LENGTH[rule_index] as usize;
            if !lex_rule_hit(rule_text, &self.input, match_start)
            {
                continue;
            }
            let last = rule_text.chars().last();
            let next = self.peek(rule_length);
            if is_word(last) && is_word(next)
            {
                continue;
            }
            if rule_length > best_length
            {
                best_length = rule_length;
                best_kind = _LEX_RULES_TYPE[rule_index];
                best_from_regex = false;
                best_wildcard = rule_text.contains(BLANK_WILDCARD);
                best_text = rule_text.to_string();
                best_order = _LEX_RULES_ORDER[rule_index];
            }
        }
        // %token regex：每条规则一张 DFA 表，扫一遍取最长接受前缀。
        // 同长度时按词法声明序（先声明优先），与 regex 那条路径一致。
        for (regex_index, token_kind) in _REGEX_TYPES.iter().enumerate()
        {
            let (trans, accept) = _lex_dfa_table(0, regex_index);
            let matched = lex_dfa_scan(trans, accept, &self.text, self.byte_pos);
            if matched > best_length
            {
                best_length = matched;
                best_kind = *token_kind;
                best_from_regex = true;
                best_order = _REGEX_ORDERS[regex_index];
            }
        }

        // %commit：与 Token 规则共用最长匹配；同长度按声明序，先声明优先。
        // skip 命中直接丢掉（不算 Token）。
        let mut commit_length = 0usize;
        let mut commit_index = 0usize;
        for index in 0.._COMMIT_COUNT
        {
            let (trans, accept) = _lex_dfa_table(2, index);
            let matched = lex_dfa_scan(trans, accept, &self.text, self.byte_pos);
            if matched > commit_length
            {
                commit_length = matched;
                commit_index = index;
            }
        }
        if (commit_length != 0)
            && ((commit_length > best_length)
                || ((commit_length == best_length)
                    && ((best_kind == TOKEN_INVALID)
                        || (_COMMIT_ORDERS[commit_index] < best_order))))
        {
            if !_COMMIT_SKIPS[commit_index]
                && self.commits.last().map_or(true, |last| last.offset < item.offset)
            {
                self.commits.push(ParserCommit {
                    line: item.line as i32,
                    column: item.column,
                    offset: item.offset,
                    kind: _COMMIT_TYPES[commit_index].to_string(),
                    text: self.input[match_start..match_start + commit_length]
                        .iter()
                        .collect(),
                });
            }
            for _ in 0..commit_length
            {
                self.read_char();
            }
            continue;
        }

        if best_kind != TOKEN_INVALID
        {
            for _ in 0..best_length
            {
                self.read_char();
            }
            item.kind = best_kind;
            if best_from_regex || best_wildcard
            {
                self.lexeme = self.input[match_start..match_start + best_length]
                    .iter()
                    .collect();
                item.text = self.lexeme.clone();
            }
            else
            {
                item.text = best_text;
            }
            item.value = value_from_text(item.kind, &item.text);
            return STATUS_OK;
        }


        // 小数点和指数决定浮点，后缀 d 决定 double；后缀 u 只用于整数。
        if is_digit(self.peek(0))
            || ((self.peek(0) == Some('.')) && is_digit(self.peek(1)))
        {
            let number_start = self.text_pos;
            let mut has_dot = false;
            let mut has_exponent = false;
            let mut suffix = '\0';
            while is_digit(self.peek(0))
            {
                self.read_char();
            }
            if self.peek(0) == Some('.')
            {
                has_dot = true;
                self.read_char();
                while is_digit(self.peek(0))
                {
                    self.read_char();
                }
            }
            if matches!(self.peek(0), Some('e') | Some('E'))
            {
                has_exponent = true;
                self.read_char();
                if matches!(self.peek(0), Some('+') | Some('-'))
                {
                    self.read_char();
                }
                if !is_digit(self.peek(0))
                {
                    return STATUS_ERR_LEXER;
                }
                while is_digit(self.peek(0))
                {
                    self.read_char();
                }
            }
            if is_alpha(self.peek(0))
            {
                suffix = self.read_char();
            }
            if is_alpha(self.peek(0))
            {
                return STATUS_ERR_LEXER;
            }
            let mut lexeme: String = self.input[number_start..self.text_pos].iter().collect();
            if suffix != '\0'
            {
                lexeme.pop();
            }
            let mut number_long: i64 = 0;
            let mut number_double: f64 = 0.0;
            let mut is_float = false;
            let mut ok = false;
            if (suffix == 'u') || (suffix == 'U')
            {
                if has_dot || has_exponent
                {
                    return STATUS_ERR_LEXER;
                }
                if let Ok(value) = lexeme.parse::<i64>()
                {
                    if (value >= 0) && (value <= 0xFFFF_FFFF)
                    {
                        number_long = value;
                        ok = true;
                    }
                }
            }
            else if (suffix == 'd') || (suffix == 'D')
            {
                if !has_dot && !has_exponent
                {
                    return STATUS_ERR_LEXER;
                }
                if let Ok(value) = lexeme.parse::<f64>()
                {
                    number_double = value;
                    is_float = true;
                    ok = true;
                }
            }
            else if suffix != '\0'
            {
                return STATUS_ERR_LEXER;
            }
            else if has_dot || has_exponent
            {
                if let Ok(value) = lexeme.parse::<f64>()
                {
                    number_double = value;
                    is_float = true;
                    ok = true;
                }
            }
            else if let Ok(value) = lexeme.parse::<i64>()
            {
                if (value >= -2147483648) && (value <= 2147483647)
                {
                    number_long = value;
                    ok = true;
                }
            }
            if !ok
            {
                return STATUS_ERR_LEXER;
            }
            self.lexeme = lexeme.clone();
            item.kind = TOKEN_NUMBER;
            item.text = lexeme;
            item.value = value_from_number(
                if is_float
                {
                    number_double
                }
                else
                {
                    number_long as f64
                },
                is_float,
            );
            return STATUS_OK;
        }


        // 标识符：%identifier 的 DFA（命中关键字时换成关键字 Token）。
        let (ident_trans, ident_accept) = _lex_dfa_table(1, 0);
        let ident_length =
            lex_dfa_scan(ident_trans, ident_accept, &self.text, self.byte_pos);
        if ident_length > 0
        {
            let ident_start = self.text_pos;
            for _ in 0..ident_length
            {
                self.read_char();
            }
            self.lexeme = self.input[ident_start..self.text_pos].iter().collect();
            let keyword = keyword_type(&self.lexeme);
            item.kind = if keyword != TOKEN_INVALID
            {
                keyword
            }
            else
            {
                TOKEN_VARIABLE
            };
            item.text = self.lexeme.clone();
            item.value = value_from_text(item.kind, &self.lexeme);
            return STATUS_OK;
        }


        // 一条规则都没命中：认不出来的字符（细分码，与其它目标一致）
        return STATUS_ERR_LEX_CHAR;
        }
    }

}

// ============================================================
// 模块级辅助函数（词法 DFA / 语义值转换 / 关键字表）
// ============================================================


/// 字面量里的 `\b` 占位符（生成期写成 0x1F）：命中任意一个空白字符。
const BLANK_WILDCARD: char = '\u{1f}';

fn is_digit(ch: Option<char>) -> bool
{
    matches!(ch, Some('0'..='9'))
}

fn is_alpha(ch: Option<char>) -> bool
{
    matches!(ch, Some('a'..='z') | Some('A'..='Z'))
}

fn is_alnum(ch: Option<char>) -> bool
{
    is_alpha(ch) || is_digit(ch)
}

fn is_word(ch: Option<char>) -> bool
{
    is_alnum(ch) || matches!(ch, Some('_'))
}

fn is_space(ch: Option<char>) -> bool
{
    matches!(
        ch,
        Some(' ') | Some('\t') | Some('\n') | Some('\u{b}') | Some('\u{c}') | Some('\r')
    )
}

/// 固定字面量命中判断（规则里的 0x1F 是 `\b`）。
fn lex_rule_hit(rule: &str, text: &[char], start: usize) -> bool
{
    for (offset, ch) in rule.chars().enumerate()
    {
        let probe = text.get(start + offset).copied();
        if ch == BLANK_WILDCARD
        {
            if !is_space(probe)
            {
                return false;
            }
        }
        else if probe != Some(ch)
        {
            return false;
        }
    }
    true
}

/// 当前位置能不能开始一个以空白 / `\b` 通配开头的固定字面量。
fn lex_blank_rule_hit(text: &[char], start: usize) -> bool
{
    for index in 0.._LEX_RULES_TEXT.len()
    {
        if (_LEX_RULES_BLANK[index] == 1)
            && lex_rule_hit(_LEX_RULES_TEXT[index], text, start)
        {
            return true;
        }
    }
    false
}

/// 这个字符在取 Token 前要不要跳过（`%space` 决定的空白集合）。
fn lex_is_skip_char(ch: Option<char>) -> bool
{
    matches!(ch, Some(value) if _LEX_SKIP_CHARS.contains(value))
}


/// 一个字节落在哪个字符类（生成期按所有正则的区间表切好的划分）。
/// DFA 模式只编译 ASCII 等价子集，字节值直接查表即可。
fn lex_dfa_class(byte: u8) -> usize
{
    if (byte as usize) < _LEX_CLASS_MAP.len()
    {
        _LEX_CLASS_MAP[byte as usize] as usize
    }
    else
    {
        0
    }
}

/// 从 `start`（UTF-8 字节偏移）起按一张 DFA 走表，返回最长接受前缀的
/// **字符数**（0 表示这个位置匹配不上）。转移表状态 × 字符类展平。
fn lex_dfa_scan(trans: &[u16], accept: &[u8], text: &str, start: usize) -> usize
{
    let bytes = text.as_bytes();
    if trans.is_empty() || accept.is_empty()
    {
        return 0;
    }
    let mut state = 0usize;
    let mut matched_bytes = 0usize;
    let mut cursor = start;
    while cursor < bytes.len()
    {
        let cls = lex_dfa_class(bytes[cursor]);
        let idx = state * _LEX_CLASS_COUNT + cls;
        if idx >= trans.len()
        {
            break;
        }
        let target = trans[idx] as usize;
        if target == 0
        {
            break;
        }
        state = target;
        cursor += 1;
        if state < accept.len() && accept[state] != 0
        {
            matched_bytes = cursor - start;
        }
    }
    if matched_bytes == 0
    {
        return 0;
    }
    // 接受前缀按字节推进，换算成字符数（ASCII 子集里字节数 == 字符数）。
    text.get(start..start + matched_bytes).map_or(0, |part| part.chars().count())
}


/// 把 Token 词素转成语义值（按 %value_type / %union 生成）。
fn value_from_text(kind: i32, text: &str) -> i64
{
    let _ = text;
    Default::default()
}

/// 把数字词素转成语义值（按 %value_type / %union 生成）。
fn value_from_number(number: f64, is_float: bool) -> i64
{
    let _ = is_float;
    number as i64
}


/// 关键字查表：命中返回对应 Token 类型，否则 `TOKEN_INVALID`。
fn keyword_type(text: &str) -> i32
{
    match text
    {
        _ => TOKEN_INVALID,
    }
}




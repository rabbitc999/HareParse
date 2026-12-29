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

/// 解析 / 词法成功状态码。
pub const STATUS_OK: i32 = 0;
/// 词法或语法分析失败状态码。
pub const STATUS_ERR_LEXER: i32 = -22;
/// 字符串字面量未闭合状态码。
pub const STATUS_ERR_LEX_UNTERMINATED: i32 = -28;
/// 无法识别的字符状态码。
pub const STATUS_ERR_LEX_CHAR: i32 = -29;

/// 一次词法分析最多记录多少条错误（`%max_errors`）。
const MAX_ERRORS: usize = 8;

/// Token 个数（含 END）：与解析产物一致；查表时仅作生成期元信息。
const _TERMINAL_COUNT: usize = 6;


/// 固定字面量词法规则（按长度降序；第 4 张表说明该字面量以
/// 空白 / \b 通配开头，跳空白时要先看它能不能命中）。
static _LEX_RULES_TEXT: &[&str] = &[
    ];
/// 每条固定字面量规则对应的 Token 类型编号。
static _LEX_RULES_TYPE: &[i32] = &[
    ];
/// 每条固定字面量规则的字符长度。
static _LEX_RULES_LENGTH: &[i32] = &[
    ];
/// 该字面量是否以空白 / \b 通配开头（1 = 是，0 = 否）。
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
/// 一维长数组统一每行 25 项，便于阅读与 diff。
static _LEX_CLASS_MAP: &[u16] = &[
    0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 2, 2, 3, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4,
    4, 4, 4, 4, 4, 4, 4, 5, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 7, 7,
    7, 7, 7, 7, 7, 7, 7, 7, 8, 8, 8, 8, 8, 8, 8, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9,
    9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 10, 10, 10, 10, 11, 12, 13, 13, 13,
    13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 14, 14,
    14, 14, 14, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 14, 14, 14, 14, 14, 14,
    14, 14, 14, 14, 14, 14, 14, 14, 14, 14, 14, 14, 14, 14, 14, 14, 14, 14, 14, 14, 14, 14, 14, 14, 0,
    14, 14, 14, 14, 14, 14, 14, 14, 14, 14, 14, 14, 14, 14, 14, 0, 14, 14, 14, 14, 0, 0, 0, 0, 14,
    14, 14, 14, 0, 0, 0,
];

/// %token regex 的元信息：Token 类型 / 声明序。
const _REGEX_COUNT: usize = 2;
/// 每条 %token regex 对应的 Token 类型编号。
static _REGEX_TYPES: &[i32] = &[
    TOKEN_ID,
    TOKEN_NUM,
];
/// 每条 %token regex 在文法中的声明序（同长度时先声明优先）。
static _REGEX_ORDERS: &[i32] = &[
    1,
    0,
];
/// %commit / %trivia：类型 / 别名 / skip / 声明序。
/// 每条 %commit 的类型名（占位规则为空串）。
static _COMMIT_TYPES: &[&str] = &[
    "skip",
];
/// 每条 %commit 的别名（占位规则为空串）。
static _COMMIT_ALIASES: &[&str] = &[
    "",
];
/// 每条 %commit 命中后是否直接丢弃原文而不收集。
static _COMMIT_SKIPS: &[bool] = &[
    true,
];
/// 每条 %commit 在文法中的声明序。
static _COMMIT_ORDERS: &[i32] = &[
    2,
];
/// %commit 规则条数。
const _COMMIT_COUNT: usize = 1;
/// Regex · ID：slot 0
/// 转移表按状态 × 字符类展平成一维，每行 25 项；接受表同样每行 25 项。
static S_LEX_TOKEN0_TRANS: &[u16] = &[
    1, 1, 1, 1, 1, 1, 1, 1, 1, 2, 1, 2, 1, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 2, 1, 2, 1, 2, 1, 2, 1,
];
/// Regex · ID 的接受状态表（0 = 非接受，非 0 = 接受）。
static S_LEX_TOKEN0_ACCEPT: &[u8] = &[
    0, 0, 1,
];
/// Regex · ID 的陷阱状态号（死状态，进入即停止扫描）。
const S_LEX_TOKEN0_DEAD: usize = 1;

/// Regex · NUM：slot 1
/// 转移表按状态 × 字符类展平成一维，每行 25 项；接受表同样每行 25 项。
static S_LEX_TOKEN1_TRANS: &[u16] = &[
    1, 1, 1, 1, 1, 1, 1, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 2, 1, 1, 1, 1, 1, 1, 1,
];
/// Regex · NUM 的接受状态表（0 = 非接受，非 0 = 接受）。
static S_LEX_TOKEN1_ACCEPT: &[u8] = &[
    0, 0, 1,
];
/// Regex · NUM 的陷阱状态号（死状态，进入即停止扫描）。
const S_LEX_TOKEN1_DEAD: usize = 1;

/// Identifier · 标识符：slot 0
/// 转移表按状态 × 字符类展平成一维，每行 25 项；接受表同样每行 25 项。
static S_LEX_IDENTIFIER_TRANS: &[u16] = &[
    1, 1, 1, 1, 1, 1, 1, 1, 1, 2, 1, 2, 1, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 2, 1, 2, 1, 2, 1, 2, 1,
];
/// Identifier · 标识符 的接受状态表（0 = 非接受，非 0 = 接受）。
static S_LEX_IDENTIFIER_ACCEPT: &[u8] = &[
    0, 0, 1,
];
/// Identifier · 标识符 的陷阱状态号（死状态，进入即停止扫描）。
const S_LEX_IDENTIFIER_DEAD: usize = 1;

/// Commit · commit #0：slot 0
/// 转移表按状态 × 字符类展平成一维，每行 25 项；接受表同样每行 25 项。
static S_LEX_COMMIT0_TRANS: &[u16] = &[
    1, 2, 1, 2, 1, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 2, 1, 2, 1, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1,
];
/// Commit · commit #0 的接受状态表（0 = 非接受，非 0 = 接受）。
static S_LEX_COMMIT0_ACCEPT: &[u8] = &[
    0, 0, 1,
];
/// Commit · commit #0 的陷阱状态号（死状态，进入即停止扫描）。
const S_LEX_COMMIT0_DEAD: usize = 1;

/// 按 (规则种类, 规则号) 取一张 DFA 的转移表、接受表与陷阱状态号。
/// kind：0 = %token regex，1 = %identifier，2 = %commit。
fn _lex_dfa_table(kind: u8, index: usize) -> (&'static [u16], &'static [u8], usize)
{
    // 未匹配到 (kind, index) 时返回空表与 usize::MAX，交给调用方安全降级。
    match (kind, index)
    {
        (0, 0) => (S_LEX_TOKEN0_TRANS, S_LEX_TOKEN0_ACCEPT, S_LEX_TOKEN0_DEAD),
        (0, 1) => (S_LEX_TOKEN1_TRANS, S_LEX_TOKEN1_ACCEPT, S_LEX_TOKEN1_DEAD),
        (1, 0) => (S_LEX_IDENTIFIER_TRANS, S_LEX_IDENTIFIER_ACCEPT, S_LEX_IDENTIFIER_DEAD),
        (2, 0) => (S_LEX_COMMIT0_TRANS, S_LEX_COMMIT0_ACCEPT, S_LEX_COMMIT0_DEAD),
        _ => (&[], &[], usize::MAX),
    }
}


/// 取状态码的名字（如 `"Ok"` / `"ErrLexer"`）。
pub fn status_name(status: i32) -> &'static str
{
    // 只映射已知状态码，未知码统一返回 "Unknown"，不做数组下标查表。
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
    /// 错误码（`STATUS_ERR_*` 之一）。
    pub code: i32,
    /// 错误所在行号（1 起）。
    pub line: u32,
    /// 错误所在列号（1 起）。
    pub column: u32,
    /// 错误文案（可能已被 `ErrorFormatter` 改写）。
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

    // 记录一条错误，必要时先交给用户设置的错误提示函数改写文案。
    fn append_error(&mut self, mut item: ParserError)
    {
        if let Some(formatter) = self.error_formatter.as_mut() {
            item.message = formatter(item.code, item.line, item.column, &item.message);
        }
        self.errors.push(item);
    }

    // 单次解析的错误条数上限由 MAX_ERRORS 控制，超出后静默丢弃。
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
        // 1) 重置词法状态：字符缓冲、原文、行列与字节偏移、commit 与错误列表。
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
            // 2) 逐个取 Token；非零状态码立即转成 ParserFailure。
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
            // 3) 遇到 TOKEN_END 收尾，否则继续下一个词法单元。
            let done = item.kind == TOKEN_END;
            tokens.push(item);
            if done
            {
                break;
            }
        }
        Ok(tokens)
    }

    // 预读当前位置之后 offset 个字符；越界返回 None（用 checked_add 防止加法溢出）。
    fn peek(&self, offset: usize) -> Option<char>
    {
        let index = self.text_pos.checked_add(offset)?;
        self.input.get(index).copied()
    }

    // 消费当前字符并同步行列 / UTF-8 字节偏移；游标越界时不推进状态并返回 '\0'，
    // 由调用方通过 peek 或错误码处理，避免裸下标 panic。
    fn read_char(&mut self) -> char
    {
        let ch = match self.input.get(self.text_pos).copied()
        {
            Some(ch) => ch,
            None => return '\0',
        };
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
    /// 真正执行词法扫描（不含 `%post_lex` 后处理），成功返回 `STATUS_OK`。
    fn lex_next(&mut self, item: &mut Token) -> i32
    {
        // %commit 命中时是「吃掉这段原文（收进容器或丢掉）再继续取 Token」，
        // 不是 Token，所以整段套一个循环。
        loop
        {
        // 1) 跳过 %space 空白；命中以空白 / \b 开头的字面量时留给用户规则。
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
        // 2) 位置在跳完空白之后再定（与其它目标的列号一致）；EOF 直接产出 TOKEN_END。
        item.line = self.line;
        item.column = self.column;
        item.offset = self.byte_pos as u32;
        if self.peek(0).is_none()
        {
            item.kind = TOKEN_END;
            return STATUS_OK;
        }

        // 3) 按优先级依次尝试：内建字符串、固定字面量与正则 DFA、数字、标识符。
        // 内建双引号字符串：词法阶段完成反转义，结果就是语义值。
        if self.peek(0) == Some('"')
        {
            // 1) 吃掉起始引号，逐字符扫描并反转义；read_char 越界返回 '\0'，
            //    非法转义（含反斜杠正好在 EOF）统一由 STATUS_ERR_LEXER 上报。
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
            // 2) 必须以闭合引号收尾，否则按未闭合字符串报错。
            if self.peek(0) != Some('"')
            {
                return STATUS_ERR_LEX_UNTERMINATED;
            }
            self.read_char();
            // 3) 写回 TOKEN_STRING 与语义值。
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
        // 1) 遍历固定字面量规则，所有表访问都用 .get() 防止表长不一致越界。
        for (rule_index, rule_text) in _LEX_RULES_TEXT.iter().enumerate()
        {
            let rule_length = match _LEX_RULES_LENGTH.get(rule_index).copied()
            {
                Some(length) if length >= 0 => length as usize,
                _ => continue,
            };
            if !lex_rule_hit(rule_text, &self.input, match_start)
            {
                continue;
            }
            // 2) 标识符边界检查：字面量以单词字符结尾时，下一个字符不能也是单词字符。
            let last = rule_text.chars().last();
            let next = self.peek(rule_length);
            if is_word(last) && is_word(next)
            {
                continue;
            }
            // 3) 更长的字面量胜出，记录类型、通配标记与声明序。
            if rule_length > best_length
            {
                best_length = rule_length;
                best_kind = match _LEX_RULES_TYPE.get(rule_index).copied()
                {
                    Some(kind) => kind,
                    None => return STATUS_ERR_LEXER,
                };
                best_from_regex = false;
                best_wildcard = rule_text.contains(BLANK_WILDCARD);
                best_text = rule_text.to_string();
                best_order = _LEX_RULES_ORDER.get(rule_index).copied().unwrap_or(0);
            }
        }
        // %token regex：每条规则一张 DFA 表，扫一遍取最长接受前缀。
        // 同长度时按词法声明序（先声明优先），与 regex 那条路径一致。
        for (regex_index, token_kind) in _REGEX_TYPES.iter().enumerate()
        {
            // 1) 按规则号取 DFA 表；缺失时返回空表，扫描结果必然为 0。
            let (trans, accept, dead) = _lex_dfa_table(0, regex_index);
            let matched = lex_dfa_scan(trans, accept, dead, &self.text, self.byte_pos);
            // 2) 更长的前缀胜出；声明序用 .get() 安全读取，缺失时保持原序。
            if matched > best_length
            {
                best_length = matched;
                best_kind = *token_kind;
                best_from_regex = true;
                if let Some(&order) = _REGEX_ORDERS.get(regex_index)
                {
                    best_order = order;
                }
            }
        }

        // %commit：与 Token 规则共用最长匹配；同长度按声明序，先声明优先。
        // skip 命中直接丢掉（不算 Token）。
        let mut commit_length = 0usize;
        let mut commit_index = 0usize;
        // 1) 扫描所有 %commit 的 DFA，取最长接受前缀。
        for index in 0.._COMMIT_COUNT
        {
            let (trans, accept, dead) = _lex_dfa_table(2, index);
            let matched = lex_dfa_scan(trans, accept, dead, &self.text, self.byte_pos);
            if matched > commit_length
            {
                commit_length = matched;
                commit_index = index;
            }
        }
        // 2) 与 Token 最长匹配比较；表项缺失时返回错误码，绝不做越界下标。
        if commit_length != 0
        {
            let commit_order = match _COMMIT_ORDERS.get(commit_index).copied()
            {
                Some(order) => order,
                None => return STATUS_ERR_LEXER,
            };
            if (commit_length > best_length)
                || ((commit_length == best_length)
                    && ((best_kind == TOKEN_INVALID) || (commit_order < best_order)))
            {
                let skip = match _COMMIT_SKIPS.get(commit_index).copied()
                {
                    Some(skip) => skip,
                    None => return STATUS_ERR_LEXER,
                };
                let kind = match _COMMIT_TYPES.get(commit_index).copied()
                {
                    Some(kind) => kind,
                    None => return STATUS_ERR_LEXER,
                };
                // 3) 非 skip 且未重复记录时收集片段；切片越界返回 STATUS_ERR_LEXER。
                if !skip
                    && self.commits.last().map_or(true, |last| last.offset < item.offset)
                {
                    let end = match match_start.checked_add(commit_length)
                    {
                        Some(end) => end,
                        None => return STATUS_ERR_LEXER,
                    };
                    let text: String = match self.input.get(match_start..end)
                    {
                        Some(slice) => slice.iter().collect(),
                        None => return STATUS_ERR_LEXER,
                    };
                    self.commits.push(ParserCommit {
                        line: item.line as i32,
                        column: item.column,
                        offset: item.offset,
                        kind: kind.to_string(),
                        text,
                    });
                }
                // 4) 吃掉 commit 原文后继续取下一个 Token。
                for _ in 0..commit_length
                {
                    self.read_char();
                }
                continue;
            }
        }

        // 4) 消费最长匹配前缀并生成 Token；切片越界时返回 STATUS_ERR_LEXER。
        if best_kind != TOKEN_INVALID
        {
            for _ in 0..best_length
            {
                self.read_char();
            }
            item.kind = best_kind;
            if best_from_regex || best_wildcard
            {
                let end = match match_start.checked_add(best_length)
                {
                    Some(end) => end,
                    None => return STATUS_ERR_LEXER,
                };
                self.lexeme = match self.input.get(match_start..end)
                {
                    Some(slice) => slice.iter().collect(),
                    None => return STATUS_ERR_LEXER,
                };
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
            // 1) 扫描整数部分、小数部分与指数部分，同步推进词法游标。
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
            // 2) 读取单个字母后缀；只允许一个，跟随第二个字母则报错。
            if is_alpha(self.peek(0))
            {
                suffix = self.read_char();
            }
            if is_alpha(self.peek(0))
            {
                return STATUS_ERR_LEXER;
            }
            // 3) 用 .get() 切出数字词素，越界时返回 STATUS_ERR_LEXER。
            let mut lexeme: String = match self.input.get(number_start..self.text_pos)
            {
                Some(slice) => slice.iter().collect(),
                None => return STATUS_ERR_LEXER,
            };
            if suffix != '\0'
            {
                lexeme.pop();
            }
            // 4) 按后缀与小数点 / 指数解析语义值，范围或语法不对即报错。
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
            // 5) 解析成功才写回 Token 与词素缓存。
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
        let (ident_trans, ident_accept, ident_dead) = _lex_dfa_table(1, 0);
        // 1) 按 DFA 扫描最长标识符前缀。
        let ident_length =
            lex_dfa_scan(ident_trans, ident_accept, ident_dead, &self.text, self.byte_pos);
        if ident_length > 0
        {
            let ident_start = self.text_pos;
            // 2) 消费字符并用切片生成词素；越界返回 STATUS_ERR_LEXER。
            for _ in 0..ident_length
            {
                self.read_char();
            }
            self.lexeme = match self.input.get(ident_start..self.text_pos)
            {
                Some(slice) => slice.iter().collect(),
                None => return STATUS_ERR_LEXER,
            };
            // 3) 关键字查表，命中则改用关键字类型，否则是普通标识符。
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


        // 4) 一条规则都没命中：认不出来的字符（细分码，与其它目标一致）。
        return STATUS_ERR_LEX_CHAR;
        }
    }

}

// ============================================================
// 模块级辅助函数（词法 DFA / 语义值转换 / 关键字表）
// ============================================================


/// 字面量里的 `\b` 占位符（生成期写成 0x1F）：命中任意一个空白字符。
const BLANK_WILDCARD: char = '\u{1f}';

/// 判断预读字符是否为十进制数字；`None` 表示已到输入末尾。
fn is_digit(ch: Option<char>) -> bool
{
    matches!(ch, Some('0'..='9'))
}

/// 判断预读字符是否为 ASCII 字母。
fn is_alpha(ch: Option<char>) -> bool
{
    matches!(ch, Some('a'..='z') | Some('A'..='Z'))
}

/// 判断预读字符是否为字母或数字。
fn is_alnum(ch: Option<char>) -> bool
{
    is_alpha(ch) || is_digit(ch)
}

/// 判断预读字符是否可出现在标识符中（字母、数字或下划线）。
fn is_word(ch: Option<char>) -> bool
{
    is_alnum(ch) || matches!(ch, Some('_'))
}

/// 判断预读字符是否为 `\b` 所匹配的空白字符。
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
        // 1) 用 checked_add + get 安全预读，越界或加法溢出都视为不匹配。
        let probe = start.checked_add(offset).and_then(|index| text.get(index)).copied();
        if ch == BLANK_WILDCARD
        {
            // 2) 通配符要求该位置是空白字符。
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
    // 逐条查 _LEX_RULES_TEXT / _LEX_RULES_BLANK，全部用 .get() 防止表长不一致越界。
    for (index, rule_text) in _LEX_RULES_TEXT.iter().enumerate()
    {
        if (_LEX_RULES_BLANK.get(index) == Some(&1))
            && lex_rule_hit(rule_text, text, start)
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
/// DFA 模式只编译 ASCII 等价子集，字节值直接查表即可；越界回退到 0 类。
fn lex_dfa_class(byte: u8) -> usize
{
    match _LEX_CLASS_MAP.get(byte as usize)
    {
        Some(&class) => class as usize,
        None => 0,
    }
}

/// 从 `start`（UTF-8 字节偏移）起按一张 DFA 走表，返回最长接受前缀的
/// **字符数**（0 表示这个位置匹配不上）。转移表状态 × 字符类展平。
/// `dead` 是生成期 DFA 的陷阱状态（死状态）：所有字符类均自环且非接受。
fn lex_dfa_scan(trans: &[u16], accept: &[u8], dead: usize, text: &str, start: usize) -> usize
{
    let bytes = text.as_bytes();
    // 1) 空表（例如未匹配到对应规则）直接返回不匹配。
    if trans.is_empty() || accept.is_empty()
    {
        return 0;
    }
    let mut state = 0usize;
    let mut matched_bytes = 0usize;
    let mut cursor = start;
    // 2) 逐字节查字符类与转移表；字节读取和索引计算全程 checked / .get()。
    while cursor < bytes.len()
    {
        let byte = match bytes.get(cursor).copied()
        {
            Some(byte) => byte,
            None => break,
        };
        let cls = lex_dfa_class(byte);
        let idx = match state.checked_mul(_LEX_CLASS_COUNT).and_then(|base| base.checked_add(cls))
        {
            Some(idx) => idx,
            None => break,
        };
        let target = match trans.get(idx)
        {
            Some(&target) => target as usize,
            None => break,
        };
        // 进入陷阱状态后不可能再出现更长的接受前缀，立即停止，避免一路空转
        // 到文件末尾。不能用 `target == 0` 判断死状态：0 是起始状态，某些
        // 正则的合法转移会回到起始状态。
        if target == dead
        {
            break;
        }
        state = target;
        cursor += 1;
        // 3) 记录最近一次接受状态对应的最长前缀长度。
        if let Some(&accepted) = accept.get(state)
        {
            if accepted != 0
            {
                matched_bytes = cursor - start;
            }
        }
    }
    if matched_bytes == 0
    {
        return 0;
    }
    // 4) 接受前缀按字节推进，换算成字符数（ASCII 子集里字节数 == 字符数）。
    let end = match start.checked_add(matched_bytes)
    {
        Some(end) => end,
        None => return 0,
    };
    text.get(start..end).map_or(0, |part| part.chars().count())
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
    // 用 match 静态查表，未知词素一律回退到 TOKEN_INVALID，不存在越界访问。
    match text
    {
        _ => TOKEN_INVALID,
    }
}




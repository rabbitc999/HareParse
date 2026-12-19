//! parser.rs —— LALR(1) 解析器（Rust 产物）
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
// 状态码 / 容量常量（数值与 C / C++17 / Python / Java / C# 产物一致）
// ============================================================

pub const STATUS_OK: i32 = 0;
pub const STATUS_ERR_STACK: i32 = -20;
pub const STATUS_ERR_SYNTAX: i32 = -21;
pub const STATUS_ERR_LEXER: i32 = -22;
pub const STATUS_ERR_DUPLICATE: i32 = -23;
pub const STATUS_ERR_UNDEFINED: i32 = -24;
pub const STATUS_ERR_SYSTEM: i32 = -25;
pub const STATUS_ERR_EXPECTED: i32 = -26;
pub const STATUS_ERR_UNEXPECTED_EOF: i32 = -27;
pub const STATUS_ERR_LEX_UNTERMINATED: i32 = -28;
pub const STATUS_ERR_LEX_CHAR: i32 = -29;

/// 分析栈最大深度（`%max_stack_depth`），0 表示不限。
const MAX_STACK_DEPTH: usize = 0;
/// 一次解析最多记录多少条错误（`%max_errors`）。
const MAX_ERRORS: usize = 8;
/// 恢复成功后要连续移进多少个真实 Token 才退出错误状态。
const ERROR_RECOVERY_TOKENS: i32 = 3;
/// 语义动作里 `$1..$n` 的槽位个数。
const VALUE_SLOTS: usize = 6;

const MAX_EXPECTED: usize = 8;
const INVALID_STATE: i32 = 0xFFFF;
const INVALID_INDEX: i32 = 0xFFFF;
const ACCEPT_ACTION: i32 = 2147483647;

/// Token 个数（含 END）/ 非终结符个数 / 起始非终结符编号。
const _TERMINAL_COUNT: usize = 6;
const _NONTERM_COUNT: usize = 3;
const _START_ID: i32 = 0;
/// LR 自动机状态个数（LL 模式没有状态机，这里是 0）。
const _STATE_COUNT: usize = 6;
/// LR(k) / LALR(k) 的展望符长度与归约列数。
const _LOOKAHEAD_K: i32 = 1;
const _LOOKAHEAD_COLUMN_COUNT: usize = 0;
/// LL 分析栈上的项目类型（只有 LL 模式用得上）。
const _ITEM_TERMINAL: i32 = 0;
const _ITEM_NONTERM: i32 = 1;
const _ITEM_ACTION: i32 = 2;
const _ITEM_ACTION_KEEP: i32 = 3;
const _ITEM_FORWARD: i32 = 4;
const _ITEM_LEFT_LOOP: i32 = 5;
const _ITEM_TREE_END: i32 = 6;
/// 每一行「期望的 Token」：语法错误时用来填 `expected`。
static _EXPECTED: &[&[i32]] = &[
    &[3],
    &[5],
    &[4, 5],
    &[4, 5],
    &[3],
    &[4, 5],
];
/// 期望集为空时的兜底说明（LL 说「产生式」、LR 说「动作」）。
const _EXPECTED_FALLBACK: &str = "该状态下无可用动作";


/// 固定字面量词法规则（按长度降序；第 4 张表说明该字面量以
/// 空白 / \b 通配开头，跳空白时要先看它能不能命中）。
static _LEX_RULES_TEXT: &[&str] = &[
        "123",
        "+",
    ];
static _LEX_RULES_TYPE: &[i32] = &[
        3,
        4,
    ];
static _LEX_RULES_LENGTH: &[i32] = &[
        3,
        1,
    ];
static _LEX_RULES_BLANK: &[i32] = &[
        0,
        0,
    ];
/// 词法声明序（%commit 与 Token 同长度时比较「谁先声明」）。
static _LEX_RULES_ORDER: &[i32] = &[
        0,
        1,
    ];
/// 取 Token 前跳过的空白字符（%space；空串表示一个都不跳过）。
static _LEX_SKIP_CHARS: &str = " \t\n\u{b}\u{c}\r";

/// 字符类个数（所有正则合起来的划分，转移表按它展平）。
const _LEX_CLASS_COUNT: usize = 1;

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
];

/// 按 (规则种类, 规则号) 取一张 DFA 的转移表与接受表。
/// kind：0 = %token regex，1 = %identifier，2 = %commit。
fn _lex_dfa_table(kind: u8, index: usize) -> (&'static [u16], &'static [u8])
{
    match (kind, index)
    {
        _ => (&[], &[]),
    }
}

// ---------- 分析表 ----------
/// ACTION：0 出错，>0 移进到 action-1，<0 归约 -action-1；
/// GOTO：INVALID_STATE 出错。
static _ACTION: &[&[i32]] = &[
    &[0, 0, 0, 4, 0, 0],
    &[0, 0, 0, 0, 0, 2147483647],
    &[0, 0, 0, 0, 5, -4],
    &[0, 0, 0, 0, -3, -3],
    &[0, 0, 0, 6, 0, 0],
    &[0, 0, 0, 0, -2, -2],
];
static _GOTO: &[&[i32]] = &[
    &[65535, 2, 1],
    &[65535, 65535, 65535],
    &[65535, 65535, 65535],
    &[65535, 65535, 65535],
    &[65535, 65535, 65535],
    &[65535, 65535, 65535],
];
/// k = 1：没有第二层（占位让常量始终存在）。
static _REDUCE: &[&[i32]] = &[];
static _LOOKAHEAD_CODE: &[i64] = &[];
static _LOOKAHEAD_COLUMN: &[i32] = &[];
static _PRODUCTION_LENGTH: &[i32] = &[1, 3, 1, 1];
static _PRODUCTION_LHS: &[i32] = &[0, 1, 1, 2];

/// %sync 声明的同步 Token / error 伪终结符。
static _SYNC_TOKENS: &[i32] = &[];
const _HAS_ERROR_TOKEN: bool = false;
const _ERROR_TOKEN_ID: i32 = 0;

/// 非终结符名表（%tree 建内部分支节点用）。
static _TREE_NONTERM_NAMES: &[&str] = &[
    "__lalr_start",
    "a",
    "s",
];


/// 取状态码的名字（如 `"Ok"` / `"ErrSyntax"`）。
pub fn status_name(status: i32) -> &'static str
{
    match status
    {
        STATUS_OK => "Ok",
        STATUS_ERR_STACK => "ErrStack",
        STATUS_ERR_SYNTAX => "ErrSyntax",
        STATUS_ERR_LEXER => "ErrLexer",
        STATUS_ERR_DUPLICATE => "ErrDuplicate",
        STATUS_ERR_UNDEFINED => "ErrUndefined",
        STATUS_ERR_SYSTEM => "ErrSystem",
        _ => "Unknown",
    }
}

// ============================================================
// 解析错误 / 语法树
// ============================================================

/// 一条解析错误：一次解析可以累积多条（错误恢复时）。
#[derive(Clone, Debug)]
pub struct ParserError
{
    /// 错误码（`STATUS_*` 或细分码）。
    pub code: i32,
    /// 行号（1 起）。
    pub line: u32,
    /// 列号（1 起）。
    pub column: u32,
    /// 说明文本。
    pub message: String,
    /// 实际看到的 Token 类型（语法错误时有内容）。
    pub token_kind: i32,
    /// 实际看到的 Token 词素。
    pub token_text: String,
    /// LR 状态号 / LL 栈顶符号编号。
    pub state: i32,
    /// 这里期望的 Token 类型列表。
    pub expected: Vec<i32>,
}

impl ParserError
{
    /// 建一条错误。
    fn new(code: i32, line: u32, column: u32, message: &str) -> ParserError
    {
        ParserError {
            code,
            line,
            column,
            message: message.to_string(),
            token_kind: TOKEN_INVALID,
            token_text: String::new(),
            state: 0,
            expected: Vec::new(),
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

/// 一次解析失败：主状态码 + 本次累积的全部错误。
///
/// 公开 API 不再返回裸状态码，而是用 `Result<T, ParserFailure>` 承载结果；
/// `errors` 保留错误恢复期间记录的多条错误，`status` 与从前的 `STATUS_*`
/// 常量取值一致，方便迁移。
#[derive(Clone, Debug)]
pub struct ParserFailure
{
    /// 主状态码（`STATUS_ERR_*`）。
    pub status: i32,
    /// 本次解析累积的错误（可能多条）。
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
            None => write!(out, "解析失败：{}", status_name(self.status)),
        }
    }
}

impl std::error::Error for ParserFailure {}

/// 解析结果类型：成功 `Ok(T)`，失败 `Err(ParserFailure)`。
pub type ParseResult<T> = Result<T, ParserFailure>;

/// 把内部状态码 + 错误列表转换成 `ParseResult<()>`（公开 API 的统一出口）。
fn status_result(status: i32, errors: &[ParserError]) -> ParseResult<()>
{
    if status == STATUS_OK
    {
        Ok(())
    }
    else
    {
        Err(ParserFailure { status, errors: errors.to_vec() })
    }
}

/// `%commit` 收集到的一条片段：行号 + 类型 + 原文。
///
/// `kind` 就是 `%commit` 的类型名（`type` 是 Rust 关键字，改名对齐 Token 的
/// `kind` 习惯）；跳过 `%commit skip` / `%trivia` 的片段不进容器。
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

/// LR 增量友好的 Token 缓存项。
#[derive(Clone, Debug)]
pub struct IncrementalToken
{
    pub kind: i32,
    pub value: i64,
    pub text: String,
    pub line: u32,
    pub column: u32,
    pub offset: u32,
}

/// LR 前缀状态 checkpoint。
///
/// 当前版本只记录语义模式所需的 LR 栈；`parse_tree` 的节点栈不在 checkpoint 里。
#[derive(Clone, Debug)]
pub struct LrStackCheckpoint
{
    pub token_index: usize,
    pub top: usize,
    pub states: Vec<i32>,
    pub symbols: Vec<i32>,
    pub values: Vec<i64>,
    pub names: Vec<String>,
}

/// LL / DD / LR 模式的增量解析缓存。
///
/// LL / DD 采用保守失效策略：输入文本完全一致时复用上次结果，文本变化时自动
/// 完整重算并刷新缓存。确定性 LR 模式还会保存 token cache 与前缀栈 checkpoint，
/// 文本变化后从公共 Token 前缀内最近的 checkpoint 恢复，恢复失败再完整重算。
/// 这不是完整 LR 增量解析；状态栈局部修补、错误恢复延续、语义动作副作用纯度约束
/// / 禁用策略以及 CST 修补属于后续完整方案。
#[derive(Clone, Debug)]
pub struct IncrementalCache
{
    /// 缓存是否可用。
    pub valid: bool,
    /// 上次解析的完整输入。
    pub text: String,
    /// 上次解析状态。
    pub status: i32,
    /// 上次语义结果。
    pub result: i64,
    /// 上次错误表。
    pub errors: Vec<ParserError>,
    /// 上次 `%commit` 片段。
    pub commits: Vec<ParserCommit>,
    /// 每移进多少个 Token 记录一个 LR 栈快照；0 表示不记录。
    pub checkpoint_interval: usize,
    /// 上次解析收集到的 Token 缓存。
    pub tokens: Vec<IncrementalToken>,
    /// 仍可复用的前缀栈快照。
    pub checkpoints: Vec<LrStackCheckpoint>,
}

impl IncrementalCache
{
    /// 建一个空缓存。
    pub fn new() -> IncrementalCache
    {
        IncrementalCache {
            valid: false,
            text: String::new(),
            status: STATUS_ERR_SYSTEM,
            result: Default::default(),
            errors: Vec::new(),
            commits: Vec::new(),
            checkpoint_interval: 32,
            tokens: Vec::new(),
            checkpoints: Vec::new(),
        }
    }

    /// 清空缓存。
    pub fn clear(&mut self)
    {
        self.valid = false;
        self.text.clear();
        self.status = STATUS_ERR_SYSTEM;
        self.result = Default::default();
        self.errors.clear();
        self.commits.clear();
        self.tokens.clear();
        self.checkpoints.clear();
    }
}

impl Default for IncrementalCache
{
    fn default() -> Self
    {
        Self::new()
    }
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

/// 语法树节点（`%tree` 文法）：名字 + 词素 + 子节点。
#[derive(Clone, Debug)]
pub struct Tree
{
    /// 符号名（终结符 / 非终结符）。
    pub name: String,
    /// 终结符词素；非终结符是空串。
    pub text: String,
    /// 节点位置；没有时用 `location()`（会退到第一个有位置的子节点）。
    pub location: Option<ParserLocation>,
    /// 子节点。
    pub children: Vec<Tree>,
}

impl Tree
{
    /// 建一个节点。
    pub fn new(name: &str, text: &str) -> Tree
    {
        Tree {
            name: name.to_string(),
            text: text.to_string(),
            location: None,
            children: Vec::new(),
        }
    }

    /// 设置节点位置（叶节点创建时由词法器位置填入）。
    pub fn set_location(&mut self, location: ParserLocation)
    {
        self.location = Some(location);
    }

    /// 取节点位置：自己的没有就退到第一个有位置的子节点（覆盖文本的起点）。
    pub fn location(&self) -> Option<ParserLocation>
    {
        if self.location.is_some()
        {
            return self.location;
        }
        for child in &self.children
        {
            if let Some(found) = child.location()
            {
                return Some(found);
            }
        }
        None
    }

    /// 子节点个数。
    pub fn child_count(&self) -> usize
    {
        self.children.len()
    }

    /// 取第 `index` 个子节点；越界返回 `None`。
    pub fn child(&self, index: usize) -> Option<&Tree>
    {
        self.children.get(index)
    }

    /// 追加一个子节点。
    pub fn add_child(&mut self, node: Tree)
    {
        self.children.push(node);
    }

    /// 深拷贝整棵子树（`#[derive(Clone)]` 给的 `clone()` 同义，这里只为对齐）。
    pub fn clone_tree(&self) -> Tree
    {
        self.clone()
    }

    /// 打印整棵树（写到标准输出）。
    pub fn print(&self)
    {
        print!("{}", self);
    }
}

impl std::fmt::Display for Tree
{
    /// 缩进文本（每层两个空格）。
    fn fmt(&self, out: &mut std::fmt::Formatter) -> std::fmt::Result
    {
        fn walk(node: &Tree, depth: usize, out: &mut std::fmt::Formatter) -> std::fmt::Result
        {
            for _ in 0..depth
            {
                write!(out, "  ")?;
            }
            write!(out, "{}", node.name)?;
            if !node.text.is_empty()
            {
                write!(out, "({})", node.text)?;
            }
            writeln!(out)?;
            for child in &node.children
            {
                walk(child, depth + 1, out)?;
            }
            Ok(())
        }
        walk(self, 0, out)
    }
}

/// 一次归约的语义结果壳：动作里的 `$$` 就是它的 `value`。
struct Holder
{
    value: i64,
}

/// LL 语义帧：一个非终结符展开期间的全部语义槽。
struct LlFrame
{
    parent_frame: i32,
    parent_value: i32,
    values: Vec<i64>,
    names: Vec<String>,
    result_value: i64,
    discarded: bool,
}

// ============================================================
// 解析器
// ============================================================

/// 自定义错误提示：参数为错误码、行号、列号、默认文案，返回替换文案。
pub type ErrorFormatter = Box<dyn FnMut(i32, u32, u32, &str) -> String>;

/// LALR(1) 解析器：一次解析的全部状态都在这里。
///
/// 同一个解析器实例可以连续解析多次：每次 `run_text` / `run` / `parse_tree`
/// 都会先清空上一次的错误表与结果。
pub struct Parser
{
    errors: Vec<ParserError>,
    error_formatter: Option<ErrorFormatter>,
    result_value: i64,

    input: Vec<char>,
    /// 原始输入文本：词法正则走官方的 `regex`（以**字节**定位），
    /// 表里存的是字符，所以这里再留一份原文给 `lex_regex_match` 用。
    text: String,
    text_pos: usize,
    text_mode: bool,
    tokens: Vec<Token>,
    token_pos: usize,
    current: Token,
    lookahead: Vec<Token>,
    line: u32,
    column: u32,
    byte_pos: usize,
    lexeme: String,
    commits: Vec<ParserCommit>,
    error_status: i32,

    // LR 分析栈：状态 / 符号 / 语义值 / 变量名 / 语法树节点
    states: Vec<i32>,
    symbols: Vec<i32>,
    values: Vec<i64>,
    names: Vec<String>,
    nodes: Vec<Option<Tree>>,
    top: usize,
    action_values: Vec<i64>,
    lr_incremental_recording: bool,
    lr_incremental_interval: usize,
    lr_incremental_tokens: Vec<IncrementalToken>,
    lr_incremental_checkpoints: Vec<LrStackCheckpoint>,

    // LL：分析栈 / 语义帧栈 / 根语义值 / 建树路径
    ll_stack: Vec<[i32; 5]>,
    ll_frames: Vec<LlFrame>,
    root_result: i64,
    tree_root: Option<Tree>,
    tree_path: Vec<Tree>,

}

impl Parser
{
    /// 建一个解析器（状态在每次解析开始时复位）。
    pub fn new() -> Parser
    {
        Parser {
            errors: Vec::new(),
            error_formatter: None,
            result_value: Default::default(),
            input: Vec::new(),
            text: String::new(),
            text_pos: 0,
            text_mode: true,
            tokens: Vec::new(),
            token_pos: 0,
            current: Token::new(),
            lookahead: Vec::new(),
            line: 1,
            column: 1,
            byte_pos: 0,
            lexeme: String::new(),
            commits: Vec::new(),
            error_status: 0,
            states: Vec::new(),
            symbols: Vec::new(),
            values: Vec::new(),
            names: Vec::new(),
            nodes: Vec::new(),
            top: 0,
            action_values: vec![Default::default(); VALUE_SLOTS + 1],
            lr_incremental_recording: false,
            lr_incremental_interval: 32,
            lr_incremental_tokens: Vec::new(),
            lr_incremental_checkpoints: Vec::new(),
            ll_stack: Vec::new(),
            ll_frames: Vec::new(),
            root_result: Default::default(),
            tree_root: None,
            tree_path: Vec::new(),
        }
    }

    // ---------- 只读查询 ----------

    /// 本次解析累积的错误。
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

    /// 当前 lookahead 的位置（行 / 列 1 起，`offset` 是 UTF-8 字节偏移）。
    ///
    /// 语义动作里的 `$line` / `$column` 读的就是这里的值。
    pub fn current_location(&self) -> ParserLocation
    {
        ParserLocation {
            line: self.current.line as i32,
            column: self.current.column as i32,
            offset: self.current.offset as i32,
        }
    }

    /// 最近一次解析的语义结果（语义值是 `Copy` 的，直接返回值）。
    pub fn result(&self) -> i64
    {
        self.result_value
    }

    /// `$line` 用的当前行号。
    fn current_line(&self) -> u32
    {
        self.current_location().line as u32
    }

    /// `$column` 用的当前列号。
    fn current_column(&self) -> u32
    {
        self.current_location().column as u32
    }

    /// `$token` 用的当前词素。
    fn current_token_text(&self) -> String
    {
        self.current.text.clone()
    }

    /// `$code` 用的最近一条错误码。
    fn last_error_code(&self) -> i32
    {
        match self.errors.last()
        {
            Some(item) => item.code,
            None => 0,
        }
    }

    /// `$message` 用的最近一条错误说明。
    fn last_error_message(&self) -> String
    {
        match self.errors.last()
        {
            Some(item) => item.message.clone(),
            None => String::new(),
        }
    }

    /// `yyerrok`：清掉「正在恢复」状态。
    fn yy_err_ok(&mut self)
    {
        self.error_status = 0;
    }

    /// `yyclearin`：丢掉当前 lookahead。
    fn yy_clearin(&mut self)
    {
        if self.current.kind != TOKEN_END
        {
            self.advance();
        }
    }

    // ---------- 错误记录 ----------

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

    fn set_expected_one_error(&mut self, expected_kind: i32)
    {
        if self.errors.len() >= MAX_ERRORS
        {
            return;
        }
        let message = format!(
            "语法错误：期望 {}，实际是 {}",
            Token::token_name(expected_kind),
            Token::token_name(self.current.kind)
        );
        let mut item = ParserError::new(
            STATUS_ERR_EXPECTED,
            self.current.line,
            self.current.column,
            &message,
        );
        item.token_kind = self.current.kind;
        item.token_text = self.current.text.clone();
        item.expected = vec![expected_kind];
        self.append_error(item);
    }

    fn set_syntax_error(&mut self, row: i32, expected_kinds: &[i32])
    {
        if self.errors.len() >= MAX_ERRORS
        {
            return;
        }
        let total = expected_kinds.len();
        let count = std::cmp::min(total, MAX_EXPECTED);
        let expected: Vec<i32> = expected_kinds[..count].to_vec();
        let listed = std::cmp::min(count, 4);
        let mut names = String::new();
        for index in 0..listed
        {
            if index != 0
            {
                names.push_str(" / ");
            }
            names.push_str(Token::token_name(expected[index]));
        }
        let actual = Token::token_name(self.current.kind);
        let message = if total == 0
        {
            format!("语法错误：{}", _EXPECTED_FALLBACK)
        }
        else if total == 1
        {
            format!("语法错误：期望 {}，实际是 {}", names, actual)
        }
        else
        {
            let mut text = format!("语法错误：期望 {}", names);
            if total > listed
            {
                text.push_str(&format!(" 等 {} 个之一", total));
            }
            else
            {
                text.push_str(" 之一");
            }
            text.push_str(&format!("，实际是 {}", actual));
            text
        };
        let code = if total == 0
        {
            STATUS_ERR_SYNTAX
        }
        else if self.current.kind == TOKEN_END
        {
            STATUS_ERR_UNEXPECTED_EOF
        }
        else
        {
            STATUS_ERR_EXPECTED
        };
        let mut item =
            ParserError::new(code, self.current.line, self.current.column, &message);
        item.token_kind = self.current.kind;
        item.token_text = self.current.text.clone();
        item.state = row;
        item.expected = expected;
        self.append_error(item);
    }

    // ---------- 解析入口 ----------

    fn prepare_text(&mut self, text: &str) -> i32
    {
        self.input = text.chars().collect();
        self.text = text.to_string();
        self.text_pos = 0;
        self.text_mode = true;
        self.prepare_common()
    }

    fn prepare_tokens(&mut self, tokens: Vec<Token>) -> i32
    {
        self.tokens = tokens;
        self.token_pos = 0;
        self.text_mode = false;
        self.input.clear();
        self.text.clear();
        self.text_pos = 0;
        self.prepare_common()
    }

    fn prepare_common(&mut self) -> i32
    {
        self.errors.clear();
        self.commits.clear();
        self.lexeme.clear();
        self.error_status = 0;
        self.line = 1;
        self.column = 1;
        self.byte_pos = 0;
        self.current = Token::new();
        self.result_value = Default::default();
        if self.advance() != STATUS_OK
        {
            return STATUS_ERR_LEXER;
        }
        self.fill_lookahead_window()
    }

    fn fill_lookahead_window(&mut self) -> i32
    {
        self.lookahead.clear();
        if _LOOKAHEAD_K <= 1
        {
            return STATUS_OK;
        }
        let head = self.current.clone();
        for _ in 1.._LOOKAHEAD_K
        {
            let status = self.advance();
            if status != STATUS_OK
            {
                return status;
            }
            self.lookahead.push(self.current.clone());
        }
        self.current = head;
        STATUS_OK
    }

    fn advance_window(&mut self) -> i32
    {
        if _LOOKAHEAD_K <= 1
        {
            return self.advance();
        }
        let status = self.advance();
        if status != STATUS_OK
        {
            return status;
        }
        let fresh = self.current.clone();
        self.current = self.lookahead[0].clone();
        for index in 0..self.lookahead.len() - 1
        {
            self.lookahead[index] = self.lookahead[index + 1].clone();
        }
        let last = self.lookahead.len() - 1;
        self.lookahead[last] = fresh;
        STATUS_OK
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
        // UTF-8 字节偏移（与 C99 / 其它四档对齐）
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

    fn advance(&mut self) -> i32
    {
        if !self.text_mode
        {
            if self.token_pos < self.tokens.len()
            {
                self.current = self.tokens[self.token_pos].clone();
                self.token_pos += 1;
            }
            else
            {
                self.current = Token::with_kind(TOKEN_END);
            }
            return STATUS_OK;
        }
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
            item.kind = TOKEN_INVALID;
            self.current = item;
            return status;
        }
        self.current = item;
        STATUS_OK
    }

    /// 解析一段文本，成功返回 `Ok(())`，失败返回 `Err(ParserFailure)`。
    /// 语义结果读 `result()`；完整错误列表可用 `errors()` 查询。
    pub fn run_text(&mut self, text: &str) -> ParseResult<()>
    {
        let status = self.run_text_status(text);
        status_result(status, &self.errors)
    }

    /// 内部状态码版解析入口（供增量等复用）。
    fn run_text_status(&mut self, text: &str) -> i32
    {
        if self.prepare_text(text) != STATUS_OK
        {
            return STATUS_ERR_LEXER;
        }
        self.run_loop(false)
    }

    fn prepare_incremental_lex(&mut self, text: &str) -> i32
    {
        self.input = text.chars().collect();
        self.text = text.to_string();
        self.text_pos = 0;
        self.text_mode = true;
        self.tokens.clear();
        self.token_pos = 0;
        self.errors.clear();
        self.commits.clear();
        self.lexeme.clear();
        self.error_status = 0;
        self.line = 1;
        self.column = 1;
        self.byte_pos = 0;
        self.current = Token::new();
        self.lookahead.clear();
        self.result_value = Default::default();
        STATUS_OK
    }

    fn collect_incremental_tokens(&mut self, text: &str)
        -> (i32, Vec<IncrementalToken>, Vec<ParserError>, Vec<ParserCommit>)
    {
        let mut items = Vec::new();
        let ready = self.prepare_incremental_lex(text);
        if ready != STATUS_OK
        {
            return (STATUS_ERR_LEXER, items, self.errors.clone(), self.commits.clone());
        }
        loop
        {
            let status = self.advance();
            if status != STATUS_OK
            {
                return (status, items, self.errors.clone(), self.commits.clone());
            }
            if self.current.kind == TOKEN_END
            {
                return (STATUS_OK, items, self.errors.clone(), self.commits.clone());
            }
            items.push(IncrementalToken {
                kind: self.current.kind,
                value: self.current.value,
                text: self.current.text.clone(),
                line: self.current.line,
                column: self.current.column,
                offset: self.current.offset,
            });
        }
    }

    fn same_incremental_token(left: &IncrementalToken, right: &IncrementalToken) -> bool
    {
        (left.kind == right.kind) && (left.text == right.text)
    }

    fn common_token_prefix(old_tokens: &[IncrementalToken],
                           new_tokens: &[IncrementalToken]) -> usize
    {
        let limit = std::cmp::min(old_tokens.len(), new_tokens.len());
        let mut index = 0;
        while (index < limit)
            && Self::same_incremental_token(&old_tokens[index], &new_tokens[index])
        {
            index += 1;
        }
        index
    }

    fn best_checkpoint_index(cache: &IncrementalCache,
                             common_prefix: usize) -> Option<usize>
    {
        let mut best = None;
        for (index, checkpoint) in cache.checkpoints.iter().enumerate()
        {
            if checkpoint.token_index <= common_prefix
            {
                best = Some(index);
            }
            else
            {
                break;
            }
        }
        best
    }

    fn token_from_incremental(item: &IncrementalToken) -> Token
    {
        Token {
            kind: item.kind,
            text: item.text.clone(),
            value: item.value,
            line: item.line,
            column: item.column,
            offset: item.offset,
        }
    }

    fn replay_tokens_from(items: &[IncrementalToken], start: usize) -> Vec<Token>
    {
        let mut tokens = Vec::new();
        if start < items.len()
        {
            tokens.reserve(items.len() - start);
        }
        for item in items.iter().skip(start)
        {
            tokens.push(Self::token_from_incremental(item));
        }
        tokens
    }

    fn restore_lr_checkpoint(&mut self, checkpoint: &LrStackCheckpoint)
    {
        self.top = checkpoint.top;
        self.states = checkpoint.states.clone();
        self.symbols = checkpoint.symbols.clone();
        self.values = checkpoint.values.clone();
        self.names = checkpoint.names.clone();
        self.nodes.clear();
        self.nodes.resize_with(checkpoint.top, || None);
    }

    fn parse_incremental_from_checkpoint(&mut self,
                                         checkpoint: &LrStackCheckpoint,
                                         new_tokens: &[IncrementalToken],
                                         lex_commits: &[ParserCommit]) -> i32
    {
        let replay = Self::replay_tokens_from(new_tokens, checkpoint.token_index);
        if self.prepare_tokens(replay) != STATUS_OK
        {
            return STATUS_ERR_LEXER;
        }
        self.restore_lr_checkpoint(checkpoint);
        self.commits = lex_commits.to_vec();
        self.continue_lr_loop(false)
    }

    fn run_incremental_full_from_tokens(&mut self,
                                        new_tokens: &[IncrementalToken],
                                        lex_commits: &[ParserCommit],
                                        cache: &mut IncrementalCache) -> i32
    {
        self.lr_incremental_recording = true;
        self.lr_incremental_interval = cache.checkpoint_interval;
        self.lr_incremental_tokens.clear();
        self.lr_incremental_checkpoints.clear();
        let replay = Self::replay_tokens_from(new_tokens, 0);
        let ready = self.prepare_tokens(replay);
        let status = if ready == STATUS_OK
        {
            self.run_loop(false)
        }
        else
        {
            STATUS_ERR_LEXER
        };
        self.lr_incremental_recording = false;
        self.commits = lex_commits.to_vec();
        cache.tokens = std::mem::take(&mut self.lr_incremental_tokens);
        cache.checkpoints = std::mem::take(&mut self.lr_incremental_checkpoints);
        status
    }


    /// 增量解析的状态码版（内部用）；公开入口见 `run_text_incremental`。
    fn run_text_incremental_status(&mut self, text: &str,
                                   cache: &mut IncrementalCache) -> i32
    {
        if cache.valid && (cache.text == text)
        {
            self.errors = cache.errors.clone();
            self.commits = cache.commits.clone();
            self.result_value = cache.result;
            return cache.status;
        }
        let (lex_status, new_tokens, lex_errors, lex_commits) =
            self.collect_incremental_tokens(text);
        if lex_status != STATUS_OK
        {
            cache.valid = true;
            cache.text = text.to_string();
            cache.status = lex_status;
            cache.result = Default::default();
            cache.errors = lex_errors;
            cache.commits = lex_commits;
            cache.tokens.clear();
            cache.checkpoints.clear();
            self.result_value = Default::default();
            return lex_status;
        }

        let common_prefix = if cache.valid
        {
            Self::common_token_prefix(&cache.tokens, &new_tokens)
        }
        else
        {
            0
        };
        if let Some(checkpoint_index) = Self::best_checkpoint_index(cache, common_prefix)
        {
            let checkpoint = cache.checkpoints[checkpoint_index].clone();
            let status = self.parse_incremental_from_checkpoint(
                &checkpoint,
                &new_tokens,
                &lex_commits,
            );
            if status == STATUS_OK
            {
                let keep_to = checkpoint.token_index;
                cache.valid = true;
                cache.text = text.to_string();
                cache.status = status;
                cache.result = self.result_value;
                cache.errors = self.errors.clone();
                cache.commits = self.commits.clone();
                cache.tokens = new_tokens;
                cache.checkpoints.retain(|item| item.token_index <= keep_to);
                return status;
            }
        }

        let status = self.run_incremental_full_from_tokens(
            &new_tokens,
            &lex_commits,
            cache,
        );
        cache.valid = true;
        cache.text = text.to_string();
        cache.status = status;
        cache.result = self.result_value;
        cache.errors = self.errors.clone();
        cache.commits = self.commits.clone();
        status
    }

    /// LL / DD / LR 模式的增量文本解析，成功返回 `Ok(())`，失败返回
    /// `Err(ParserFailure)`。缓存命中时复用上次状态、错误表、commit 表与语义结果；
    /// LR 文本变化时优先从公共 Token 前缀内最近的 checkpoint 恢复，失败再完整重算。
    pub fn run_text_incremental(&mut self, text: &str,
                                cache: &mut IncrementalCache) -> ParseResult<()>
    {
        let status = self.run_text_incremental_status(text, cache);
        status_result(status, &self.errors)
    }

    /// 解析已经切好的 Token 序列，成功返回 `Ok(())`，失败返回 `Err(ParserFailure)`。
    pub fn run(&mut self, tokens: Vec<Token>) -> ParseResult<()>
    {
        if self.prepare_tokens(tokens) != STATUS_OK
        {
            return Err(ParserFailure {
                status: STATUS_ERR_LEXER,
                errors: self.errors.clone(),
            });
        }
        let status = self.run_loop(false);
        status_result(status, &self.errors)
    }

    /// 解析文本并构建语法树（只建树，不跑语义动作）。
    /// 成功返回 `Ok(Tree)`，失败返回 `Err(ParserFailure)`。
    pub fn parse_tree(&mut self, text: &str) -> ParseResult<Tree>
    {
        self.tree_root = None;
        let status = if self.prepare_text(text) != STATUS_OK
        {
            STATUS_ERR_LEXER
        }
        else
        {
            self.run_loop(true)
        };
        match status_result(status, &self.errors)
        {
            Ok(()) => match self.tree_root.take()
            {
                Some(tree) => Ok(tree),
                None => Err(ParserFailure {
                    status: STATUS_ERR_SYSTEM,
                    errors: self.errors.clone(),
                }),
            },
            Err(failure) => Err(failure),
        }
    }

    /// 本模式的解析主循环（`%tree` 时只建树）。
    fn run_loop(&mut self, tree_mode: bool) -> i32
    {
        self.run_lr_loop(tree_mode)
    }


    fn reset_states(&mut self)
    {
        self.states.clear();
        self.symbols.clear();
        self.values.clear();
        self.names.clear();
        self.nodes.clear();
        self.states.push(0);
        self.symbols.push(INVALID_INDEX);
        self.values.push(Default::default());
        self.names.push(String::new());
        self.nodes.push(None);
        self.top = 1;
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


        // 标识符：没有 %identifier 时的内建 C 风格规则。
        if is_alpha(self.peek(0)) || (self.peek(0) == Some('_'))
        {
            let ident_start = self.text_pos;
            while is_word(self.peek(0))
            {
                self.read_char();
            }
            self.lexeme = self.input[ident_start..self.text_pos].iter().collect();
            item.kind = TOKEN_VARIABLE;
            item.text = self.lexeme.clone();
            item.value = value_from_text(TOKEN_VARIABLE, &self.lexeme);
            return STATUS_OK;
        }


        // 一条规则都没命中：认不出来的字符（细分码，与其它目标一致）
        return STATUS_ERR_LEX_CHAR;
        }
    }

    /// 执行一个产生式的语义动作。
    ///
    /// - `values`：右部语义值切片（`$1` 就是 `values[0]`）；
    /// - `result`：语义结果（动作写它的 `value`）。
    fn apply_action(
        &mut self,
        production: i32,
        values: &[i64],
        result: &mut Holder,
    ) -> i32
    {
        if production == 0
        {
            return STATUS_OK;
        }
        else if production == 1
        {
        // 在 tests/gram/parse_rust.gram 的第 7 行
            result.value = values[0] + values[2];
            // 继续 parser.rs 的正文
            return STATUS_OK;
        }
        else if production == 2
        {
        // 在 tests/gram/parse_rust.gram 的第 8 行
            result.value = values[0];
            // 继续 parser.rs 的正文
            return STATUS_OK;
        }
        else if production == 3
        {
        // 在 tests/gram/parse_rust.gram 的第 6 行
            result.value = values[0];
            // 继续 parser.rs 的正文
            return STATUS_OK;
        }

        STATUS_ERR_SYNTAX
    }
    // ---------- LR 分析栈 ----------

    fn lr_push(
        &mut self,
        state: i32,
        symbol: i32,
        value: i64,
        name: &str,
        node: Option<Tree>,
    ) -> i32
    {
        if MAX_STACK_DEPTH != 0 && self.top >= MAX_STACK_DEPTH
        {
            return STATUS_ERR_STACK;
        }
        self.states.push(state);
        self.symbols.push(symbol);
        self.values.push(value);
        self.names.push(name.to_string());
        self.nodes.push(node);
        self.top = self.states.len();
        STATUS_OK
    }

    fn lr_pop_to(&mut self, new_top: usize)
    {
        if new_top >= self.top
        {
            return;
        }
        self.states.truncate(new_top);
        self.symbols.truncate(new_top);
        self.values.truncate(new_top);
        self.names.truncate(new_top);
        self.nodes.truncate(new_top);
        self.top = new_top;
    }

    fn lr_discard_top(&mut self)
    {
        if self.top > 0
        {
            self.lr_pop_to(self.top - 1);
        }
    }

    /// 移进：把当前 Token 压栈；`%tree` 时顺带建一个叶子节点。
    fn lr_shift(&mut self, state: i32, tree_mode: bool) -> i32
    {
        let node = if tree_mode
        {
            Some(make_leaf(&self.current))
        }
        else
        {
            None
        };
        let (kind, value, text) = (
            self.current.kind,
            self.current.value,
            self.current.text.clone(),
        );
        let status = self.lr_push(state, kind, value, &text, node);
        if (status == STATUS_OK) && !tree_mode
        {
            self.lr_record_incremental_point(kind, value, &text);
        }
        status
    }

    /// LR 增量友好记录：保存本次移进的 Token，并按间隔保存前缀栈快照。
    fn lr_record_incremental_point(&mut self, kind: i32, value: i64,
                                   text: &str)
    {
        if !self.lr_incremental_recording
        {
            return;
        }
        self.lr_incremental_tokens.push(IncrementalToken {
            kind,
            value,
            text: text.to_string(),
            line: self.current.line,
            column: self.current.column,
            offset: self.current.offset,
        });
        let token_index = self.lr_incremental_tokens.len();
        let interval = self.lr_incremental_interval;
        if (interval == 0) || ((token_index % interval) != 0)
        {
            return;
        }
        self.lr_incremental_checkpoints.push(LrStackCheckpoint {
            token_index,
            top: self.top,
            states: self.states.clone(),
            symbols: self.symbols.clone(),
            values: self.values.clone(),
            names: self.names.clone(),
        });
    }

    /// 归约：执行语义动作、弹出右部、按 GOTO 压回结果。
    fn lr_reduce(&mut self, production: i32, tree_mode: bool) -> i32
    {
        let length = _PRODUCTION_LENGTH[production as usize] as usize;
        let lhs = _PRODUCTION_LHS[production as usize];
        if length > self.top
        {
            return STATUS_ERR_STACK;
        }
        let base = self.top - length;
        let mut node: Option<Tree> = None;
        let mut result_value: i64 = Default::default();
        if tree_mode
        {
            let mut branch = Tree::new(tree_name(lhs), "");
            for index in 0..length
            {
                if let Some(child) = self.nodes[base + index].take()
                {
                    branch.add_child(child);
                }
            }
            node = Some(branch);
        }
        else
        {
            for index in 0..length
            {
                self.action_values[index] = self.values[base + index];
            }
            let values = std::mem::take(&mut self.action_values);
            let mut result = Holder {
                value: Default::default(),
            };
            let status = self.apply_action(production, &values, &mut result);
            self.action_values = values;
            if status != STATUS_OK
            {
                return STATUS_ERR_SYNTAX;
            }
            result_value = result.value;
        }
        self.lr_pop_to(base);
        if self.top == 0
        {
            let (line, column) = (self.current.line, self.current.column);
            self.set_error(STATUS_ERR_STACK, line, column, "归约后分析栈为空");
            return STATUS_ERR_STACK;
        }
        let state = _GOTO[self.states[self.top - 1] as usize][lhs as usize];
        if state == INVALID_STATE
        {
            let (line, column) = (self.current.line, self.current.column);
            self.set_error(STATUS_ERR_SYNTAX, line, column, "GOTO 表没有匹配项");
            return STATUS_ERR_SYNTAX;
        }
        self.lr_push(state, lhs, result_value, "", node)
    }

    /// panic reduce：`%sync` 恢复时先把栈顶状态上待归约的项做掉。
    fn lr_panic_reduce(&mut self, state: i32, tree_mode: bool) -> i32
    {
        if _LOOKAHEAD_K > 1
        {
            for column in 0.._LOOKAHEAD_COLUMN_COUNT
            {
                let action = _REDUCE[state as usize][column];
                if action >= 0
                {
                    continue;
                }
                let production = -action - 1;
                let length = _PRODUCTION_LENGTH[production as usize] as usize;
                if length == 0
                {
                    continue;
                }
                if length > self.top
                {
                    return STATUS_ERR_SYNTAX;
                }
                return self.lr_reduce(production, tree_mode);
            }
            return STATUS_ERR_SYNTAX;
        }
        for terminal in 0.._TERMINAL_COUNT
        {
            let action = _ACTION[state as usize][terminal];
            if action >= 0
            {
                continue;
            }
            let production = -action - 1;
            let length = _PRODUCTION_LENGTH[production as usize] as usize;
            if length == 0
            {
                continue;
            }
            if length > self.top
            {
                return STATUS_ERR_SYNTAX;
            }
            return self.lr_reduce(production, tree_mode);
        }
        STATUS_ERR_SYNTAX
    }

    fn lookahead_code_long(&self, head_kind: i32) -> i64
    {
        let mut code = head_kind as i64;
        let mut scale = _TERMINAL_COUNT as i64;
        for index in 1.._LOOKAHEAD_K
        {
            code += (self.lookahead[index as usize - 1].kind as i64) * scale;
            scale *= _TERMINAL_COUNT as i64;
        }
        code
    }

    /// 二分查找窗口对应的归约列；没有这一列返回 `-1`。
    fn find_lookahead_column(&self, code: i64) -> i32
    {
        if _LOOKAHEAD_COLUMN_COUNT == 0
        {
            return -1;
        }
        let mut low = 0usize;
        let mut high = _LOOKAHEAD_COLUMN_COUNT - 1;
        while low <= high
        {
            let mid = low + (high - low) / 2;
            let mid_code = _LOOKAHEAD_CODE[mid];
            if mid_code == code
            {
                return _LOOKAHEAD_COLUMN[mid];
            }
            if mid_code < code
            {
                low = mid + 1;
            }
            else
            {
                if mid == 0
                {
                    break;
                }
                high = mid - 1;
            }
        }
        -1
    }

    /// 两层查表：先按 k 元组展望符查归约列，再按窗口首个 Token 查移进。
    fn lookup_window_action(&self, state: i32, head_kind: i32) -> i32
    {
        if _LOOKAHEAD_K <= 1
        {
            return _ACTION[state as usize][head_kind as usize];
        }
        let column = self.find_lookahead_column(self.lookahead_code_long(head_kind));
        if column >= 0
        {
            let reduced = _REDUCE[state as usize][column as usize];
            if reduced != 0
            {
                return reduced;
            }
        }
        _ACTION[state as usize][head_kind as usize]
    }

    fn lr_can_shift_sync_token(&self, state: i32) -> bool
    {
        for kind in _SYNC_TOKENS
        {
            if _ACTION[state as usize][*kind as usize] > 0
            {
                return true;
            }
        }
        false
    }

    /// 语法错误恢复：`error` 产生式优先，`%sync` 兜底。
    fn lr_recover(&mut self, tree_mode: bool) -> i32
    {
        // ① 已经在错误状态里：先丢掉当前 lookahead 再试
        if self.error_status > 0
        {
            while self.current.kind != TOKEN_END
            {
                if self.advance_window() != STATUS_OK
                {
                    return STATUS_ERR_LEXER;
                }
                let kind = self.current.kind;
                if (kind >= 0)
                    && ((kind as usize) < _TERMINAL_COUNT)
                    && (self.lookup_window_action(self.states[self.top - 1], kind) != 0)
                {
                    self.error_status = ERROR_RECOVERY_TOKENS;
                    return STATUS_OK;
                }
            }
            return STATUS_ERR_SYNTAX;
        }
        // ② error 产生式：弹栈到能移进 error 的状态
        if _HAS_ERROR_TOKEN
        {
            while self.top > 0
            {
                let action =
                    _ACTION[self.states[self.top - 1] as usize][_ERROR_TOKEN_ID as usize];
                if action > 0
                {
                    let status = self.lr_push(
                        action - 1,
                        _ERROR_TOKEN_ID,
                        Default::default(),
                        "error",
                        None,
                    );
                    if status != STATUS_OK
                    {
                        return STATUS_ERR_STACK;
                    }
                    self.error_status = ERROR_RECOVERY_TOKENS;
                    return STATUS_OK;
                }
                self.lr_discard_top();
            }
        }
        // ③ %sync panic mode：弹栈到能移进某个同步 Token 的状态，再丢输入到它
        if !_SYNC_TOKENS.is_empty()
        {
            let mut reduce_budget = 256;
            while self.top > 0
            {
                let state = self.states[self.top - 1];
                if self.lr_can_shift_sync_token(state)
                {
                    while (self.current.kind != TOKEN_END)
                        && !is_sync_token(self.current.kind)
                    {
                        if self.advance_window() != STATUS_OK
                        {
                            return STATUS_ERR_LEXER;
                        }
                    }
                    if self.current.kind == TOKEN_END
                    {
                        return STATUS_ERR_SYNTAX;
                    }
                    let action =
                        _ACTION[state as usize][self.current.kind as usize];
                    if action > 0
                    {
                        if self.lr_shift(action - 1, tree_mode) != STATUS_OK
                        {
                            return STATUS_ERR_STACK;
                        }
                        if self.advance_window() != STATUS_OK
                        {
                            return STATUS_ERR_LEXER;
                        }
                        self.error_status = ERROR_RECOVERY_TOKENS;
                        return STATUS_OK;
                    }
                }
                else if (reduce_budget > 0)
                    && (self.lr_panic_reduce(state, tree_mode) == STATUS_OK)
                {
                    reduce_budget -= 1;
                    if _LOOKAHEAD_K > 1
                    {
                        if self.lookup_window_action(
                            self.states[self.top - 1],
                            self.current.kind,
                        ) != 0
                        {
                            self.error_status = ERROR_RECOVERY_TOKENS;
                            return STATUS_OK;
                        }
                    }
                    continue;
                }
                self.lr_discard_top();
            }
        }
        STATUS_ERR_SYNTAX
    }

    /// LR 主循环：移进 / 归约 / 接受。
    fn run_lr_loop(&mut self, tree_mode: bool) -> i32
    {
        self.reset_states();
        self.continue_lr_loop(tree_mode)
    }

    /// 从当前 lookahead 与现有 LR 栈继续主循环。
    fn continue_lr_loop(&mut self, tree_mode: bool) -> i32
    {
        loop
        {
            let state = self.states[self.top - 1];
            let kind = self.current.kind;
            if (state >= _STATE_COUNT as i32)
                || ((kind as usize) >= _TERMINAL_COUNT)
            {
                let (line, column) = (self.current.line, self.current.column);
                self.set_error(STATUS_ERR_SYNTAX, line, column, "状态或 Token 越界");
                return STATUS_ERR_SYNTAX;
            }
            let action = self.lookup_window_action(state, kind);
            if action == ACCEPT_ACTION
            {
                self.result_value = self.values[self.top - 1];
                if tree_mode
                {
                    self.tree_root = self.nodes[self.top - 1].take();
                }
                return STATUS_OK;
            }
            if action > 0
            {
                if self.lr_shift(action - 1, tree_mode) != STATUS_OK
                {
                    let (line, column) = (self.current.line, self.current.column);
                    self.set_error(STATUS_ERR_STACK, line, column, "分析栈已满");
                    return STATUS_ERR_STACK;
                }
                if self.advance_window() != STATUS_OK
                {
                    return STATUS_ERR_LEXER;
                }
                if self.error_status > 0
                {
                    self.error_status -= 1;
                }
                continue;
            }
            if action < 0
            {
                if self.lr_reduce(-action - 1, tree_mode) != STATUS_OK
                {
                    return STATUS_ERR_SYNTAX;
                }
                continue;
            }
            if self.error_status == 0
            {
                let expected = _EXPECTED[state as usize];
                self.set_syntax_error(state, expected);
                if self.errors.len() >= MAX_ERRORS
                {
                    return STATUS_ERR_SYNTAX;
                }
            }
            if self.lr_recover(tree_mode) != STATUS_OK
            {
                return STATUS_ERR_SYNTAX;
            }
        }
    }


}

// ============================================================
// 模块级辅助函数（词法 DFA / 语义值转换 / 关键字表）
// ============================================================

/// 非终结符编号 -> 名字（`%tree` 建内部分支节点用）。
fn tree_name(symbol_id: i32) -> &'static str
{
    if (symbol_id >= 0) && ((symbol_id as usize) < _TREE_NONTERM_NAMES.len())
    {
        return _TREE_NONTERM_NAMES[symbol_id as usize];
    }
    "?"
}

/// 建一个终结符叶子节点。
fn make_leaf(item: &Token) -> Tree
{
    let mut node = Tree::new(Token::token_name(item.kind), &item.text);
    node.set_location(ParserLocation {
        line: item.line as i32,
        column: item.column as i32,
        offset: item.offset as i32,
    });
    node
}

/// 这个 Token 是不是同步锚点（`%sync`）。
fn is_sync_token(kind: i32) -> bool
{
    _SYNC_TOKENS.contains(&kind)
}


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






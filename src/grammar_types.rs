//! 文法数据模型：产生式、规则表、文法配置。
//!
//! 对应 C++ 版 `include/HareParse/grammar_types.hpp`。有序字典用
//! 有序映射一律 `BTreeMap`（对应 `std::map`）。

use std::collections::BTreeMap;

use crate::error::Error;

/// 文本词法器始终提供的基础终结符。
pub const DEFAULT_TOKEN_NAMES: [&str; 3] = ["STRING", "NUMBER", "VARIABLE"];

/// error 产生式里那个保留的伪终结符名（yacc 风格的恢复锚点）。
pub const ERROR_TOKEN_NAME: &str = "error";

/// 可空标记（对应 Python 里的 EPS = ""）。
pub const EPSILON: &str = "";

/// `PARSER_MAX_STACK_DEPTH`（分析栈深度上限）在 C 后端的缺省值。
pub const MAX_STACK_DEPTH_DEFAULT: i32 = 64;

/// `%max_stack_depth` 允许的最大值（栈下标是 uint16_t，不能再大）。
pub const MAX_STACK_DEPTH_LIMIT: i32 = 65535;

/// `PARSER_MAX_ERRORS`（一次解析最多报几条错）的缺省值。
pub const MAX_ERRORS_DEFAULT: i32 = 8;

/// `%max_errors` 允许的最大值。
pub const MAX_ERRORS_LIMIT: i32 = 4096;

/// `PARSER_ERROR_RECOVERY_TOKENS`（错误恢复后静默的 Token 数）的缺省值。
pub const ERROR_RECOVERY_TOKENS_DEFAULT: i32 = 3;

/// `%error_recovery_tokens` 允许的最大值。
pub const ERROR_RECOVERY_TOKENS_LIMIT: i32 = 4096;

/// 字面量里的「空白通配」占位字节（对应文法里的 `\b`）。
///
/// `"\b"` 表示「一个空白字符」（空格 / `\t` / `\n` / `\v` / `\f` / `\r`）。
/// 字面量是要按字节比对的，没法直接存「任意一个空白」，所以生成期把它解码成
/// 这个控制字节（U+001F，正文里几乎不会出现），词法器匹配到它时改成「吃掉
/// 任意一个空白字符」，见各后端的 `Parser_LexRuleMatch` / `_lex_rule_match`。
pub const BLANK_WILDCARD_CHAR: char = '\x1f';

/// 判断是不是 C 的空白字符（与 "C" locale 下的 isspace 一致）。
pub fn is_blank_char(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\u{0b}' | '\u{0c}' | '\r')
}

/// 全部空白字符（`%space` 的缺省集合，也是 `\b` 展开出来的集合）。
pub fn blank_chars() -> &'static str {
    " \t\n\u{0b}\u{0c}\r"
}

/// 字面量里是否含 `\b` 空白通配。
pub fn literal_has_blank_wildcard(literal: &str) -> bool {
    literal.contains(BLANK_WILDCARD_CHAR)
}

/// 字面量能不能在空白字符处命中（首字符是空白字符或 `\b` 通配）。
///
/// 词法器跳空白时用它判断「要不要先看看固定字面量」：只有首字符是空白 /
/// 通配的字面量才可能在这里命中，其余字面量的首字符比对必然失败。
pub fn literal_can_start_blank(literal: &str) -> bool {
    match literal.chars().next() {
        Some(first) => is_blank_char(first) || first == BLANK_WILDCARD_CHAR,
        None => false,
    }
}

/// 条件编译（%if / %elif / %else / %endif）的变量表。
///
/// 只有命令行 `--define NAME[=VALUE]` 能往里填：变量名 -> 真假。同名后传覆盖
/// 先传。没有「值」的概念，只有真 / 假。
pub type DefineMap = BTreeMap<String, bool>;

/// 一条产生式（对应 Python 里的 prod 字典）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Production {
    /// 右部符号
    pub rhs: Vec<String>,
    /// 语义动作原文
    pub action: String,
    /// 左递归消除标记
    pub transform: String,
    /// left_base 的原始右部长度
    pub base_rhs_length: i32,
    /// left_continue / left_empty 归属
    pub owner: String,
    /// 摊平后的全局产生式编号
    pub id: i32,
    /// 左部非终结符
    pub lhs: String,
    /// 该产生式在 .gram 文本里的起始字节偏移（报错定位用）
    pub source_offset: usize,
    /// 语义动作在**原文件**里的起始行号（#line 用）；0 = 未知
    pub action_line: usize,
}

/// 文法本体：起始符号 + 有序规则表。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Grammar {
    /// 起始符号
    pub start: String,
    /// 规则表（非终结符 -> 产生式列表，按声明序）
    pub rules: BTreeMap<String, Vec<Production>>,
}

/// 优先级与冲突消解配置（SLR / LALR 共用）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PriorityConfig {
    /// Token 优先级
    pub precedence: BTreeMap<String, i32>,
    /// Token 结合性
    pub associativity: BTreeMap<String, String>,
    /// %prec 覆盖（(产生式左部, 右部长度) -> 结合性）
    pub production_prec: BTreeMap<(String, i32), String>,
    /// %expect
    pub expect_conflicts: Option<i32>,
}

/// 一条 %copy 指令：把源文件 / 目录拷进产物目录。
///
/// `kind` 为 "file" / "dir"（缺省 "file"）；`path` 已在加载阶段解析成
/// 相对文法文件目录的路径（load_grammar_text 时保持原样）。
#[derive(Debug, Clone, PartialEq)]
pub struct CopySpec {
    /// 拷贝类型：file / dir
    pub kind: String,
    /// 源路径
    pub path: String,
}

impl Default for CopySpec {
    fn default() -> Self {
        CopySpec { kind: "file".to_string(), path: String::new() }
    }
}

/// 一条 `%commit` 声明：匹配到的文本收进容器，不进语法层。
///
/// `type` 是容器元素的类型名（`%commit "..."` 缺省 "default"）；`pattern`
/// 是匹配模式，由所选正则引擎执行——没有正则元字符时就是固定字面量。
/// `is_skip` 为 true（`%commit skip "..."`）时匹配即丢，不进容器。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CommitSpec {
    /// 类型名（`%commit skip` 时是 "skip"）
    pub kind: String,
    /// 匹配模式（正则；无元字符即固定字面量）
    pub pattern: String,
    /// 匹配即丢，不进容器
    pub is_skip: bool,
    /// 指令在**原文件**里的行号（报错 / 文档定位用）
    pub line: usize,
    /// 词法声明序（同长度时先声明优先）
    pub order: i32,
    /// 别名
    pub alias: String,
}

/// 词法扩展配置：%token regex 与 %identifier。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LexSpec {
    /// Token 名 -> 正则
    pub regex: BTreeMap<String, String>,
    /// 标识符正则
    pub identifier: Option<String>,
    /// %commit（声明序）
    pub commits: Vec<CommitSpec>,
    /// Token 名 -> 词法声明序（%define / %token / %token regex 共用）。
    ///
    /// 只用于 `%commit` 与 Token 规则的最长匹配同长度时比较「谁先声明」。
    pub token_lex_order: BTreeMap<String, i32>,
    /// Token 别名表
    pub token_aliases: BTreeMap<String, String>,
    /// %posttokens 目标语言代码
    pub post_tokens: String,
    /// %postlex 目标语言代码
    pub post_lex: String,
}

/// %union 里的一个成员。
///
/// 生成期不解析 C 声明符：`c_type` 是成员段落原文（去掉结尾分号、去掉首尾
/// 空白），数组成员带 `[16]`、函数指针成员带参数列表，都原样保留，真正的
/// 声明符解析交给 C 编译器。`name` 是生成期按括号配平规则提取出来的成员名。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UnionMember {
    /// 成员名（如 ival / point / callback）
    pub name: String,
    /// 成员声明原文（不含结尾分号）
    pub c_type: String,
}

/// .gram 解析结果（对应 load_grammar_text 返回的 cfg 字典）。
#[derive(Debug, Clone, Default)]
pub struct GrammarConfig {
    /// 全部终结符
    pub tokens: Vec<String>,
    /// 固定字面量（Token 名 -> 字面量列表）
    pub token_defs: BTreeMap<String, Vec<String>>,
    /// 起始符号与规则
    pub grammar: Grammar,
    /// %tree
    pub tree: bool,
    /// %teach（教学模式）
    pub teach: bool,
    /// %mermaid（Mermaid 状态机图示）
    pub mermaid: bool,
    /// %max_stack_depth
    pub max_stack_depth: Option<i32>,
    /// %max_errors
    pub max_errors: Option<i32>,
    /// %error_recovery_tokens
    pub error_recovery_tokens: Option<i32>,
    /// 文法里写了 error 产生式
    pub uses_error: bool,
    /// 文法里写了 %sync
    pub uses_sync: bool,
    /// %sync 的 Token（声明序）
    pub sync_tokens: Vec<String>,
    /// 生成模式（缺省 IELR(1)）
    pub mode: String,
    /// 是否写了 %mode
    pub mode_declared: bool,
    /// `%example "..."`：生成文档中展示的、符合本文法的示例输入。
    pub example_input: Option<String>,
    /// LR(k) / LALR(k) 的 k（`%lookahead` / `--lookahead`）。
    ///
    /// 只对 `%mode lrk` / `%mode lalrk` 有意义：k = 1 时这两种模式分别退化
    /// 成 LR(1) / LALR(1)，k > 1 时 ACTION 表按 k 个 Token 的展望符建列。
    /// 其它模式写了 `%lookahead` 会报错（LL(1) 是自顶向下，不需要 k）。
    pub lookahead: i32,
    /// 是否写了 %lookahead
    pub lookahead_declared: bool,
    /// `%error_context`：让错误记录里带「出错那一行 + ^ 指示」。
    ///
    /// 关掉（缺省）时产物里没有 context 字段，省内存；打开时每条错误多
    /// `PARSER_ERROR_CONTEXT_LENGTH`（缺省 120）字节，并且只在文本模式下能拿到
    /// 源文（Token 数组模式没有原文，context 留空）。
    pub error_context: bool,
    /// 是否写了 %error_context
    pub error_context_declared: bool,
    /// 目标语言
    pub lang: String,
    /// 是否写了 %lang
    pub lang_declared: bool,
    /// `%build_files on|off`：是否导出工程构建文件。
    ///
    /// 打开（缺省）时照旧写 CMakeLists.txt / Makefile / Cargo.toml / *.csproj /
    /// pom.xml / package.json / go.mod 等；关闭时只写目标语言源码与 RESULT.md，
    /// 构建工程由用户自己维护。命令行 `--build-files` / `--no-build-files` 优先。
    pub build_files: bool,
    /// 是否写了 %build_files
    pub build_files_declared: bool,
    /// `%cpp_only`：文法是 C++17 专属的，`--lang c` 会被拒绝。
    pub cpp_only: bool,
    /// C++17 产物的命名空间名与文件名前缀（`%namespace` / `--namespace`）。
    ///
    /// 空字符串表示退化成现状：命名空间用 `Parser`、产物文件不带前缀。
    pub cpp_namespace: String,
    /// 是否写了 %namespace
    pub cpp_namespace_explicit: bool,
    /// C99 公开符号前缀（%prefix）
    pub c_prefix: String,
    /// 是否写了 %prefix
    pub c_prefix_explicit: bool,
    /// `%lexer std | dfa | vm`：统一词法引擎声明（对所有支持词法引擎的目标语言生效）。
    ///
    /// 这个字段只记录「写过统一指令」。具体值映射到 `cpp_lexer` / `rust_lexer` /
    /// `go_lexer`；不支持该引擎的目标语言会静默忽略，不报错也不提示。
    pub lexer_declared: bool,
    /// `%cpp_lexer dfa | std | vm`：C++17 产物的词法引擎（`--cpp-lexer`）。
    ///
    /// `std`（缺省）使用标准库字节正则；`dfa` 只优化等价 ASCII 子集，其余回退；
    /// `vm` 使用支持预算的有序运行时。显式 Unicode 规则始终使用共享运行时。
    pub cpp_lexer: String,
    /// `%rust_lexer std | dfa`：Rust 产物的词法引擎（`--rust-lexer`）。
    ///
    /// `std`（缺省）使用官方 `regex` crate；`dfa` 仅优化等价 ASCII 子集，
    /// 编译成独立 DFA 表（产物不再依赖 `regex` crate），其余回退 `regex`。
    pub rust_lexer: String,
    /// 是否写了 %rust_lexer
    pub rust_lexer_declared: bool,
    /// `%go_lexer std | dfa`：Go 产物的词法引擎（`%go_lexer`）。
    ///
    /// `std`（缺省）使用 Go 标准库 `regexp`；`dfa` 把已证明等价的 ASCII
    /// 子集编译成生成期 DFA 表，产物不再依赖 `regexp`。
    pub go_lexer: String,
    /// 是否写了 %go_lexer
    pub go_lexer_declared: bool,
    /// %naming_style 指定下划线风格
    pub snake_case: bool,
    /// 是否写了 %cpp_lexer
    pub cpp_lexer_declared: bool,
    /// Python 产物的解析器类名（`%class` / `--class`）。
    ///
    /// 空字符串 = 用缺省类名 `Parser`；只对 `--lang python` 有意义。
    pub python_class: String,
    /// 是否写了 %class
    pub python_class_explicit: bool,
    /// `%package NAME`：C# 的 `namespace NAME`。
    ///
    /// 空字符串表示没写。只对 `--lang csharp` 有意义，其它
    /// 目标语言下生成期给一句提示并忽略（与 `%namespace` / `%class` 的
    /// 「指令不适用」处理保持一致）。
    pub package_name: String,
    /// 是否写了 %package
    pub package_declared: bool,
    /// %package 的原文件行号
    pub package_line: usize,
    /// `%import NAME`（可重复）：C# 的 `using NAME;`。
    ///
    /// 按出现顺序保存；只对 `--lang csharp` 有意义，生成 `using NAME;`。
    pub imports: Vec<String>,
    /// 每个 %import 的原文件行号
    pub import_lines: Vec<usize>,
    /// `%class_body` … `%endbody`：原样插进解析器类内部的用户正文。
    ///
    /// 与 `%code` … `%endcode` 一样「两个标记各自单独成行、正文原样收集」，
    /// 但落点是**解析器类内部**（放辅助方法 / 字段 / 内部类）。只对
    /// `--lang csharp` 有意义。`class_body_line` 是 `%class_body` 标记所在行，
    /// 正文从它的下一行开始。
    pub has_class_body: bool,
    /// %class_body 正文（原样）
    pub class_body: String,
    /// %class_body 的原文件行号
    pub class_body_line: usize,
    /// %code 拼接
    pub user_code: String,
    /// %code 各块正文（按出现顺序）
    pub user_blocks: Vec<String>,
    /// 每个 %code 的起始行号
    pub user_block_lines: Vec<usize>,
    /// 写了 %epilogue
    pub has_epilogue: bool,
    /// %epilogue 正文（原样）
    pub epilogue: String,
    /// %epilogue 标记的原文件行号
    pub epilogue_line: usize,
    /// %main 正文（按出现顺序）
    pub main_blocks: Vec<String>,
    /// 每个 %main 段所在的原文件行号（与 main_blocks 一一对应）。
    ///
    /// 「多个 %main 同时生效」的报错发生在产物拼装阶段，那时只剩数据模型，
    /// 所以要在这里带上行号，报错才能指回原文件。
    pub main_block_lines: Vec<usize>,
    /// %union 标记的原文件行号
    pub union_line: usize,
    /// `%destructor <成员> { 动作 }`：按 `%union` 成员登记清理代码。
    ///
    /// 键是成员名，值是花括号里的原文（里面用 `$$` 指「正在被丢弃的那个值」）。
    /// 错误恢复弹栈、解析失败收尾清栈时，运行时按栈上符号的成员标签调对应片段；
    /// 同一个成员只允许一条（bison 也是这个粒度）。
    pub destructors: BTreeMap<String, String>,
    /// 每个 `%destructor` 的原文件行号（键同 `destructors`），报错定位用。
    pub destructor_lines: BTreeMap<String, usize>,
    /// 优先级元数据
    pub priority: PriorityConfig,
    /// 正则 Token（Token 名 -> 正则）
    pub regex_defs: BTreeMap<String, String>,
    /// 生成器自带的正则编译器没认下的正则（说明 + 原文件行号）。
    ///
    /// C 与 C++ 显式 vm 必须能通过共享编译器；原生路径保留警告。
    /// RegexCompatibility 进一步拒绝已知不支持的能力，严格模式还拒绝
    /// 尚未证明与共享规范等价的原生语义。
    pub regex_diagnostics: Vec<Error>,
    /// %identifier
    pub identifier_pattern: Option<String>,
    /// %commit（声明序）
    pub commits: Vec<CommitSpec>,
    /// Token 名 -> 词法声明序（%define / %token / %token regex 共用）。
    ///
    /// 只用于 `%commit` 与 Token 规则的最长匹配同长度时比较「谁先声明」。
    pub token_lex_order: BTreeMap<String, i32>,
    /// Token 别名表
    pub token_aliases: BTreeMap<String, String>,
    /// %posttokens 目标语言代码
    pub post_tokens: String,
    /// %postlex 目标语言代码
    pub post_lex: String,
    /// `%space`：取 Token 前跳过的空白字符集。
    ///
    /// `space_declared` 为 false 时用缺省值（全部空白，[`blank_chars`]）；
    /// 为 true 时 `space_chars` 是去重后的字符集，空串表示「一个都不跳过」。
    pub space_declared: bool,
    /// %space 声明的跳过字符集
    pub space_chars: String,
    /// %copy 指令
    pub copies: Vec<CopySpec>,
    /// %value_type 声明的语义值类型；没写时为空。
    ///
    /// 写了就由生成器补 `typedef <类型> ParserValue_T;`（追加在 %code
    /// 用户代码之后），用户不用自己 typedef。
    pub value_type: Option<String>,
    /// %union 成员（声明序）
    pub union_members: Vec<UnionMember>,
    /// 是否写了 %union
    pub has_union: bool,
    /// %union 原文（不含最外层花括号）
    pub union_body: String,
    /// 符号 -> %union 成员
    pub symbol_value_member: BTreeMap<String, String>,
}

//! 产物工程组装的入参集合（对应 C++ `project.hpp` 的 `ProjectRequest`）。
//!
//! C++ 版大量字段是「指向调用方数据模型的裸指针 / optional」，缺省为 `nullptr`
//! 表示「没写这条指令」。Rust 版改为借用切片 / `Option<&T>`，语义一致：
//! `None` = 文法里没写，`Some` = 写了（值可以是空串，含义不同，见各字段注释）。
//!
//! 这里只放数据模型与 `LineInfo`；组装器本体（[`crate::project`] 的
//! `generate_parser_project` 等）在移植 `project.cpp` 时补上。

use crate::analysis::AnalysisResult;
use crate::error::Error;
use crate::analysis::resolution_line;
use crate::analysis_mode::{
    is_dd_mode, is_glr_mode, is_lex_mode, is_lr_mode, is_tree_draw_mode, mode_label_text,
};
use crate::grammar_types::{
    CopySpec, Grammar, LexSpec, PriorityConfig, UnionMember, ERROR_RECOVERY_TOKENS_DEFAULT,
    ERROR_TOKEN_NAME, MAX_ERRORS_DEFAULT, MAX_STACK_DEPTH_DEFAULT,
};
use crate::template_engine::{to_snake_case, SnippetTable, Value};
use crate::utils::load_template;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

/// #line 指令需要的行号信息（文法路径 + 各段在 .gram 里的起始行）。
#[derive(Debug, Clone, Default)]
pub struct LineInfo<'a> {
    /// --grammar-file 的路径（保持原样）
    pub grammar_path: String,
    /// %union 那一行
    pub union_line: usize,
    /// %epilogue 那一行
    pub epilogue_line: usize,
    /// %code 各行
    pub user_block_lines: &'a [usize],
    /// %main 各行
    pub main_lines: &'a [usize],
    /// %code 各块正文
    pub user_blocks: &'a [String],
}

/// [`crate::project::generate_parser_project`] 的入参集合（替代 Python 的关键字参数）。
///
/// 用 [`ProjectRequest::new`] 构造：必填字段（grammar / tokens）走参数，
/// 其余字段全部取与 C++ 相同的缺省值，再按需逐个赋值。
pub struct ProjectRequest<'a> {
    /// 文法；必填
    pub grammar: &'a Grammar,
    /// 终结符列表；必填
    pub tokens: &'a [String],
    /// 固定字面量 Token
    pub token_defs: Option<&'a BTreeMap<String, Vec<String>>>,
    /// 拒绝未证明与共享规范等价的原生正则。
    pub strict_regex: bool,
    /// 是否 %tree
    pub tree: bool,
    /// 是否教学模式（%teach / --teach）
    pub teach: bool,
    /// 是否生成 mermaid/ 状态机图示
    pub mermaid: bool,
    /// 文法里写了 error 产生式
    pub uses_error: bool,
    /// `%error_context`：错误记录里带「出错那一行 + ^ 指示」（费内存，默认关）
    pub error_context: bool,
    /// `%destructor <成员> { ... }`：成员名 -> 清理片段（可空）。
    pub destructors: Option<&'a BTreeMap<String, String>>,
    /// %sync 的 Token（声明序）
    pub sync_tokens: Option<&'a [String]>,
    /// 文法里写了 %epilogue
    pub has_epilogue: bool,
    /// %epilogue 正文
    pub epilogue: Option<&'a str>,
    /// `%space` 声明的「取 Token 前跳过的空白字符集」。
    ///
    /// `None` 表示文法里没写 `%space`（缺省跳过全部空白）；`Some("")`
    /// 表示「一个空白都不跳过」。
    pub space_chars: Option<&'a str>,
    /// #line 的行号信息（没写就不插）
    pub lines: Option<LineInfo<'a>>,
    /// %main 段（按出现顺序）
    pub main_blocks: Option<&'a [String]>,
    /// 每个 %main 的行号
    pub main_block_lines: Option<&'a [usize]>,
    /// %max_stack_depth（None = 按后端缺省）
    pub max_stack_depth: Option<i32>,
    /// %max_errors（None = 缺省 8）
    pub max_errors: Option<i32>,
    /// %error_recovery_tokens（None = 缺省 3）
    pub error_recovery_tokens: Option<i32>,
    /// ll1 / slr / lalr / lrk / lalrk / ielr / …
    pub mode: String,
    /// LR(k) / LALR(k) 的 k（只对 lrk / lalrk）
    pub lookahead_k: i32,
    /// 目标语言：c / cpp17 / java / …
    pub lang: String,
    /// `%example "..."`；未声明时生成文档显示通用占位输入。
    pub example_input: Option<String>,
    /// C++17 产物的命名空间名与文件名前缀（`%namespace` / `--namespace`）。
    ///
    /// 空字符串 = 退化成现状：命名空间 `Parser`、产物文件名不带前缀。
    pub cpp_namespace: String,
    /// C99 公开符号前缀（%prefix / --prefix）
    pub c_prefix: String,
    /// C++17 产物的词法引擎（`%cpp_lexer` / `--cpp-lexer`）：std / dfa / vm。
    pub cpp_lexer: String,
    /// Rust 产物的词法引擎（`%rust_lexer` / `--rust-lexer`）：std / dfa。
    pub rust_lexer: String,
    /// Go 产物的词法引擎（`%go_lexer`）：std / dfa。
    pub go_lexer: String,
    /// 生成期回填：Rust DFA 是否真正启用（规则全兼容）。
    pub rust_dfa_active: bool,
    /// 使用下划线风格生成 C/C++ 接口。
    pub snake_case: bool,
    /// Python 产物的解析器类名（`%class` / `--class`）。
    pub python_class: String,
    /// `%package NAME`：C# 的 `namespace NAME`。
    pub package_name: String,
    /// `%import` 的名字（按出现顺序）
    pub imports: Option<&'a [String]>,
    /// `%class_body` … `%endbody`：原样插进解析器类内部的用户正文。
    ///
    /// `None` / 空串表示没写；只对 `--lang csharp` 有意义。
    pub class_body: Option<&'a str>,
    /// `%class_body` 标记所在的原文件行号（正文从它的下一行开始）。
    pub class_body_line: usize,
    /// 文法文件名
    pub source_name: String,
    /// 分析报告文本
    pub report_text: String,
    /// RESULT.md 是否带上分析报告全文（命令行 `--full-report`）。
    pub full_report: bool,
    /// 优先级配置
    pub priority: Option<&'a PriorityConfig>,
    /// 词法扩展配置
    pub lex_spec: Option<&'a LexSpec>,
    /// %code 拼接内容
    pub user_code: String,
    /// 文法的原始文本（只给 `--lang gram` 导出原文件用）。
    ///
    /// `None` 表示调用方没提供，`--lang gram` 会直接报错。
    pub grammar_text: Option<&'a str>,
    /// %value_type；没写时为 None
    pub value_type: Option<&'a str>,
    /// %union body；没写 %union 时为 None
    pub union_body: Option<&'a str>,
    /// %union 成员（声明序）
    pub union_members: Option<&'a [UnionMember]>,
    /// 符号 -> %union 成员
    pub symbol_value_member: Option<&'a BTreeMap<String, String>>,
    /// 已算好的分析结果；可为 None
    pub analysis: Option<&'a AnalysisResult>,
    /// %copy 指令；可为 None
    pub copies: Option<&'a [CopySpec]>,
}

impl<'a> ProjectRequest<'a> {
    /// 构造一个除必填字段外全部取缺省值的入参集合。
    pub fn new(grammar: &'a Grammar, tokens: &'a [String]) -> Self {
        ProjectRequest {
            grammar,
            tokens,
            token_defs: None,
            strict_regex: false,
            tree: false,
            teach: false,
            mermaid: false,
            uses_error: false,
            error_context: false,
            destructors: None,
            sync_tokens: None,
            has_epilogue: false,
            epilogue: None,
            space_chars: None,
            lines: None,
            main_blocks: None,
            main_block_lines: None,
            max_stack_depth: None,
            max_errors: None,
            error_recovery_tokens: None,
            mode: "ielr".to_string(),
            lookahead_k: 1,
            lang: "cpp17".to_string(),
            example_input: None,
            cpp_namespace: String::new(),
            c_prefix: String::new(),
            cpp_lexer: "std".to_string(),
            rust_lexer: "std".to_string(),
            go_lexer: "std".to_string(),
            rust_dfa_active: false,
            snake_case: false,
            python_class: String::new(),
            package_name: String::new(),
            imports: None,
            class_body: None,
            class_body_line: 0,
            source_name: String::new(),
            report_text: String::new(),
            full_report: false,
            priority: None,
            lex_spec: None,
            user_code: String::new(),
            grammar_text: None,
            value_type: None,
            union_body: None,
            union_members: None,
            symbol_value_member: None,
            analysis: None,
            copies: None,
        }
    }
}

/// 产物清单（自定义语义值运行时；写 `%code` / `%union` 时多一个 parser_user.h）。
pub const K_PROJECT_FILES: [&str; 10] = [
    "parser.h",
    "parser.c",
    "parser_token.h",
    "parser_token.c",
    "parser_user.h",
    "parser_table.c",
    "main.c",
    "Makefile",
    "CMakeLists.txt",
    "RESULT.md",
];

/// 词法产物历史上就没填过模式标签：产物里留的是字面量 `__MODE_NAME__`。
///
/// 解析产物的同名文件由收尾阶段填上真标签。迁到模板引擎后这个差异靠
/// 「照旧传这个字面量」保持逐字节不变。
const LEGACY_MODE_MARKER: &str = "__MODE_NAME__";

/// 「生成信息」表里「优先级指令」那一行的一项（`result_info_precedence.md`）。
#[derive(Clone, Debug, Default)]
struct ResultPrecedenceRow {
    /// left / right / nonassoc
    assoc: String,
    /// 符号名
    name: String,
}

/// 「生成信息」表里「%token regex」那一行的一项（`result_info_regex.md`）。
#[derive(Clone, Debug, Default)]
struct ResultRegexRow {
    /// Token 名
    name: String,
    /// 正则正文
    pattern: String,
}

/// 「IELR(1) 状态拆分」小节里的一条拆分记录（`result_ielr_section.md`）。
#[derive(Clone, Debug, Default)]
struct ResultIelrSplit {
    /// 被拆的 LALR 状态号
    lalr_state: i64,
    /// 拆出来的子状态号
    parts: Vec<i64>,
    /// 触发拆分的那类 Token
    token: String,
    /// 冲突类型（移进 / 归约 或 归约 / 归约）
    kind: String,
    /// 为什么要拆
    reason: String,
}

/// 文档示例输入；未写 `%example` 时保留清楚的占位文本。
fn example_input(request: &ProjectRequest) -> String {
    request
        .example_input
        .clone()
        .unwrap_or_else(|| "<符合文法的语言>".to_string())
}

/// POSIX Shell 单引号字面量（单引号按 `'\''` 重新拼接）。
fn shell_quote(value: &str) -> String {
    let mut result = String::from("'");
    for ch in value.chars() {
        if ch == '\'' {
            result.push_str("'\\''");
        } else {
            result.push(ch);
        }
    }
    result.push('\'');
    result
}

/// C / C++ / Python 都能识别的双引号字符串字面量。
fn code_string_literal(value: &str) -> String {
    // 按字节处理：非 ASCII 的原样透传（C++ 版把 `char` 直接 push 进
    // `std::string`），这样才能保住中文占位文本的 UTF-8 编码
    let mut bytes: Vec<u8> = Vec::with_capacity(value.len() + 2);
    bytes.push(b'"');
    for raw in value.bytes() {
        match raw {
            b'\\' => bytes.extend_from_slice(b"\\\\"),
            b'"' => bytes.extend_from_slice(b"\\\""),
            b'\n' => bytes.extend_from_slice(b"\\n"),
            b'\r' => bytes.extend_from_slice(b"\\r"),
            b'\t' => bytes.extend_from_slice(b"\\t"),
            other if other < 0x20 || other == 0x7F => {
                bytes.push(b'\\');
                bytes.push(b'0' + ((other >> 6) & 7));
                bytes.push(b'0' + ((other >> 3) & 7));
                bytes.push(b'0' + (other & 7));
            }
            other => bytes.push(other),
        }
    }
    bytes.push(b'"');
    String::from_utf8_lossy(&bytes).into_owned()
}

/// 给 C99 产物的公开符号加上 `%prefix` / `--prefix` 前缀。
///
/// 只改标识符：`Parser` / `PARSER` 开头的名字按需替换，用户代码块（`%code` /
/// `%main` / `%epilogue` / `%postlex` / `%posttokens`）先占位保护，不会被误改。
fn apply_c_prefix(input: &str, request: &ProjectRequest) -> String {
    if request.c_prefix.is_empty() {
        return input.to_string();
    }
    let mut text = input.to_string();
    let mut saved: Vec<String> = Vec::new();
    let protect = |text: &mut String, saved: &mut Vec<String>, part: &str| {
        if part.is_empty() {
            return;
        }
        let mark = format!("__SE_USER_KEEP_{}__", saved.len());
        let mut position = 0usize;
        while let Some(found) = text[position..].find(part).map(|at| at + position) {
            text.replace_range(found..found + part.len(), &mark);
            position = found + mark.len();
        }
        saved.push(part.to_string());
    };
    if let Some(epilogue) = request.epilogue {
        protect(&mut text, &mut saved, epilogue);
    }
    if let Some(blocks) = request.main_blocks {
        for part in blocks {
            protect(&mut text, &mut saved, part);
        }
    }
    if let Some(lines) = request.lines.as_ref() {
        for part in lines.user_blocks {
            protect(&mut text, &mut saved, part);
        }
    }
    if request.snake_case {
        if let Some(lex_spec) = request.lex_spec {
            let post_lex = crate::utils::collapse_blank_lines(&lex_spec.post_lex);
            let post_tokens = crate::utils::collapse_blank_lines(&lex_spec.post_tokens);
            protect(&mut text, &mut saved, &post_lex);
            protect(&mut text, &mut saved, &post_tokens);
        }
    }
    let upper = request.c_prefix.to_ascii_uppercase();
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut index = 0usize;
    while index < bytes.len() {
        let ch = bytes[index];
        if ch.is_ascii_alphabetic() || ch == b'_' {
            let mut end = index + 1;
            while end < bytes.len()
                && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_')
            {
                end += 1;
            }
            let id = &text[index..end];
            let keep = id.starts_with("PARSER_USER_")
                || id == "PARSER_MEMSET"
                || id == "PARSER_MEMCPY";
            match (keep, id.find("Parser"), id.find("PARSER")) {
                (false, Some(found), _) => {
                    out.push_str(&id[..found]);
                    out.push_str(&request.c_prefix);
                    out.push_str(&id[found + 6..]);
                }
                (false, None, Some(found)) => {
                    out.push_str(&id[..found]);
                    out.push_str(&upper);
                    out.push_str(&id[found + 6..]);
                }
                _ => out.push_str(id),
            }
            index = end;
        } else {
            let ch_len = text[index..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
            out.push_str(&text[index..index + ch_len]);
            index += ch_len;
        }
    }
    for (order, part) in saved.iter().enumerate() {
        let mark = format!("__SE_USER_KEEP_{order}__");
        let mut position = 0usize;
        while let Some(found) = out[position..].find(&mark).map(|at| at + position) {
            out.replace_range(found..found + mark.len(), part);
            position = found + part.len();
        }
    }
    out
}

/// 派生生成器接口的下划线名称。
///
/// * `id`：源标识符。
/// * `cpp`：是否为 C++17。
/// * `prefix`：C99 当前符号前缀。
fn generated_snake_name(id: &str, cpp: bool, prefix: &str) -> String {
    // 语义值类型是 %code 和 PARSER_USER_* 可提供的跨语言接口。
    if id == format!("{prefix}Value_T") || id == "Parser_UserTokenValue" {
        return id.to_string();
    }
    if cpp {
        if id == "ParserError_T" {
            return "ParserError".to_string();
        }
        if id.starts_with("Parser_") {
            return to_snake_case(id);
        }
        const MEMBERS: &[&str] = &[
            "addChild",
            "cachedSemanticRevision",
            "checkpointInterval",
            "childCount",
            "currentLocation",
            "endToken",
            "forestEdgeCount",
            "forestNode",
            "forestNodeCount",
            "forestRoots",
            "fromNode",
            "glrResult",
            "glrResultCount",
            "glrTree",
            "invalidatedForestEdgeCount",
            "invalidatedForestNodes",
            "invalidatedReduceEntries",
            "lastError",
            "lastRegexResult",
            "m_tokenText",
            "m_tokenType",
            "makeUnique",
            "newBegin",
            "newEnd",
            "nextForestId",
            "oldBegin",
            "oldEnd",
            "parseTree",
            "rawValue",
            "rebuiltForestNodeCount",
            "reduceEntries",
            "reduceVisitCount",
            "resultCount",
            "reusedForestNodeCount",
            "reusedSemanticResults",
            "runGlr",
            "runGlrIncremental",
            "runGlrTree",
            "runGlrTreeIncremental",
            "runText",
            "runTextIncremental",
            "semanticResultsReusable",
            "semanticReuse",
            "semanticRevision",
            "setAmbiguityResolver",
            "setErrorFormatter",
            "setLocation",
            "setRegexLimits",
            "startToken",
            "statusName",
            "tokenChange",
            "tokenIndex",
            "tokenName",
            "tokenText",
            "tokenType",
            "toNode",
            "toString",
            "treeMode",
        ];
        return if MEMBERS.contains(&id) { to_snake_case(id) } else { id.to_string() };
    }
    // 函数、类型、结构体标签和表都使用同一个 C99 前缀。
    let start = id.find(|ch: char| ch != '_');
    let name = match start {
        Some(start) if id[start..].starts_with("s_") => Some(start + 2),
        other => other,
    };
    if let Some(name) = name {
        if id[name..].starts_with(prefix) && id.len() > name + prefix.len() {
            let next = id.as_bytes()[name + prefix.len()];
            if next == b'_' || next.is_ascii_uppercase() {
                return format!(
                    "{}{}_{}",
                    &id[..name],
                    to_snake_case(prefix),
                    to_snake_case(&id[name + prefix.len()..])
                );
            }
        }
    }
    const MEMBERS: &[&str] = &[
        "childCapacity",
        "childCount",
        "pAccept",
        "pName",
        "pText",
        "pTrans",
        "ppChildren",
        "startState",
        "stateCount",
        "textMode",
        "textPosition",
        "trapState",
    ];
    if MEMBERS.contains(&id) {
        to_snake_case(id)
    } else {
        id.to_string()
    }
}

/// 判断字节是不是标识符首字符（与 C++ 版一致：`_`、非 ASCII、字母）。
fn identifier_start(raw: u8) -> bool {
    raw == b'_' || raw >= 128 || raw.is_ascii_alphabetic()
}

/// 判断字节是不是标识符后续字符。
fn identifier_part(raw: u8) -> bool {
    identifier_start(raw) || raw.is_ascii_digit()
}

/// 转换生成器标识符，保留文法代码段、字符串、字符与注释。
fn apply_naming_style(
    text: &str,
    request: &ProjectRequest,
    cpp: bool,
    prefix: &str,
) -> String {
    if !request.snake_case {
        return text.to_string();
    }
    let bytes = text.as_bytes();
    let mut hook_bodies: BTreeMap<usize, usize> = BTreeMap::new();
    if let Some(lex_spec) = request.lex_spec {
        for hook in [&lex_spec.post_lex, &lex_spec.post_tokens] {
            if hook.is_empty() {
                continue;
            }
            let body = if cpp { hook.clone() } else { crate::utils::collapse_blank_lines(hook) };
            let needle = format!("\n{body}\n");
            if let Some(position) = text.find(&needle) {
                hook_bodies.insert(position + 1, body.len());
            }
        }
    }
    let mut result: Vec<u8> = Vec::with_capacity(text.len());
    let mut grammar_code = false;
    let mut start = 0usize;
    while start < bytes.len() {
        let mut end = start + 1;
        let ch = bytes[start];
        if let Some(length) = hook_bodies.get(&start) {
            end = start + length;
        } else if ch == b'#' && bytes[start..].starts_with(b"#line") {
            end = match find_byte(bytes, b'\n', end) {
                Some(found) => found,
                None => bytes.len(),
            };
            let directive = &text[start..end];
            if directive.contains(crate::code_gen::GRAMMAR_FILE_PLACEHOLDER) {
                grammar_code = true;
            } else if directive.contains(crate::code_gen::LINE_BACK_PLACEHOLDER) {
                grammar_code = false;
            }
        } else if bytes[start..].starts_with(b"/*") {
            end = match find_bytes(bytes, b"*/", start + 2) {
                Some(found) => found + 2,
                None => bytes.len(),
            };
        } else if bytes[start..].starts_with(b"//") {
            loop {
                end = match find_byte(bytes, b'\n', end) {
                    Some(found) => found,
                    None => {
                        end = bytes.len();
                        break;
                    }
                };
                if end == bytes.len() {
                    break;
                }
                let last = end - usize::from(bytes[end - 1] == b'\r') * 2 - usize::from(bytes[end - 1] != b'\r');
                end += 1;
                if bytes[last] != b'\\' || end >= bytes.len() {
                    break;
                }
            }
        } else if ch.is_ascii_digit() {
            // 数字中的单引号是 C++ 数字分隔符。
            while end < bytes.len()
                && (identifier_part(bytes[end])
                    || (cpp
                        && bytes[end] == b'\''
                        && end + 1 < bytes.len()
                        && identifier_part(bytes[end + 1])))
            {
                end += 1;
            }
        } else if ch == b'"' || ch == b'\'' {
            while end < bytes.len() {
                let current = bytes[end];
                end += 1;
                if current == ch {
                    break;
                }
                if current == b'\\' && end < bytes.len() {
                    end += 1;
                }
            }
        } else if identifier_start(ch) {
            while end < bytes.len() && identifier_part(bytes[end]) {
                end += 1;
            }
            let id = &text[start..end];
            if end < bytes.len()
                && bytes[end] == b'"'
                && matches!(id, "R" | "u8R" | "uR" | "UR" | "LR")
            {
                if let Some(open) = find_byte(bytes, b'(', end + 1) {
                    if open - end <= 17 {
                        let terminator = format!("){}\"", &text[end + 1..open]);
                        end = match text[open + 1..].find(&terminator) {
                            Some(found) => open + 1 + found + terminator.len(),
                            None => bytes.len(),
                        };
                    }
                }
            }
            // 词法器里 value 的子成员来自文法的 %union。
            else if !grammar_code
                && !(start >= 7 && bytes[start - 7..start].starts_with(b".value."))
                && !(start >= 8 && bytes[start - 8..start].starts_with(b"->value."))
            {
                result.extend_from_slice(generated_snake_name(id, cpp, prefix).as_bytes());
                start = end;
                continue;
            }
        }
        result.extend_from_slice(&bytes[start..end]);
        start = end;
    }
    String::from_utf8_lossy(&result).into_owned()
}

/// 从 `from` 开始找单个字节。
fn find_byte(bytes: &[u8], needle: u8, from: usize) -> Option<usize> {
    bytes.iter().skip(from).position(|raw| *raw == needle).map(|at| at + from)
}

/// 从 `from` 开始找字节串。
fn find_bytes(bytes: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || from > bytes.len() {
        return None;
    }
    bytes[from..]
        .windows(needle.len())
        .position(|window| window == needle)
        .map(|at| at + from)
}

/// 把字符串里的全部 needle 替换成 replacement。
fn replace_all(text: &str, needle: &str, replacement: &str) -> String {
    if needle.is_empty() {
        return text.to_string();
    }
    let mut result = String::new();
    let mut position = 0usize;
    while let Some(found) = text[position..].find(needle).map(|at| at + position) {
        result.push_str(&text[position..found]);
        result.push_str(replacement);
        position = found + needle.len();
    }
    result.push_str(&text[position..]);
    result
}

/// 把每一行行首的 `static const` 改成 `const`（分文件布局用）。
fn strip_static_const(text: &str) -> String {
    let mut result = String::new();
    let mut position = 0usize;
    loop {
        let line_end = text[position..].find('\n').map(|at| at + position);
        let stop = line_end.unwrap_or(text.len());
        let mut line = text[position..stop].to_string();
        if let Some(rest) = line.strip_prefix("static const ") {
            line = format!("const {rest}");
        }
        result.push_str(&line);
        match line_end {
            Some(end) => {
                result.push('\n');
                position = end + 1;
            }
            None => break,
        }
    }
    result
}

/// 去掉字符串末尾的空白。
fn rstrip_whitespace(text: &str) -> String {
    text.trim_end_matches([' ', '\t', '\n', '\r', '\u{b}', '\u{c}']).to_string()
}

/// 一条 `%copy` 展开后的产物：输出名（可含子目录）与内容。
#[derive(Clone, Debug, Default)]
struct CopyEntry {
    /// 相对输出目录的路径
    name: String,
    /// 文件内容（二进制原样）
    content: Vec<u8>,
}

/// 以二进制方式读取文件。
fn read_binary_file(path: &Path) -> Result<Vec<u8>, Error> {
    fs::read(path).map_err(|_| Error::new(format!("无法读取 %copy 源文件: {}", path.display()), 0))
}

/// 把 `%copy` 指定的文件 / 目录展开成「输出名 -> 内容」。
///
/// `file` 默认按文件名放进输出目录；`dir` 递归拷贝，输出名是
/// 源目录名 + 相对路径（如 `lib/util.h`），保持同样的目录层次。
fn load_copy_entries(copies: &[CopySpec]) -> Result<Vec<CopyEntry>, Error> {
    let mut entries: Vec<CopyEntry> = Vec::new();
    for copy in copies {
        let source = Path::new(&copy.path);
        if copy.kind == "dir" {
            if !source.is_dir() {
                return Err(Error::new(format!("%copy 目录不存在: {}", copy.path), 0));
            }
            let mut files: Vec<PathBuf> = Vec::new();
            collect_regular_files(source, &mut files)?;
            files.sort();
            let base = source.file_name().map(|name| name.to_string_lossy().into_owned());
            for file in files {
                let relative = file.strip_prefix(source).unwrap_or(&file);
                let name = match &base {
                    Some(base) => {
                        let mut parts: Vec<String> = vec![base.clone()];
                        for part in relative.components() {
                            parts.push(part.as_os_str().to_string_lossy().into_owned());
                        }
                        parts.join("/")
                    }
                    None => relative.to_string_lossy().replace('\\', "/"),
                };
                let content = read_binary_file(&file)?;
                entries.push(CopyEntry { name, content });
            }
        } else {
            if !source.is_file() {
                return Err(Error::new(format!("%copy 文件不存在: {}", copy.path), 0));
            }
            let content = read_binary_file(source)?;
            let name = source
                .file_name()
                .map(|value| value.to_string_lossy().into_owned())
                .unwrap_or_default();
            entries.push(CopyEntry { name, content });
        }
    }
    Ok(entries)
}

/// 递归收集目录下的普通文件。
fn collect_regular_files(root: &Path, out: &mut Vec<PathBuf>) -> Result<(), Error> {
    let reader = fs::read_dir(root)
        .map_err(|_| Error::new(format!("%copy 目录不存在: {}", root.display()), 0))?;
    for entry in reader.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_regular_files(&path, out)?;
        } else if path.is_file() {
            out.push(path);
        }
    }
    Ok(())
}

/// 从拷贝项里挑出指定后缀的输出名。
fn copy_names_with_suffix(entries: &[CopyEntry], suffix: &str) -> Vec<String> {
    entries
        .iter()
        .filter(|entry| entry.name.len() >= suffix.len() && entry.name.ends_with(suffix))
        .map(|entry| entry.name.clone())
        .collect()
}

/// C 产物里带扩展名的文件名（[`rename_product_files`] 只换这些）。
const C_PRODUCT_NAMES: [&str; 7] = [
    "parser.h",
    "parser.c",
    "parser_token.h",
    "parser_token.c",
    "parser_table.c",
    "main.c",
    "parser_user.h",
];

/// C++17 产物里带扩展名的文件名（[`rename_product_files`] 只换这些）。
const CPP17_PRODUCT_NAMES: [&str; 4] = ["parser.hpp", "parser.cpp", "main.cpp", "parser_user.h"];

/// 把构建脚本 / RESULT.md 里写死的产物文件名换成带前缀的名字。
///
/// 只换带扩展名的产物名（`libparser.a`、`parser_demo`、`%copy` 拷进来的用户
/// 文件都不动）。前缀为空时原样返回。
fn rename_product_files(text: &str, prefix: &str, cpp17: bool) -> String {
    if prefix.is_empty() {
        return text.to_string();
    }
    let names: &[&str] = if cpp17 { &CPP17_PRODUCT_NAMES } else { &C_PRODUCT_NAMES };
    let mut result = text.to_string();
    for name in names {
        result = replace_all(&result, name, &format!("{prefix}_{name}"));
    }
    result
}

/// 生成 `parser_table.c`：分析表 / 产生式表 / 树元数据表。
fn generator_parser_table_c(
    tree: bool,
    table_text: &str,
    tree_tables_text: &str,
    mode_label: &str,
) -> String {
    // 分文件布局下表不再是 static：parser.c 通过 extern 引用它们
    let table_body = strip_static_const(table_text);
    let tree_body = if tree { format!("\n{}", strip_static_const(tree_tables_text)) } else { String::new() };
    render(
        "c99_parser_table.c",
        vec![
            ("mode_name", Value::str(mode_label)),
            ("table_text", Value::str(table_body)),
            ("tree_tables", Value::str(tree_body)),
        ],
    )
}

/// 生成 C 产物的 Makefile。
fn generator_makefile_custom(
    user_header: bool,
    copy_sources: &[String],
    copy_headers: &[String],
    mode_label: &str,
) -> String {
    render(
        "Makefile_custom",
        vec![
            ("mode_name", Value::str(mode_label)),
            ("user_header", Value::bool(user_header)),
            ("lib_srcs", strings(copy_sources)),
            ("hdr_srcs", strings(copy_headers)),
        ],
    )
}

/// 生成 C++17 产物的 Makefile（产物名带 `%namespace` 前缀）。
fn generator_makefile_cpp17(
    user_header: bool,
    copy_sources: &[String],
    copy_headers: &[String],
    prefix: &str,
    mode_label: &str,
) -> String {
    let text = render(
        "Makefile_custom_cpp17",
        vec![
            ("mode_name", Value::str(mode_label)),
            ("user_header", Value::bool(user_header)),
            ("lib_srcs", strings(copy_sources)),
            ("hdr_srcs", strings(copy_headers)),
        ],
    );
    rename_product_files(&text, prefix, true)
}

/// 生成 C 产物的 `CMakeLists.txt`。
fn generator_cmake_custom(copy_sources: &[String], mode_label: &str) -> String {
    render(
        "CMakeLists_custom.txt",
        vec![
            ("mode_name", Value::str(mode_label)),
            ("copy_sources", strings(copy_sources)),
        ],
    )
}

/// 生成 C++17 产物的 `CMakeLists.txt`（产物名带 `%namespace` 前缀）。
fn generator_cmake_cpp17(copy_sources: &[String], prefix: &str, mode_label: &str) -> String {
    let text = render(
        "CMakeLists_custom_cpp17.txt",
        vec![
            ("mode_name", Value::str(mode_label)),
            ("copy_sources", strings(copy_sources)),
        ],
    );
    rename_product_files(&text, prefix, true)
}

/// 按模板名渲染（占位符名字用 `&str` 摆，内部转成 `String`）。
fn render(name: &str, values: Vec<(&str, Value)>) -> String {
    crate::code_gen::render_template_internal(
        name,
        values
            .into_iter()
            .map(|(key, value)| (key.to_string(), value))
            .collect(),
    )
}

/// 往片段表里放一份模板正文（`{% include %}` 用）。
fn put(snippets: &mut SnippetTable, name: &str, template: &str) {
    snippets.insert(name.to_string(), load_template(template).as_str().to_string());
}

/// 摆一个对象值（模板里按 `row.field` 取）。
fn obj(pairs: Vec<(&str, Value)>) -> Value {
    Value::Object(pairs.into_iter().map(|(key, value)| (key.to_string(), value)).collect())
}

/// 摆一串字符串值。
fn strings(items: &[String]) -> Value {
    Value::Array(items.iter().map(Value::str).collect())
}

/// 生成 RESULT.md：生成信息、产物清单、编译运行说明与分析报告。
fn generator_result_md(
    request: &ProjectRequest,
    mode: &str,
    analysis: &AnalysisResult,
    product_files: &[String],
) -> String {
    let sample = example_input(request);
    let sample_shell = shell_quote(&sample);
    let sample_code = code_string_literal(&sample);
    let mode_label = mode_label_text(mode);
    // LR(k) / LALR(k) 的标签要带上实际的 k（mode_label_text 只有模式名）
    let mode_label_value = if matches!(mode, "lrk" | "lalrk" | "slrk" | "llk") {
        let family = match mode {
            "lrk" => "LR(",
            "lalrk" => "LALR(",
            "slrk" => "SLR(",
            _ => "LL(",
        };
        format!("{family}{})", analysis.lookahead_k.max(1))
    } else {
        mode_label
    };
    // 产物语言：python 走 Python 后端；缺省与任何非 "c" 的取值都走 C++17
    let python = request.lang == "python";
    let cpp17 = !python && request.lang != "c";
    let main_file_name = if python {
        "main.py"
    } else if cpp17 {
        "main.cpp"
    } else {
        "main.c"
    };
    // 「只当解析库用时」那一句：直接用具体文件名拼，免得依赖占位符替换顺序
    let lib_note = if python {
        "只当解析库用时 `import parser` 即可：`parser.py` 里词法器、\
         分析驱动与公开 API 都齐了，没有编译 / 链接步骤。\n"
            .to_string()
    } else if cpp17 {
        format!(
            "只当解析库用时去掉 `{main_file_name}`；解析器的运行时就是 \
             `parser.cpp` 一个文件（接口是 `parser.hpp`），链进你的程序\
             即可，不需要额外链接选项。\n"
        )
    } else {
        format!(
            "只当解析库用时去掉 `{main_file_name}`；链接时 parser 需要与\n\
             `parser_token.c` / `parser_table.c` 一起编译。\n"
        )
    };
    // C / C++17 的「编译运行」段：`{{ link_command }}` / `{{ lib_note }}` 由
    // result_run_section_c_cpp17.md 取值（Python 走自己的那份模板）。
    let link_command = if cpp17 {
        "g++ -std=c++17 -Wall -Wextra -O2 parser.cpp main.cpp -lm -o parser_demo"
    } else {
        "gcc -std=c99 -Wall -Wextra -O2 *.c -lm -o parser_demo"
    };
    // 优先级按 (数值, 名字) 排序，与 Python 的 sorted(key=...) 一致
    let mut precedence_order: Vec<(i32, String)> = Vec::new();
    for (name, value) in &analysis.priority.precedence {
        precedence_order.push((*value, name.clone()));
    }
    precedence_order.sort();
    let mut precedence: Vec<ResultPrecedenceRow> = Vec::new();
    for (_, name) in precedence_order {
        let assoc_name = analysis
            .priority
            .associativity
            .get(&name)
            .cloned()
            .unwrap_or_else(|| "left".to_string());
        precedence.push(ResultPrecedenceRow {
            assoc: match assoc_name.as_str() {
                "right" => "right".to_string(),
                "nonassoc" => "nonassoc".to_string(),
                _ => "left".to_string(),
            },
            name,
        });
    }
    let empty_lex = LexSpec::default();
    let lex_spec = request.lex_spec.unwrap_or(&empty_lex);
    let identifier_text = lex_spec
        .identifier
        .clone()
        .unwrap_or_else(|| "未使用".to_string());

    // 位置信息 / %commit：公开 API 就在既有产物文件里，这一节由
    // result_api_section.md 排版（名字与所有权写清楚；C99 的释放约定也在那）
    let has_commits = !lex_spec.commits.is_empty();
    let lex_mode = is_lex_mode(mode);
    // 词法产物的接口在 lexer.h 里，与解析产物的文件不同
    let api_file_name = if python {
        "parser.py".to_string()
    } else if cpp17 {
        "parser.hpp".to_string()
    } else if lex_mode {
        "lexer.h".to_string()
    } else {
        "parser.h".to_string()
    };
    let loc_api_name = if python {
        "engine.current_location()".to_string()
    } else if cpp17 {
        "Engine::currentLocation()".to_string()
    } else if lex_mode {
        "Parser_LexCurrentLocation(&lexer)".to_string()
    } else {
        "Parser_CurrentLocation()".to_string()
    };
    let commit_api_name = if python {
        "ParserCommit / engine.commits".to_string()
    } else if cpp17 {
        "ParserCommit / Engine::commits()".to_string()
    } else if lex_mode {
        "ParserCommit / Parser_LexGetCommits(&lexer)".to_string()
    } else {
        "ParserCommit / Parser_GetCommits()".to_string()
    };
    let free_api_name = if lex_mode {
        "Parser_LexFreeCommits(&lexer)".to_string()
    } else {
        "Parser_FreeCommits()".to_string()
    };
    // 「取完要手动释放」那一行只有 C99 需要（另外两档有 RAII / GC）
    let show_free_commits = !python && !cpp17;

    // 正则 Token 一行（空数组时模板里写「未使用」）
    let regex_tokens: Vec<ResultRegexRow> = lex_spec
        .regex
        .iter()
        .map(|(name, pattern)| ResultRegexRow {
            name: name.clone(),
            pattern: pattern.clone(),
        })
        .collect();

    let mut resolutions_text = String::new();
    for entry in &analysis.resolutions {
        if !resolutions_text.is_empty() {
            resolutions_text.push('\n');
        }
        resolutions_text.push_str(&resolution_line(entry));
    }
    if resolutions_text.is_empty() {
        resolutions_text = "（无）".to_string();
    }
    let mut unresolved_text = String::new();
    for entry in &analysis.unresolved {
        if !unresolved_text.is_empty() {
            unresolved_text.push('\n');
        }
        unresolved_text.push_str(&entry.text);
    }
    if unresolved_text.is_empty() {
        unresolved_text = "（无）".to_string();
    }

    // 状态机图示：模式里没有 LR 状态机（LL(1)）时文法图不生成，词法图仍可能有
    let mermaid_state = if !request.mermaid {
        "未启用"
    } else if is_lr_mode(mode) {
        "启用（LR 状态机 + 词法 DFA）"
    } else {
        "启用（只有词法 DFA）"
    };
    // 教学模式只对确定性 LR 模式生效，其它模式在命令行入口就被忽略了
    let teach_state = if !analysis.teach {
        "未启用"
    } else if is_lr_mode(mode) {
        "启用（教学模式）"
    } else {
        "未启用"
    };
    // %sync：不进分析层，只在这里把锚点清单摆好
    let sync_tokens: Vec<String> = match request.sync_tokens {
        Some(tokens) if !tokens.is_empty() => tokens.to_vec(),
        _ => Vec::new(),
    };
    let max_errors_name = if python {
        "Parser.max_errors"
    } else if cpp17 {
        "Parser::kMaxErrors"
    } else {
        "PARSER_MAX_ERRORS"
    };
    let is_ll1 = analysis.mode == "ll1";

    // 容量宏 / 容量常量：只有文法里写了 %max_stack_depth / %max_errors /
    // %error_recovery_tokens 时才单列一节（没写时模板里整段不出现）
    let caps_present = request.max_stack_depth.is_some()
        || request.max_errors.is_some()
        || request.error_recovery_tokens.is_some();
    // C++17 / Python 叫「常量」，C 叫「宏」
    let caps_const = cpp17 || python;
    let stack_name = if python {
        "Parser.max_stack_depth"
    } else if cpp17 {
        "Parser::kMaxStackDepth"
    } else {
        "PARSER_MAX_STACK_DEPTH"
    };
    let errors_name = max_errors_name;
    let recovery_name = if python {
        "Parser.error_recovery_tokens"
    } else if cpp17 {
        "Parser::kErrorRecoveryTokens"
    } else {
        "PARSER_ERROR_RECOVERY_TOKENS"
    };
    let stack_value = request
        .max_stack_depth
        .unwrap_or(if caps_const { 0 } else { MAX_STACK_DEPTH_DEFAULT })
        .to_string();
    let errors_value = request.max_errors.unwrap_or(MAX_ERRORS_DEFAULT).to_string();
    let recovery_value = request
        .error_recovery_tokens
        .unwrap_or(ERROR_RECOVERY_TOKENS_DEFAULT)
        .to_string();
    let stack_source = if request.max_stack_depth.is_some() {
        "`%max_stack_depth`"
    } else {
        "缺省"
    };
    let errors_source = if request.max_errors.is_some() {
        "`%max_errors`"
    } else {
        "缺省"
    };
    let recovery_source = if request.error_recovery_tokens.is_some() {
        "`%error_recovery_tokens`"
    } else {
        "缺省"
    };

    // %epilogue / %main：只有文法里写了这两个段时才单列一节
    let main_count = request.main_blocks.map(|blocks| blocks.len()).unwrap_or(0);
    let has_user_sections = request.has_epilogue || main_count > 0;
    let user_parser_name = if python {
        "parser.py"
    } else if cpp17 {
        "parser.cpp"
    } else {
        "parser.c"
    };
    let user_namespace = if cpp17 {
        crate::code_gen_cpp17::namespace_name(request)
    } else {
        String::new()
    };

    let is_ielr = mode == "ielr";
    let ielr_splits: Vec<ResultIelrSplit> = analysis
        .ielr_splits
        .iter()
        .map(|split| ResultIelrSplit {
            lalr_state: i64::from(split.lalr_state),
            parts: split.parts.iter().map(|part| i64::from(*part)).collect(),
            token: split.token.clone(),
            kind: split.kind.clone(),
            reason: split.reason.clone(),
        })
        .collect();

    let has_lookahead = matches!(mode, "lrk" | "lalrk" | "slrk" | "llk");
    let lookahead_is_llk = mode == "llk";
    let lookahead_family = match mode {
        "lalrk" => "LALR",
        "slrk" => "SLR",
        "llk" => "LL",
        _ => "LR",
    };

    // 状态机图示：产物清单里出现 mermaid/ 才算生成了
    let mermaid_files: Vec<String> = product_files
        .iter()
        .filter(|name| name.starts_with("mermaid/"))
        .cloned()
        .collect();

    // 各小节的模板都在自己的 .tmpl 里，RESULT.md 用 {% include %} 拼进来：
    // 名字对应哪一份模板由后端决定，不该出现的名字不放（include 出空串）
    let mut snippets: SnippetTable = SnippetTable::new();
    put(&mut snippets, "run_section", if python {
            "result_run_section_python.md"
        } else {
            "result_run_section_c_cpp17.md"
        });
    put(&mut snippets, "runtime_section", if python {
            "result_runtime_section_python.md"
        } else if cpp17 {
            "result_runtime_section_cpp17.md"
        } else {
            "result_runtime_section_custom.md"
        });
    if request.tree {
        put(&mut snippets, "tree_section", if python {
                "result_tree_section_python.md"
            } else if cpp17 {
                "result_tree_section_cpp17.md"
            } else {
                "result_tree_section_custom.md"
            });
    }
    // 绘图（语法树 / 语法图）：目前只有 Python 档白名单模式会发这套方法
    if python && (is_tree_draw_mode(&analysis.mode) || is_glr_mode(&analysis.mode)) {
        put(&mut snippets, "draw_section", if is_glr_mode(&analysis.mode) {
                "result_draw_section_python_glr.md"
            } else {
                "result_draw_section_python.md"
            });
    }
    // 「生成信息」表里那两行（语言中立）
    put(&mut snippets, "info_precedence", "result_info_precedence.md");
    put(&mut snippets, "info_regex", "result_info_regex.md");
    // 语言说明：C 档没有这一段
    if python {
        put(&mut snippets, "lang_note_section", "result_lang_note_python.md");
    } else if cpp17 {
        put(&mut snippets, "lang_note_section", "result_lang_note_cpp17.md");
    }
    // 数据驱动小节：有无由模板里的条件判断决定
    put(&mut snippets, "api_section", "result_api_section.md");
    put(&mut snippets, "sync_section", "result_sync_section.md");
    put(&mut snippets, "caps_section", "result_caps_section.md");
    put(&mut snippets, "user_section", "result_user_section.md");
    put(&mut snippets, "lookahead_section", "result_lookahead_section.md");
    put(&mut snippets, "ielr_section", "result_ielr_section.md");
    put(&mut snippets, "mermaid_section", "result_mermaid_section.md");

    let precedence_values: Vec<Value> = precedence
        .iter()
        .map(|row| {
            obj(vec![
                ("assoc", Value::str(row.assoc.clone())),
                ("name", Value::str(row.name.clone())),
            ])
        })
        .collect();
    let regex_values: Vec<Value> = regex_tokens
        .iter()
        .map(|row| {
            obj(vec![
                ("name", Value::str(row.name.clone())),
                ("pattern", Value::str(row.pattern.clone())),
            ])
        })
        .collect();
    let split_values: Vec<Value> = ielr_splits
        .iter()
        .map(|row| {
            let parts: Vec<Value> = row.parts.iter().map(|part| Value::int(*part)).collect();
            obj(vec![
                ("lalr_state", Value::int(row.lalr_state)),
                ("parts", Value::Array(parts)),
                ("token", Value::str(row.token.clone())),
                ("kind", Value::str(row.kind.clone())),
                ("reason", Value::str(row.reason.clone())),
            ])
        })
        .collect();

    // 数据摆成「名字 → 值」交给 RESULT.md 与它 include 进来的各小节模板
    let values: Vec<(&str, Value)> = vec![
        (
            "source_name",
            Value::str(if request.source_name.is_empty() {
                "(命令行内联文法)".to_string()
            } else {
                request.source_name.clone()
            }),
        ),
        ("mode_label", Value::str(mode_label_value)),
        (
            "lang_label",
            Value::str(if python {
                "Python"
            } else if cpp17 {
                "C++17"
            } else {
                "C99"
            }),
        ),
        ("tree_state", Value::str(if request.tree { "启用" } else { "未启用" })),
        ("teach_state", Value::str(teach_state)),
        ("mermaid_state", Value::str(mermaid_state)),
        (
            "expect",
            Value::str(match analysis.priority.expect_conflicts {
                Some(value) => value.to_string(),
                None => "未使用".to_string(),
            }),
        ),
        ("identifier", Value::str(identifier_text)),
        // 「生成信息」表里那两行 + 各小节
        ("precedence", Value::Array(precedence_values)),
        ("regex_tokens", Value::Array(regex_values)),
        ("class_name", Value::str(crate::code_gen_python::class_name(request))),
        ("loc_api", Value::str(loc_api_name)),
        ("loc_file", Value::str(api_file_name.clone())),
        ("has_commits", Value::bool(has_commits)),
        ("commit_api", Value::str(commit_api_name)),
        ("commit_file", Value::str(api_file_name.clone())),
        ("show_free_commits", Value::bool(show_free_commits)),
        ("free_api", Value::str(free_api_name)),
        ("free_file", Value::str(api_file_name)),
        ("sync_tokens", strings(&sync_tokens)),
        ("max_errors_name", Value::str(max_errors_name)),
        ("is_ll1", Value::bool(is_ll1)),
        ("caps_present", Value::bool(caps_present)),
        ("caps_const", Value::bool(caps_const)),
        ("python", Value::bool(python)),
        ("cpp17", Value::bool(cpp17)),
        ("stack_name", Value::str(stack_name)),
        ("stack_value", Value::str(stack_value)),
        ("stack_source", Value::str(stack_source)),
        ("errors_name", Value::str(errors_name)),
        ("errors_value", Value::str(errors_value)),
        ("errors_source", Value::str(errors_source)),
        ("recovery_name", Value::str(recovery_name)),
        ("recovery_value", Value::str(recovery_value)),
        ("recovery_source", Value::str(recovery_source)),
        ("has_user_sections", Value::bool(has_user_sections)),
        ("has_epilogue", Value::bool(request.has_epilogue)),
        ("main_count", Value::int(main_count as i64)),
        ("parser_name", Value::str(user_parser_name)),
        ("main_name", Value::str(main_file_name)),
        ("namespace_name", Value::str(user_namespace)),
        ("is_ielr", Value::bool(is_ielr)),
        ("lalr_state_count", Value::int(i64::from(analysis.ielr_lalr_state_count))),
        ("ielr_state_count", Value::int(analysis.state_count() as i64)),
        ("lr1_state_count", Value::int(i64::from(analysis.lr1_state_count))),
        ("action_count", Value::int(analysis.action.len() as i64)),
        ("transition_count", Value::int(analysis.transitions.len() as i64)),
        ("ielr_splits", Value::Array(split_values)),
        ("has_lookahead", Value::bool(has_lookahead)),
        ("lookahead_is_llk", Value::bool(lookahead_is_llk)),
        ("family", Value::str(lookahead_family)),
        ("k", Value::int(i64::from(analysis.lookahead_k))),
        ("select_count", Value::int(analysis.table.len() as i64)),
        ("action_state_count", Value::int(analysis.state_count() as i64)),
        (
            "lookahead_column_count",
            Value::int(analysis.lookahead_columns.len() as i64),
        ),
        ("mermaid_files", strings(&mermaid_files)),
        ("product_files", strings(product_files)),
        ("resolutions", Value::str(resolutions_text)),
        ("unresolved", Value::str(unresolved_text)),
        ("report", Value::str(rstrip_whitespace(&request.report_text))),
        // RESULT.md 默认是简化版（到「未消解冲突」收尾）：末尾那一节
        // `## 文法分析报告` 只在 --full-report 时输出，模板里用 {% if %} 把关。
        ("full_report", Value::bool(request.full_report)),
        // 下面几个不直接出现在 RESULT.md 里，是给 include 进来的
        // 「编译运行」片段用的——片段按模板渲染，用的是同一个上下文。
        ("main_file", Value::str(main_file_name)),
        ("link_command", Value::str(link_command)),
        ("lib_note", Value::str(lib_note)),
        ("example_shell", Value::str(sample_shell)),
        ("example_code", Value::str(sample_code)),
    ];
    let text = match crate::template_engine::render_values_with_snippets(
        load_template("RESULT.md").as_str(),
        values
            .into_iter()
            .map(|(key, value)| (key.to_string(), value))
            .collect(),
        &snippets,
    ) {
        Ok(text) => text,
        Err(message) => crate::error::fatal_internal(&format!("RESULT.md 渲染失败：{message}")),
    };
    // RESULT.md 里的文件名（产物清单来自 displayFiles，正文里的说明也一起对齐）
    // 前缀由 rename_product_files 自己加下划线（`myapp` -> `myapp_parser.hpp`）
    let prefix = if cpp17 { request.cpp_namespace.clone() } else { String::new() };
    rename_product_files(&text, &prefix, cpp17)
}

/// 校验 `%main` 段数并生成插好 #line 的正文。
///
/// 多段 `%main` 同时生效说明 `%if` 的条件写错了（正常写法保证只有一段生效），
/// 直接报错而不是随便挑一段。空字符串表示用内建 demo main。
fn build_main_body(
    request: &ProjectRequest,
    out_name: &str,
    line_directives: bool,
) -> Result<String, Error> {
    let main_blocks: &[String] = request.main_blocks.unwrap_or(&[]);
    if main_blocks.len() > 1 {
        let line = match request.main_block_lines {
            Some(lines) if lines.len() > 1 => lines[1],
            _ => 0,
        };
        return Err(Error::new(
            format!(
                "多个 %main 同时生效（共 {} 段），请用 %if 保证只有一个；要覆盖内建 \
                 demo main 也可以改用 %copy file 自己的 main 源文件",
                main_blocks.len()
            ),
            line,
        ));
    }
    let mut out = main_blocks.first().cloned().unwrap_or_default();
    if !line_directives {
        // Python 产物没有 #line 概念，%main 正文原样贴
        return Ok(out);
    }
    let main_line = match request.lines.as_ref() {
        Some(lines) => lines.main_lines.first().copied().unwrap_or(0),
        None => 0,
    };
    if out.is_empty() || main_line == 0 {
        return Ok(out);
    }
    if !out.ends_with('\n') {
        out.push('\n');
    }
    // 段正文是从标记行的**下一行**开始的，所以前向 #line 指向 markerLine + 1，
    // 这样正文第一行才正好落在它自己的行号上
    Ok(format!(
        "#line {} \"{}\"\n{}#line {} \"{}\"\n",
        main_line + 1,
        crate::code_gen::GRAMMAR_FILE_PLACEHOLDER,
        out,
        crate::code_gen::LINE_BACK_PLACEHOLDER,
        out_name
    ))
}

/// 把 `%epilogue` 正文追加到产物源码末尾（同时补 #line）。
///
/// C++17 下先补一行 `using namespace <命名空间>;`：`%epilogue` 里的代码常常是
/// 照 C 产物写的（`Parser_RunText` 这类名字），这样能直接用。
fn append_epilogue(
    request: &ProjectRequest,
    out_name: &str,
    outside_namespace: bool,
    content: &mut String,
) {
    let Some(epilogue) = request.epilogue else {
        return;
    };
    if !request.has_epilogue || epilogue.is_empty() {
        return;
    }
    if !content.is_empty() && !content.ends_with('\n') {
        content.push('\n');
    }
    content.push('\n');
    if outside_namespace {
        content.push_str(&format!(
            "using namespace {};\n\n",
            crate::code_gen_cpp17::namespace_name(request)
        ));
    }
    // %epilogue 前后的 #line（行号先留占位符，下面统一回填）
    let epilogue_line = request
        .lines
        .as_ref()
        .map(|lines| lines.epilogue_line)
        .unwrap_or(0);
    let has_line = epilogue_line != 0;
    if has_line {
        // 正文从 %epilogue 的下一行开始：前向 #line 指向 +1
        content.push_str(&format!(
            "#line {} \"{}\"\n",
            epilogue_line + 1,
            crate::code_gen::GRAMMAR_FILE_PLACEHOLDER
        ));
    }
    content.push_str(epilogue);
    if !content.ends_with('\n') {
        content.push('\n');
    }
    if has_line {
        content.push_str(&format!(
            "#line {} \"{}\"\n",
            crate::code_gen::LINE_BACK_PLACEHOLDER,
            out_name
        ));
    }
}

/// 手写后端的 RESULT.md 末尾按 `--full-report` 附上分析报告。
///
/// C# / Rust / Go 三档的 RESULT.md 是逐行拼出来的字符串，不走 `RESULT.md`
/// 模板，模板里那把 `{% if full_report %}` 管不到它们；`--full-report` 要生效
/// 就得在这里补一次，语义与模板档一致（同一份报告原文、同一节标题）。
fn append_full_report(request: &ProjectRequest, text: &str) -> String {
    if !request.full_report {
        return text.to_string();
    }
    format!(
        "{text}\n## 文法分析报告\n\n```text\n{}\n```\n",
        rstrip_whitespace(&request.report_text)
    )
}

/// C# 产物的 RESULT.md（生成信息 + 产物清单 + 编译运行）。
fn generator_csharp_result_md(
    request: &ProjectRequest,
    mode: &str,
    product_files: &[String],
    terminals: &[String],
    lex_mode: bool,
) -> String {
    let mut value_text =
        "`object`（缺省：词法器给出 `int` / `double` / `string`）".to_string();
    if request.symbol_value_member.is_some() && request.union_members.is_some() {
        value_text = "%union（生成带成员字段的 `ParserValue`）".to_string();
    } else if let Some(value_type) = request.value_type {
        value_text = format!("`%value_type {value_type}`");
    }
    let mut text = String::from("# 生成结果（C# 产物）\n\n");
    text.push_str("- 文法文件：`");
    let grammar_path = request
        .lines
        .as_ref()
        .map(|lines| lines.grammar_path.clone())
        .filter(|path| !path.is_empty())
        .unwrap_or_else(|| "<default_grammar.gram>".to_string());
    text.push_str(&grammar_path);
    text.push_str("`\n");
    text.push_str(&format!(
        "- 生成模式：{}{}\n",
        mode_label_text(mode),
        if lex_mode { "（只导出词法器，产物里没有解析器）" } else { "" }
    ));
    text.push_str("- 目标语言：`--lang csharp`\n");
    if !lex_mode {
        text.push_str(&format!("- 语义值类型：{value_text}\n"));
        text.push_str(&format!(
            "- 语法树（`%tree`）：{}\n",
            if request.tree { "启用" } else { "未启用" }
        ));
    }
    if !request.package_name.is_empty() {
        text.push_str(&format!(
            "- `%package`：`{}`（生成 namespace）\n",
            request.package_name
        ));
    }
    if let Some(imports) = request.imports {
        if !imports.is_empty() {
            text.push_str("- `%import`：`using ");
            for (index, name) in imports.iter().enumerate() {
                if index != 0 {
                    text.push_str("`、`");
                }
                text.push_str(name);
            }
            text.push_str("`\n");
        }
    }
    if request.class_body.map(|body| !body.is_empty()).unwrap_or(false) {
        text.push_str("- `%class_body`：有（正文插在解析器类内部）\n");
    }
    text.push_str("\n## 产物\n\n");
    for name in product_files {
        text.push_str(&format!("- `{name}`\n"));
    }
    // 位置信息 / %commit：与 C/C++17/Python 的 RESULT.md 同一节口径
    text.push_str("\n## 位置信息与 %commit\n\n");
    text.push_str("| 内容 | 位置 | 说明 |\n| --- | --- | --- |\n");
    text.push_str(
        "| `Parser.CurrentLocation` | `Parser.cs` | 当前 lookahead 的位置（行 / 列 1 起，\
         `Offset` 是 UTF-8 字节偏移） |\n",
    );
    let has_commits = request
        .lex_spec
        .map(|lex| !lex.commits.is_empty())
        .unwrap_or(false);
    if has_commits {
        text.push_str(
            "| `Parser.Commit / Parser.Commits` | `Parser.cs` | `%commit` 收集到的片段（按出现\
             顺序；元素含行号 / 类型 / 原文） |\n",
        );
    } else {
        text.push_str("| `%commit` | — | 本文法没有声明 `%commit`，容器恒为空 |\n");
    }
    text.push_str("\n## 编译与运行\n\n");
    text.push_str("```sh\n");
    text.push_str("dotnet build\n");
    text.push_str(&format!(
        "printf '%s\\n' {} | dotnet run    # 演示程序从标准输入读一行\n",
        shell_quote(&example_input(request))
    ));
    text.push_str("```\n\n");
    text.push_str(
        "只当解析库用时把 `Main.cs` 的 `OutputType=Exe` 改成 `Library`，或者直接引用 \
         `Parser.cs` / `Token.cs`（同一个 namespace 或同一个工程）。\n",
    );
    text.push('\n');
    if lex_mode {
        text.push_str("## Token\n\n");
        text.push_str("| Token | 写法 |\n| --- | --- |\n");
        let empty_defs: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let token_defs = request.token_defs.unwrap_or(&empty_defs);
        let empty_lex = LexSpec::default();
        let lex_spec = request.lex_spec.unwrap_or(&empty_lex);
        for name in terminals {
            let mut how = String::new();
            if let Some(literals) = token_defs.get(name) {
                how = "固定字面量".to_string();
                for (index, literal) in literals.iter().enumerate() {
                    how.push_str(if index == 0 { " " } else { " / " });
                    how.push_str(&format!("`{literal}`"));
                }
            }
            if let Some(pattern) = lex_spec.regex.get(name) {
                how = format!("正则 `{pattern}`");
            }
            if how.is_empty() {
                how = "由词法层外部产生（没有字面量 / 正则）".to_string();
            }
            text.push_str(&format!("| `{name}` | {how} |\n"));
        }
        if let Some(identifier) = &lex_spec.identifier {
            text.push_str(&format!("| `VARIABLE` | `%identifier` `{identifier}` |\n"));
        }
        text.push('\n');
    }
    text.push_str("## 说明\n\n");
    text.push_str("- 报错定位：C# 没有可移植的 `#line`，所以「来自 .gram 的代码段」\n");
    text.push_str("  前后各插了一行注释——`// 在 <文法文件> 的第 <N> 行` 指明出处，\n");
    text.push_str("  `// 继续 <产物文件> 的正文` 说明后面回到产物自己的正文。\n");
    text.push_str(
        "- 边界：不做嵌套 `%union`、不支持 `%destructor`、不做复杂类型跨语言映射。\n",
    );
    text.push_str(
        "- 详细的分析报告（产生式 / FIRST / FOLLOW / 冲突）加 `--full-report` 会写在本文档\
         末尾，也可以用 `--report FILE` 单独导出一份。\n",
    );
    append_full_report(request, &text)
}

/// C# 产物里「文法代码段」的行号注释包装与 `%epilogue` 追加。
fn csharp_epilogue_append(request: &ProjectRequest, parser_text: &mut String) {
    let Some(epilogue) = request.epilogue else {
        return;
    };
    if !request.has_epilogue || epilogue.is_empty() {
        return;
    }
    if !parser_text.is_empty() && !parser_text.ends_with('\n') {
        parser_text.push('\n');
    }
    parser_text.push_str("\n    // ---------- %epilogue（用户正文）----------\n");
    let line = request.lines.as_ref().map(|lines| lines.epilogue_line).unwrap_or(0);
    parser_text.push_str(&crate::code_gen_csharp::with_line_markers(
        epilogue,
        if line == 0 { 0 } else { line + 1 },
        "",
        "Parser.cs",
    ));
}

/// 生成 C# 产物工程（Parser.cs / Token.cs / Program.cs / parser.csproj）。
fn generate_csharp_project(
    request: &ProjectRequest,
    mode: &str,
    copies: &[CopyEntry],
    analysis: &AnalysisResult,
    out: &mut Vec<(String, String)>,
) -> Result<(), Error> {
    let mut parser_text = crate::code_gen_csharp::parser_cs(request, mode, analysis)?;
    let token_text = crate::code_gen_csharp::token_cs(request, analysis.terminals.as_slice());
    let mut main_body = build_main_body(request, "Program.cs", false)?;
    let main_line = request
        .lines
        .as_ref()
        .and_then(|lines| lines.main_lines.first().copied())
        .unwrap_or(0);
    if !main_body.is_empty() && main_line != 0 {
        main_body = crate::code_gen_csharp::with_line_markers(
            &main_body,
            main_line + 1,
            "",
            "Program.cs",
        );
    }
    let mut main_text = crate::code_gen_csharp::main_cs(request, mode, &main_body);
    csharp_epilogue_append(request, &mut parser_text);
    let grammar_path = request
        .lines
        .as_ref()
        .map(|lines| lines.grammar_path.clone())
        .filter(|path| !path.is_empty())
        .unwrap_or_else(|| "<default_grammar.gram>".to_string());
    let parser_text = replace_all(
        &parser_text,
        crate::code_gen::GRAMMAR_FILE_PLACEHOLDER,
        &grammar_path,
    );
    let token_text = replace_all(
        &token_text,
        crate::code_gen::GRAMMAR_FILE_PLACEHOLDER,
        &grammar_path,
    );
    main_text = replace_all(
        &main_text,
        crate::code_gen::GRAMMAR_FILE_PLACEHOLDER,
        &grammar_path,
    );
    let mut base_files: Vec<String> =
        vec!["Parser.cs".to_string(), "Token.cs".to_string(), "Program.cs".to_string(), "parser.csproj".to_string()];
    for entry in copies {
        base_files.push(entry.name.clone());
    }
    base_files.push("RESULT.md".to_string());
    let result_md = generator_csharp_result_md(
        request,
        mode,
        &base_files,
        analysis.terminals.as_slice(),
        false,
    );
    out.push(("Parser.cs".to_string(), parser_text));
    out.push(("Token.cs".to_string(), token_text));
    out.push(("Program.cs".to_string(), main_text));
    out.push(("parser.csproj".to_string(), crate::code_gen_csharp::csproj(request)));
    for entry in copies {
        out.push((entry.name.clone(), String::from_utf8_lossy(&entry.content).into_owned()));
    }
    out.push(("RESULT.md".to_string(), result_md));
    Ok(())
}

/// 生成词法模式（`%mode lex`）的 C# 产物。
fn generate_lex_csharp_project(
    request: &ProjectRequest,
    copies: &[CopyEntry],
    out: &mut Vec<(String, String)>,
) -> Result<(), Error> {
    let terminals = lex_terminals(request);
    let parser_text = crate::code_gen_csharp::lexer_cs(request, &terminals);
    let token_text = crate::code_gen_csharp::token_cs(request, &terminals);
    let mut main_body = build_main_body(request, "Program.cs", false)?;
    let main_line = request
        .lines
        .as_ref()
        .and_then(|lines| lines.main_lines.first().copied())
        .unwrap_or(0);
    if !main_body.is_empty() && main_line != 0 {
        main_body = crate::code_gen_csharp::with_line_markers(
            &main_body,
            main_line + 1,
            "",
            "Program.cs",
        );
    }
    let mut main_text = crate::code_gen_csharp::lexer_main_cs(request, &main_body);
    let mut parser_text = parser_text;
    csharp_epilogue_append(request, &mut parser_text);
    let grammar_path = request
        .lines
        .as_ref()
        .map(|lines| lines.grammar_path.clone())
        .filter(|path| !path.is_empty())
        .unwrap_or_else(|| "<default_grammar.gram>".to_string());
    let parser_text = replace_all(
        &parser_text,
        crate::code_gen::GRAMMAR_FILE_PLACEHOLDER,
        &grammar_path,
    );
    let token_text = replace_all(
        &token_text,
        crate::code_gen::GRAMMAR_FILE_PLACEHOLDER,
        &grammar_path,
    );
    main_text = replace_all(
        &main_text,
        crate::code_gen::GRAMMAR_FILE_PLACEHOLDER,
        &grammar_path,
    );
    let mut base_files: Vec<String> =
        vec!["Parser.cs".to_string(), "Token.cs".to_string(), "Program.cs".to_string(), "parser.csproj".to_string()];
    for entry in copies {
        base_files.push(entry.name.clone());
    }
    base_files.push("RESULT.md".to_string());
    let result_md =
        generator_csharp_result_md(request, "lex", &base_files, &terminals, true);
    out.push(("Parser.cs".to_string(), parser_text));
    out.push(("Token.cs".to_string(), token_text));
    out.push(("Program.cs".to_string(), main_text));
    out.push(("parser.csproj".to_string(), crate::code_gen_csharp::csproj(request)));
    for entry in copies {
        out.push((entry.name.clone(), String::from_utf8_lossy(&entry.content).into_owned()));
    }
    out.push(("RESULT.md".to_string(), result_md));
    Ok(())
}

/// 词法模式的 Token 列表（内置 Token + 文法声明的 + END）。
fn lex_terminals(request: &ProjectRequest) -> Vec<String> {
    let mut terminals: Vec<String> = Vec::new();
    let mut append = |name: &str| {
        if !terminals.iter().any(|item| item == name) {
            terminals.push(name.to_string());
        }
    };
    for name in crate::grammar_types::DEFAULT_TOKEN_NAMES {
        append(name);
    }
    for name in request.tokens {
        append(name);
    }
    append("END");
    terminals
}

/// 手写后端里文法文件的显示名（没给文法文件时用内建名）。
fn grammar_path_of(request: &ProjectRequest) -> String {
    request
        .lines
        .as_ref()
        .map(|lines| lines.grammar_path.clone())
        .filter(|path| !path.is_empty())
        .unwrap_or_else(|| "<default_grammar.gram>".to_string())
}

/// 手写后端共用的产物清单（产物名 + copies + RESULT.md）。
fn base_file_names(names: &[&str], copies: &[CopyEntry]) -> Vec<String> {
    let mut files: Vec<String> = names.iter().map(|name| name.to_string()).collect();
    for entry in copies {
        files.push(entry.name.clone());
    }
    files.push("RESULT.md".to_string());
    files
}

/// 手写后端共用的产物组装：正文项 + copies + RESULT.md（顺序即写出顺序）。
fn assemble_handwritten(
    entries: Vec<(&str, String)>,
    copies: &[CopyEntry],
    result_md: String,
) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = entries
        .into_iter()
        .map(|(name, content)| (name.to_string(), content))
        .collect();
    for entry in copies {
        out.push((
            entry.name.clone(),
            String::from_utf8_lossy(&entry.content).into_owned(),
        ));
    }
    out.push(("RESULT.md".to_string(), result_md));
    out
}

/// 把 `%epilogue` 追加到解析器正文（手写后端：注释头 + 行号注释）。
fn handwritten_epilogue(
    request: &ProjectRequest,
    parser_text: &mut String,
    comment: &str,
    file_name: &str,
    markers: fn(&str, usize, &str, &str) -> String,
) {
    let Some(epilogue) = request.epilogue else {
        return;
    };
    if !request.has_epilogue || epilogue.is_empty() {
        return;
    }
    if !parser_text.is_empty() && !parser_text.ends_with('\n') {
        parser_text.push('\n');
    }
    parser_text.push_str(comment);
    let line = request.lines.as_ref().map(|lines| lines.epilogue_line).unwrap_or(0);
    parser_text.push_str(&markers(
        epilogue,
        if line == 0 { 0 } else { line + 1 },
        "",
        file_name,
    ));
}

/// 手写后端里 `%main` 正文的行号注释包装。
fn handwritten_main(
    request: &ProjectRequest,
    out_name: &str,
    file_name: &str,
    markers: fn(&str, usize, &str, &str) -> String,
) -> Result<String, Error> {
    let mut main_body = build_main_body(request, out_name, false)?;
    let main_line = request
        .lines
        .as_ref()
        .and_then(|lines| lines.main_lines.first().copied())
        .unwrap_or(0);
    if !main_body.is_empty() && main_line != 0 {
        main_body = markers(&main_body, main_line + 1, "", file_name);
    }
    Ok(main_body)
}

/// Rust 产物（Cargo 工程）的 RESULT.md。
fn generator_rust_result_md(
    request: &ProjectRequest,
    mode: &str,
    product_files: &[String],
    terminals: &[String],
    lex_mode: bool,
) -> String {
    let mut value_text =
        "`i64`（缺省：数字 Token 给整数，其它 Token 给 0）".to_string();
    if request.symbol_value_member.is_some() && request.union_members.is_some() {
        value_text = "`%union`（生成带成员字段的 `ParserValue` 结构体）".to_string();
    } else if let Some(value_type) = request.value_type {
        value_text = format!("`%value_type {value_type}`");
    }
    let mut text = String::from("# 生成结果（Rust 产物）\n\n");
    text.push_str(&format!("- 文法文件：`{}`\n", grammar_path_of(request)));
    text.push_str(&format!(
        "- 生成模式：{}{}\n",
        mode_label_text(mode),
        if lex_mode { "（只导出词法器，产物里没有解析器）" } else { "" }
    ));
    text.push_str("- 目标语言：`--lang rust`\n");
    text.push_str(&format!(
        "- crate 名：`{}`",
        crate::code_gen_rust::crate_name(request)
    ));
    if !request.package_name.is_empty() {
        text.push_str(&format!(
            "（来自 `%package {}`，点号换成下划线）",
            request.package_name
        ));
    }
    text.push('\n');
    if !lex_mode {
        text.push_str(&format!("- 语义值类型：{value_text}\n"));
        text.push_str(&format!(
            "- 语法树（`%tree`）：{}\n",
            if request.tree { "启用" } else { "未启用" }
        ));
    }
    if let Some(imports) = request.imports {
        if !imports.is_empty() {
            text.push_str("- `%import`：`use ");
            for (index, name) in imports.iter().enumerate() {
                if index != 0 {
                    text.push_str("`、`");
                }
                text.push_str(name);
            }
            text.push_str("`\n");
        }
    }
    if request.class_body.map(|body| !body.is_empty()).unwrap_or(false) {
        text.push_str("- `%class_body`：有（正文插成一段 `impl Parser { ... }`）\n");
    }
    text.push_str("\n## 产物\n\n");
    for name in product_files {
        text.push_str(&format!("- `{name}`\n"));
    }
    // 位置信息 / %commit：与另外几档同一节口径（Rust 的类型在 src/parser.rs）
    text.push_str("\n## 位置信息与 %commit\n\n");
    text.push_str("| 内容 | 位置 | 说明 |\n| --- | --- | --- |\n");
    text.push_str(
        "| `ParserLocation` / `current_location()` | `src/parser.rs` | 当前 lookahead \
         的位置（行 / 列 1 起，`offset` 是 UTF-8 字节偏移） |\n",
    );
    let has_commits = request
        .lex_spec
        .map(|lex| !lex.commits.is_empty())
        .unwrap_or(false);
    if has_commits {
        text.push_str(
            "| `ParserCommit` / `commits()` | `src/parser.rs` | `%commit` 收集到的片段\
             （按出现顺序；字段 `line` / `kind` / `text`） |\n",
        );
    } else {
        text.push_str("| `%commit` | — | 本文法没有声明 `%commit`，容器恒为空 |\n");
    }
    text.push_str("\n## 编译与运行\n\n");
    text.push_str("```sh\n");
    text.push_str("cargo build\n");
    text.push_str(&format!(
        "printf '%s\\n' {} | cargo run --quiet    # 演示程序从标准输入读一行\n",
        shell_quote(&example_input(request))
    ));
    text.push_str("```\n\n");
    text.push_str(
        "只当解析库用时：去掉 `src/main.rs`，把 `src/parser.rs` / `src/token.rs` 加进你\
         自己的 crate 当模块用。\n\n",
    );
    text.push_str("## 语义值类型的要求（重要）\n\n");
    text.push_str("Rust 的语义值在分析栈上**按值拷贝**，所以语义值类型要同时满足\n");
    text.push_str("`Copy + Default + Debug`：\n\n");
    text.push_str("- 标量（`i64` / `f64` / `bool` / `u8` …）天然满足；\n");
    text.push_str(
        "- `%union` 生成的 `ParserValue` 会自带 `#[derive(Clone, Copy, Default, Debug)]`，\
         只要成员类型也满足这三条；\n",
    );
    text.push_str(
        "- `String` / `Vec<T>` / `Box<T>` 这类**非 `Copy`** 类型不适用（编译期会报 \
         `the trait bound ... Copy ... is not satisfied`）；\n",
    );
    text.push_str(
        "- 用 `%value_type` 指定自己的类型时，请给它 `#[derive(Clone, Copy, Default, Debug)]`\
         （或多个类型共同的 `impl`）。\n\n",
    );
    text.push_str(
        "`Copy` 之外的三个 trait 里，`Debug` 只有演示程序打印结果时才需要\
         （`println!(\"{:?}\", engine.result())`）。\n",
    );
    text.push('\n');
    if lex_mode {
        text.push_str(&token_table_md(request, terminals));
    }
    text.push_str("## 说明\n\n");
    text.push_str("- 报错定位：Rust 没有可移植的 `#line`，所以「来自 .gram 的代码段」\n");
    text.push_str("  前后各插了一行注释——`// 在 <文法文件> 的第 <N> 行` 指明出处，\n");
    text.push_str("  `// 继续 <产物文件> 的正文` 说明后面回到产物自己的正文。\n");
    text.push_str(
        "- 边界：不做嵌套 `%union`、不支持 `%destructor`、不做复杂类型跨语言映射。\n",
    );
    text.push_str(
        "- 详细的分析报告（产生式 / FIRST / FOLLOW / 冲突）加 `--full-report` 会写在本文档\
         末尾，也可以用 `--report FILE` 单独导出一份。\n",
    );
    append_full_report(request, &text)
}

/// 词法模式下 RESULT.md 里的 Token 表（C# / Rust / Go 共用）。
fn token_table_md(request: &ProjectRequest, terminals: &[String]) -> String {
    let mut text = String::from("## Token\n\n");
    text.push_str("| Token | 写法 |\n| --- | --- |\n");
    let empty_defs: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let token_defs = request.token_defs.unwrap_or(&empty_defs);
    let empty_lex = LexSpec::default();
    let lex_spec = request.lex_spec.unwrap_or(&empty_lex);
    for name in terminals {
        let mut how = String::new();
        if let Some(literals) = token_defs.get(name) {
            how = "固定字面量".to_string();
            for (index, literal) in literals.iter().enumerate() {
                how.push_str(if index == 0 { " " } else { " / " });
                how.push_str(&format!("`{literal}`"));
            }
        }
        if let Some(pattern) = lex_spec.regex.get(name) {
            how = format!("正则 `{pattern}`");
        }
        if how.is_empty() {
            how = "由词法层外部产生（没有字面量 / 正则）".to_string();
        }
        text.push_str(&format!("| `{name}` | {how} |\n"));
    }
    if let Some(identifier) = &lex_spec.identifier {
        text.push_str(&format!("| `VARIABLE` | `%identifier` `{identifier}` |\n"));
    }
    text.push('\n');
    text
}

/// 生成 Rust 产物工程（Cargo 工程：Cargo.toml + src 下的三个 .rs）。
fn generate_rust_project(
    request: &mut ProjectRequest,
    mode: &str,
    copies: &[CopyEntry],
    analysis: &AnalysisResult,
    out: &mut Vec<(String, String)>,
) -> Result<(), Error> {
    let mut parser_text = crate::code_gen_rust::parser_rs(request, mode, analysis)?;
    let token_text = crate::code_gen_rust::token_rs(request, analysis.terminals.as_slice());
    let main_body = handwritten_main(request, "src/main.rs", "main.rs", crate::code_gen_rust::with_line_markers)?;
    let mut main_text = crate::code_gen_rust::main_rs(request, mode, &main_body);
    handwritten_epilogue(
        request,
        &mut parser_text,
        "\n// ---------- %epilogue（用户正文）----------\n",
        "parser.rs",
        crate::code_gen_rust::with_line_markers,
    );
    let grammar_path = grammar_path_of(request);
    let parser_text = replace_all(
        &parser_text,
        crate::code_gen::GRAMMAR_FILE_PLACEHOLDER,
        &grammar_path,
    );
    let token_text = replace_all(
        &token_text,
        crate::code_gen::GRAMMAR_FILE_PLACEHOLDER,
        &grammar_path,
    );
    main_text = replace_all(
        &main_text,
        crate::code_gen::GRAMMAR_FILE_PLACEHOLDER,
        &grammar_path,
    );
    let base_files = base_file_names(
        &["Cargo.toml", "src/parser.rs", "src/token.rs", "src/main.rs"],
        copies,
    );
    let result_md = generator_rust_result_md(
        request,
        mode,
        &base_files,
        analysis.terminals.as_slice(),
        false,
    );
    *out = assemble_handwritten(
        vec![
            ("Cargo.toml", crate::code_gen_rust::cargo_toml(request)),
            ("src/parser.rs", parser_text),
            ("src/token.rs", token_text),
            ("src/main.rs", main_text),
        ],
        copies,
        result_md,
    );
    Ok(())
}

/// 生成词法模式（`%mode lex`）的 Rust 产物。
fn generate_lex_rust_project(
    request: &mut ProjectRequest,
    copies: &[CopyEntry],
    out: &mut Vec<(String, String)>,
) -> Result<(), Error> {
    let terminals = lex_terminals(request);
    let mut parser_text = crate::code_gen_rust::lexer_rs(request, &terminals);
    let token_text = crate::code_gen_rust::token_rs(request, &terminals);
    let main_body = handwritten_main(request, "src/main.rs", "main.rs", crate::code_gen_rust::with_line_markers)?;
    let mut main_text = crate::code_gen_rust::lexer_main_rs(request, &main_body);
    handwritten_epilogue(
        request,
        &mut parser_text,
        "\n// ---------- %epilogue（用户正文）----------\n",
        "parser.rs",
        crate::code_gen_rust::with_line_markers,
    );
    let grammar_path = grammar_path_of(request);
    let parser_text = replace_all(
        &parser_text,
        crate::code_gen::GRAMMAR_FILE_PLACEHOLDER,
        &grammar_path,
    );
    let token_text = replace_all(
        &token_text,
        crate::code_gen::GRAMMAR_FILE_PLACEHOLDER,
        &grammar_path,
    );
    main_text = replace_all(
        &main_text,
        crate::code_gen::GRAMMAR_FILE_PLACEHOLDER,
        &grammar_path,
    );
    let base_files = base_file_names(
        &["Cargo.toml", "src/parser.rs", "src/token.rs", "src/main.rs"],
        copies,
    );
    let result_md =
        generator_rust_result_md(request, "lex", &base_files, &terminals, true);
    *out = assemble_handwritten(
        vec![
            ("Cargo.toml", crate::code_gen_rust::cargo_toml(request)),
            ("src/parser.rs", parser_text),
            ("src/token.rs", token_text),
            ("src/main.rs", main_text),
        ],
        copies,
        result_md,
    );
    Ok(())
}

/// Go 产物（Go 模块）的 RESULT.md。
fn generator_go_result_md(
    request: &ProjectRequest,
    mode: &str,
    product_files: &[String],
    terminals: &[String],
    lex_mode: bool,
) -> String {
    let mut value_text = "`int64`（缺省：数字 Token 给整数，其它 Token 给零值）".to_string();
    if request.symbol_value_member.is_some() && request.union_members.is_some() {
        value_text = "`%union`（生成带成员字段的 `ParserValue` 结构体）".to_string();
    } else if let Some(value_type) = request.value_type {
        value_text = format!("`%value_type {value_type}`");
    }
    let mut text = String::from("# 生成结果（Go 产物）\n\n");
    text.push_str(&format!("- 文法文件：`{}`\n", grammar_path_of(request)));
    text.push_str(&format!(
        "- 生成模式：{}{}\n",
        mode_label_text(mode),
        if lex_mode { "（只导出词法器，产物里没有解析器）" } else { "" }
    ));
    text.push_str("- 目标语言：`--lang go`\n");
    text.push_str(&format!(
        "- module path：`{}`",
        crate::code_gen_go::module_name(request)
    ));
    if !request.package_name.is_empty() {
        text.push_str(&format!(
            "（来自 `%package {}`，`::` 归一成 `/`）",
            request.package_name
        ));
    }
    text.push('\n');
    if !lex_mode {
        text.push_str(&format!("- 语义值类型：{value_text}\n"));
        text.push_str(&format!(
            "- 语法树（`%tree`）：{}\n",
            if request.tree { "启用" } else { "未启用" }
        ));
    }
    if let Some(imports) = request.imports {
        if !imports.is_empty() {
            text.push_str("- `%import`：`import ");
            for (index, name) in imports.iter().enumerate() {
                if index != 0 {
                    text.push_str("`、`");
                }
                text.push_str(name);
            }
            text.push_str("`\n");
        }
    }
    if request.class_body.map(|body| !body.is_empty()).unwrap_or(false) {
        text.push_str("- `%class_body`：有（正文贴成一组 `func (p *Parser) …` 方法）\n");
    }
    text.push_str("\n## 产物\n\n");
    for name in product_files {
        text.push_str(&format!("- `{name}`\n"));
    }
    // 位置信息 / %commit：与另外几档同一节口径（Go 的类型在 parser.go）
    text.push_str("\n## 位置信息与 %commit\n\n");
    text.push_str("| 内容 | 位置 | 说明 |\n| --- | --- | --- |\n");
    text.push_str(
        "| `ParserLocation` / `CurrentLocation()` | `parser.go` | 当前 lookahead 的位置\
         （行 / 列 1 起，`Offset` 是 UTF-8 字节偏移） |\n",
    );
    let has_commits = request
        .lex_spec
        .map(|lex| !lex.commits.is_empty())
        .unwrap_or(false);
    if has_commits {
        text.push_str(
            "| `ParserCommit` / `Commits()` | `parser.go` | `%commit` 收集到的片段（按出现\
             顺序；字段 `Line` / `Type` / `Text`） |\n",
        );
    } else {
        text.push_str("| `%commit` | — | 本文法没有声明 `%commit`，容器恒为空 |\n");
    }
    text.push_str("\n## 编译与运行\n\n");
    text.push_str("```sh\n");
    text.push_str("go build\n");
    text.push_str(&format!(
        "printf '%s\\n' {} | go run .    # 演示程序从标准输入读一行\n",
        shell_quote(&example_input(request))
    ));
    text.push_str("```\n\n");
    text.push_str(
        "只当解析库用时：删掉 `main.go`，把 `parser.go` / `token.go` 加进你自己的包里\n\
         （它们都是 `package main`，改成你的包名即可）。\n\n",
    );
    text.push_str("## 语义值类型的要求\n\n");
    text.push_str(
        "Go 的语义值在分析栈上**按值拷贝**（`int64` 这类标量、`%union` 生成的\n\
         `ParserValue` 结构体都是值）：\n\n",
    );
    text.push_str("- 标量（`int64` / `float64` / `bool` / `string` …）直接可用；\n");
    text.push_str(
        "- `%union` 生成的 `ParserValue` 是普通结构体，成员声明照 C 的写法（`int32 ival;`）\n  \
         拼成 Go 的字段写法（`ival int32`），类型要能零值初始化；\n",
    );
    text.push_str(
        "- 切片 / map 这类引用类型也能用（拷贝的是引用），但语义动作里要注意\n  \
         多个槽位共享同一份底层数据的情况；\n",
    );
    text.push_str(
        "- 用 `%value_type` 指定自己的类型时，它要是可比较 / 可赋值的普通 Go 类型。\n",
    );
    text.push('\n');
    if lex_mode {
        text.push_str(&token_table_md(request, terminals));
    }
    text.push_str("## 说明\n\n");
    text.push_str("- 报错定位：Go 没有可移植的 `#line`，所以「来自 .gram 的代码段」\n");
    text.push_str("  前后各插了一行注释——`// 在 <文法文件> 的第 <N> 行` 指明出处，\n");
    text.push_str("  `// 继续 <产物文件> 的正文` 说明后面回到产物自己的正文。\n");
    text.push_str(
        "- 词法正则用标准库的 `regexp`（RE2）：`%token regex` / `%identifier` /\n  \
         `%commit` 的模式原样交给它，产物里没有生成期算好的 DFA 表（`%commit`\n  \
         相关的表只在文法里写了 `%commit` 时才出现）。\n",
    );
    text.push_str(
        "- 边界：不做嵌套 `%union`、不支持 `%destructor`、不做复杂类型跨语言映射。\n",
    );
    text.push_str(
        "- 详细的分析报告（产生式 / FIRST / FOLLOW / 冲突）加 `--full-report` 会写在本文档\
         末尾，也可以用 `--report FILE` 单独导出一份。\n",
    );
    append_full_report(request, &text)
}

/// 生成 Go 产物工程（Go 模块：go.mod + parser.go / token.go / main.go）。
fn generate_go_project(
    request: &ProjectRequest,
    mode: &str,
    copies: &[CopyEntry],
    analysis: &AnalysisResult,
    out: &mut Vec<(String, String)>,
) -> Result<(), Error> {
    let mut parser_text = crate::code_gen_go::parser_go(request, mode, analysis)?;
    let token_text = crate::code_gen_go::token_go(request, analysis.terminals.as_slice());
    let main_body = handwritten_main(request, "main.go", "main.go", crate::code_gen_go::with_line_markers)?;
    let mut main_text = crate::code_gen_go::main_go(request, mode, &main_body);
    handwritten_epilogue(
        request,
        &mut parser_text,
        "\n// ---------- %epilogue（用户正文）----------\n",
        "parser.go",
        crate::code_gen_go::with_line_markers,
    );
    let grammar_path = grammar_path_of(request);
    let parser_text = replace_all(
        &parser_text,
        crate::code_gen::GRAMMAR_FILE_PLACEHOLDER,
        &grammar_path,
    );
    let token_text = replace_all(
        &token_text,
        crate::code_gen::GRAMMAR_FILE_PLACEHOLDER,
        &grammar_path,
    );
    main_text = replace_all(
        &main_text,
        crate::code_gen::GRAMMAR_FILE_PLACEHOLDER,
        &grammar_path,
    );
    let base_files =
        base_file_names(&["go.mod", "parser.go", "token.go", "main.go"], copies);
    let result_md = generator_go_result_md(
        request,
        mode,
        &base_files,
        analysis.terminals.as_slice(),
        false,
    );
    *out = assemble_handwritten(
        vec![
            ("go.mod", crate::code_gen_go::go_mod(request)),
            ("parser.go", parser_text),
            ("token.go", token_text),
            ("main.go", main_text),
        ],
        copies,
        result_md,
    );
    Ok(())
}

/// 生成词法模式（`%mode lex`）的 Go 产物。
fn generate_lex_go_project(
    request: &ProjectRequest,
    copies: &[CopyEntry],
    out: &mut Vec<(String, String)>,
) -> Result<(), Error> {
    let terminals = lex_terminals(request);
    let parser_text = crate::code_gen_go::lexer_go(request, &terminals);
    let token_text = crate::code_gen_go::token_go(request, &terminals);
    let main_body = handwritten_main(request, "main.go", "main.go", crate::code_gen_go::with_line_markers)?;
    let mut main_text = crate::code_gen_go::lexer_main_go(request, &main_body);
    let mut parser_text = parser_text;
    handwritten_epilogue(
        request,
        &mut parser_text,
        "\n// ---------- %epilogue（用户正文）----------\n",
        "parser.go",
        crate::code_gen_go::with_line_markers,
    );
    let grammar_path = grammar_path_of(request);
    let parser_text = replace_all(
        &parser_text,
        crate::code_gen::GRAMMAR_FILE_PLACEHOLDER,
        &grammar_path,
    );
    let token_text = replace_all(
        &token_text,
        crate::code_gen::GRAMMAR_FILE_PLACEHOLDER,
        &grammar_path,
    );
    main_text = replace_all(
        &main_text,
        crate::code_gen::GRAMMAR_FILE_PLACEHOLDER,
        &grammar_path,
    );
    let base_files =
        base_file_names(&["go.mod", "parser.go", "token.go", "main.go"], copies);
    let result_md = generator_go_result_md(request, "lex", &base_files, &terminals, true);
    *out = assemble_handwritten(
        vec![
            ("go.mod", crate::code_gen_go::go_mod(request)),
            ("parser.go", parser_text),
            ("token.go", token_text),
            ("main.go", main_text),
        ],
        copies,
        result_md,
    );
    Ok(())
}

/// `--lang gram` 导出到产物目录的文法文件名（沿用输入文件的名字）。
fn grammar_export_name(request: &ProjectRequest) -> String {
    let Some(lines) = request.lines.as_ref() else {
        return "grammar.gram".to_string();
    };
    if lines.grammar_path.is_empty() {
        return "grammar.gram".to_string();
    }
    let name = Path::new(&lines.grammar_path)
        .file_name()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_default();
    if name.is_empty() {
        "grammar.gram".to_string()
    } else {
        name
    }
}

/// 文法导出（`--lang gram`）里分析报告的文件名（与文法原文件成对）。
fn grammar_analysis_name(export_name: &str) -> String {
    let path = Path::new(export_name);
    let stem = path
        .file_stem()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_default();
    if stem.is_empty() {
        "grammar.analysis.md".to_string()
    } else {
        format!("{stem}.analysis.md")
    }
}

/// 文法导出（`--lang gram`）的分析报告：生成信息 + 冲突 + 报告全文。
fn generator_gram_analysis_md(
    request: &ProjectRequest,
    mode: &str,
    export_name: &str,
    lex_mode: bool,
) -> String {
    let source_path = request
        .lines
        .as_ref()
        .map(|lines| lines.grammar_path.clone())
        .filter(|path| !path.is_empty())
        .unwrap_or_else(|| "（内建 default_grammar.gram）".to_string());
    let mut text = format!("# 文法分析报告（{}）\n\n", mode_label_text(mode));
    text.push_str(&format!("- 源文法：`{source_path}`\n"));
    text.push_str(&format!(
        "- 导出文件：`{export_name}`（输入文件原样，逐字节）\n"
    ));
    text.push_str("- 目标：`--lang gram`（只要文法与分析报告，不要代码）\n");
    if lex_mode {
        text.push_str(
            "- 这一份是 `%mode lex`（词法模式）：没有分析表，下面是词法一节 + Token 表\n",
        );
        text.push('\n');
        // 词法模式：把 Token 表列出来（与词法产物的 RESULT.md 同一套口径）
        text.push_str(&token_table_md(request, &lex_terminals(request)));
    } else {
        let mut resolutions_text = String::new();
        let mut unresolved_text = String::new();
        if let Some(analysis) = request.analysis {
            for entry in &analysis.resolutions {
                if !resolutions_text.is_empty() {
                    resolutions_text.push('\n');
                }
                resolutions_text.push_str(&resolution_line(entry));
            }
            for entry in &analysis.unresolved {
                if !unresolved_text.is_empty() {
                    unresolved_text.push('\n');
                }
                unresolved_text.push_str(&entry.text);
            }
        }
        if resolutions_text.is_empty() {
            resolutions_text = "（无）".to_string();
        }
        if unresolved_text.is_empty() {
            unresolved_text = "（无）".to_string();
        }
        text.push_str(&format!("\n## 冲突消解\n\n{resolutions_text}\n\n"));
        text.push_str(&format!("## 未消解冲突\n\n{unresolved_text}\n\n"));
    }
    text.push_str("## 文法分析报告\n\n");
    text.push_str(&format!(
        "```text\n{}\n```\n",
        rstrip_whitespace(&request.report_text)
    ));
    text.push_str("\n## 说明\n\n");
    text.push_str(
        "- 这一份就是 `--report FILE` 写出来的那份分析（逐字），换 `--mode`\n  \
         再导一次就是另一套分析（产生式 / FIRST / FOLLOW / 状态机 / 冲突）。\n",
    );
    if lex_mode {
        text.push_str(
            "- `--lang gram` 这一档**不生成词法器**：要词法器请用 `--lang c` / `c++17` /\n  \
             `python` / `csharp` / `rust` / `go` 配 `--mode lex`；\n  \
             词法分析的结果在上面的报告与 Token 表里（固定字面量 /\n  \
             `%token regex` / `%identifier`）。\n",
        );
    } else {
        text.push_str(
            "- 这一档**不生成解析器 / 词法器**，也没有构建脚本：产物目录里\n  \
             只有文法原文件、本文件与 `RESULT.md`。\n",
        );
    }
    text.push_str(
        "- 报错定位：报告里的行号就是 `.gram` 的行号（这一档不生成代码，所以没有\n  \
         `#line` / 行标记那一层）。\n",
    );
    text.push_str(
        "- 边界：不做嵌套 `%union`、不支持 `%destructor`、不做复杂类型跨语言映射——\n  \
         这些边界是给代码生成档的，文法导出档不涉及。\n",
    );
    text
}

/// 文法导出（`--lang gram`）的 RESULT.md：生成信息 + 产物清单 + 怎么用。
fn generator_gram_result_md(
    request: &ProjectRequest,
    mode: &str,
    product_files: &[String],
    export_name: &str,
    analysis_name: &str,
    lex_mode: bool,
) -> String {
    let source_path = request
        .lines
        .as_ref()
        .map(|lines| lines.grammar_path.clone())
        .filter(|path| !path.is_empty())
        .unwrap_or_else(|| "（内建 default_grammar.gram）".to_string());
    let mut text = String::from("# 生成结果（文法导出）\n\n");
    text.push_str("这一档（`--lang gram`）**不生成解析器 / 词法器代码**：产物目录里\n");
    text.push_str("只有文法原文件与分析报告，用来把「这份文法 + 它的分析结果」一起\n");
    text.push_str("归档 / 提交 / 交接给别的工具。\n\n");
    text.push_str("## 生成信息\n\n");
    text.push_str("| 项目 | 值 |\n| --- | --- |\n");
    text.push_str("| 生成器 | HareParse |\n");
    text.push_str(&format!("| 源文法 | `{source_path}` |\n"));
    text.push_str(&format!(
        "| 导出文件 | `{export_name}`（输入文件原样，逐字节） |\n"
    ));
    text.push_str(&format!(
        "| 分析报告 | `{analysis_name}`（冲突 + 分析报告全文） |\n"
    ));
    text.push_str(&format!("| 生成模式 | {} |\n", mode_label_text(mode)));
    text.push_str("| 目标 | `--lang gram`（只要文法与分析报告，不要代码） |\n");
    if !lex_mode {
        text.push_str(&format!(
            "| %tree | {} |\n",
            if request.tree { "启用" } else { "未启用" }
        ));
    }
    text.push_str("\n## 产物\n\n");
    for name in product_files {
        text.push_str(&format!("- `{name}`\n"));
    }
    text.push_str("\n## 怎么用\n\n");
    text.push_str(&format!(
        "把这两份文件一起收着就行（`{export_name}` 是文法本身，\n"
    ));
    text.push_str(&format!(
        "`{analysis_name}` 是它的分析报告）；想要某种语言的解析器时，\n"
    ));
    text.push_str("拿这份 `.gram` 换一个 `--lang` 重新生成：\n\n");
    text.push_str("```sh\n");
    text.push_str(&format!("HareParse {export_name} --out-dir out --lang c\n"));
    text.push_str(&format!(
        "HareParse {export_name} --out-dir out --lang python\n"
    ));
    text.push_str("```\n\n");
    text.push_str("分析报告随生成模式变化：换 `--mode` 再导一次就是另一套分析\n");
    text.push_str(&format!("（`{analysis_name}` 会跟着重写）。\n\n"));
    text.push_str("## 说明\n\n");
    if lex_mode {
        text.push_str(
            "- 这一档**不生成词法器**：要词法器请用 `--lang c` / `c++17` /\n  \
             `python` / `csharp` / `rust` / `go` 配 `--mode lex`；\n  \
             词法分析的结果在 `",
        );
        text.push_str(analysis_name);
        text.push_str("` 里。\n");
    } else {
        text.push_str(
            "- 这一档**不生成解析器 / 词法器**，也没有构建脚本：产物目录里\n  \
             只有文法原文件、分析报告与本文件。\n",
        );
    }
    text.push_str(
        "- 报错定位：分析报告里的行号就是 `.gram` 的行号（这一档不生成代码，所以\n  \
         没有 `#line` / 行标记那一层）。\n",
    );
    text.push_str(
        "- 边界：不做嵌套 `%union`、不支持 `%destructor`、不做复杂类型跨语言映射——\n  \
         这些边界是给代码生成档的，文法导出档不涉及。\n",
    );
    text
}

/// 生成文法导出（`--lang gram`）产物：文法原文件 + 分析报告 + RESULT.md。
fn generate_gram_project(
    request: &ProjectRequest,
    mode: &str,
    copies: &[CopyEntry],
) -> Result<Vec<(String, String)>, Error> {
    let Some(grammar_text) = request.grammar_text else {
        return Err(Error::new(
            "--lang gram 需要文法原文才能导出原文件：调用方要先读一份（见 \
             ProjectRequest::grammar_text）",
            0,
        ));
    };
    let export_name = grammar_export_name(request);
    let analysis_name = grammar_analysis_name(&export_name);
    let lex_mode = is_lex_mode(mode);
    let mut out: Vec<(String, String)> = Vec::new();
    out.push((export_name.clone(), grammar_text.to_string()));
    for entry in copies {
        out.push((
            entry.name.clone(),
            String::from_utf8_lossy(&entry.content).into_owned(),
        ));
    }
    out.push((
        analysis_name.clone(),
        generator_gram_analysis_md(request, mode, &export_name, lex_mode),
    ));
    let mut product_files: Vec<String> =
        vec![export_name.clone(), analysis_name.clone(), "RESULT.md".to_string()];
    for entry in copies {
        product_files.push(entry.name.clone());
    }
    out.push((
        "RESULT.md".to_string(),
        generator_gram_result_md(
            request,
            mode,
            &product_files,
            &export_name,
            &analysis_name,
            lex_mode,
        ),
    ));
    Ok(out)
}

/// 生成 Python 产物工程（parser.py / main.py）。
fn generate_python_project(
    request: &ProjectRequest,
    mode: &str,
    copies: &[CopyEntry],
    analysis: &AnalysisResult,
) -> Result<Vec<(String, String)>, Error> {
    let parser_file = crate::code_gen_python::parser_file_name();
    let main_file = crate::code_gen_python::main_file_name();
    let mut parser_text = crate::code_gen_python::parser_py(request, mode, analysis)?;
    let mut main_body = build_main_body(request, main_file, false)?;
    // Python 没有 #line：%main 正文前贴一行注释，标明它来自 .gram 的哪一行。
    // 正文从 %main 标记行的**下一行**开始，所以指向 +1。
    let main_line = request
        .lines
        .as_ref()
        .and_then(|lines| lines.main_lines.first().copied())
        .unwrap_or(0);
    if !main_body.is_empty() && main_line != 0 {
        main_body = format!(
            "{}{}",
            crate::code_gen_python::grammar_line_marker(main_line + 1),
            main_body
        );
    }
    let main_text = crate::code_gen_python::main_py(request, mode, &main_body);
    if let Some(epilogue) = request.epilogue {
        if request.has_epilogue {
            // %epilogue 在 Python 下同样按缩进规则归一化：正文常常跟着文法缩进写，
            // 直接贴进模块顶层会是 IndentationError。
            let epilogue = crate::code_gen_python::normalize_user_code(epilogue);
            if !epilogue.is_empty() {
                if !parser_text.ends_with('\n') {
                    parser_text.push('\n');
                }
                parser_text.push_str("\n# ---------- %epilogue（用户正文）----------\n\n");
                // 同 %main：Python 没有 #line，用一行注释标出 %epilogue 在 .gram
                // 里的位置（正文从 %epilogue 的下一行开始，所以指向 +1）
                let epilogue_line = request
                    .lines
                    .as_ref()
                    .map(|lines| lines.epilogue_line)
                    .unwrap_or(0);
                if epilogue_line != 0 {
                    parser_text.push_str(&crate::code_gen_python::grammar_line_marker(
                        epilogue_line + 1,
                    ));
                }
                parser_text.push_str(&epilogue);
            }
        }
    }

    // Mermaid 状态机图示（与目标语言无关）
    let empty_token_defs: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let empty_lex = LexSpec::default();
    let mermaid_files = crate::mermaid::Mermaid::project_files(
        analysis,
        request.lex_spec.unwrap_or(&empty_lex),
        request.token_defs.unwrap_or(&empty_token_defs),
        request.mermaid,
    )?;

    let grammar_path = grammar_path_of(request);
    let parser_text = replace_all(
        &parser_text,
        crate::code_gen::GRAMMAR_FILE_PLACEHOLDER,
        &grammar_path,
    );
    let main_text = replace_all(
        &main_text,
        crate::code_gen::GRAMMAR_FILE_PLACEHOLDER,
        &grammar_path,
    );

    let mut base_files: Vec<String> = vec![parser_file.to_string(), main_file.to_string()];
    for (name, _) in &mermaid_files {
        base_files.push(name.clone());
    }
    for entry in copies {
        base_files.push(entry.name.clone());
    }
    base_files.push("RESULT.md".to_string());
    let result_md = generator_result_md(request, mode, analysis, &base_files);

    let mut out: Vec<(String, String)> = vec![
        (parser_file.to_string(), parser_text),
        (main_file.to_string(), main_text),
    ];
    for (name, content) in &mermaid_files {
        out.push((name.clone(), content.clone()));
    }
    for entry in copies {
        out.push((
            entry.name.clone(),
            String::from_utf8_lossy(&entry.content).into_owned(),
        ));
    }
    out.push(("RESULT.md".to_string(), result_md));
    Ok(out)
}

/// `%union` 正文前后的 `#line`（与 C++ 版的 unionBodyWithLines 同构）。
fn union_body_with_lines(request: &ProjectRequest<'_>, union_body: &str) -> String {
    let Some(lines) = request.lines.as_ref() else {
        return union_body.to_string();
    };
    if union_body.is_empty() || lines.union_line == 0 {
        return union_body.to_string();
    }
    let mut text = String::new();
    text.push('\n');
    text.push_str(&format!(
        "#line {} \"{}\"\n",
        lines.union_line,
        crate::code_gen::GRAMMAR_FILE_PLACEHOLDER
    ));
    text.push_str(union_body);
    if !union_body.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(&format!(
        "#line {} \"{}\"\n",
        crate::code_gen::LINE_BACK_PLACEHOLDER,
        crate::code_gen_cpp17::user_header_name(request)
    ));
    text
}

/// 生成 C++17 产物工程（parser.hpp / parser.cpp / main.cpp）。
fn generate_cpp17_project(
    request: &ProjectRequest,
    mode: &str,
    copies: &[CopyEntry],
    analysis: &AnalysisResult,
    user_code_with_lines: &str,
    union_body: &str,
) -> Result<Vec<(String, String)>, Error> {
    use crate::code_gen_cpp17 as cpp;
    let hpp_name = cpp::hpp_name(request);
    let source_name = cpp::parser_source_name(request);
    let main_name = cpp::main_source_name(request);
    let user_header_name = cpp::user_header_name(request);
    let user_header = cpp::user_header(request, user_code_with_lines);

    let main_body = build_main_body(request, &main_name, true)?;
    let hpp = cpp::parser_hpp(request, mode, analysis, union_body)?;
    let parser_source = cpp::parser_cpp(request, mode, analysis)?;
    let hpp = apply_naming_style(&hpp, request, true, "Parser");
    let mut parser_source = apply_naming_style(&parser_source, request, true, "Parser");
    // %epilogue 追加在 parser.cpp 末尾：在命名空间外面，前面补 using
    append_epilogue(request, &source_name, true, &mut parser_source);
    let mut main_source = cpp::main_cpp(request, mode, &main_body);
    if main_body.is_empty() {
        main_source = apply_naming_style(&main_source, request, true, "Parser");
    }

    let mut copy_sources = copy_names_with_suffix(copies, ".c");
    copy_sources.extend(copy_names_with_suffix(copies, ".cpp"));
    let mut copy_headers = copy_names_with_suffix(copies, ".h");
    copy_headers.extend(copy_names_with_suffix(copies, ".hpp"));

    // 产物清单用「不带前缀」的名字：RESULT.md 正文与清单里的文件名统一由
    // rename_product_files 按 %namespace 前缀改写
    let mut base_files: Vec<String> =
        vec!["parser.hpp".to_string(), "parser.cpp".to_string(), "main.cpp".to_string()];
    if user_header.is_some() {
        base_files.push("parser_user.h".to_string());
    }
    base_files.push("Makefile".to_string());
    base_files.push("CMakeLists.txt".to_string());
    base_files.push("RESULT.md".to_string());
    let mut files: Vec<String> = vec![hpp_name.clone(), source_name.clone(), main_name.clone()];
    if user_header.is_some() {
        files.push(user_header_name.clone());
    }
    files.push("Makefile".to_string());
    files.push("CMakeLists.txt".to_string());
    files.push("RESULT.md".to_string());

    // Mermaid 状态机图示（与目标语言无关）
    let empty_token_defs: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let empty_lex = LexSpec::default();
    let mermaid_files = crate::mermaid::Mermaid::project_files(
        analysis,
        request.lex_spec.unwrap_or(&empty_lex),
        request.token_defs.unwrap_or(&empty_token_defs),
        request.mermaid,
    )?;
    for (name, _) in &mermaid_files {
        files.push(name.clone());
        base_files.push(name.clone());
    }
    for entry in copies {
        files.push(entry.name.clone());
        base_files.push(entry.name.clone());
    }

    let grammar_path = request
        .lines
        .as_ref()
        .map(|lines| lines.grammar_path.clone())
        .unwrap_or_default();
    let mut project: Vec<(String, String)> = Vec::new();
    let mut push = |name: String, content: String| project.push((name, content));
    push(
        hpp_name.clone(),
        crate::code_gen::resolve_line_directives(&hpp, &grammar_path, &hpp_name),
    );
    push(
        source_name.clone(),
        crate::code_gen::resolve_line_directives(&parser_source, &grammar_path, &source_name),
    );
    push(
        main_name.clone(),
        crate::code_gen::resolve_line_directives(&main_source, &grammar_path, &main_name),
    );
    let mode_label = mode_label_text(mode);
    push(
        "Makefile".to_string(),
        generator_makefile_cpp17(
            user_header.is_some(),
            &copy_sources,
            &copy_headers,
            &request.cpp_namespace,
            &mode_label,
        ),
    );
    push(
        "CMakeLists.txt".to_string(),
        generator_cmake_cpp17(&copy_sources, &request.cpp_namespace, &mode_label),
    );
    for (name, content) in &mermaid_files {
        push(name.clone(), content.clone());
    }
    push(
        "RESULT.md".to_string(),
        generator_result_md(request, mode, analysis, &base_files),
    );
    if let Some(header) = user_header {
        // parser_user.h 原样保留，不做空行压缩 / 占位符替换
        push(
            user_header_name.clone(),
            crate::code_gen::resolve_line_directives(&header, &grammar_path, &user_header_name),
        );
    }

    let mut out: Vec<(String, String)> = Vec::new();
    for name in &files {
        if let Some((_, text)) = project.iter().find(|(key, _)| key == name) {
            if !out.iter().any(|(key, _)| key == name) {
                out.push((name.clone(), text.clone()));
            }
        }
    }
    // %copy 的内容原样写入，不做空行压缩
    for entry in copies {
        if !out.iter().any(|(key, _)| key == &entry.name) {
            out.push((
                entry.name.clone(),
                String::from_utf8_lossy(&entry.content).into_owned(),
            ));
        }
    }
    Ok(out)
}

/// 词法模式产物的 Makefile（C）。
fn generator_makefile_lex(
    user_header: bool,
    copy_sources: &[String],
    copy_headers: &[String],
) -> String {
    render(
        "Makefile_lex",
        vec![
            ("user_header", Value::bool(user_header)),
            ("lib_srcs", strings(copy_sources)),
            ("hdr_srcs", strings(copy_headers)),
        ],
    )
}

/// 词法模式产物的 CMakeLists.txt（C）。
fn generator_cmake_lex(copy_sources: &[String]) -> String {
    render("CMakeLists_lex.txt", vec![("copy_sources", strings(copy_sources))])
}

/// 词法模式产物的 C++17 Makefile（产物名带 `%namespace` 前缀）。
fn generator_makefile_lex_cpp17(
    user_header: bool,
    copy_sources: &[String],
    copy_headers: &[String],
    prefix: &str,
) -> String {
    let text = render(
        "Makefile_lex_cpp17",
        vec![
            ("user_header", Value::bool(user_header)),
            ("lib_srcs", strings(copy_sources)),
            ("hdr_srcs", strings(copy_headers)),
        ],
    );
    rename_product_files(&text, prefix, true)
}

/// 词法模式产物的 C++17 CMakeLists.txt（产物名带 `%namespace` 前缀）。
fn generator_cmake_lex_cpp17(copy_sources: &[String], prefix: &str) -> String {
    let text = render(
        "CMakeLists_lex_cpp17.txt",
        vec![("copy_sources", strings(copy_sources))],
    );
    rename_product_files(&text, prefix, true)
}

/// 词法模式产物的 RESULT.md：产物清单 + Token 表 + 编译运行说明。
fn generator_lex_result_md(
    request: &ProjectRequest,
    product_files: &[String],
    lang: &str,
) -> String {
    let terminals = lex_terminals(request);
    let sample = example_input(request);
    let sample_shell = shell_quote(&sample);
    let sample_code = code_string_literal(&sample);
    let mut text = String::from("# 词法模式（%mode lex）生成结果\n\n");
    text.push_str("这份产物**只有词法器**：没有分析栈、分析表，也没有解析入口；\n");
    text.push_str(
        "`lexer_demo` 把标准输入读成 Token 流，逐个打印 Token 的类型与词素。\n\n",
    );
    text.push_str("## 产物\n\n");
    for name in product_files {
        text.push_str(&format!("- `{name}`\n"));
    }
    text.push('\n');
    text.push_str(&token_table_md(request, &terminals));
    text.push_str("## 编译与运行\n\n");
    if lang == "python" {
        text.push_str(&format!(
            "```sh\nprintf '%s\\n' {sample_shell} | python3 main.py\n```\n\n"
        ));
    } else {
        text.push_str(&format!(
            "```sh\nmake\nprintf '%s\\n' {sample_shell} | ./lexer_demo\n```\n\n"
        ));
    }
    text.push_str(
        "输出一行一个 Token：`<类型>  \"<词素>\"  <行>:<列>`，最后一行是总数；\n",
    );
    text.push_str(
        "认不出来的字符 / 字符串没有闭合会打印一行错误说明并以退出码 1 结束。\n\n",
    );
    text.push_str("## 当库用\n\n");
    if lang == "python" {
        text.push_str("```python\nimport parser\n\n");
        text.push_str(&format!(
            "lexer = parser.{}()\n",
            crate::code_gen_python::class_name(request)
        ));
        text.push_str(&format!("status, tokens = lexer.tokenize({sample_code})\n"));
        text.push_str("for token in tokens:\n");
        text.push_str("    print(parser.token_name(token.type), token.text)\n");
        text.push_str("```\n");
    } else if lang == "cpp17" {
        text.push_str("```cpp\n#include \"lexer.hpp\"\n\n");
        text.push_str("std::vector<Token> tokens;\n");
        text.push_str("Engine engine;\n");
        text.push_str(&format!(
            "if (engine.tokenize({sample_code}, &tokens) == Status::Ok) {{\n"
        ));
        text.push_str("    for (const Token &token : tokens) {\n");
        text.push_str("        std::cout << tokenName(token.type) << ' '\n");
        text.push_str("                  << tokenText(token) << '\\n';\n");
        text.push_str("    }\n}\n```\n");
    } else {
        text.push_str("```c\n#include \"lexer.h\"\n\n");
        text.push_str("ParserLexer_T lexer;\n");
        text.push_str("ParserToken_T token;\n");
        text.push_str(&format!("Parser_LexInit(&lexer, {sample_code});\n"));
        text.push_str("while (Parser_NextToken(&lexer, &token) == PARSER_OK) {\n");
        text.push_str("    if (token.type == TOKEN_END) { break; }\n");
        text.push_str("    printf(\"%s\\n\", Parser_TokenName(token.type));\n");
        text.push_str("}\n```\n");
    }
    text
}

/// `%code` / `%union` 正文的前后 `#line`（C 产物用，恢复行指向 `parser_user.h`）。
fn user_code_with_lines(request: &ProjectRequest) -> String {
    let mut user_code_with_lines = request.user_code.clone();
    let Some(lines) = request.lines.as_ref() else {
        return user_code_with_lines;
    };
    if lines.user_blocks.is_empty() || lines.user_blocks.len() != lines.user_block_lines.len() {
        return user_code_with_lines;
    }
    user_code_with_lines.clear();
    for (index, block) in lines.user_blocks.iter().enumerate() {
        let line = lines.user_block_lines[index];
        if line == 0 {
            user_code_with_lines.push_str(block);
            continue;
        }
        user_code_with_lines.push_str(&format!(
            "#line {} \"{}\"\n{}",
            line,
            crate::code_gen::GRAMMAR_FILE_PLACEHOLDER,
            block
        ));
        if !user_code_with_lines.ends_with('\n') {
            user_code_with_lines.push('\n');
        }
        user_code_with_lines.push_str(&format!(
            "#line {} \"parser_user.h\"\n",
            crate::code_gen::LINE_BACK_PLACEHOLDER
        ));
    }
    user_code_with_lines
}

/// 生成词法模式（`%mode lex`）的 C 产物。
fn generate_lex_project(
    request: &ProjectRequest,
    copies: &[CopyEntry],
) -> Result<Vec<(String, String)>, Error> {
    let empty_lex = LexSpec::default();
    let lex_spec = request.lex_spec.unwrap_or(&empty_lex);
    let union_body = request.union_body.unwrap_or("");
    let value_type = request.value_type.unwrap_or("");
    let user_code_with_lines = user_code_with_lines(request);
    let union_body_with_lines = union_body_with_lines(request, union_body);
    // 词法模式的 Token 表与分析层一致：三个内置 Token + 文法声明的 + END
    let terminals = lex_terminals(request);
    // prologue 是「分段容器」：渲染完整份之后按 `__SEC_*` 标记把 DEFINES /
    // ERROR_TYPE 两段取出来。词法产物用不到分析栈 / 语义槽。
    let prologue = render(
        "c99_parser_prologue.c",
        vec![
            ("max_slots", Value::str("4")),
            (
                "max_stack_depth",
                Value::str(
                    request
                        .max_stack_depth
                        .unwrap_or(MAX_STACK_DEPTH_DEFAULT)
                        .to_string(),
                ),
            ),
            (
                "max_errors",
                Value::str(request.max_errors.unwrap_or(MAX_ERRORS_DEFAULT).to_string()),
            ),
            (
                "error_recovery_tokens",
                Value::str(
                    request
                        .error_recovery_tokens
                        .unwrap_or(ERROR_RECOVERY_TOKENS_DEFAULT)
                        .to_string(),
                ),
            ),
            ("lookahead_k", Value::str("1")),
            ("lookahead_column_count", Value::str("1")),
        ],
    );
    let mut defines = crate::code_gen::extract_section(&prologue, "DEFINES");
    if request.error_context {
        defines = format!("#define PARSER_ERROR_CONTEXT 1\n{defines}");
    }
    let error_type = crate::code_gen::extract_section(&prologue, "ERROR_TYPE");
    let mut token_enum = String::new();
    for (index, name) in terminals.iter().enumerate() {
        if index != 0 {
            token_enum.push_str(", ");
        }
        token_enum.push_str(&format!("TOKEN_{name}"));
    }
    token_enum.push_str(", TOKEN_INVALID");
    let union_value = request.symbol_value_member.is_some();
    let mut token_types = String::new();
    if union_value {
        token_types.push_str(
            "#ifndef PARSER_USER_HEADER_INCLUDED\n#define PARSER_USER_HEADER_INCLUDED 1\n\
             #include \"parser_user.h\"\n#endif\n\n",
        );
    }
    token_types.push_str(&format!(
        "typedef enum __ParserTokenType_T {{ {token_enum} }} ParserTokenType_T;\n\n\
         typedef struct __ParserToken_T\n{{\n    ParserTokenType_T type;\n"
    ));
    token_types.push_str(if union_value {
        "    ParserValue_T value;\n"
    } else {
        "    int32_t value;\n"
    });
    token_types.push_str(
        "    const char *name;\n    const char *pName;\n    uint32_t line;\n    \
         uint32_t column;\n    uint32_t offset;\n} ParserToken_T;\n",
    );
    let empty_token_defs: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let token_defs = request.token_defs.unwrap_or(&empty_token_defs);
    let (lex_decls, lex_tables) = crate::code_gen_c99::lex_dfa(
        token_defs,
        &lex_spec.regex,
        lex_spec.identifier.as_deref(),
        &lex_spec.commits,
        &lex_spec.token_lex_order,
    )?;
    let user_header =
        crate::code_gen_c99::custom_user_header(&user_code_with_lines, &union_body_with_lines, value_type);

    let mut files: Vec<String> = vec![
        "lexer.h".to_string(),
        "lexer.c".to_string(),
        "parser_token.h".to_string(),
        "parser_token.c".to_string(),
    ];
    if user_header.is_some() {
        files.push("parser_user.h".to_string());
    }
    files.push("main.c".to_string());
    files.push("Makefile".to_string());
    files.push("CMakeLists.txt".to_string());
    files.push("RESULT.md".to_string());
    let copy_sources = copy_names_with_suffix(copies, ".c");
    let copy_headers = copy_names_with_suffix(copies, ".h");
    for entry in copies {
        files.push(entry.name.clone());
    }

    let mut project: BTreeMap<String, String> = BTreeMap::new();
    project.insert(
        "lexer.h".to_string(),
        crate::code_gen_c99::lexer_only_h(&defines, &error_type, &request.user_code, union_body, value_type),
    );
    project.insert(
        "lexer.c".to_string(),
        crate::code_gen_c99::lexer_only_c(
            token_defs,
            lex_spec,
            request.space_chars,
            &user_code_with_lines,
            &union_body_with_lines,
            value_type,
            request.symbol_value_member,
        ),
    );
    project.insert(
        "parser_token.h".to_string(),
        crate::code_gen_c99::custom_parser_token_h(&token_types, &lex_decls, LEGACY_MODE_MARKER),
    );
    project.insert(
        "parser_token.c".to_string(),
        crate::code_gen_c99::custom_parser_token_c(
            &crate::code_gen_c99::token_names(&terminals),
            &lex_decls,
            &lex_tables,
            LEGACY_MODE_MARKER,
        ),
    );
    // %main：0 段用内建词法演示 CLI；1 段用用户内容替换正文；多段报错
    let main_body = build_main_body(request, "main.c", true)?;
    project.insert(
        "main.c".to_string(),
        render(
            "c99_lexer_main_custom.c",
            vec![
                ("main_from_grammar", Value::bool(!main_body.is_empty())),
                (
                    "lex_demo_main",
                    Value::str(if main_body.is_empty() {
                        load_template("c99_lexer_demo_main_custom.c").as_str().to_string()
                    } else {
                        format!("\n\n{main_body}\n")
                    }),
                ),
            ],
        ),
    );
    project.insert(
        "Makefile".to_string(),
        generator_makefile_lex(user_header.is_some(), &copy_sources, &copy_headers),
    );
    project.insert("CMakeLists.txt".to_string(), generator_cmake_lex(&copy_sources));
    project.insert(
        "RESULT.md".to_string(),
        generator_lex_result_md(request, &files, "c"),
    );
    if let Some(header) = &user_header {
        project.insert("parser_user.h".to_string(), header.clone());
    }
    // 与解析产物同一套收尾：压空行、%epilogue 贴到 lexer.c 末尾、#line 占位符落地
    let mut out: Vec<(String, String)> = Vec::new();
    for name in &files {
        let Some(content) = project.get(name) else {
            continue;
        };
        let mut text = crate::utils::collapse_blank_lines(content);
        if name == "lexer.c"
            || name == "lexer.h"
            || name == "parser_token.c"
            || name == "parser_token.h"
            || (name == "main.c" && main_body.is_empty())
        {
            text = apply_naming_style(&text, request, false, "Parser");
        }
        if name == "lexer.c" {
            append_epilogue(request, "lexer.c", false, &mut text);
        }
        let grammar_path = request
            .lines
            .as_ref()
            .map(|lines| lines.grammar_path.clone())
            .unwrap_or_default();
        out.push((
            name.clone(),
            crate::code_gen::resolve_line_directives(&text, &grammar_path, name),
        ));
    }
    // %copy 的内容原样写入，不做空行压缩
    for entry in copies {
        out.push((
            entry.name.clone(),
            String::from_utf8_lossy(&entry.content).into_owned(),
        ));
    }
    Ok(out)
}

/// 生成词法模式（`%mode lex`）的 Python 产物。
fn generate_lex_python_project(
    request: &ProjectRequest,
    copies: &[CopyEntry],
) -> Result<Vec<(String, String)>, Error> {
    let terminals = lex_terminals(request);
    let mut parser_text = crate::code_gen_python::lexer_py(request, &terminals)?;
    let mut main_body = build_main_body(request, "main.py", false)?;
    // Python 没有 #line：%main 正文前贴一行注释，标出它来自 .gram 的哪一行
    let main_line = request
        .lines
        .as_ref()
        .and_then(|lines| lines.main_lines.first().copied())
        .unwrap_or(0);
    if !main_body.is_empty() && main_line != 0 {
        main_body = format!(
            "{}{}",
            crate::code_gen_python::grammar_line_marker(main_line + 1),
            main_body
        );
    }
    let main_text = crate::code_gen_python::lexer_main_py(request, &main_body);
    if request.has_epilogue {
        if let Some(epilogue) = request.epilogue {
            // %epilogue 在 Python 下按缩进规则归一化后再贴到模块末尾
            let epilogue = crate::code_gen_python::normalize_user_code(epilogue);
            if !epilogue.is_empty() {
                if !parser_text.ends_with('\n') {
                    parser_text.push('\n');
                }
                parser_text.push_str("\n# ---------- %epilogue（用户正文）----------\n\n");
                let epilogue_line = request
                    .lines
                    .as_ref()
                    .map(|lines| lines.epilogue_line)
                    .unwrap_or(0);
                if epilogue_line != 0 {
                    parser_text.push_str(&crate::code_gen_python::grammar_line_marker(
                        epilogue_line + 1,
                    ));
                }
                parser_text.push_str(&epilogue);
            }
        }
    }
    let grammar_path = grammar_path_of(request);
    let parser_text = replace_all(
        &parser_text,
        crate::code_gen::GRAMMAR_FILE_PLACEHOLDER,
        &grammar_path,
    );
    let main_text = replace_all(
        &main_text,
        crate::code_gen::GRAMMAR_FILE_PLACEHOLDER,
        &grammar_path,
    );
    let mut files: Vec<String> = vec!["parser.py".to_string(), "main.py".to_string()];
    for entry in copies {
        files.push(entry.name.clone());
    }
    files.push("RESULT.md".to_string());
    let result_md = generator_lex_result_md(request, &files, "python");
    let mut out: Vec<(String, String)> =
        vec![("parser.py".to_string(), parser_text), ("main.py".to_string(), main_text)];
    for entry in copies {
        out.push((
            entry.name.clone(),
            String::from_utf8_lossy(&entry.content).into_owned(),
        ));
    }
    out.push(("RESULT.md".to_string(), result_md));
    Ok(out)
}

/// 生成词法模式（`%mode lex`）的 C++17 产物。
fn generate_lex_cpp17_project(
    request: &ProjectRequest,
    copies: &[CopyEntry],
) -> Result<Vec<(String, String)>, Error> {
    use crate::code_gen_cpp17 as cpp;
    // %code ... %endcode / %union 的 #line：与解析产物同一套
    let mut user_code_with_lines = request.user_code.clone();
    if let Some(lines) = request.lines.as_ref() {
        if !lines.user_blocks.is_empty()
            && lines.user_blocks.len() == lines.user_block_lines.len()
        {
            user_code_with_lines.clear();
            for (index, block) in lines.user_blocks.iter().enumerate() {
                let line = lines.user_block_lines[index];
                if line == 0 {
                    user_code_with_lines.push_str(block);
                    continue;
                }
                user_code_with_lines.push_str(&format!(
                    "#line {} \"{}\"\n{}",
                    line,
                    crate::code_gen::GRAMMAR_FILE_PLACEHOLDER,
                    block
                ));
                if !user_code_with_lines.ends_with('\n') {
                    user_code_with_lines.push('\n');
                }
                user_code_with_lines.push_str(&format!(
                    "#line {} \"{}\"\n",
                    crate::code_gen::LINE_BACK_PLACEHOLDER,
                    cpp::user_header_name(request)
                ));
            }
        }
    }
    let union_body = request.union_body.unwrap_or("");
    let union_body_with_lines = union_body_with_lines(request, union_body);
    let terminals = lex_terminals(request);
    let hpp_name = cpp::lexer_hpp_name(request);
    let source_name = cpp::lexer_source_name(request);
    let main_name = cpp::main_source_name(request);
    let hpp_text = cpp::lexer_hpp(request, &terminals, &union_body_with_lines)?;
    let cpp_text = cpp::lexer_cpp(request, &terminals, &union_body_with_lines)?;
    let main_body = build_main_body(request, &main_name, true)?;
    let main_text = cpp::lexer_main_cpp(request, &main_body);
    let hpp_text = apply_naming_style(&hpp_text, request, true, "Parser");
    let mut cpp_text = apply_naming_style(&cpp_text, request, true, "Parser");
    let mut main_text = main_text;
    if main_body.is_empty() {
        main_text = apply_naming_style(&main_text, request, true, "Parser");
    }
    append_epilogue(request, &source_name, true, &mut cpp_text);
    let user_header = cpp::user_header(request, &user_code_with_lines);
    let copy_sources = copy_names_with_suffix(copies, ".c");
    let copy_headers = copy_names_with_suffix(copies, ".h");
    let mut files: Vec<String> = vec![hpp_name.clone(), source_name.clone(), main_name.clone()];
    if user_header.is_some() {
        files.push(cpp::user_header_name(request));
    }
    files.push("Makefile".to_string());
    files.push("CMakeLists.txt".to_string());
    files.push("RESULT.md".to_string());
    for entry in copies {
        files.push(entry.name.clone());
    }
    let grammar_path = request
        .lines
        .as_ref()
        .map(|lines| lines.grammar_path.clone())
        .unwrap_or_default();
    let mut project: Vec<(String, String)> = Vec::new();
    project.push((
        hpp_name.clone(),
        crate::code_gen::resolve_line_directives(&hpp_text, &grammar_path, &hpp_name),
    ));
    project.push((
        source_name.clone(),
        crate::code_gen::resolve_line_directives(&cpp_text, &grammar_path, &source_name),
    ));
    project.push((
        main_name.clone(),
        crate::code_gen::resolve_line_directives(&main_text, &grammar_path, &main_name),
    ));
    if let Some(header) = &user_header {
        let user_header_name = cpp::user_header_name(request);
        project.push((
            user_header_name.clone(),
            crate::code_gen::resolve_line_directives(header, &grammar_path, &user_header_name),
        ));
    }
    project.push((
        "Makefile".to_string(),
        generator_makefile_lex_cpp17(
            user_header.is_some(),
            &copy_sources,
            &copy_headers,
            &request.cpp_namespace,
        ),
    ));
    project.push((
        "CMakeLists.txt".to_string(),
        generator_cmake_lex_cpp17(&copy_sources, &request.cpp_namespace),
    ));
    let result_md = generator_lex_result_md(request, &files, "cpp17");
    let mut out: Vec<(String, String)> = Vec::new();
    for name in &files {
        if let Some((_, text)) = project.iter().find(|(key, _)| key == name) {
            if !out.iter().any(|(key, _)| key == name) {
                out.push((name.clone(), text.clone()));
            }
        }
    }
    out.push(("RESULT.md".to_string(), result_md));
    Ok(out)
}

/// 生成分文件工程（C99 主路径；语言分派也在这里）。
fn generate_custom_project(
    request: &mut ProjectRequest,
    mode: &str,
    copies: &[CopyEntry],
    out: &mut Vec<(String, String)>,
) -> Result<(), Error> {
    let empty_lex = LexSpec::default();
    let lex_spec = request.lex_spec.unwrap_or(&empty_lex).clone();
    let union_body = request.union_body.unwrap_or("").to_string();
    // %code ... %endcode 各块前后插 #line：段里的类型/语法错误能指回 .gram 的行
    let user_code_with_lines = user_code_with_lines(request);
    // %union 正文前后插 #line：成员类型写错时，编译器报错指回 %union 那一行
    let union_body_with_lines = union_body_with_lines(request, &union_body);
    let value_type = request.value_type.unwrap_or("").to_string();
    // 调用方（命令行入口）通常已经算过分析表，直接复用
    let owned_analysis;
    let analysis: &AnalysisResult = match request.analysis {
        Some(analysis) => analysis,
        None => {
            owned_analysis = crate::analysis::analyze(
                request.grammar,
                request.tokens,
                mode,
                request.priority,
                request.teach,
                request.lookahead_k,
            )?;
            &owned_analysis
        }
    };
    if request.lang == "lepus" {
        *out = crate::code_gen_lepus::generate_lepus_project(request, analysis)?
            .into_iter()
            .collect();
        return Ok(());
    }
    // Java 与 JavaScript/TypeScript 是窄后端，只接 DD / Earley / CYK。
    if request.lang == "java" {
        *out = crate::code_gen_java::generate_java_project(request, analysis)?
            .into_iter()
            .collect();
        return Ok(());
    }
    if request.lang == "js" {
        *out = crate::code_gen_js::generate_js_project(request, analysis)?
            .into_iter()
            .collect();
        return Ok(());
    }
    // DD（递归下降）也是「运行时特性」：产物里要有「每个非终结符一个解析函数
    // + 保存 / 恢复词法位置的原语」这一整套回溯运行时。
    let dd_langs = ["c", "csharp", "cpp17", "python", "rust", "go", "java", "js"];
    if is_dd_mode(mode) && !dd_langs.contains(&request.lang.as_str()) {
        return Err(Error::new(
            format!(
                "DD（%mode dd / --mode dd）的递归下降运行时还没接上 --lang {}（分析层已经能用：\
                 --lang gram 或 --report 能看到报告里的产生式清单与左递归检查结果）",
                request.lang
            ),
            0,
        ));
    }
    let terminals = analysis.terminals.clone();
    let nonterms = analysis.nonterms.clone();
    let mut max_slots = 4usize;
    for production in &analysis.productions {
        max_slots = max_slots.max(production.rhs.len() + 3);
    }
    // prologue 是「分段容器」：整份渲染之后再按 `__SEC_*` 标记抽两段
    let prologue = render(
        "c99_parser_prologue.c",
        vec![
            ("max_slots", Value::str(max_slots.to_string())),
            (
                "max_stack_depth",
                Value::str(
                    request
                        .max_stack_depth
                        .unwrap_or(MAX_STACK_DEPTH_DEFAULT)
                        .to_string(),
                ),
            ),
            (
                "max_errors",
                Value::str(request.max_errors.unwrap_or(MAX_ERRORS_DEFAULT).to_string()),
            ),
            (
                "error_recovery_tokens",
                Value::str(
                    request
                        .error_recovery_tokens
                        .unwrap_or(ERROR_RECOVERY_TOKENS_DEFAULT)
                        .to_string(),
                ),
            ),
            ("lookahead_k", Value::str(request.lookahead_k.max(0).to_string())),
            (
                "lookahead_column_count",
                Value::str(analysis.lookahead_columns.len().max(1).to_string()),
            ),
        ],
    );
    let mut defines = crate::code_gen::extract_section(&prologue, "DEFINES");
    if request.error_context {
        // %error_context：让 ParserError_T 多一个 context 字段（默认关，省内存）
        defines = format!("#define PARSER_ERROR_CONTEXT 1\n{defines}");
    }
    // 写了 error 产生式时，把 error 在终结符表里的下标告诉运行时
    if request.uses_error {
        if let Some(index) = terminals.iter().position(|name| name == ERROR_TOKEN_NAME) {
            defines.push_str(&format!("#define PARSER_TOKEN_ERROR {index}u\n"));
        }
    }
    let error_type = crate::code_gen::extract_section(&prologue, "ERROR_TYPE");
    let mut token_enum = String::new();
    for (index, name) in terminals.iter().enumerate() {
        if index != 0 {
            token_enum.push_str(", ");
        }
        token_enum.push_str(&format!("TOKEN_{name}"));
    }
    token_enum.push_str(", TOKEN_INVALID");
    // 写了 %union 时语义值就是 ParserValue_T：ParserToken_T.value 直接用它
    let union_value = request.symbol_value_member.is_some();
    let mut token_types = String::new();
    if union_value {
        token_types.push_str(
            "#ifndef PARSER_USER_HEADER_INCLUDED\n#define PARSER_USER_HEADER_INCLUDED 1\n\
             #include \"parser_user.h\"\n#endif\n\n",
        );
    }
    token_types.push_str(&format!(
        "typedef enum __ParserTokenType_T {{ {token_enum} }} ParserTokenType_T;\n\n\
         typedef struct __ParserToken_T\n{{\n    ParserTokenType_T type;\n"
    ));
    token_types.push_str(if union_value {
        "    ParserValue_T value;\n"
    } else {
        "    int32_t value;\n"
    });
    token_types.push_str(
        "    const char *name;\n    const char *pName;\n    uint32_t line;\n    \
         uint32_t column;\n    uint32_t offset;\n} ParserToken_T;\n",
    );
    let empty_token_defs: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let token_defs = request.token_defs.unwrap_or(&empty_token_defs);
    // 目标语言在入口处分岔：C++17 / Python 等都有独立的后端与模板
    match request.lang.as_str() {
        "python" => {
            *out = generate_python_project(request, mode, copies, analysis)?;
            return Ok(());
        }
        "csharp" => {
            *out = Vec::new();
            let mut files = Vec::new();
            generate_csharp_project(request, mode, copies, analysis, &mut files)?;
            *out = files;
            return Ok(());
        }
        "rust" => {
            *out = Vec::new();
            let mut files = Vec::new();
            generate_rust_project(request, mode, copies, analysis, &mut files)?;
            *out = files;
            return Ok(());
        }
        "go" => {
            *out = Vec::new();
            let mut files = Vec::new();
            generate_go_project(request, mode, copies, analysis, &mut files)?;
            *out = files;
            return Ok(());
        }
        "c" => {}
        _ => {
            *out = generate_cpp17_project(
                request,
                mode,
                copies,
                analysis,
                &user_code_with_lines,
                &union_body_with_lines,
            )?;
            return Ok(());
        }
    }
    // 以下两步只服务 C99 产物
    let (lex_decls, lex_tables) = crate::code_gen_c99::lex_dfa(
        token_defs,
        &lex_spec.regex,
        lex_spec.identifier.as_deref(),
        &lex_spec.commits,
        &lex_spec.token_lex_order,
    )?;
    let user_header =
        crate::code_gen_c99::custom_user_header(&user_code_with_lines, &union_body_with_lines, &value_type);
    // C99 的 ACTION/GOTO 文本只有 C 产物用得到
    let tables_text = if is_lr_mode(mode) {
        crate::code_gen_c99::lr_tables(analysis)
    } else {
        crate::code_gen_c99::ll_tables(analysis, terminals.len(), nonterms.len())
    };
    let mut files: Vec<String> = K_PROJECT_FILES.iter().map(|name| name.to_string()).collect();
    if user_header.is_none() {
        files.retain(|name| name != "parser_user.h");
    }
    // Mermaid 状态机图示（独立开关 %mermaid / --mermaid，与教学模式无关）
    let mermaid_files = crate::mermaid::Mermaid::project_files(
        analysis,
        &lex_spec,
        token_defs,
        request.mermaid,
    )?;
    for (name, _) in &mermaid_files {
        files.push(name.clone());
    }
    let mode_label = mode_label_text(mode);
    let copy_sources = copy_names_with_suffix(copies, ".c");
    let copy_headers = copy_names_with_suffix(copies, ".h");
    for entry in copies {
        files.push(entry.name.clone());
    }

    let mut project: BTreeMap<String, String> = BTreeMap::new();
    project.insert(
        "parser.h".to_string(),
        crate::code_gen_c99::custom_parser_h(
            &defines,
            &error_type,
            &request.user_code,
            &union_body,
            &value_type,
            request.tree,
            &mode_label,
        ),
    );
    let parser_c = crate::code_gen_c99::custom_parser(
        request.grammar,
        request.tokens,
        token_defs,
        mode,
        request.tree,
        request.priority,
        &lex_spec,
        request.space_chars,
        request.teach,
        &request.user_code,
        &union_body,
        &value_type,
        request.symbol_value_member,
        request.destructors,
        request.sync_tokens,
        Some(analysis),
    )?;
    project.insert("parser.c".to_string(), parser_c);
    project.insert(
        "parser_token.h".to_string(),
        crate::code_gen_c99::custom_parser_token_h(&token_types, &lex_decls, &mode_label),
    );
    project.insert(
        "parser_token.c".to_string(),
        crate::code_gen_c99::custom_parser_token_c(
            &crate::code_gen_c99::token_names(&terminals),
            &lex_decls,
            &lex_tables,
            &mode_label,
        ),
    );
    project.insert(
        "parser_table.c".to_string(),
        generator_parser_table_c(false, &tables_text, "", &mode_label),
    );
    // %main：0 段用内建 demo main；1 段用用户内容替换 main.c 的正文；多段报错
    let main_body = build_main_body(request, "main.c", true)?;
    project.insert(
        "main.c".to_string(),
        if main_body.is_empty() {
            crate::code_gen_c99::custom_main(
                request.tree,
                request
                    .lex_spec
                    .map(|lex| !lex.commits.is_empty())
                    .unwrap_or(false),
                &mode_label,
            )
        } else {
            crate::code_gen_c99::custom_main_with_body(&main_body, &mode_label)
        },
    );
    project.insert(
        "Makefile".to_string(),
        generator_makefile_custom(
            user_header.is_some(),
            &copy_sources,
            &copy_headers,
            &mode_label,
        ),
    );
    project.insert(
        "CMakeLists.txt".to_string(),
        generator_cmake_custom(&copy_sources, &mode_label),
    );
    for (name, content) in &mermaid_files {
        project.insert(name.clone(), content.clone());
    }
    let result_md = generator_result_md(request, mode, analysis, &files);
    project.insert("RESULT.md".to_string(), result_md);
    if let Some(header) = &user_header {
        // parser_user.h 原样保留，不做空行压缩 / 占位符替换
        project.insert("parser_user.h".to_string(), header.clone());
    }
    let grammar_path = request
        .lines
        .as_ref()
        .map(|lines| lines.grammar_path.clone())
        .unwrap_or_default();
    let naming_prefix = if request.c_prefix.is_empty() {
        "Parser".to_string()
    } else {
        request.c_prefix.clone()
    };

    let mut result: Vec<(String, String)> = Vec::new();
    for name in &files {
        let Some(text) = project.get(name) else {
            continue;
        };
        let mut text = text.clone();
        if name == "parser_user.h" {
            // 用户代码块 / %union 的 #line 也要在这里落地
            if !request.c_prefix.is_empty() {
                if let Some(generated) = text.find("语义值类型") {
                    if let Some(position) = text[..].rfind("ParserValue_T") {
                        if position >= generated {
                            text.replace_range(position..position + 13, &format!("{}Value_T", request.c_prefix));
                        }
                    }
                }
            }
            result.push((
                name.clone(),
                crate::code_gen::resolve_line_directives(&text, &grammar_path, "parser_user.h"),
            ));
            continue;
        }
        // 模式标签已经由各模板在渲染时填好，这里不再做全局替换
        let mut content = crate::utils::collapse_blank_lines(&text);
        // %epilogue：贴到 parser.c 最后（定义留在全局作用域）
        if name == "parser.c" && !request.snake_case {
            append_epilogue(request, "parser.c", false, &mut content);
        }
        content = apply_c_prefix(&content, request);
        if name == "parser.c"
            || name == "parser.h"
            || (name == "main.c" && main_body.is_empty())
            || name == "parser_token.c"
            || name == "parser_token.h"
            || name == "parser_table.c"
        {
            content = apply_naming_style(&content, request, false, &naming_prefix);
        }
        if name == "parser.c" && request.snake_case {
            append_epilogue(request, "parser.c", false, &mut content);
        }
        // #line 占位符落地：.gram 路径换真实路径，恢复行换最终行号与产物名
        let content = crate::code_gen::resolve_line_directives(&content, &grammar_path, name);
        result.push((name.clone(), content));
    }
    // %copy 的内容原样写入，不做空行压缩
    for entry in copies {
        if !result.iter().any(|(key, _)| key == &entry.name) {
            result.push((
                entry.name.clone(),
                String::from_utf8_lossy(&entry.content).into_owned(),
            ));
        }
    }
    *out = result;
    Ok(())
}

// ---------------------------------------------------------------------------
// 工程组装入口、写盘与产物清单（对应 project.cpp 尾部）
// ---------------------------------------------------------------------------

/// 产物清单文件名（生成器自己管理，不写进清单自身）。
const K_PROJECT_MANIFEST_NAME: &str = ".hareparse-manifest";

/// 产物清单首行（版本标识；格式变了就换这一行，旧清单会被明确拒绝）。
const K_PROJECT_MANIFEST_HEADER: &str = "# HareParse generated files v1";

/// 词法规范化：去掉 `.`、折叠 `a/../b`，保留前导根与打头的 `..`。
///
/// 对应 `std::filesystem::path::lexically_normal`，只做字符串层面的处理，
/// 不访问文件系统。
fn normalize_lexically(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                } else {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// 把路径转成清单里统一的「用 `/` 分隔」形状。
fn generic_path_text(path: &Path) -> String {
    let mut out = String::new();
    for component in path.components() {
        let text = component.as_os_str().to_string_lossy();
        if text.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push('/');
        }
        out.push_str(&text);
    }
    out
}

/// 把输出目录解析成绝对路径并做词法规范化。
fn project_root(out_dir: &str) -> Result<PathBuf, Error> {
    let base = if out_dir.is_empty() { PathBuf::from(".") } else { PathBuf::from(out_dir) };
    let absolute = if base.is_absolute() {
        base
    } else {
        match std::env::current_dir() {
            Ok(current) => current.join(base),
            Err(error) => {
                return Err(Error::new(
                    format!("无法解析输出目录：{}（{}）", out_dir, error),
                    0,
                ));
            }
        }
    };
    Ok(normalize_lexically(&absolute))
}

/// 校验并规范化清单里的一项相对路径。
///
/// 拒绝绝对路径、`..` 越界与内部清单名占用，避免清单被篡改后删到输出目录外。
fn managed_relative_path(text: &str) -> Result<PathBuf, Error> {
    let path = normalize_lexically(Path::new(text));
    let rooted = path
        .components()
        .any(|part| matches!(part, Component::Prefix(_) | Component::RootDir));
    if path.as_os_str().is_empty() || path == Path::new(".") || path.is_absolute() || rooted {
        return Err(Error::new(format!("产物清单包含不安全路径：{}", text), 0));
    }
    for part in path.components() {
        if part == Component::ParentDir {
            return Err(Error::new(format!("产物清单不能越出输出目录：{}", text), 0));
        }
    }
    if generic_path_text(&path) == K_PROJECT_MANIFEST_NAME {
        return Err(Error::new(
            format!("产物不能占用内部清单名：{}", K_PROJECT_MANIFEST_NAME),
            0,
        ));
    }
    Ok(path)
}

/// 拒绝「父目录链上出现符号链接」的产物路径，避免写到输出目录之外。
fn reject_symlink_parents(root: &Path, relative: &Path) -> Result<(), Error> {
    let mut current = root.to_path_buf();
    if let Some(parent) = relative.parent() {
        for part in parent.components() {
            current.push(part.as_os_str());
            match fs::symlink_metadata(&current) {
                Ok(metadata) => {
                    if metadata.file_type().is_symlink() {
                        return Err(Error::new(
                            format!("产物目录不能经过符号链接：{}", current.to_string_lossy()),
                            0,
                        ));
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(Error::new(
                        format!(
                            "无法检查产物目录：{}（{}）",
                            current.to_string_lossy(),
                            error
                        ),
                        0,
                    ));
                }
            }
        }
    }
    Ok(())
}

/// 读取产物清单；没有清单时 `exists` 为假（不算错误）。
fn read_project_manifest(root: &Path) -> Result<(BTreeSet<String>, bool), Error> {
    let manifest = root.join(K_PROJECT_MANIFEST_NAME);
    if !manifest.exists() {
        return Ok((BTreeSet::new(), false));
    }
    let text = fs::read_to_string(&manifest).map_err(|_| {
        Error::new(format!("无法读取产物清单：{}", manifest.to_string_lossy()), 0)
    })?;
    let mut lines = text.split('\n').map(|line| line.strip_suffix('\r').unwrap_or(line));
    let Some(header) = lines.next() else {
        return Err(Error::new(
            format!("产物清单为空或损坏：{}", manifest.to_string_lossy()),
            0,
        ));
    };
    if header != K_PROJECT_MANIFEST_HEADER {
        return Err(Error::new(
            format!("产物清单版本无法识别：{}", manifest.to_string_lossy()),
            0,
        ));
    }
    let mut files: BTreeSet<String> = BTreeSet::new();
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let relative = managed_relative_path(line)?;
        files.insert(generic_path_text(&relative));
    }
    Ok((files, true))
}

/// 写入产物清单（内容没变就保留原文件的时间戳）。
fn write_project_manifest(root: &Path, files: &BTreeSet<String>) -> Result<(), Error> {
    let manifest = root.join(K_PROJECT_MANIFEST_NAME);
    let mut content = String::from(K_PROJECT_MANIFEST_HEADER);
    content.push('\n');
    for file in files {
        content.push_str(file);
        content.push('\n');
    }
    if same_contents(&manifest, content.as_bytes()) {
        return Ok(());
    }
    fs::write(&manifest, content.as_bytes()).map_err(|_| {
        Error::new(format!("无法写入产物清单：{}", manifest.to_string_lossy()), 0)
    })?;
    Ok(())
}

/// 分块比较文件内容，未变产物保留时间戳。
fn same_contents(path: &Path, bytes: &[u8]) -> bool {
    match fs::metadata(path) {
        Ok(metadata) if metadata.len() == bytes.len() as u64 => {}
        _ => return false,
    }
    match fs::read(path) {
        Ok(existing) => existing == bytes,
        Err(_) => false,
    }
}

/// 删除清单里登记过、这次没再生成的产物，并清理因此变空的子目录。
fn remove_managed_files(
    root: &Path,
    files: &BTreeSet<String>,
    kept: &BTreeSet<String>,
    removed: &mut usize,
) -> Result<(), Error> {
    let mut parents: Vec<PathBuf> = Vec::new();
    for name in files {
        if kept.contains(name) {
            continue;
        }
        let relative = managed_relative_path(name)?;
        reject_symlink_parents(root, &relative)?;
        let target = root.join(&relative);
        let present = target.exists() || fs::symlink_metadata(&target).is_ok();
        if present {
            fs::remove_file(&target).map_err(|error| {
                Error::new(
                    format!("无法删除旧产物：{}（{}）", target.to_string_lossy(), error),
                    0,
                )
            })?;
            *removed += 1;
        }
        let mut parent = target.parent();
        while let Some(directory) = parent {
            if directory == root || directory.as_os_str().is_empty() {
                break;
            }
            parents.push(directory.to_path_buf());
            parent = directory.parent();
        }
    }
    // 先删深的：父目录在子目录清空之后才可能变空
    parents.sort_by(|left, right| {
        let left_len = left.as_os_str().len();
        let right_len = right.as_os_str().len();
        if left_len != right_len {
            return right_len.cmp(&left_len);
        }
        left.as_os_str().cmp(right.as_os_str())
    });
    parents.dedup();
    for parent in &parents {
        match fs::read_dir(parent) {
            Ok(mut entries) => {
                if entries.next().is_some() {
                    continue;
                }
            }
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound ||
                    error.kind() == std::io::ErrorKind::NotADirectory =>
            {
                continue;
            }
            Err(error) => {
                return Err(Error::new(
                    format!("无法检查产物目录：{}（{}）", parent.to_string_lossy(), error),
                    0,
                ));
            }
        }
        fs::remove_dir(parent).map_err(|error| {
            Error::new(
                format!(
                    "无法清理空产物目录：{}（{}）",
                    parent.to_string_lossy(),
                    error
                ),
                0,
            )
        })?;
    }
    Ok(())
}

/// 判断产物清单里的一项是不是「工程构建文件」。
///
/// `--no-build-files` 时这些文件不该由生成器写出，也不该被当作过期产物删掉——
/// 用户可能已经手写了同名文件（例如 lepus 自己维护的 `Makefile`）。
/// 只看路径的 basename，覆盖各语言后端的构建工程文件。
pub fn is_build_file_name(relative: &str) -> bool {
    let name = relative.rsplit(['/', '\\']).next().unwrap_or(relative);
    if matches!(
        name,
        "Makefile"
            | "makefile"
            | "GNUmakefile"
            | "CMakeLists.txt"
            | "Cargo.toml"
            | "Cargo.lock"
            | "go.mod"
            | "go.sum"
            | "pom.xml"
            | "build.gradle"
            | "build.gradle.kts"
            | "settings.gradle"
            | "settings.gradle.kts"
            | "package.json"
            | "package-lock.json"
            | "tsconfig.json"
    ) {
        return true;
    }
    match name.rsplit_once('.') {
        Some((_, extension)) => matches!(
            extension,
            "csproj" | "sln" | "vcxproj" | "fsproj" | "props" | "targets"
        ),
        None => false,
    }
}

/// 组装已通过兼容性校验的工程。
fn generate_parser_project_impl(
    request: &mut ProjectRequest,
    out: &mut BTreeMap<String, String>,
) -> Result<(), Error> {
    let mut mode = request.mode.clone();
    if mode.is_empty() {
        mode = "ielr".to_string();
    }
    mode = mode.to_lowercase();
    if !matches!(mode.as_str(), "ll1" | "llk" | "ll0") &&
        !is_lr_mode(&mode) &&
        !is_lex_mode(&mode) &&
        !is_dd_mode(&mode)
    {
        return Err(Error::new(
            format!(
                "未知的生成模式：{}（只支持 lex、ll1、lr0、slr、lalr、lr1、ielr、glr、\
                 earley、cyk、dd、lrk、lalrk、slrk 或 llk）",
                mode
            ),
            0,
        ));
    }
    // GLR 家族只在带相应运行时的后端生成；C99 暂不支持。
    let narrow_chart = (mode == "earley" || mode == "cyk") &&
        (request.lang == "java" || request.lang == "js");
    if is_glr_mode(&mode) &&
        !narrow_chart &&
        !matches!(
            request.lang.as_str(),
            "lepus" | "gram" | "cpp17" | "python" | "rust" | "csharp" | "go"
        )
    {
        return Err(Error::new(
            format!(
                "{} 只支持 --lang cpp17 / python / rust / csharp / go / lepus，\
                 当前目标语言是 {}",
                mode_label_text(&mode),
                request.lang
            ),
            0,
        ));
    }
    if is_glr_mode(&mode) && request.lang != "gram" && request.uses_error {
        return Err(Error::new(
            format!(
                "{} 不支持 error 产生式：多路径结果重建没有确定的恢复点",
                mode_label_text(&mode)
            ),
            0,
        ));
    }
    let has_destructors = request
        .destructors
        .map(|map| !map.is_empty())
        .unwrap_or(false);
    if is_glr_mode(&mode) && request.lang != "gram" && has_destructors {
        return Err(Error::new(
            format!(
                "{} 不支持 %destructor：多路径结果重建没有确定的丢弃次数",
                mode_label_text(&mode)
            ),
            0,
        ));
    }
    let has_sync = request
        .sync_tokens
        .map(|tokens| !tokens.is_empty())
        .unwrap_or(false);
    if request.lang != "gram" && (mode == "earley" || mode == "cyk") && has_sync {
        return Err(Error::new(
            format!(
                "{} 不支持 %sync：图表判定严格检查整段输入，不跳过错误 Token",
                mode_label_text(&mode)
            ),
            0,
        ));
    }
    // k 没有策略上限，但 k 元组列编码（Σ Token号 × Token个数^i）放不下就
    // 会算错，所以在生成期拦一下并给出这个文法的上限
    if matches!(mode.as_str(), "lrk" | "lalrk" | "slrk" | "llk" | "ll0") {
        let max_k = crate::analysis::lookahead_encoding_max_k(request.tokens.len());
        if request.lookahead_k > max_k {
            return Err(Error::new(
                format!(
                    "k = {} 太大——k 元组列编码放不进 64 位（这个文法最多 k = {}）",
                    request.lookahead_k, max_k
                ),
                0,
            ));
        }
    }
    let empty_copies: [CopySpec; 0] = [];
    let copies = load_copy_entries(request.copies.unwrap_or(&empty_copies))?;
    // 文法导出档（--lang gram）：产物目录里只有文法原文件 + 分析报告，没有
    // 解析器 / 词法器 / 构建脚本——所以它在模式分岔之前就单独走一条路（lex
    // 模式也一样，这一档连词法器都不出）。
    if request.lang == "gram" {
        *out = generate_gram_project(request, &mode, &copies)?.into_iter().collect();
        return Ok(());
    }
    // 词法模式：产物里只有词法器与「看成什么 Token」的 CLI，没有解析器。
    if is_lex_mode(&mode) {
        if request.lang == "lepus" {
            let mut terminals = request.tokens.to_vec();
            if !terminals.iter().any(|name| name == "END") {
                terminals.push("END".to_string());
            }
            let lexical = AnalysisResult {
                mode: "lex".to_string(),
                terminals,
                ..AnalysisResult::default()
            };
            *out = crate::code_gen_lepus::generate_lepus_project(request, &lexical)?
                .into_iter()
                .collect();
            return Ok(());
        }
        let mut entries: Vec<(String, String)> = Vec::new();
        if request.lang == "python" {
            entries = generate_lex_python_project(request, &copies)?;
        } else if request.lang == "csharp" {
            generate_lex_csharp_project(request, &copies, &mut entries)?;
        } else if request.lang == "rust" {
            generate_lex_rust_project(request, &copies, &mut entries)?;
        } else if request.lang == "go" {
            generate_lex_go_project(request, &copies, &mut entries)?;
        } else if request.lang != "c" {
            entries = generate_lex_cpp17_project(request, &copies)?;
        } else {
            entries = generate_lex_project(request, &copies)?;
        }
        *out = entries.into_iter().collect();
        return Ok(());
    }
    let mut entries: Vec<(String, String)> = Vec::new();
    generate_custom_project(request, &mode, &copies, &mut entries)?;
    *out = entries.into_iter().collect();
    Ok(())
}

/// 校验正则兼容性并组装带逐规则报告的内存工程。
///
/// 产物映射按文件名排序（与 C++ 的 `std::map` 一致）。
pub fn generate_parser_project(
    request: &mut ProjectRequest,
    out: &mut BTreeMap<String, String>,
) -> Result<(), Error> {
    let empty_lex = LexSpec::default();
    let report = crate::regex_compatibility::analyze(
        request.lex_spec.unwrap_or(&empty_lex),
        &request.lang,
        &request.cpp_lexer,
    );
    crate::regex_compatibility::validate(&report, request.strict_regex)?;
    generate_parser_project_impl(request, out)?;
    // 下划线风格是「整份产物统一改写」，RESULT.md 里提到的产物名也要跟着改
    if request.snake_case &&
        (request.lang == "c" || request.lang == "cpp17" || request.lang.is_empty())
    {
        let cpp = request.lang != "c";
        let prefix = if !cpp && !is_lex_mode(&request.mode) && !request.c_prefix.is_empty() {
            request.c_prefix.as_str()
        } else {
            "Parser"
        };
        let text = out.get("RESULT.md").cloned().unwrap_or_default();
        out.insert(
            "RESULT.md".to_string(),
            apply_naming_style(&text, request, cpp, prefix),
        );
    }
    out.entry("RESULT.md".to_string())
        .or_default()
        .push_str(&crate::regex_compatibility::markdown(&report));
    Ok(())
}

/// 把产物写进 `out_dir`（UTF-8，自动建目录）。
///
/// `written` 按写出顺序追加文件的绝对路径；`preserve_build_files` 为真时不把
/// 构建工程文件（Makefile / CMakeLists.txt / Cargo.toml / *.csproj / pom.xml /
/// package.json / go.mod 等）当作过期产物删除——`--no-build-files` 时用户自己
/// 写的那份必须留着。
pub fn write_parser_project(
    out_dir: &str,
    project: &BTreeMap<String, String>,
    written: &mut Vec<String>,
    preserve_build_files: bool,
) -> Result<(), Error> {
    let root = project_root(out_dir)?;
    if !root.is_dir() {
        fs::create_dir_all(&root).map_err(|error| {
            Error::new(
                format!("无法创建输出目录：{}（{}）", root.to_string_lossy(), error),
                0,
            )
        })?;
    }
    let mut current_files: BTreeSet<String> = BTreeSet::new();
    for name in project.keys() {
        let relative = managed_relative_path(name)?;
        reject_symlink_parents(&root, &relative)?;
        current_files.insert(generic_path_text(&relative));
    }
    let (old_files, has_manifest) = read_project_manifest(&root)?;
    for (name, content) in project {
        let path = root.join(name);
        if same_contents(&path, content.as_bytes()) {
            written.push(path.to_string_lossy().into_owned());
            continue;
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|error| {
                Error::new(
                    format!("无法创建产物目录：{}（{}）", parent.to_string_lossy(), error),
                    0,
                )
            })?;
        }
        fs::write(&path, content.as_bytes()).map_err(|_| {
            Error::new(format!("无法写入文件：{}", path.to_string_lossy()), 0)
        })?;
        written.push(path.to_string_lossy().into_owned());
    }
    let mut stale_files = old_files;
    if preserve_build_files {
        // `--no-build-files`：构建工程文件不归生成器管，别删用户的 Makefile 等。
        stale_files.retain(|name| !is_build_file_name(name));
    }
    if has_manifest {
        let mut stale_removed = 0usize;
        remove_managed_files(&root, &stale_files, &current_files, &mut stale_removed)?;
    }
    write_project_manifest(&root, &current_files)
}

/// 删除 `out_dir` 中上一次由 HareParse 登记的生成文件。
///
/// 未登记的用户文件始终保留；清理后顺便删除因此变空的生成子目录。
/// 返回实际删除的生成文件数量（不含清单自身）；没有清单也算成功。
pub fn clear_parser_project(out_dir: &str) -> Result<usize, Error> {
    let root = project_root(out_dir)?;
    let (files, has_manifest) = read_project_manifest(&root)?;
    if !has_manifest {
        return Ok(0);
    }
    let mut removed = 0usize;
    remove_managed_files(&root, &files, &BTreeSet::new(), &mut removed)?;
    let manifest = root.join(K_PROJECT_MANIFEST_NAME);
    fs::remove_file(&manifest).map_err(|error| {
        Error::new(
            format!("无法删除产物清单：{}（{}）", manifest.to_string_lossy(), error),
            0,
        )
    })?;
    Ok(removed)
}

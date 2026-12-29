//! `%token NAME include "csv"` 展开。
//!
//! 本模块在 [`crate::preprocessor`] 之后、[`crate::grammar_parser`] 之前被
//! 调用，流程与 C++ 版 `token_dict.cpp` 一致：
//!
//! 1. 按行扫预处理后的文本（%if 假分支已被 Preprocessor 丢掉），识别：
//!    a) 已声明的 Token 名（`%token X` / `%define X` / `%token regex X`），
//!       用于「别名 == 已声明 Token 名」的冲突检查；
//!    b) `%token ... include "csv"` 指令（位置 / Token 名 / union 标签 /
//!       CSV 路径）；
//!    c) 手写的字面量声明（`%token X "lit"` / `%define X "lit"`），用于
//!       与 include 合并——现有文法里同一个 Token 的多个字面量必须写在
//!       一条指令里（`"x|y"`），多条会报「Token X 重复定义」，所以展开
//!       时要把「手写字面量 + CSV 字面量」合并成一条声明。
//! 2. 按规范化路径缓存读 CSV（同一 `.gram` 内多处引用同一份只读一次）：
//!    每行取前两列，第 1 列 = Token 名、第 2 列 = 字面量（双引号字符串），
//!    第 3 列及以后忽略；空行与 `#` 注释行跳过；表头行（第 1 列对不上任何
//!    被导入的 Token 名）自然被忽略。RFC 4180 最小子集：双引号包裹、字段
//!    内逗号、`""` 表示一个 `"`；不支持跨行字段。
//! 3. 全量唯一性扫描（一次收齐再判，避免「先展开后到」的顺序问题）：
//!    - 同一 Token 下重复字面量：静默去重，保留首次出现顺序；
//!    - 不同 Token 用同一字面量：报错，错误指向 CSV 行与首次分配处；
//!    - 字面量与已声明 Token 名相同：报错；
//!    - CSV 第 1 列不在「被导入 Token 名集合」：整行忽略（不报错）。
//! 4. 展开：对每个被 include 的 Token X，把它的全部字面量来源（手写行 +
//!    include 行）按出现顺序合并成一条 `%token [<tag>] X "lit1|lit2|..."`
//!    （alias 如果第一条来源行带了就保留），写在**第一条来源行**的位置；
//!    其余来源行删除。字面量按现有 `%define` 规则转义（`|` → `\|`、
//!    `\` → `\\`、`"` → `\"`），交给 GramParser 后与手写
//!    `%token X "lit1|lit2"` 完全等价。
//!
//! 没有任何 include 时文本原样返回（与输入逐字节相同），保证不用此特性的
//! 文法产物不变。
//!
//! 与 C++ 版的一致性说明：CSV 文件按 UTF-8 读取（无效字节按替换字符处理）；
//! C++ 版按原始字节处理，实际使用中 CSV 都是 UTF-8 文本，行为一致。

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::grammar_loader::split_define_literal;

// ---------------------------------------------------------------------
// 小工具
// ---------------------------------------------------------------------

/// 是否是 Token 名首字符（与 .gram 词法的 isIdStart 一致）。
fn is_name_start(ch: u8) -> bool {
    ch.is_ascii_alphabetic() || ch == b'_' || ch == b'%'
}

/// Token 名后续字符。
fn is_name_part(ch: u8) -> bool {
    ch.is_ascii_alphanumeric() || ch == b'_'
}

/// 去掉首尾空白。
fn strip_text(text: &str) -> &str {
    text.trim_matches(|ch| {
        ch == ' ' || ch == '\t' || ch == '\n' || ch == '\r' || ch == '\u{0b}' || ch == '\u{0c}'
    })
}

/// 按行切分，保留每行原本的行尾（`\n` 或 `\r\n`）。
///
/// 与 Preprocessor 的 splitLines 一致：保留行尾是「没有 include 时与原文本
/// 逐字节相同」的必要条件。
fn split_lines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let bytes = text.as_bytes();
    let mut index = 0usize;
    while index < text.len() {
        match bytes[index..].iter().position(|&b| b == b'\n') {
            Some(rel) => {
                let found = index + rel;
                lines.push(&text[index..found + 1]);
                index = found + 1;
            }
            None => {
                lines.push(&text[index..]);
                break;
            }
        }
    }
    lines
}

/// 去掉一行的行尾换行（`\n` / `\r\n`）。
fn trim_line_end(line: &str) -> &str {
    line.trim_end_matches(|ch| ch == '\n' || ch == '\r')
}

/// 把 `source` 里从 `*index` 开始的一个字符（1~4 字节 UTF-8 序列）追加到
/// `target`，并把 `*index` 推进到下一个字符边界。
///
/// C++ 版按字节逐个拷贝；Rust 的 String 要求合法 UTF-8，这里按字符整体
/// 拷贝，结果一致（CSV 内容按 UTF-8 读取）。
fn push_char_at(target: &mut String, source: &str, index: &mut usize) {
    let bytes = source.as_bytes();
    let lead = bytes[*index];
    let len = if lead >= 0xF0 {
        4
    } else if lead >= 0xE0 {
        3
    } else if lead >= 0xC0 {
        2
    } else {
        1
    };
    let end = (*index + len).min(source.len());
    target.push_str(&source[*index..end]);
    *index = end;
}

/// 把一个已解码的字面量按 `%define` 规则编码（`|` → `\|`、`\` → `\\`、
/// `"` → `\"`），不带外层引号。
fn encode_literal_body(value: &str) -> String {
    let mut result = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => result.push_str("\\\\"),
            '"' => result.push_str("\\\""),
            '|' => result.push_str("\\|"),
            other => result.push(other),
        }
    }
    result
}

/// 解码手写字面量声明 `"x\|y"` 为候选列表。
///
/// 与 GrammarLoader::split_define_literal 同一套规则（`|` 分隔候选、`\|` 是
/// 普通竖线、`\n` / `\r` / `\t` / `\v` / `\f` / `\b` / `\0` / `\\` / `\"`
/// 按 C 转义、其它 `\x` → `x`）。解码失败（孤立 `\` / 空分支 / 形态不是
/// 带引号字符串）时返回 `None`——此时该行保留原样交给 GramParser 报它
/// 自己的错，本模块不掺和。
fn decode_literal_candidates(quoted_text: &str) -> Option<Vec<String>> {
    let bytes = quoted_text.as_bytes();
    if bytes.len() < 2 || bytes[0] != b'"' || bytes[bytes.len() - 1] != b'"' {
        return None;
    }
    split_define_literal(quoted_text, "字面量").ok()
}

// ---------------------------------------------------------------------
// 行内词法
// ---------------------------------------------------------------------

/// 一行内的 token：只识别 %token / %define 指令需要看到的形态。
///
/// kind 取值：`id` / `str`（带引号字面量）/ `lt`（<）/ `gt`（>）/ `comma`；
/// 空串 = 不可识别字符，由外层决定怎么处理。
struct LineToken<'a> {
    /// id / str / lt / gt / comma；空 = 不可识别
    kind: &'static str,
    /// 原文
    text: &'a str,
    /// 在行内的起始偏移
    start: usize,
}

/// 把一行切成 LineToken 序列。
fn tokenize_line(line: &str) -> Vec<LineToken<'_>> {
    let bytes = line.as_bytes();
    let mut out: Vec<LineToken<'_>> = Vec::new();
    let mut index = 0usize;
    while index < bytes.len() {
        let ch = bytes[index];
        if ch == b' ' || ch == b'\t' || ch == b'\r' {
            index += 1;
            continue;
        }
        if ch == b'\n' {
            break;
        }
        if ch == b'/' && index + 1 < bytes.len() && bytes[index + 1] == b'/' {
            break; // 行注释
        }
        if ch == b'/' && index + 1 < bytes.len() && bytes[index + 1] == b'*' {
            index = match line[index + 2..].find("*/") {
                Some(rel) => index + 2 + rel + 2,
                None => line.len(),
            };
            continue;
        }
        if ch == b',' {
            out.push(LineToken { kind: "comma", text: ",", start: index });
            index += 1;
            continue;
        }
        if ch == b'<' {
            out.push(LineToken { kind: "lt", text: "<", start: index });
            index += 1;
            continue;
        }
        if ch == b'>' {
            out.push(LineToken { kind: "gt", text: ">", start: index });
            index += 1;
            continue;
        }
        if ch == b'"' || ch == b'\'' {
            let quote = ch;
            let mut end = index + 1;
            while end < bytes.len() {
                if bytes[end] == b'\\' {
                    if end + 1 >= bytes.len() {
                        break;
                    }
                    end += 2;
                    continue;
                }
                if bytes[end] == quote {
                    end += 1;
                    break;
                }
                end += 1;
            }
            out.push(LineToken { kind: "str", text: &line[index..end], start: index });
            index = end;
            continue;
        }
        if is_name_start(ch) {
            let mut end = index + 1;
            while end < bytes.len() && is_name_part(bytes[end]) {
                end += 1;
            }
            out.push(LineToken { kind: "id", text: &line[index..end], start: index });
            index = end;
            continue;
        }
        // 不可识别字符
        out.push(LineToken { kind: "", text: &line[index..index + 1], start: index });
        index += 1;
    }
    out
}

// ---------------------------------------------------------------------
// 扫描数据结构
// ---------------------------------------------------------------------

/// 一个 Token 的一条「字面量来源」：手写声明或 include 指令。
///
/// 合并时同一 Token 的全部来源按 line_start 排序；第一条来源行的区间被
/// 替换为合并后的声明，其余来源行的区间被删除。
#[derive(Default)]
struct SourceDecl {
    /// 替换区间起始（指向 `%token` / `%define` 的 `%`）
    line_start: usize,
    /// 替换区间结束（行尾，不含换行）
    line_end: usize,
    /// 在预处理后文本里的 1-based 行号
    source_line: usize,
    /// Token 名
    token_name: String,
    /// `<成员>` 的成员名；空 = 没写
    union_tag: String,
    /// `alias "..."` 原文（带引号、不带 alias 关键字）；空 = 没写
    alias_raw: String,
    /// true = include 指令；false = 手写字面量声明
    is_include: bool,
    /// 手写：解码后的候选
    handwritten_candidates: Vec<String>,
    /// include：指令里写的路径（去引号）
    csv_path: String,
    /// include：解析后的绝对路径
    resolved_csv_path: PathBuf,
    /// 手写：字面量是否解码成功
    decoded: bool,
}

/// CSV 解析后的单行（前两列）。
struct CsvRow {
    /// 第 1 列
    token_name: String,
    /// 第 2 列（引号内的内容，`""` 已还原）
    literal: String,
    /// CSV 文件里的 1-based 行号
    source_line: usize,
    /// 第 2 列起始的 1-based 列号
    literal_column: usize,
}

/// CSV 文件解析结果。
struct CsvData {
    /// 报错用的路径（include 里写的那个）
    display_path: String,
    rows: Vec<CsvRow>,
}

/// 扫描结果。
#[derive(Default)]
struct ScanResult {
    /// include 指令 + 手写字面量声明
    sources: Vec<SourceDecl>,
    /// 已声明的 Token 名（含 include 的）
    declared: Vec<String>,
    saw_include: bool,
}

// ---------------------------------------------------------------------
// CSV 读取
// ---------------------------------------------------------------------

/// 读 CSV 文件并按行解析前两列。
///
/// 行解析规则（「表头忽略、不校验、只读前两列」）：
/// - 空行 / 只有空白 / 行首 `#`：跳过；
/// - 第 1 列（Token 名）：允许带双引号或不带；读到分隔 `,` 为止；前后空白
///   不裁剪。**第 1 列不在 `imported_names` 里时整行直接跳过，第 2 列连解析
///   都不做**——这就是「表头不校验」：`token,word` 这类表头行因为第一列
///   对不上，自然被忽略，不会因为第二列不是合法字面量而报错；
/// - `,` 之后是第 2 列（只对第 1 列匹配上的行解析）：必须是双引号字符串
///   字面量（`""` 表示一个 `"`、字段内可含逗号）；不以 `"` 开头或引号
///   不闭合 / 为空 → 报错；
/// - 第 3 列及以后：一律忽略。
///
/// 返回 `Ok(None)` 表示文件打不开（由调用方按「.gram 内错误」的格式报）；
/// `Err` 表示 CSV 内容有错（信息里已带 文件:行:列，`Error.line == 0`）。
#[allow(unused_assignments)]
fn read_csv(
    path: &Path,
    display_path: &str,
    imported_names: &BTreeSet<String>,
) -> std::result::Result<Option<CsvData>, Error> {
    let content = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(_) => return Ok(None),
    };
    let content = String::from_utf8_lossy(&content);
    let mut data = CsvData {
        display_path: display_path.to_string(),
        rows: Vec::new(),
    };
    let lines = split_lines(&content);
    for (line_index, raw_line) in lines.iter().enumerate() {
        let line = trim_line_end(raw_line);
        let bytes = line.as_bytes();
        let mut cursor = 0usize;
        while cursor < bytes.len() && (bytes[cursor] == b' ' || bytes[cursor] == b'\t') {
            cursor += 1;
        }
        if cursor >= bytes.len() {
            continue; // 空行
        }
        if bytes[cursor] == b'#' {
            continue; // 注释行
        }
        // ---- 第 1 列：Token 名 ----
        let token_column = cursor + 1;
        let mut token_field = String::new();
        if bytes[cursor] == b'"' {
            cursor += 1;
            let mut closed = false;
            while cursor < bytes.len() {
                if bytes[cursor] == b'"' {
                    if cursor + 1 < bytes.len() && bytes[cursor + 1] == b'"' {
                        token_field.push('"');
                        cursor += 2;
                        continue;
                    }
                    cursor += 1;
                    closed = true;
                    break;
                }
                push_char_at(&mut token_field, line, &mut cursor);
            }
            if !closed {
                return Err(Error::new(
                    format!(
                        "{}:{}:{}: 第 1 列（Token 名）的双引号没有闭合",
                        display_path,
                        line_index + 1,
                        token_column
                    ),
                    0,
                ));
            }
        } else {
            while cursor < bytes.len() && bytes[cursor] != b',' {
                push_char_at(&mut token_field, line, &mut cursor);
            }
        }
        // 「表头不校验」：第 1 列非空但对不上任何被导入 Token 名 → 整行跳过，
        // 第 2 列不解析（因此 `token,word` 表头不会因为第二列不是合法字面量
        // 而报错）。**第 1 列为空是格式错误**（与是否匹配无关），照报。
        if token_field.is_empty() {
            return Err(Error::new(
                format!(
                    "{}:{}:{}: 第 1 列（Token 名）不能为空",
                    display_path,
                    line_index + 1,
                    token_column
                ),
                0,
            ));
        }
        if !imported_names.contains(&token_field) {
            continue;
        }
        // 跳过第 1 列后的空白，找分隔逗号
        while cursor < bytes.len() && (bytes[cursor] == b' ' || bytes[cursor] == b'\t') {
            cursor += 1;
        }
        if cursor >= bytes.len() {
            // 第 1 列匹配上了却没有第 2 列：报「第 2 列不能为空」
            return Err(Error::new(
                format!(
                    "{}:{}:{}: 第 2 列（字面量）不能为空",
                    display_path,
                    line_index + 1,
                    token_column + 1
                ),
                0,
            ));
        }
        if bytes[cursor] != b',' {
            return Err(Error::new(
                format!(
                    "{}:{}:{}: 第 2 列（字面量）前缺少分隔逗号",
                    display_path,
                    line_index + 1,
                    cursor + 1
                ),
                0,
            ));
        }
        cursor += 1; // 消耗 `,`
        // ---- 第 2 列：字面量 ----
        while cursor < bytes.len() && (bytes[cursor] == b' ' || bytes[cursor] == b'\t') {
            cursor += 1;
        }
        let literal_column = cursor + 1;
        if cursor >= bytes.len() {
            return Err(Error::new(
                format!(
                    "{}:{}:{}: 第 2 列（字面量）不能为空",
                    display_path,
                    line_index + 1,
                    literal_column
                ),
                0,
            ));
        }
        if bytes[cursor] != b'"' {
            return Err(Error::new(
                format!(
                    "{}:{}:{}: 第 2 列（字面量）必须是带双引号的字符串字面量（与 %token NAME \"...\" 的写法一致）",
                    display_path,
                    line_index + 1,
                    literal_column
                ),
                0,
            ));
        }
        let mut literal_raw = String::new();
        cursor += 1;
        let mut closed = false;
        while cursor < bytes.len() {
            if bytes[cursor] == b'"' {
                if cursor + 1 < bytes.len() && bytes[cursor + 1] == b'"' {
                    literal_raw.push('"');
                    cursor += 2;
                    continue;
                }
                closed = true;
                cursor += 1;
                break;
            }
            push_char_at(&mut literal_raw, line, &mut cursor);
        }
        if !closed {
            return Err(Error::new(
                format!(
                    "{}:{}:{}: 第 2 列（字面量）的双引号没有闭合",
                    display_path,
                    line_index + 1,
                    literal_column
                ),
                0,
            ));
        }
        if token_field.is_empty() {
            return Err(Error::new(
                format!(
                    "{}:{}:{}: 第 1 列（Token 名）不能为空",
                    display_path,
                    line_index + 1,
                    token_column
                ),
                0,
            ));
        }
        if literal_raw.is_empty() {
            return Err(Error::new(
                format!(
                    "{}:{}:{}: 第 2 列（字面量）不能为空",
                    display_path,
                    line_index + 1,
                    literal_column
                ),
                0,
            ));
        }
        // 第 3 列及以后忽略
        data.rows.push(CsvRow {
            token_name: token_field,
            literal: literal_raw,
            source_line: line_index + 1,
            literal_column,
        });
    }
    Ok(Some(data))
}

// ---------------------------------------------------------------------
// %token / %define 行解析
// ---------------------------------------------------------------------

/// 解析一行 `%token ...` 指令，收集其中的 include 指令与字面量声明。
///
/// 需要消化的形态（与 GramParser 的 %token 解析一致）：
///
/// ```text
/// %token X                          纯声明（记进 declared，不进 sources）
/// %token X "lit"                    手写字面量声明 → SourceDecl
/// %token X include "csv"            include 指令 → SourceDecl
/// %token regex X "pattern"          正则声明（记进 declared）
/// %token <member> ...               带成员标签（作用于本行后续符号）
/// ... alias "显示名"                 显示别名（保留在合并后的声明里）
/// ```
///
/// 同一行可以有多个符号（`%token A B C`）；每个 `X include "csv"` 都是一条
/// 独立的 SourceDecl。
///
/// 返回 `false` 表示行内形态不合法（外层报错）。
fn parse_token_line(
    line: &str,
    line_base: usize,
    source_line: usize,
    out: &mut ScanResult,
) -> bool {
    let tokens = tokenize_line(line);
    if tokens.is_empty() || tokens[0].kind != "id" || tokens[0].text != "%token" {
        return true;
    }
    let directive_start = line_base + tokens[0].start;
    let mut tag = "";
    let mut pos = 1usize;
    while pos < tokens.len() {
        if tokens[pos].kind == "lt" {
            if pos + 2 >= tokens.len()
                || tokens[pos + 1].kind != "id"
                || tokens[pos + 2].kind != "gt"
            {
                return false;
            }
            tag = tokens[pos + 1].text;
            pos += 3;
            continue;
        }
        if tokens[pos].kind == "id" && tokens[pos].text == "alias" {
            // alias 属于前面最近声明的符号；这里只做「跳过」处理，
            // 合并时 alias 保留在第一条来源行。
            if pos + 1 >= tokens.len() || tokens[pos + 1].kind != "str" {
                return false;
            }
            pos += 2;
            continue;
        }
        if tokens[pos].kind == "id" && tokens[pos].text == "regex" {
            if pos + 2 >= tokens.len()
                || tokens[pos + 1].kind != "id"
                || tokens[pos + 2].kind != "str"
            {
                return false;
            }
            out.declared.push(tokens[pos + 1].text.to_string());
            pos += 3;
            continue;
        }
        if tokens[pos].kind == "comma" {
            pos += 1;
            continue;
        }
        if tokens[pos].kind != "id" {
            return false;
        }
        let name = tokens[pos].text;
        // `X include "csv"`：include 指令
        if pos + 2 < tokens.len()
            && tokens[pos + 1].kind == "id"
            && tokens[pos + 1].text == "include"
            && tokens[pos + 2].kind == "str"
        {
            let mut decl = SourceDecl {
                token_name: name.to_string(),
                union_tag: tag.to_string(),
                is_include: true,
                csv_path: tokens[pos + 2].text.to_string(),
                ..SourceDecl::default()
            };
            if decl.csv_path.len() >= 2 {
                let first = decl.csv_path.as_bytes()[0];
                let last = decl.csv_path.as_bytes()[decl.csv_path.len() - 1];
                if (first == b'"' || first == b'\'') && last == first {
                    decl.csv_path = decl.csv_path[1..decl.csv_path.len() - 1].to_string();
                }
            }
            // alias（可选）：`X include "csv" alias "Name"`
            if pos + 4 < tokens.len()
                && tokens[pos + 3].kind == "id"
                && tokens[pos + 3].text == "alias"
                && tokens[pos + 4].kind == "str"
            {
                decl.alias_raw = tokens[pos + 4].text.to_string();
                pos += 5;
            } else {
                pos += 3;
            }
            decl.line_start = directive_start;
            decl.line_end = line_base + line.len();
            decl.source_line = source_line;
            out.sources.push(decl);
            out.saw_include = true;
            out.declared.push(name.to_string());
            continue;
        }
        // `X "lit"`：手写字面量声明
        if pos + 1 < tokens.len() && tokens[pos + 1].kind == "str" {
            let (candidates, decoded) = match decode_literal_candidates(tokens[pos + 1].text) {
                Some(candidates) => (candidates, true),
                None => (Vec::new(), false),
            };
            let mut decl = SourceDecl {
                token_name: name.to_string(),
                union_tag: tag.to_string(),
                is_include: false,
                handwritten_candidates: candidates,
                decoded,
                ..SourceDecl::default()
            };
            if pos + 3 < tokens.len()
                && tokens[pos + 2].kind == "id"
                && tokens[pos + 2].text == "alias"
                && tokens[pos + 3].kind == "str"
            {
                decl.alias_raw = tokens[pos + 3].text.to_string();
                pos += 4;
            } else {
                pos += 2;
            }
            decl.line_start = directive_start;
            decl.line_end = line_base + line.len();
            decl.source_line = source_line;
            out.sources.push(decl);
            out.declared.push(name.to_string());
            continue;
        }
        // `X`：纯声明
        out.declared.push(name.to_string());
        pos += 1;
    }
    true
}

/// 解析一行 `%define X "lit"` 指令（手写字面量声明）。
fn parse_define_line(line: &str, line_base: usize, source_line: usize, out: &mut ScanResult) {
    let tokens = tokenize_line(line);
    if tokens.is_empty() || tokens[0].kind != "id" || tokens[0].text != "%define" {
        return;
    }
    let directive_start = line_base + tokens[0].start;
    let mut pos = 1usize;
    if pos >= tokens.len() || tokens[pos].kind != "id" {
        return;
    }
    let name = tokens[pos].text;
    pos += 1;
    if pos >= tokens.len() || tokens[pos].kind != "str" {
        return;
    }
    let (candidates, decoded) = match decode_literal_candidates(tokens[pos].text) {
        Some(candidates) => (candidates, true),
        None => (Vec::new(), false),
    };
    pos += 1;
    let mut alias_raw = String::new();
    if pos + 1 < tokens.len()
        && tokens[pos].kind == "id"
        && tokens[pos].text == "alias"
        && tokens[pos + 1].kind == "str"
    {
        alias_raw = tokens[pos + 1].text.to_string();
    }
    out.sources.push(SourceDecl {
        line_start: directive_start,
        line_end: line_base + line.len(),
        source_line,
        token_name: name.to_string(),
        union_tag: String::new(),
        alias_raw,
        is_include: false,
        handwritten_candidates: candidates,
        csv_path: String::new(),
        resolved_csv_path: PathBuf::new(),
        decoded,
    });
    out.declared.push(name.to_string());
}

/// 解析一行 `%regex X "pattern"`（只记 declared）。
fn parse_regex_line(line: &str, out: &mut ScanResult) {
    let tokens = tokenize_line(line);
    if tokens.is_empty() || tokens[0].kind != "id" || tokens[0].text != "%regex" {
        return;
    }
    if tokens.len() >= 3 && tokens[1].kind == "id" && tokens[2].kind == "str" {
        out.declared.push(tokens[1].text.to_string());
    }
}

/// 判断一行去掉空白后是否是某个段标记（`%epilogue` / `%main` 等）。
fn is_line_marker(line: &str, marker: &str) -> bool {
    let stripped = strip_text(line);
    if !stripped.starts_with(marker) {
        return false;
    }
    stripped[marker.len()..]
        .bytes()
        .all(|ch| ch == b' ' || ch == b'\t' || ch == b'\r')
}

/// 扫预处理后的文本：收集 include 指令、手写字面量声明、已声明 Token 名。
///
/// 与 Preprocessor 一致地跳过「不透明区」：`%code ... %endcode` 段、
/// 块注释；行注释在 tokenize_line 里跳过。
/// `%epilogue` / `%main` 段的正文按「非指令行」对待（不扫）。
fn scan_preprocessed_text(text: &str) -> Result<ScanResult> {
    // 逐行扫描分四步：先维护不透明区状态（代码块、块注释、%epilogue / %main
    // 段正文），再识别 `%postlex` / `%posttokens` / `%code` 起点，最后把
    // 指令行交给对应的行解析器，同时累计字节偏移用于生成替换区间。
    let lines = split_lines(text);
    let mut result = ScanResult::default();
    let mut line_base = 0usize;
    let mut code_end: Option<&'static str> = None;
    let mut in_block_comment = false;
    let mut in_section = false; // %epilogue / %main 正文
    for (line_index, raw_line) in lines.iter().enumerate() {
        let line = trim_line_end(raw_line);
        let source_line = line_index + 1;
        let stripped = strip_text(line);
        if let Some(marker) = code_end {
            if is_line_marker(line, marker) {
                code_end = None;
            }
            line_base += raw_line.len();
            continue;
        }
        if in_block_comment {
            if stripped.contains("*/") {
                in_block_comment = false;
            }
            line_base += raw_line.len();
            continue;
        }
        if in_section {
            // %epilogue / %main 正文：到下一个「行首是 %」的行为止
            if !stripped.is_empty() && stripped.as_bytes()[0] == b'%' {
                in_section = false; // 掉出段，继续按指令行处理
            } else {
                line_base += raw_line.len();
                continue;
            }
        }
        // 块注释打开？
        if let Some(open_at) = stripped.find("/*") {
            if stripped[open_at + 2..].find("*/").is_none() {
                in_block_comment = true;
                line_base += raw_line.len();
                continue;
            }
        }
        if is_line_marker(line, "%postlex") || is_line_marker(line, "%posttokens") {
            code_end = Some(if is_line_marker(line, "%postlex") {
                "%endpostlex"
            } else {
                "%endposttokens"
            });
            line_base += raw_line.len();
            continue;
        }
        // %code ... %endcode
        if is_line_marker(line, "%code") {
            code_end = Some("%endcode");
            line_base += raw_line.len();
            continue;
        }
        // %epilogue / %main 段
        if is_line_marker(line, "%epilogue") || is_line_marker(line, "%main") {
            in_section = true;
            line_base += raw_line.len();
            continue;
        }
        // 指令行
        if !stripped.is_empty() && stripped.as_bytes()[0] == b'%' {
            let bytes = stripped.as_bytes();
            // 前缀是关键字本身，且关键字后是行尾、空格或制表符
            let starts_with = |keyword: &str| -> bool {
                stripped.starts_with(keyword)
                    && matches!(
                        bytes.get(keyword.len()),
                        None | Some(b' ') | Some(b'\t')
                    )
            };
            if starts_with("%token") {
                if !parse_token_line(line, line_base, source_line, &mut result) {
                    return Err(Error::new(
                        format!("无法解析 %token 指令：{}", stripped),
                        source_line,
                    ));
                }
            } else if starts_with("%define") {
                parse_define_line(line, line_base, source_line, &mut result);
            } else if starts_with("%regex") {
                parse_regex_line(line, &mut result);
            }
        }
        line_base += raw_line.len();
    }
    Ok(result)
}

// ---------------------------------------------------------------------
// 合并与唯一性
// ---------------------------------------------------------------------

/// 展开计划：替换区间 → 新文本（空串 = 删除该区间）。
struct Replacement {
    /// 区间起始（文本内字节偏移）
    start: usize,
    /// 区间结束（exclusive）
    end: usize,
    /// 替换文本；空 = 删除
    text: String,
}

/// C++ `std::filesystem::weakly_canonical` 的近似实现：能规范化多少就
/// 规范化多少（文件不存在时对已存在的父目录做规范化，再拼上文件名）。
fn weakly_canonical(path: &Path) -> PathBuf {
    /// 去掉 Windows 路径Canonicalize 产生的 `\?\` 前缀，贴近 C++ 版输出。
    fn strip_verbatim(path: PathBuf) -> PathBuf {
        // Windows 的 canonicalize 会给出 `\\?\` 前缀，剥掉以贴近 C++ 的输出
        let text = path.as_os_str().to_string_lossy().into_owned();
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            PathBuf::from(format!(r"\\{}", rest))
        } else if let Some(rest) = text.strip_prefix(r"\\?\") {
            PathBuf::from(rest)
        } else {
            path
        }
    }
    if let Ok(canon) = fs::canonicalize(path) {
        return strip_verbatim(canon);
    }
    if let Some(parent) = path.parent() {
        if let Ok(canon_parent) = fs::canonicalize(parent) {
            if let Some(file) = path.file_name() {
                return strip_verbatim(canon_parent.join(file));
            }
        }
    }
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        match std::env::current_dir() {
            Ok(cwd) => cwd.join(path),
            Err(_) => path.to_path_buf(),
        }
    }
}

/// 收集所有 include 的 CSV（按规范化路径缓存）。
///
/// 每个 SourceDecl 的 resolved_csv_path 在这里填好；读盘失败报
/// `<gramPath>:<行>:<列>: 找不到 CSV 文件 <相对路径>`。
fn collect_csvs(
    sources: &mut [SourceDecl],
    base_dir: &str,
    gram_path: &str,
    imported_names: &BTreeSet<String>,
    cache: &mut BTreeMap<PathBuf, CsvData>,
) -> Result<()> {
    for decl in sources.iter_mut() {
        if !decl.is_include {
            continue;
        }
        let raw = Path::new(&decl.csv_path);
        let resolved = if raw.is_relative() && !base_dir.is_empty() {
            Path::new(base_dir).join(raw)
        } else {
            raw.to_path_buf()
        };
        let resolved = weakly_canonical(&resolved);
        decl.resolved_csv_path = resolved.clone();
        if cache.contains_key(&resolved) {
            continue;
        }
        match read_csv(&resolved, &decl.csv_path, imported_names)? {
            Some(data) => {
                cache.insert(resolved, data);
            }
            None => {
                // 读盘失败（文件不存在 / 不可读）→ 报「.gram 内错误」的格式
                if !gram_path.is_empty() {
                    return Err(Error::new(
                        format!(
                            "{}:{}:1: 找不到 CSV 文件 {}",
                            gram_path, decl.source_line, decl.csv_path
                        ),
                        0,
                    ));
                }
                return Err(Error::new(
                    format!(
                        "第 {} 行的 %token include: 找不到 CSV 文件 {}",
                        decl.source_line, decl.csv_path
                    ),
                    decl.source_line,
                ));
            }
        }
    }
    Ok(())
}

/// 字面量归属记录（跨 Token 冲突报错用）。
struct OwnerInfo {
    token_name: String,
    /// 来源描述（CSV 路径:行:列 或 .gram 行号）
    where_text: String,
}

/// 合并每个被 include 的 Token 的全部字面量来源，生成替换计划。
///
/// 唯一性规则（需求 §别名唯一性）：
/// 1. 同一 Token 下重复字面量 → 静默去重，保留首次出现顺序；
/// 2. 不同 Token 用同一字面量 → 报错（错误指向 CSV 行与首次分配处）；
/// 3. 字面量与已声明的 Token 名相同 → 报错；
/// 4. 正则 Token 不参与字面量别名唯一性判定（本函数只看字面量来源）。
///
/// 合并输出：每个被 include 的 Token X 的第一条来源行区间替换为
/// `%token [<tag>] X "lit1|lit2|..."`（第一条来源行的 alias 保留），
/// 其余来源行区间删除。手写字面量声明不在被 include 的 Token 上时
/// 原样保留（保证「不使用 include 的文法行为完全不变」）。
///
/// # Errors
/// CSV 缓存缺项、字面量归属冲突或来源索引越界时返回 `Error`。
/// 按来源下标安全取出一条声明；下标由扫描阶段生成，越界视为内部不一致。
fn source_at(scan: &ScanResult, index: usize) -> Result<&SourceDecl> {
    scan.sources.get(index).ok_or_else(|| {
        Error::new(format!("%token include 来源下标 {} 越界", index), 0)
    })
}

fn resolve_and_plan(scan: &ScanResult, cache: &BTreeMap<PathBuf, CsvData>) -> Result<Vec<Replacement>> {
    let mut plan: Vec<Replacement> = Vec::new();
    // 被导入的 Token 名集合
    let imported_names: BTreeSet<&str> = scan
        .sources
        .iter()
        .filter(|decl| decl.is_include)
        .map(|decl| decl.token_name.as_str())
        .collect();
    if imported_names.is_empty() {
        return Ok(plan);
    }
    // 已声明 Token 名 → 首次声明行（冲突报错用）
    let mut declared_names: HashMap<&str, usize> = HashMap::new();
    for name in &scan.declared {
        declared_names.entry(name.as_str()).or_insert(0); // 行号信息在下面补
    }
    for decl in &scan.sources {
        if let Some(slot) = declared_names.get_mut(decl.token_name.as_str()) {
            if *slot == 0 {
                *slot = decl.source_line;
            }
        }
    }
    // 字面量归属：literal -> (token 名, 来源描述)。
    // 手写来源没有 CSV 位置，报错时用 .gram 行号。
    let mut owner_by_literal: HashMap<&str, OwnerInfo> = HashMap::new();
    // 按 Token 分组来源（保持扫描顺序）；Token 之间按名字典序（与 C++
    // std::map 的遍历序一致，冲突报错的先后随之一致）
    let mut by_token: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (index, decl) in scan.sources.iter().enumerate() {
        by_token.entry(decl.token_name.as_str()).or_default().push(index);
    }
    for (token_name, indices) in &by_token {
        let token_name: &str = token_name;
        let has_include = imported_names.contains(token_name);
        if !has_include {
            continue; // 没有 include 的 Token：不动它的手写声明
        }
        // ---- 合并字面量（按来源出现顺序）----
        let mut merged: Vec<&str> = Vec::new();
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        let mut first_decl: Option<usize> = None;
        for &decl_index in indices {
            let decl = source_at(scan, decl_index)?;
            if decl.is_include {
                let data = match cache.get(&decl.resolved_csv_path) {
                    Some(data) => data,
                    None => {
                        return Err(Error::new(
                            format!("CSV 路径 {} 没有读到（内部错误）", decl.csv_path),
                            decl.source_line,
                        ));
                    }
                };
                for row in &data.rows {
                    // 只取第 1 列等于本 Token 名的行
                    if row.token_name != token_name {
                        continue;
                    }
                    // 别名 == 已声明 Token 名（且不是自己）→ 报错
                    if declared_names.contains_key(row.literal.as_str())
                        && row.literal.as_str() != token_name
                    {
                        return Err(Error::new(
                            format!(
                                "{}:{}:{}: 别名 \"{}\" 与已声明的 token 名 {} 冲突",
                                data.display_path,
                                row.source_line,
                                row.literal_column,
                                row.literal,
                                row.literal
                            ),
                            decl.source_line,
                        ));
                    }
                    // 不同 Token 用同一字面量 → 报错
                    if let Some(owner) = owner_by_literal.get(row.literal.as_str()) {
                        if owner.token_name != token_name {
                            return Err(Error::new(
                                format!(
                                    "{}:{}:{}: 别名 \"{}\" 已被 token {} 使用，不能重复分配给 token {}（首次出现于 {}）",
                                    data.display_path,
                                    row.source_line,
                                    row.literal_column,
                                    row.literal,
                                    owner.token_name,
                                    token_name,
                                    owner.where_text
                                ),
                                decl.source_line,
                            ));
                        }
                    }
                    // 同一 Token 下重复 → 静默去重
                    if seen.contains(row.literal.as_str()) {
                        continue;
                    }
                    seen.insert(row.literal.as_str());
                    merged.push(row.literal.as_str());
                    if !owner_by_literal.contains_key(row.literal.as_str()) {
                        owner_by_literal.insert(
                            row.literal.as_str(),
                            OwnerInfo {
                                token_name: token_name.to_string(),
                                where_text: format!(
                                    "{}:{}:{}",
                                    data.display_path, row.source_line, row.literal_column
                                ),
                            },
                        );
                    }
                }
            } else {
                // 手写来源：解码失败就保留原样（GramParser 会报它自己的错）
                if !decl.decoded {
                    continue;
                }
                for literal in &decl.handwritten_candidates {
                    if let Some(owner) = owner_by_literal.get(literal.as_str()) {
                        if owner.token_name != token_name {
                            return Err(Error::new(
                                format!(
                                    "第 {} 行的手写字面量 \"{}\" 已被 token {} 使用（首次出现于 {}）",
                                    decl.source_line, literal, owner.token_name, owner.where_text
                                ),
                                decl.source_line,
                            ));
                        }
                    }
                    if seen.contains(literal.as_str()) {
                        continue;
                    }
                    seen.insert(literal.as_str());
                    merged.push(literal.as_str());
                    if !owner_by_literal.contains_key(literal.as_str()) {
                        owner_by_literal.insert(
                            literal.as_str(),
                            OwnerInfo {
                                token_name: token_name.to_string(),
                                where_text: format!(".gram 第 {} 行", decl.source_line),
                            },
                        );
                    }
                }
            }
            if first_decl.is_none() {
                first_decl = Some(decl_index);
            }
        }
        // ---- 生成替换计划 ----
        let first_decl = match first_decl {
            Some(index) => index,
            None => continue,
        };
        if merged.is_empty() {
            // CSV 里没有这个 Token 的行：所有相关 include 行删除
            for &decl_index in indices {
                let decl = source_at(scan, decl_index)?;
                if decl.is_include {
                    plan.push(Replacement {
                        start: decl.line_start,
                        end: decl.line_end,
                        text: String::new(),
                    });
                }
            }
            continue;
        }
        // 合并声明写在第一条来源行的位置
        let first = source_at(scan, first_decl)?;
        let mut replaced = String::from("%token ");
        if !first.union_tag.is_empty() {
            replaced.push_str(&format!("<{}> ", first.union_tag));
        }
        replaced.push_str(token_name);
        replaced.push_str(" \"");
        for (index, literal) in merged.iter().enumerate() {
            if index > 0 {
                replaced.push('|');
            }
            replaced.push_str(&encode_literal_body(literal));
        }
        replaced.push('"');
        if !first.alias_raw.is_empty() {
            replaced.push_str(&format!(" alias {}", first.alias_raw));
        }
        plan.push(Replacement {
            start: first.line_start,
            end: first.line_end,
            text: replaced,
        });
        // 其余来源行（含手写）删除
        for &decl_index in indices {
            if decl_index == first_decl {
                continue;
            }
            let decl = source_at(scan, decl_index)?;
            plan.push(Replacement {
                start: decl.line_start,
                end: decl.line_end,
                text: String::new(),
            });
        }
    }
    Ok(plan)
}

// ---------------------------------------------------------------------
// 公开接口
// ---------------------------------------------------------------------

/// `%token NAME include "csv"` 的展开结果。
#[derive(Debug)]
pub struct TokenDictExpandResult {
    /// 处理后的文本。
    ///
    /// 每条 `%token ... include "csv"` 与同 Token 的手写字面量声明合并成一条
    /// `%token [<tag>] NAME "lit1|lit2|..."`（写在第一条来源行的位置），其余
    /// 来源行删除。文本里没有 `include` 时与输入**逐字节相同**。
    pub text: String,

    /// 行号映射表（展开不增减行数，恒为空 = 恒等；与 Preprocessor 的约定
    /// 一致，处理后行 → 原文件行的映射由调用方叠加得到）。
    pub line_map: Vec<usize>,
}

/// `%token NAME include "csv"` 展开器。
pub struct TokenDict;

impl TokenDict {
    /// 展开预处理后的文本里的 `%token ... include "csv"` 指令。
    ///
    /// 与 `Preprocessor::run` 同级：行为是纯文本变换——只读 CSV、把每条
    /// `include` 与同 Token 的手写字面量声明合并进一条声明，不碰任何其它
    /// 指令。条件编译假的 `%if` 块已经被 Preprocessor 丢掉，这里看到的
    /// 文本里只有「生效」的指令。
    ///
    /// 错误格式（与需求一致）：
    /// - `.gram` 内部的错误（缺 CSV 文件）：`<gramPath>:<行>:<列>: 找不到
    ///   CSV 文件 <相对路径>`；`gram_path` 为空时退化成
    ///   `第 <行> 行的 %token include: 找不到 CSV 文件 <相对路径>`。
    /// - CSV 内部的错误：`<CSV 相对路径>:<行>:<列>: <说明>`（路径就是
    ///   `include "..."` 里写的那个，相对文法文件所在目录）。
    ///   两种情况都是 `error.line == 0`（前一种 `gram_path` 为空的变体除外），
    ///   表示「说明文本里已经带了完整位置」。
    ///
    /// * `text`：预处理后的文本（已经过 %if 预处理）。
    /// * `base_dir`：文法文件所在目录（可为空）。CSV 的相对路径按它解析。
    /// * `gram_path`：传给 `--grammar-file` 的文法路径原文（只用于报错；
    ///   可为空）。
    ///
    /// 展开管线依次为：扫描预处理文本中的指令与字面量来源 → 读取并缓存
    /// CSV 词表 → 按 Token 合并字面量并做唯一性检查 → 生成行内替换计划 →
    /// 应用替换（行数不变，行号映射恒等）。
    ///
    /// # Errors
    /// 指令格式非法、CSV 文件打不开或解析失败、字面量归属冲突时返回 `Error`。
    pub fn expand(text: &str, base_dir: &str, gram_path: &str) -> Result<TokenDictExpandResult> {
        let mut scan = scan_preprocessed_text(text)?;
        if !scan.saw_include {
            // 没有任何 include：原样返回，保证不用此特性的文法逐字节不变
            return Ok(TokenDictExpandResult {
                text: text.to_string(),
                line_map: Vec::new(),
            });
        }
        // 被导入的 Token 名集合（CSV 行过滤用）
        let imported_names: BTreeSet<String> = scan
            .sources
            .iter()
            .filter(|decl| decl.is_include)
            .map(|decl| decl.token_name.clone())
            .collect();
        let mut cache: BTreeMap<PathBuf, CsvData> = BTreeMap::new();
        collect_csvs(
            &mut scan.sources,
            base_dir,
            gram_path,
            &imported_names,
            &mut cache,
        )?;
        let mut plan = resolve_and_plan(&scan, &cache)?;
        // ---- 应用替换计划 ----
        // 替换区间都在指令行内（不含行尾），行数不变：处理后第 N 行仍对应
        // 处理前第 N 行，因此行号恒等——GramParser 需要的「处理后行 → 原文件
        // 行」映射由 grammar_loader 把 Preprocessor 的映射叠加得到。
        plan.sort_by_key(|rep| rep.start);
        let mut result = String::with_capacity(text.len());
        let mut cursor = 0usize;
        for rep in &plan {
            if rep.start > cursor {
                result.push_str(&text[cursor..rep.start]);
            }
            result.push_str(&rep.text);
            cursor = rep.end;
        }
        if cursor < text.len() {
            result.push_str(&text[cursor..]);
        }
        // 行号恒等（展开不增减行数）；填空表示恒等，与 Preprocessor 的约定一致。
        Ok(TokenDictExpandResult {
            text: result,
            line_map: Vec::new(),
        })
    }
}

// ---------------------------------------------------------------------
// 测试
// ---------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ExpectInternal;

    /// 建一个临时目录，返回目录路径。
    fn make_temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "hareparse_token_dict_{}_{}",
            std::process::id(),
            name
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("临时目录创建失败");
        dir
    }

    #[test]
    fn 无_include_时文本逐字节不变() {
        let text = "%token A \"x\"\n%define B \"y|z\"\n\n%start S\nS : A ;\n";
        let out = TokenDict::expand(text, "", "").expect("不应失败");
        assert_eq!(out.text, text);
        assert!(out.line_map.is_empty());
    }

    #[test]
    /// 测试：`%token ... include` 把手写字面量与 CSV 字面量合并去重。
    fn include_展开合并手写与_csv_字面量() {
        let dir = make_temp_dir("merge");
        let csv = dir.join("words.csv");
        fs::write(
            &csv,
            "# 注释行\ntoken,word,note\nKW,\"hello\"\nKW,\"say \"\"hi\"\"\"\nKW,\"hello\"\nOTHER,\"不解析\"\n",
        )
        .expect("写 CSV 失败");
        let text = "%token NUM \"1\"\n%token KW include \"words.csv\" alias \"关键字\"\n%define KW \"go\"\n";
        let out =
            TokenDict::expand(text, dir.to_str().expect_internal("路径非法"), "").expect("不应失败");
        // 被删除/替换的区间不含行尾换行，因此该行的换行残留（与 C++ 一致）
        let expected =
            "%token NUM \"1\"\n%token KW \"hello|say \\\"hi\\\"|go\" alias \"关键字\"\n\n";
        assert_eq!(out.text, expected);
        assert!(out.line_map.is_empty());
    }

    #[test]
    /// 测试：`include` 展开时保留 `<value>` 等 union 成员标签。
    fn include_保留_union_成员标签() {
        let dir = make_temp_dir("tag");
        fs::write(dir.join("c.csv"), "KW,\"hi\"\n").expect("写 CSV 失败");
        let text = "%token <value> KW include \"c.csv\"\n";
        let out =
            TokenDict::expand(text, dir.to_str().expect_internal("路径非法"), "").expect("不应失败");
        assert_eq!(out.text, "%token <value> KW \"hi\"\n");
    }

    #[test]
    fn 不同_token_用同一字面量_报错() {
        let dir = make_temp_dir("conflict");
        fs::write(dir.join("c.csv"), "A,\"a\"\nB,\"a\"\n").expect("写 CSV 失败");
        let text = "%token A include \"c.csv\"\n%token B include \"c.csv\"\n";
        let error = TokenDict::expand(text, dir.to_str().expect_internal("路径非法"), "")
            .expect_err("应当报错");
        assert_eq!(error.line, 2);
        assert_eq!(
            error.message,
            "c.csv:2:3: 别名 \"a\" 已被 token A 使用，不能重复分配给 token B（首次出现于 c.csv:1:3）"
        );
    }

    #[test]
    fn 别名与已声明的_token_名冲突_报错() {
        let dir = make_temp_dir("declared");
        fs::write(dir.join("c.csv"), "A,\"B\"\n").expect("写 CSV 失败");
        let text = "%token B \"x\"\n%token A include \"c.csv\"\n";
        let error = TokenDict::expand(text, dir.to_str().expect_internal("路径非法"), "")
            .expect_err("应当报错");
        assert_eq!(error.line, 2);
        assert_eq!(error.message, "c.csv:1:3: 别名 \"B\" 与已声明的 token 名 B 冲突");
    }

    #[test]
    fn 找不到_csv_按_gram_内错误格式报() {
        let text = "%token A include \"no.csv\"\n";
        let error = TokenDict::expand(text, "", "test.gram").expect_err("应当报错");
        assert_eq!(error.line, 0);
        assert_eq!(error.message, "test.gram:1:1: 找不到 CSV 文件 no.csv");

        let error = TokenDict::expand(text, "", "").expect_err("应当报错");
        assert_eq!(error.line, 1);
        assert_eq!(error.message, "第 1 行的 %token include: 找不到 CSV 文件 no.csv");
    }

    #[test]
    /// 测试：CSV 各列格式错误逐条给出精确的行列提示。
    fn csv_格式错误逐一报() {
        let dir = make_temp_dir("format");
        let base = dir.to_str().expect_internal("路径非法");
        // 第 1 列带引号后缺分隔逗号
        fs::write(dir.join("a.csv"), "\"A\" x\n").expect("写 CSV 失败");
        let error = TokenDict::expand("%token A include \"a.csv\"\n", base, "").expect_err("应当报错");
        assert_eq!(error.message, "a.csv:1:5: 第 2 列（字面量）前缺少分隔逗号");

        // 第 2 列不是带引号的字面量
        fs::write(dir.join("b.csv"), "A,x\n").expect("写 CSV 失败");
        let error = TokenDict::expand("%token A include \"b.csv\"\n", base, "").expect_err("应当报错");
        assert_eq!(
            error.message,
            "b.csv:1:3: 第 2 列（字面量）必须是带双引号的字符串字面量（与 %token NAME \"...\" 的写法一致）"
        );

        // 第 1 列为空
        fs::write(dir.join("c.csv"), ",x\n").expect("写 CSV 失败");
        let error = TokenDict::expand("%token A include \"c.csv\"\n", base, "").expect_err("应当报错");
        assert_eq!(error.message, "c.csv:1:1: 第 1 列（Token 名）不能为空");

        // 引号没有闭合
        fs::write(dir.join("d.csv"), "A,\"x\n").expect("写 CSV 失败");
        let error = TokenDict::expand("%token A include \"d.csv\"\n", base, "").expect_err("应当报错");
        assert_eq!(error.message, "d.csv:1:3: 第 2 列（字面量）的双引号没有闭合");
    }

    #[test]
    fn 同一_token_重复字面量静默去重() {
        let dir = make_temp_dir("dedup");
        fs::write(dir.join("c.csv"), "KW,\"a\"\nKW,\"a\"\nKW,\"b\"\n").expect("写 CSV 失败");
        let text = "%token KW include \"c.csv\"\n";
        let out =
            TokenDict::expand(text, dir.to_str().expect_internal("路径非法"), "").expect("不应失败");
        assert_eq!(out.text, "%token KW \"a|b\"\n");
    }

    #[test]
    /// 测试：CSV 中没有对应行时删除 `%include` 行。
    fn csv_里没有对应行时删除_include_行() {
        let dir = make_temp_dir("empty");
        fs::write(dir.join("c.csv"), "OTHER,\"x\"\n").expect("写 CSV 失败");
        let text = "%token A \"keep\"\n%token KW include \"c.csv\"\n";
        let out =
            TokenDict::expand(text, dir.to_str().expect_internal("路径非法"), "").expect("不应失败");
        assert_eq!(out.text, "%token A \"keep\"\n\n");
    }

    #[test]
    fn 不透明区里的指令不参与扫描() {
        let dir = make_temp_dir("opaque");
        fs::write(dir.join("c.csv"), "KW,\"hi\"\n").expect("写 CSV 失败");
        let text = "%code\n%token KW include \"c.csv\"\n%endcode\n%token KW include \"c.csv\"\n";
        let out =
            TokenDict::expand(text, dir.to_str().expect_internal("路径非法"), "").expect("不应失败");
        // %code 段内原样保留；段外的 include 正常展开
        assert_eq!(
            out.text,
            "%code\n%token KW include \"c.csv\"\n%endcode\n%token KW \"hi\"\n"
        );
    }

    #[test]
    fn 字面量解码失败的行保留原样() {
        // `"x\"`：转义把闭合引号吃掉，解码时孤立 `\` → 解码失败，
        // 行原样保留交给 GramParser 报它自己的错
        let text = "%token BAD \"x\\\"\n";
        let out = TokenDict::expand(text, "", "").expect("不应失败");
        assert_eq!(out.text, text);
    }
}

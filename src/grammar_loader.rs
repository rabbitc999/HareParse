//! .gram 文法加载：分词器、%union 辅助、递归下降解析器与公开加载 API。
//!
//! 对应 C++ 版 `source/src/grammar_loader.cpp`，逐函数忠实移植；
//! 扫描按字节进行（与 `std::string` 字节语义一致），文本统一为 UTF-8。

use std::collections::BTreeSet;
use std::path::PathBuf;

use crate::error::Error;
use crate::grammar_types::*;

// ---------------------------------------------------------------------------
// 小工具
// ---------------------------------------------------------------------------

/// 把词法器给出的 num 文本安全地转成浮点。
///
/// 词法器允许 `1e3` / `3.7` 这类写法，所以按浮点解析、再由调用方决定怎么用。
/// 溢出或非数字尾巴一律算失败。
pub fn parse_num_text(text: &str) -> Option<f64> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let value: f64 = trimmed.parse().ok()?;
    if !value.is_finite() {
        return None;
    }
    Some(value)
}

/// 把已经解析出来的浮点值渲染成报错文本（保持旧提示的写法）。
pub fn num_text_for_error(raw: f64, text: &str) -> String {
    if raw < f64::from(i32::MIN) || raw > f64::from(i32::MAX) {
        return text.to_string();
    }
    (raw as i32).to_string()
}

/// 判断字节是否为十进制数字。
pub fn is_digit(ch: u8) -> bool {
    ch.is_ascii_digit()
}

/// 判断字节是否为标识符组成字符（不含首字符规则）。
pub fn is_id_part(ch: u8) -> bool {
    ch.is_ascii_alphanumeric() || ch == b'_'
}

/// 判断字节是否为标识符首字符（额外允许 %）。
pub fn is_id_start(ch: u8) -> bool {
    ch.is_ascii_alphabetic() || ch == b'_' || ch == b'%'
}

/// C++ 关键字（`%namespace` / `--namespace` 不接受这些名字）。
pub fn cpp_keywords() -> &'static BTreeSet<&'static str> {
    static KEYWORDS: std::sync::OnceLock<BTreeSet<&'static str>> = std::sync::OnceLock::new();
    KEYWORDS.get_or_init(|| {
        [
            "alignas", "alignof", "and", "and_eq", "asm", "atomic_cancel",
            "atomic_commit", "atomic_noexcept", "auto", "bitand", "bitor",
            "bool", "break", "case", "catch", "char", "char8_t", "char16_t",
            "char32_t", "class", "compl", "concept", "const", "consteval",
            "constexpr", "constinit", "const_cast", "continue", "co_await",
            "co_return", "co_yield", "decltype", "default", "delete", "do",
            "double", "dynamic_cast", "else", "enum", "explicit", "export",
            "extern", "false", "float", "for", "friend", "goto", "if",
            "inline", "int", "long", "mutable", "namespace", "new", "noexcept",
            "not", "not_eq", "nullptr", "operator", "or", "or_eq", "private",
            "protected", "public", "reflexpr", "register", "reinterpret_cast",
            "requires", "return", "short", "signed", "sizeof", "static",
            "static_assert", "static_cast", "struct", "switch", "synchronized",
            "template", "this", "thread_local", "throw", "true", "try",
            "typedef", "typeid", "typename", "union", "unsigned", "using",
            "virtual", "void", "volatile", "wchar_t", "while", "xor", "xor_eq",
        ]
        .into_iter()
        .collect()
    })
}

/// Python 关键字（`%class` 不接受这些名字）。
pub fn python_keywords() -> &'static BTreeSet<&'static str> {
    static KEYWORDS: std::sync::OnceLock<BTreeSet<&'static str>> = std::sync::OnceLock::new();
    KEYWORDS.get_or_init(|| {
        [
            "False", "None", "True", "and", "as", "assert", "async", "await",
            "break", "class", "continue", "def", "del", "elif", "else",
            "except", "finally", "for", "from", "global", "if", "import", "in",
            "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return",
            "try", "while", "with", "yield",
        ]
        .into_iter()
        .collect()
    })
}

/// 名字是不是合法的 C++ 标识符。
pub fn is_cpp_identifier(name: &str, allow_empty: bool) -> bool {
    if name.is_empty() {
        return allow_empty;
    }
    if name.contains("::") {
        return false;
    }
    let bytes = name.as_bytes();
    if !is_id_start(bytes[0]) || bytes[0] == b'%' {
        return false;
    }
    if !bytes.iter().all(|&ch| is_id_part(ch)) {
        return false;
    }
    !cpp_keywords().contains(name)
}

/// 去掉首尾空白（与 Python str.strip 一致，空白集合为 " \t\n\r\v\f"）。
pub fn strip(text: &str) -> &str {
    text.trim_matches(|ch| matches!(ch, ' ' | '\t' | '\n' | '\r' | '\u{0b}' | '\u{0c}'))
}

/// 生成 Python str 的 repr（用于错误信息里的 %r）。
pub fn python_repr(text: &str) -> String {
    let has_single = text.contains('\'');
    let has_double = text.contains('"');
    let quote = if has_single && !has_double { '"' } else { '\'' };
    let mut result = String::with_capacity(text.len() + 2);
    result.push(quote);
    for ch in text.chars() {
        if ch == '\\' || ch == quote {
            result.push('\\');
        }
        result.push(ch);
    }
    result.push(quote);
    result
}

/// 用空格连接右部符号（仅用于报错信息）。
pub fn join_symbol_names(symbols: &[String]) -> String {
    symbols.join(" ")
}

// ---------------------------------------------------------------------------
// 分词器
// ---------------------------------------------------------------------------

/// .gram 词法单元。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GramToken {
    /// num / str / id / dollar / op / nl
    pub kind: String,
    /// 原文
    pub text: String,
    /// 起始字节偏移
    pub start: usize,
    /// 结束字节偏移
    pub end: usize,
}

/// 行号换算表：字节偏移 -> **原文件**行号。
///
/// 条件编译预处理会丢掉若干整行，预处理后的行号与原文行号不再一致，所以
/// `preprocessor` 会给出一张「预处理行 -> 原文行」的映射表；这里再按
/// 每行的起始偏移把任意字节偏移换算成行号。
#[derive(Debug, Clone, Default)]
pub struct SourceLines {
    /// 每行起始字节偏移（第 i 项 = 第 i+1 行）
    pub line_starts: Vec<usize>,
    /// 预处理行 -> 原文件行；空 = 恒等
    pub line_map: Vec<usize>,
}

impl SourceLines {
    /// 建立换算表。
    ///
    /// `line_map`：预处理行 -> 原文件行；空表示没有条件编译指令。
    pub fn build(text: &str, map: Vec<usize>) -> SourceLines {
        let mut line_starts = Vec::with_capacity(text.len() / 32 + 2);
        line_starts.push(0usize);
        for (index, &b) in text.as_bytes().iter().enumerate() {
            if b == b'\n' {
                line_starts.push(index + 1);
            }
        }
        SourceLines { line_starts, line_map: map }
    }

    /// 把字节偏移换算成原文件行号；换算不出来时返回 0。
    pub fn line_of(&self, offset: usize) -> usize {
        if self.line_starts.is_empty() {
            return 0;
        }
        // upper_bound：第一个 > offset 的行起始下标，减 1 即所在行
        let index = match self.line_starts.binary_search(&offset) {
            Ok(hit) => hit + 1,
            Err(insert) => insert,
        };
        let index = index.saturating_sub(1);
        if self.line_map.is_empty() {
            return index + 1;
        }
        if index >= self.line_map.len() {
            return 0;
        }
        self.line_map[index]
    }
}

/// 把 .gram 文本切成 token（注释跳过，用户代码块单独收集）。
#[derive(Debug, Default)]
pub struct GramTokenizer {
    /// 普通 token
    pub tokens: Vec<GramToken>,
    /// %code 内容，按出现顺序
    pub user_code_parts: Vec<String>,
    /// 每个 %code 块的原文件行号
    pub user_code_lines: Vec<usize>,
    /// %epilogue 正文（原样，不含标记行）
    pub epilogue: String,
    /// 是否写了 %epilogue
    pub has_epilogue: bool,
    /// %epilogue 标记所在的原文件行号
    pub epilogue_line: usize,
    /// %main 正文（按出现顺序）
    pub main_blocks: Vec<String>,
    /// 每个 %main 标记的原文件行号
    pub main_block_lines: Vec<usize>,
    /// %postlex 正文
    pub post_lex: String,
    /// %posttokens 正文
    pub post_tokens: String,
    /// 是否写了 %posttokens
    pub has_post_tokens: bool,
    /// 是否写了 %postlex
    pub has_post_lex: bool,
    /// %class_body 正文（原样，不含标记行）
    pub class_body: String,
    /// 是否写了 %class_body
    pub has_class_body: bool,
    /// %class_body 标记所在的原文件行号
    pub class_body_line: usize,

    /// 文法文件所在目录（`include "…"` 的相对路径基准）
    base_dir: String,
    /// 行号换算表（可空）
    lines: Option<SourceLines>,
    /// 第一个错误
    error: Error,
}

impl GramTokenizer {
    /// 扫描整段文本。
    ///
    /// `base_dir`：文法文件所在目录，`include "…"` 的相对路径按它解析
    /// （空表示没有文件上下文，按当前工作目录算）。
    pub fn new(text: &str, lines: Option<&SourceLines>, base_dir: &str) -> GramTokenizer {
        let mut tokenizer = GramTokenizer {
            base_dir: base_dir.to_string(),
            lines: lines.cloned(),
            ..GramTokenizer::default()
        };
        tokenizer.scan(text);
        tokenizer
    }

    /// 是否已经出错。
    pub fn failed(&self) -> bool {
        !self.error.message.is_empty()
    }

    /// 取第一个错误。
    pub fn error(&self) -> &Error {
        &self.error
    }

    /// 取出分词错误：出错时返回 Some 并清空错误槽，无错返回 None。
    ///
    /// 结构体字段被逐个 move 走之前先把错误值抽出来，避免借用冲突。
    pub fn take_error(&mut self) -> Option<Error> {
        if self.error.message.is_empty() {
            None
        } else {
            Some(std::mem::take(&mut self.error))
        }
    }

    /// 记录第一个错误（错误槽已满时不覆盖）。
    fn fail(&mut self, message: impl Into<String>, line: usize) {
        if self.error.message.is_empty() {
            self.error = Error::new(message, line);
        }
    }

    /// 把字节偏移换算成原文件行号；没有换算表时返回 0（表示未知）。
    fn line_of(&self, offset: usize) -> usize {
        match &self.lines {
            Some(lines) => lines.line_of(offset),
            None => 0,
        }
    }

    /// 判断某个位置之前是不是只有空白（即它在一行的行首）。
    fn is_line_start_position(text: &[u8], index: usize) -> bool {
        for cursor in (0..index).rev() {
            let ch = text[cursor];
            if ch == b'\n' {
                return true;
            }
            if ch != b' ' && ch != b'\t' && ch != b'\r' {
                return false;
            }
        }
        true
    }

    /// index 处（行首）是不是以 marker 开头的行。
    fn is_marker_match(text: &[u8], index: usize, marker: &str) -> bool {
        Self::is_line_start_position(text, index)
            && text[index..].starts_with(marker.as_bytes())
    }

    /// 判断 index 处是不是「单独成行」的段标记（前后只允许空白）。
    fn is_marker_line(text: &str, index: usize, marker: &str) -> bool {
        Self::marker_tail(text, index, marker).is_empty()
            && Self::is_marker_match(text.as_bytes(), index, marker)
    }

    /// 取段标记行在标记之后的剩余内容（去掉空白与行尾换行）。
    ///
    /// 除了「标记单独成行」，段标记还能带一个 include：
    /// `%code include "user.h"`、`%epilogue include "epi.cpp"` 等。
    /// `include` 与路径之间允许不写等号（推荐）或写 `=`。标记不匹配时返回
    /// 空串，调用方用 [`Self::is_marker_match`] 区分「不是这个标记」和
    /// 「标记后面没写东西」。
    fn marker_tail(text: &str, index: usize, marker: &str) -> String {
        let bytes = text.as_bytes();
        if !Self::is_marker_match(bytes, index, marker) {
            return String::new();
        }
        let mut cursor = index + marker.len();
        while cursor < bytes.len() && bytes[cursor] != b'\n' {
            cursor += 1;
        }
        strip(&text[index + marker.len()..cursor]).to_string()
    }

    /// 解析段标记后面的 `include "路径"`。
    ///
    /// 是这个形状时返回 Some(路径)（原样，未做路径拼接）；空串或别的形状
    /// 返回 None。
    fn parse_include_tail(tail: &str) -> Option<String> {
        let bytes = tail.as_bytes();
        let mut index = 0usize;
        while index < bytes.len() && bytes[index] == b' ' {
            index += 1;
        }
        const KEYWORD: &[u8] = b"include";
        if !bytes[index..].starts_with(KEYWORD) {
            return None;
        }
        index += KEYWORD.len();
        while index < bytes.len() && bytes[index] == b' ' {
            index += 1;
        }
        if index < bytes.len() && bytes[index] == b'=' {
            // 也接受 include="…"
            index += 1;
            while index < bytes.len() && bytes[index] == b' ' {
                index += 1;
            }
        }
        if index >= bytes.len() || (bytes[index] != b'"' && bytes[index] != b'\'') {
            return None;
        }
        let quote = bytes[index];
        index += 1;
        let end = tail[index..].find(quote as char).map(|hit| index + hit)?;
        let value = &tail[index..end];
        if value.is_empty() {
            return None;
        }
        if tail[end + 1..].contains(|ch: char| ch != ' ') {
            return None; // 引号后面还有别的东西
        }
        Some(value.to_string())
    }

    /// 读一个 include 进来的文件；成功返回内容（原样，不做换行归一）。
    fn read_included(&mut self, path: &str, line: usize) -> Option<String> {
        let mut resolved = PathBuf::from(path);
        if resolved.is_relative() && !self.base_dir.is_empty() {
            resolved = PathBuf::from(&self.base_dir).join(resolved);
        }
        match std::fs::read(&resolved) {
            Ok(bytes) => Some(String::from_utf8_lossy(&bytes).into_owned()),
            Err(_) => {
                let shown = resolved.to_string_lossy().into_owned();
                self.fail(format!("include 的文件打不开: {}", shown), line);
                None
            }
        }
    }

    /// 找下一个「行首是 %」的行（%epilogue / %main 段的结束位置）。
    ///
    /// 返回该行的起始偏移；找不到返回 text.len()。
    fn find_next_directive_line(text: &str, start: usize) -> usize {
        let bytes = text.as_bytes();
        let mut line_start = start;
        while line_start < bytes.len() {
            let found = text[line_start..].find('\n').map(|hit| line_start + hit);
            let line_end = found.unwrap_or(bytes.len());
            let body = strip(&text[line_start..line_end]);
            if !body.is_empty() && body.as_bytes()[0] == b'%' {
                return line_start;
            }
            let found = match found {
                Some(hit) => hit,
                None => break,
            };
            line_start = found + 1;
        }
        bytes.len()
    }

    /// 在一段正文里用简单词法扫描找 `main` 定义。
    ///
    /// 只看行首（忽略空白与注释）那一段声明符：`main(...)`、`int main(...)`、
    /// `static int main (...)` 都算命中；一旦遇到 `=`、`(`、`;` 这类说明「不在
    /// 声明里」的字符就停止看这一行。不做完整的 C 声明符解析——宁可误报也不
    /// 漏报，因为漏报会在链接期炸出两份 main。
    /// 返回命中的原文件行号；没命中返回 0。
    #[allow(unused_assignments)] // 忠实移植 C++ 的控制流，先赋初值再覆盖
    fn find_main_definition(&self, body: &str, body_offset: usize) -> usize {
        let bytes = body.as_bytes();
        let mut index = 0usize;
        let mut in_block_comment = false;
        while index <= bytes.len() {
            let line_start = index;
            let found = body[index..].find('\n').map(|hit| index + hit);
            let line_end = found.unwrap_or(bytes.len());
            let mut cursor = line_start;
            let mut matched = false;
            while cursor < line_end {
                let ch = bytes[cursor];
                if in_block_comment {
                    let close = body[cursor.min(bytes.len())..]
                        .find("*/")
                        .map(|hit| cursor + hit);
                    match close {
                        Some(hit) if hit < line_end => {
                            in_block_comment = false;
                            cursor = hit + 2;
                            continue;
                        }
                        _ => {
                            cursor = line_end;
                            break;
                        }
                    }
                }
                if ch == b' ' || ch == b'\t' || ch == b'\r' {
                    cursor += 1;
                    continue;
                }
                if ch == b'/' && cursor + 1 < line_end && bytes[cursor + 1] == b'/' {
                    break;
                }
                if ch == b'/' && cursor + 1 < line_end && bytes[cursor + 1] == b'*' {
                    in_block_comment = true;
                    cursor += 2;
                    continue;
                }
                // 取一个标识符；不是标识符开头（`= `、`(`、`;` 之类）就不再
                // 看这一行——那些位置不可能是在声明函数
                if !is_id_start(ch) {
                    break;
                }
                let mut after = cursor + 1;
                while after < line_end && is_id_part(bytes[after]) {
                    after += 1;
                }
                let word = &body[cursor..after];
                if word == "main" {
                    if after >= line_end {
                        matched = true;
                    } else {
                        let next = bytes[after];
                        matched = next == b'(' || next == b' ' || next == b'\t' || next == b'\r';
                    }
                    break;
                }
                // 只允许「类型 / 限定符 + 空白」这样的前缀，遇到别的东西
                // （`=`、`(`、`;`……）就认为这行不是函数声明
                if after < line_end
                    && bytes[after] != b' '
                    && bytes[after] != b'\t'
                    && bytes[after] != b'\r'
                {
                    break;
                }
                cursor = after;
            }
            if matched {
                return self.line_of(body_offset + line_start);
            }
            let found = match found {
                Some(hit) => hit,
                None => break,
            };
            index = found + 1;
        }
        0
    }

    /// 处理 %epilogue / %main 段标记并原样收集正文。
    ///
    /// 返回 `Some(收集完之后的扫描位置)`；不是段标记时返回 `None`；出错时
    /// `failed()` 为 true。
    fn collect_section(&mut self, text: &str, index: usize) -> Option<usize> {
        let marker = if Self::is_marker_match(text.as_bytes(), index, "%epilogue") {
            "%epilogue"
        } else if Self::is_marker_match(text.as_bytes(), index, "%main") {
            "%main"
        } else {
            return None;
        };
        let marker_line = self.line_of(index);
        let tail = Self::marker_tail(text, index, marker);
        let included = !tail.is_empty();
        let body: String;
        let next_index: usize;
        let body_start: usize;
        let body_end: usize;
        if included {
            // `%epilogue include "…"` / `%main include "…"`：段正文来自文件，
            // 标记行后面就接着写别的指令
            body_start = marker_line; // 正文报错位置用标记行
            match self.collect_included_body(text, index, marker, &tail) {
                Some((collected, next)) => {
                    body = collected;
                    next_index = next;
                }
                None => return Some(index), // failed() 已置位
            }
            body_end = text.len();
        } else {
            let found = text[index..].find('\n').map(|hit| index + hit);
            body_start = found.map_or(text.len(), |hit| hit + 1);
            body_end = Self::find_next_directive_line(text, body_start);
            next_index = body_end;
            body = text[body_start..body_end].to_string();
        }

        // 段正文到「下一个行首是 % 的行」为止：那个终止行如果是 %epilogue，
        // 要么是重复的 epilogue，要么是 %main 里嵌了 epilogue（两者都到文件
        // 末尾，顺序反了语义不清），都报错；是 %main 则是正常的段切换
        // （%main 可以写多段，配合 %if 表达多分支）。
        if !included
            && body_end < text.len()
            && Self::is_marker_line(text, body_end, "%epilogue")
        {
            let line = self.line_of(body_end);
            if marker == "%epilogue" {
                self.fail("%epilogue 只允许一个（第二个 %epilogue 出现在这里）", line);
                return Some(index);
            }
            self.fail(
                "%main 与 %epilogue 段不能嵌套：%epilogue 段要写在 %main 段之前，两者都到文件末尾",
                line,
            );
            return Some(index);
        }

        if marker == "%epilogue" {
            let main_line = self.find_main_definition(&body, if included { 0 } else { body_start });
            if main_line != 0 {
                self.fail(
                    "%epilogue 里不允许定义 main；请把 main 放到 %main 段里",
                    if included { marker_line } else { main_line },
                );
                return Some(index);
            }
            self.has_epilogue = true;
            self.epilogue = body;
            self.epilogue_line = marker_line;
        } else {
            self.main_blocks.push(body);
            self.main_block_lines.push(marker_line);
        }
        Some(next_index)
    }

    /// 收集 %code … %endcode 用户代码块；返回收集完之后的扫描位置。
    fn collect_code_block(&mut self, text: &str, index: usize) -> usize {
        // 标记行的行尾之后就是正文；正文到「单独成行的 %endcode」为止
        let bytes = text.as_bytes();
        let found = text[index..].find('\n').map(|hit| index + hit);
        let body_start = found.map_or(bytes.len(), |hit| hit + 1);
        let body_end = match Self::find_block_end(text, body_start, "%endcode") {
            Some(end) => end,
            None => {
                self.fail("%code 段缺少单独成行的结束标记 %endcode", self.line_of(index));
                return 0;
            }
        };
        // 行号记「正文第一行」：前向 #line 指向它，段里的报错才会落在正确的行
        self.user_code_lines
            .push(if body_start < bytes.len() { self.line_of(body_start) } else { self.line_of(index) });
        self.user_code_parts.push(text[body_start..body_end].to_string());
        match text[body_end..].find('\n').map(|hit| body_end + hit) {
            Some(hit) => hit + 1,
            None => bytes.len(),
        }
    }

    /// 处理「段标记 + include」：正文从文件读，标记行后面直接接着写别的。
    ///
    /// 路径里的相对路径按**文法文件所在目录**解析（与 `%copy` 同一套规则）。
    /// 返回 `(文件内容, 扫描继续的位置)`；出错返回 None（`failed()` 已置位）。
    fn collect_included_body(
        &mut self,
        text: &str,
        index: usize,
        marker: &str,
        tail: &str,
    ) -> Option<(String, usize)> {
        let marker_line = self.line_of(index);
        let path = match Self::parse_include_tail(tail) {
            Some(path) => path,
            None => {
                self.fail(
                    format!(
                        "{} 后面只能写 include \"路径\"；段正文要么换行写在下面，要么放进文件",
                        marker
                    ),
                    marker_line,
                );
                return None;
            }
        };
        let body = self.read_included(&path, marker_line)?;
        let next = match text[index..].find('\n').map(|hit| index + hit) {
            Some(hit) => hit + 1,
            None => text.len(),
        };
        Some((body, next))
    }

    /// 处理 %class_body / %endbody 段标记并原样收集正文。
    ///
    /// 与 `%code … %endcode` 同一套写法：两个标记各自单独成行，正文到单独成行
    /// 的 `%endbody` 为止，中间内容原样收集（不解析、不转义、不配平花括号）。
    /// 正文会插到解析器类内部（只对 csharp 有意义：放在解析器类里）。
    fn collect_class_body(&mut self, text: &str, index: usize) -> usize {
        let bytes = text.as_bytes();
        let found = text[index..].find('\n').map(|hit| index + hit);
        let body_start = found.map_or(bytes.len(), |hit| hit + 1);
        let body_end = match Self::find_block_end(text, body_start, "%endbody") {
            Some(end) => end,
            None => {
                self.fail("%class_body 段缺少单独成行的结束标记 %endbody", self.line_of(index));
                return 0;
            }
        };
        if self.has_class_body {
            self.fail("%class_body 只允许一个（第二个 %class_body 出现在这里）", self.line_of(index));
            return 0;
        }
        self.has_class_body = true;
        self.class_body = text[body_start..body_end].to_string();
        self.class_body_line = self.line_of(index);
        match text[body_end..].find('\n').map(|hit| body_end + hit) {
            Some(hit) => hit + 1,
            None => bytes.len(),
        }
    }

    /// 从 start 起按行查找单独成行的代码块结束标记。
    ///
    /// 返回结束标记所在行的起始偏移；找不到返回 None。
    fn find_block_end(text: &str, start: usize, marker: &str) -> Option<usize> {
        let bytes = text.as_bytes();
        let mut position = start;
        while position <= bytes.len() {
            let line_end = text[position..]
                .find('\n')
                .map(|hit| position + hit)
                .unwrap_or(bytes.len());
            if strip(&text[position..line_end]) == marker {
                return Some(position);
            }
            if line_end == bytes.len() {
                break;
            }
            position = line_end + 1;
        }
        None
    }

    /// 逐字符（字节）扫描文本。
    fn scan(&mut self, text: &str) {
        let bytes = text.as_bytes();
        let mut index = 0usize;
        while !self.failed() && index < bytes.len() {
            let ch = bytes[index];
            // 行注释
            if ch == b'/' && index + 1 < bytes.len() && bytes[index + 1] == b'/' {
                while index < bytes.len() && bytes[index] != b'\n' {
                    index += 1;
                }
                continue;
            }
            // 块注释
            if ch == b'/' && index + 1 < bytes.len() && bytes[index + 1] == b'*' {
                index += 2;
                while index + 1 < bytes.len()
                    && !(bytes[index] == b'*' && bytes[index + 1] == b'/')
                {
                    index += 1;
                }
                index = (index + 2).min(bytes.len());
                continue;
            }
            if ch == b' ' || ch == b'\t' || ch == b'\r' {
                index += 1;
                continue;
            }
            if ch == b'\n' {
                self.tokens.push(GramToken {
                    kind: "nl".to_string(),
                    text: "\n".to_string(),
                    start: index,
                    end: index + 1,
                });
                index += 1;
                continue;
            }
            // 旧用户代码块已禁用；只保留 %code ... %endcode。
            if ch == b'%' && index + 2 < bytes.len()
                && bytes[index + 1] == b'{'
                && bytes[index + 2] == b'{'
            {
                self.fail(
                    "%{{ ... }}% 语法已禁用；请改用单独成行的 %code 与 %endcode",
                    self.line_of(index),
                );
                return;
            }
            // %epilogue / %main：单独成行的段标记，正文原样收集到下一个
            // 「行首是 %」的行或文件末尾。
            if ch == b'%' {
                // %code ... %endcode：用户代码正文进 parser_user.h。
                if Self::is_marker_match(bytes, index, "%code") {
                    let tail = Self::marker_tail(text, index, "%code");
                    if tail.is_empty() {
                        index = self.collect_code_block(text, index);
                    } else {
                        // `%code include "…"`：正文来自文件，不用写 %endcode
                        match self.collect_included_body(text, index, "%code", &tail) {
                            Some((body, next)) => {
                                self.user_code_lines.push(self.line_of(index));
                                self.user_code_parts.push(body);
                                index = next;
                            }
                            None => return, // failed() 已置位
                        }
                    }
                    continue;
                }
                if Self::is_marker_line(text, index, "%endcode") {
                    self.fail(
                        "%endcode 没有对应的 %code（%code 段必须以 %endcode 收尾）",
                        self.line_of(index),
                    );
                    return;
                }
                let post_tokens_marker = Self::is_marker_match(bytes, index, "%posttokens");
                if post_tokens_marker || Self::is_marker_match(bytes, index, "%postlex") {
                    let marker = if post_tokens_marker { "%posttokens" } else { "%postlex" };
                    let end_marker =
                        if post_tokens_marker { "%endposttokens" } else { "%endpostlex" };
                    let seen = if post_tokens_marker {
                        self.has_post_tokens
                    } else {
                        self.has_post_lex
                    };
                    if seen {
                        self.fail(format!("{} 只允许一个", marker), self.line_of(index));
                        return;
                    }
                    let tail = Self::marker_tail(text, index, marker);
                    if !tail.is_empty() {
                        match self.collect_included_body(text, index, marker, &tail) {
                            Some((body, next)) => {
                                if post_tokens_marker {
                                    self.has_post_tokens = true;
                                    self.post_tokens = body;
                                } else {
                                    self.has_post_lex = true;
                                    self.post_lex = body;
                                }
                                index = next;
                                continue;
                            }
                            None => return, // failed() 已置位
                        }
                    }
                    let body_start = text[index..].find('\n').map(|hit| index + hit);
                    let end = match body_start {
                        Some(hit) => Self::find_block_end(text, hit + 1, end_marker),
                        None => None,
                    };
                    let (body_start, end) = match (body_start, end) {
                        (Some(start), Some(end)) => (start, end),
                        _ => {
                            self.fail(
                                format!("{} 段缺少单独成行的 {}", marker, end_marker),
                                self.line_of(index),
                            );
                            return;
                        }
                    };
                    let body = text[body_start + 1..end].to_string();
                    if post_tokens_marker {
                        self.has_post_tokens = true;
                        self.post_tokens = body;
                    } else {
                        self.has_post_lex = true;
                        self.post_lex = body;
                    }
                    index = match text[end..].find('\n').map(|hit| end + hit) {
                        Some(hit) => hit + 1,
                        None => bytes.len(),
                    };
                    continue;
                }
                if Self::is_marker_line(text, index, "%endposttokens") {
                    self.fail("%endposttokens 没有对应的 %posttokens", self.line_of(index));
                    return;
                }
                if Self::is_marker_line(text, index, "%endpostlex") {
                    self.fail("%endpostlex 没有对应的 %postlex", self.line_of(index));
                    return;
                }
                // %class_body ... %endbody：原样收集要插进解析器类内部的正文
                if Self::is_marker_match(bytes, index, "%class_body") {
                    let tail = Self::marker_tail(text, index, "%class_body");
                    if tail.is_empty() {
                        index = self.collect_class_body(text, index);
                    } else {
                        match self.collect_included_body(text, index, "%class_body", &tail) {
                            Some((body, next)) => {
                                if self.has_class_body {
                                    self.fail(
                                        "%class_body 只允许一个（第二个出现在这里）",
                                        self.line_of(index),
                                    );
                                    return;
                                }
                                self.has_class_body = true;
                                self.class_body = body;
                                self.class_body_line = self.line_of(index);
                                index = next;
                            }
                            None => return, // failed() 已置位
                        }
                    }
                    continue;
                }
                if Self::is_marker_line(text, index, "%endbody") {
                    self.fail(
                        "%endbody 没有对应的 %class_body（%class_body 段必须以 %endbody 收尾）",
                        self.line_of(index),
                    );
                    return;
                }
                match self.collect_section(text, index) {
                    None => {} // 不是段标记，落到普通 token 匹配
                    Some(next) => {
                        if self.failed() {
                            return;
                        }
                        index = next;
                        continue;
                    }
                }
            }
            let matched = Self::match_token(text, index);
            match matched {
                None => {
                    self.fail(
                        format!(
                            "无法识别的字符: {} (位置 {})",
                            python_repr(&(ch as char).to_string()),
                            index
                        ),
                        self.line_of(index),
                    );
                    return;
                }
                Some((token, consumed)) => {
                    self.tokens.push(token);
                    index += consumed;
                }
            }
        }
    }

    /// 从 index 起匹配一个普通 token。
    ///
    /// 返回 `(token, 消耗的字节数)`；无法识别返回 None。
    fn match_token(text: &str, index: usize) -> Option<(GramToken, usize)> {
        let bytes = text.as_bytes();
        let size = bytes.len();
        // 数字字面量
        {
            let mut cursor = index;
            let mut ok = false;
            if is_digit(bytes[cursor]) {
                while cursor < size && is_digit(bytes[cursor]) {
                    cursor += 1;
                }
                if cursor < size && bytes[cursor] == b'.' {
                    cursor += 1;
                    while cursor < size && is_digit(bytes[cursor]) {
                        cursor += 1;
                    }
                }
                ok = true;
            } else if bytes[cursor] == b'.' && cursor + 1 < size && is_digit(bytes[cursor + 1]) {
                cursor += 1;
                while cursor < size && is_digit(bytes[cursor]) {
                    cursor += 1;
                }
                ok = true;
            }
            if ok {
                // 可选指数部分：e/E [+-]? 数字
                if cursor < size && (bytes[cursor] == b'e' || bytes[cursor] == b'E') {
                    let mut probe = cursor + 1;
                    if probe < size && (bytes[probe] == b'+' || bytes[probe] == b'-') {
                        probe += 1;
                    }
                    if probe < size && is_digit(bytes[probe]) {
                        while probe < size && is_digit(bytes[probe]) {
                            probe += 1;
                        }
                        cursor = probe;
                    }
                }
                return Some((
                    GramToken {
                        kind: "num".to_string(),
                        text: text[index..cursor].to_string(),
                        start: index,
                        end: cursor,
                    },
                    cursor - index,
                ));
            }
        }
        // 字符串 / 字符字面量
        if bytes[index] == b'"' || bytes[index] == b'\'' {
            let quote = bytes[index];
            let mut cursor = index + 1;
            while cursor < size {
                if bytes[cursor] == b'\\' {
                    cursor += 2;
                    continue;
                }
                if bytes[cursor] == quote {
                    cursor += 1;
                    return Some((
                        GramToken {
                            kind: "str".to_string(),
                            text: text[index..cursor.min(size)].to_string(),
                            start: index,
                            end: cursor,
                        },
                        cursor - index,
                    ));
                }
                cursor += 1;
            }
        }
        // 标识符 / 指令名
        if is_id_start(bytes[index]) {
            let mut cursor = index + 1;
            while cursor < size && is_id_part(bytes[cursor]) {
                cursor += 1;
            }
            return Some((
                GramToken {
                    kind: "id".to_string(),
                    text: text[index..cursor].to_string(),
                    start: index,
                    end: cursor,
                },
                cursor - index,
            ));
        }
        // $$ / $n / $
        if bytes[index] == b'$' {
            let mut cursor = index + 1;
            if cursor < size && bytes[cursor] == b'$' {
                cursor += 1;
            } else {
                while cursor < size && is_digit(bytes[cursor]) {
                    cursor += 1;
                }
            }
            return Some((
                GramToken {
                    kind: "dollar".to_string(),
                    text: text[index..cursor].to_string(),
                    start: index,
                    end: cursor,
                },
                cursor - index,
            ));
        }
        // 运算符：先试双字符，再试单字符
        const TWO_CHAR_OPS: [&str; 9] =
            [":=", "&&", "||", "<<", ">>", "<=", ">=", "==", "!="];
        for op in TWO_CHAR_OPS {
            if text[index..].starts_with(op) {
                return Some((
                    GramToken {
                        kind: "op".to_string(),
                        text: op.to_string(),
                        start: index,
                        end: index + 2,
                    },
                    2,
                ));
            }
        }
        const SINGLE_OPS: &[u8] = b"+-*/%^&|!~<>=?:(.)[]{},;:";
        if SINGLE_OPS.contains(&bytes[index]) {
            return Some((
                GramToken {
                    kind: "op".to_string(),
                    text: (bytes[index] as char).to_string(),
                    start: index,
                    end: index + 1,
                },
                1,
            ));
        }
        None
    }
}

// ---------------------------------------------------------------------------
// C 细节跳过 / %union 辅助 / 字面量解码
// ---------------------------------------------------------------------------

/// 判断一个字节是否是 C `isspace` 认可的空白（空格、\t、\n、\v、\f、\r）。
fn is_space_byte(ch: u8) -> bool {
    matches!(ch, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

/// 按 UTF-8 lead byte 推断从 index 起一个字符占几个字节（截断到剩余长度）。
fn utf8_char_len(bytes: &[u8], index: usize) -> usize {
    let lead = bytes[index];
    let len = if lead < 0x80 {
        1
    } else if lead >= 0xf0 {
        4
    } else if lead >= 0xe0 {
        3
    } else if lead >= 0xc0 {
        2
    } else {
        1
    };
    len.min(bytes.len() - index)
}

/// 跳过 %union body 里的注释 / 字符串 / 字符字面量。
///
/// %union 的成员声明原样贴进生成代码，生成期只做括号配平与成员名提取，
/// 所以这些「内部可能带括号」的片段必须整体跳过，否则注释里的方括号会把
/// 括号计数带偏。
///
/// 返回跳过后的下标；没有可跳过内容时返回原下标。
pub fn skip_c_trivia(text: &[u8], index: usize) -> usize {
    let size = text.len();
    if text[index] == b'/' && index + 1 < size && text[index + 1] == b'/' {
        let mut cursor = index + 2;
        while cursor < size && text[cursor] != b'\n' {
            cursor += 1;
        }
        return cursor;
    }
    if text[index] == b'/' && index + 1 < size && text[index + 1] == b'*' {
        let mut cursor = index + 2;
        while cursor + 1 < size && !(text[cursor] == b'*' && text[cursor + 1] == b'/') {
            cursor += 1;
        }
        return (cursor + 2).min(size);
    }
    if text[index] == b'"' || text[index] == b'\'' {
        let quote = text[index];
        let mut cursor = index + 1;
        while cursor < size {
            if text[cursor] == b'\\' {
                cursor += 2;
                continue;
            }
            if text[cursor] == quote {
                return cursor + 1;
            }
            cursor += 1;
        }
        return size;
    }
    index
}

/// 括号配平扫描：返回与 openIndex 处 `{` 匹配的 `}` 的位置。
///
/// braces / brackets / parens 三层计数，注释、字符串与字符字面量整体跳过。
/// 中途出现不配平的闭括号时返回错误说明；扫到文件结束都没等到 `}` 时
/// 返回 `Ok(None)`（由调用方决定怎么报错）。
pub fn find_union_close(text: &str, open_index: usize) -> std::result::Result<Option<usize>, String> {
    let bytes = text.as_bytes();
    let mut braces = 0usize;
    let mut brackets = 0usize;
    let mut parens = 0usize;
    let mut index = open_index + 1;
    while index < bytes.len() {
        let skipped = skip_c_trivia(bytes, index);
        if skipped != index {
            index = skipped;
            continue;
        }
        let ch = bytes[index];
        if ch == b'{' {
            braces += 1;
        } else if ch == b'[' {
            brackets += 1;
        } else if ch == b'(' {
            parens += 1;
        } else if ch == b'}' {
            if braces == 0 && brackets == 0 && parens == 0 {
                return Ok(Some(index));
            }
            if braces == 0 {
                return Err(format!(
                    "%union 的括号不配平：位置 {} 处的 }} 之前还有没闭合的方括号 / 圆括号，%union 的结束标记被挡住了",
                    index
                ));
            }
            braces -= 1;
        } else if ch == b']' {
            if brackets == 0 {
                return Err(format!(
                    "%union 的括号不配平：位置 {} 处的 ] 没有匹配的开括号",
                    index
                ));
            }
            brackets -= 1;
        } else if ch == b')' {
            if parens == 0 {
                return Err(format!(
                    "%union 的括号不配平：位置 {} 处的 ) 没有匹配的开括号",
                    index
                ));
            }
            parens -= 1;
        }
        index += 1;
    }
    Ok(None)
}

/// 把 %union body 按顶层分号切成一个个成员段落。
///
/// 只有三种括号深度都为 0 时的 `;` 才是成员分隔符，顶层逗号直接报错
/// （一个成员段落里只允许一个声明符）。
///
/// * `body`：%union 的花括号之间原文。
/// * `base_offset`：body 首字符在全文里的下标（用于报错定位）。
///
/// 返回成员段落列表（已去掉首尾空白，空段落被丢弃）。
pub fn split_union_members(body: &str, base_offset: usize) -> std::result::Result<Vec<String>, String> {
    let bytes = body.as_bytes();
    let mut members: Vec<String> = Vec::new();
    let mut braces = 0usize;
    let mut brackets = 0usize;
    let mut parens = 0usize;
    let mut start = 0usize;
    let mut has_content = false;
    let mut index = 0usize;
    while index < bytes.len() {
        let skipped = skip_c_trivia(bytes, index);
        if skipped != index {
            index = skipped;
            continue;
        }
        let ch = bytes[index];
        if ch == b'{' {
            braces += 1;
        } else if ch == b'[' {
            brackets += 1;
        } else if ch == b'(' {
            parens += 1;
        } else if ch == b'}' {
            if braces == 0 {
                return Err(format!(
                    "%union 的括号不配平：位置 {} 处的 }} 没有匹配的开括号",
                    base_offset + index
                ));
            }
            braces -= 1;
        } else if ch == b']' {
            if brackets == 0 {
                return Err(format!(
                    "%union 的括号不配平：位置 {} 处的 ] 没有匹配的开括号",
                    base_offset + index
                ));
            }
            brackets -= 1;
        } else if ch == b')' {
            if parens == 0 {
                return Err(format!(
                    "%union 的括号不配平：位置 {} 处的 ) 没有匹配的开括号",
                    base_offset + index
                ));
            }
            parens -= 1;
        } else if ch == b';' && braces == 0 && brackets == 0 && parens == 0 {
            let segment = strip(&body[start..index]);
            if !segment.is_empty() {
                members.push(segment.to_string());
            }
            has_content = false;
            start = index + 1;
            index += 1;
            continue;
        } else if ch == b',' && braces == 0 && brackets == 0 && parens == 0 {
            return Err(format!(
                "%union 的成员请逐个声明（一段只能有一个声明符），位置 {} 处出现了顶层逗号：{}",
                base_offset + index,
                python_repr(strip(&body[start..index]))
            ));
        }
        if !is_space_byte(ch) {
            has_content = true;
        }
        index += 1;
    }
    if braces != 0 || brackets != 0 || parens != 0 {
        return Err(format!(
            "%union 的括号不配平：从位置 {} 起有没闭合的括号，请检查成员声明",
            base_offset
        ));
    }
    if has_content {
        return Err(format!(
            "最后一段成员缺少分号：{}",
            python_repr(strip(&body[start..]))
        ));
    }
    Ok(members)
}

/// 从一个 %union 成员段落里提取成员名。
///
/// 只做尾部扫描，不解析 C 声明符：先按需丢掉尾部的数组下标 / 函数指针参数
/// 列表，再取最后一段连续标识符。看不出来就是不清楚的声明符，报错时把原文
/// 附上并提示用 typedef 简化。
///
/// * `segment`：成员段落原文（已去掉结尾分号）。
/// * `ordinal`：该段落是第几个成员（从 1 开始，仅用于报错）。
#[allow(unused_assignments)] // 忠实移植 C++ 的控制流，先赋初值再覆盖
    pub fn extract_union_member_name(segment: &str, ordinal: usize) -> std::result::Result<String, String> {
    let tail_hint = || {
        format!(
            "第 {} 个成员 '{}' 里提取不出成员名，请确认它是「类型 成员名」形式；声明符太绕时建议先用 typedef 起个名字再作为成员类型",
            ordinal, segment
        )
    };
    let mut text = strip(segment).to_string();
    let bytes = text.as_bytes();
    // 位域：<声明> : <宽度>，宽度不参与成员名提取
    if let Some(&last) = bytes.last() {
        if is_digit(last) {
            let mut cursor = text.len();
            while cursor > 0 && is_id_part(bytes[cursor - 1]) {
                cursor -= 1;
            }
            let width = &text[cursor..];
            let mut probe = cursor;
            while probe > 0 && is_space_byte(bytes[probe - 1]) {
                probe -= 1;
            }
            if probe > 0 && bytes[probe - 1] == b':' && !width.is_empty() {
                text = strip(&text[..probe - 1]).to_string();
            }
        }
    }
    // 尾部的数组下标 / 函数指针参数列表
    let mut progressed = true;
    while progressed {
        progressed = false;
        if text.is_empty() {
            break;
        }
        let tail = *text.as_bytes().last().unwrap_or(&b'\0');
        if tail != b']' && tail != b')' {
            break;
        }
        let open = if tail == b']' { b'[' } else { b'(' };
        let bytes = text.as_bytes();
        let mut depth = 0usize;
        let mut cursor = text.len();
        while cursor > 0 {
            let ch = bytes[cursor - 1];
            if ch == tail {
                depth += 1;
            } else if ch == open {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            cursor -= 1;
        }
        if depth != 0 {
            return Err(format!("{}（尾部括号不配平）", tail_hint()));
        }
        let before = strip(&text[..cursor - 1]);
        let suffix = !before.is_empty()
            && (before.as_bytes().last() == Some(&b')') || before.as_bytes().last() == Some(&b']'));
        if suffix {
            // 这一对括号只是后缀（参数列表 / 函数指针数组维度），成员名在
            // 前面的声明符里，继续往前剥。
            text = before.to_string();
        } else if tail == b')' {
            // 函数指针成员：成员名在这一对括号里面（如 int (*fn)）
            text = strip(&text[cursor..text.len() - 1]).to_string();
        } else {
            text = before.to_string();
        }
        progressed = true;
    }
    let bytes = text.as_bytes();
    let mut cursor = text.len();
    while cursor > 0 && is_id_part(bytes[cursor - 1]) {
        cursor -= 1;
    }
    let name = &text[cursor..];
    if name.is_empty() || is_digit(name.as_bytes()[0]) {
        return Err(tail_hint());
    }
    Ok(name.to_string())
}

/// 去掉引号并还原 .gram 字符串字面量里的转义。
///
/// `\n` `\r` `\t` `\v` `\f` `\b`（空白通配符，见
/// [`BLANK_WILDCARD_CHAR`]）`\0` `\\` `\"` `\'` 之外的原样保留。
pub fn decode_string_literal(text: &str) -> String {
    let body = if text.len() >= 2 { &text[1..text.len() - 1] } else { "" };
    let bytes = body.as_bytes();
    let mut result: Vec<u8> = Vec::with_capacity(body.len());
    let mut index = 0usize;
    while index < bytes.len() {
        let ch = bytes[index];
        if ch == b'\\' && index + 1 < bytes.len() {
            let next = bytes[index + 1];
            if next < 0x80 {
                let mapped: u8 = match next {
                    b'n' => b'\n',
                    b'r' => b'\r',
                    b't' => b'\t',
                    b'v' => 0x0b,
                    b'f' => 0x0c,
                    // \b：空白通配（匹配任意一个空白字符）
                    b'b' => BLANK_WILDCARD_CHAR as u8,
                    b'0' => 0,
                    b'\\' => b'\\',
                    b'"' => b'"',
                    b'\'' => b'\'',
                    other => other,
                };
                result.push(mapped);
                index += 2;
                continue;
            }
            // 转义后跟多字节字符：整体复制该字符（与 C++ 逐字节拷贝结果一致）
            let ch_len = utf8_char_len(bytes, index + 1);
            result.extend_from_slice(&bytes[index + 1..index + 1 + ch_len]);
            index += 1 + ch_len;
            continue;
        }
        if ch < 0x80 {
            result.push(ch);
            index += 1;
        } else {
            let ch_len = utf8_char_len(bytes, index);
            result.extend_from_slice(&bytes[index..index + ch_len]);
            index += ch_len;
        }
    }
    String::from_utf8(result).unwrap_or_default()
}

/// 去掉引号并还原正则字面量：只还原 `\\` `\"` `\'` 三种，
/// 其余转义（`\d`、`\*` ……）原样交给正则解析器。
pub fn decode_regex_literal(text: &str) -> String {
    let body = if text.len() >= 2 { &text[1..text.len() - 1] } else { "" };
    let bytes = body.as_bytes();
    let mut result: Vec<u8> = Vec::with_capacity(body.len());
    let mut index = 0usize;
    while index < bytes.len() {
        let ch = bytes[index];
        if ch == b'\\' && index + 1 < bytes.len() {
            let next = bytes[index + 1];
            if next == b'"' || next == b'\'' || next == b'\\' {
                result.push(next);
                index += 2;
                continue;
            }
        }
        result.push(ch);
        index += 1;
    }
    String::from_utf8(result).unwrap_or_default()
}

/// 把 `"a|b|c"` 形式的 define 字面量按管道切成候选分支。
///
/// 语法糖：整个字面量只由管道符组成（`"|"` / `"||"` / ……）时，管道符是
/// 字面值而不是候选分隔符——整体当成一个候选返回。
///
/// `what` 只用于报错信息里指明是哪个指令（如 `%define` / `%space`）。
pub fn split_define_literal(text: &str, what: &str) -> std::result::Result<Vec<String>, String> {
    let body = if text.len() >= 2 { &text[1..text.len() - 1] } else { "" };
    // 语法糖：只要 body 非空且每个字符都是 '|'，就整体当成一个候选
    if !body.is_empty() && body.bytes().all(|ch| ch == b'|') {
        return Ok(vec![body.to_string()]);
    }
    let bytes = body.as_bytes();
    let mut branches: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut index = 0usize;
    while index < bytes.len() {
        let ch = bytes[index];
        if ch == b'\\' {
            if index + 1 >= bytes.len() {
                return Err(format!("{} 字面量末尾存在孤立转义符", what));
            }
            let next = bytes[index + 1];
            if next < 0x80 {
                let mapped: u8 = match next {
                    b'n' => b'\n',
                    b'r' => b'\r',
                    b't' => b'\t',
                    b'v' => 0x0b,
                    b'f' => 0x0c,
                    // \b：空白通配（匹配任意一个空白字符）
                    b'b' => BLANK_WILDCARD_CHAR as u8,
                    b'0' => 0,
                    b'\\' => b'\\',
                    b'"' => b'"',
                    b'|' => b'|',
                    other => other,
                };
                current.push(mapped as char);
                index += 2;
                continue;
            }
            // 转义后跟多字节字符：整体复制该字符
            let start = index + 1;
            let ch_len = utf8_char_len(bytes, start);
            current.push_str(&body[start..start + ch_len]);
            index = start + ch_len;
            continue;
        }
        if ch == b'|' {
            if current.is_empty() {
                return Err(format!("{} 不允许空分支", what));
            }
            branches.push(std::mem::take(&mut current));
        } else if ch < 0x80 {
            current.push(ch as char);
        } else {
            let ch_len = utf8_char_len(bytes, index);
            current.push_str(&body[index..index + ch_len]);
            index += ch_len;
            continue;
        }
        index += 1;
    }
    if current.is_empty() {
        return Err(format!("{} 不允许空分支", what));
    }
    branches.push(current);
    let unique: BTreeSet<&String> = branches.iter().collect();
    if unique.len() != branches.len() {
        return Err(format!("{} 内存在重复字面量", what));
    }
    Ok(branches)
}

/// 公开加载 API（GrammarLoader 与文件级 %include 展开）。
pub mod api;

pub use api::GrammarLoader;

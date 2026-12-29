//! `.gram` 文法文档模型与分析：给编辑器用的容错扫描 + 诊断 / 悬停 / 补全 /
//! 跳转 / 大纲 / 语义高亮 / 保守格式化 / 快速修复。
//!
//! 这一层**不生成解析器**，只是把一份 `.gram` 读成编辑器能消费的结构；真正的生成
//! 过程在 `crate::grammar_loader` 与 `crate::analysis` 里。之所以另写一套容错扫描，
//! 是因为编辑器里的文本随时是「写了一半」的状态，而生成路径必须假设输入完整。

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use super::json::utf8_length;
use super::types::{
    CodeAction, CompletionItem, Diagnostic, HoverResult, Position, Range, SemanticToken, Severity,
    SymbolInfo, TextEdit,
};

// ---------------------------------------------------------------------------
// 小工具
// ---------------------------------------------------------------------------

/// 空白判定：与生成器的扫描口径一致（不含 `\v`、`\f`）。
fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\r' | b'\n')
}

/// 标识符首字符：ASCII 字母或下划线。
fn ident_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_'
}

/// 标识符后续字符：允许 `.` 与 `$`（与生成器同一套名字规则）。
fn ident_part(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'$')
}

/// 去掉首尾空白。
fn trim(text: &str) -> &str {
    text.trim_matches(|ch: char| matches!(ch, ' ' | '\t' | '\r' | '\n'))
}

/// 一个 UTF-8 首字节在 UTF-16 里占几个代码单元（非 BMP 是代理对，算 2）。
fn utf16_units(first: u8) -> usize {
    match first {
        0x00..=0x7f => 1,
        0xc0..=0xdf => 1,
        0xe0..=0xef => 1,
        // 4 字节 UTF-8 → 非 BMP → UTF-16 里是代理对。
        _ => 2,
    }
}

// ---------------------------------------------------------------------------
// 容错扫描：把原文切成带位置的原始 token
// ---------------------------------------------------------------------------

/// 原始 token 的种类。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Raw {
    /// `%指令`。
    Directive,
    /// 标识符。
    Ident,
    /// 字符串（`text` 里是去掉引号的正文）。
    String,
    /// 数字。
    Number,
    /// 注释（`//` 或 `/* */`）。
    Comment,
    /// 代码块：`%code … %endcode`、语义动作 `{ … }`、`%{{ … }}%` 等。
    Code,
    /// `:=`。
    Assign,
    /// `$1` / `$$` 这类语义值引用。
    Dollar,
    /// `%token <成员>` 的 `<成员>`。
    Member,
    /// 其他单字符标点。
    Punct,
}

/// 一个原始 token。
#[derive(Clone, Debug)]
struct RawToken {
    kind: Raw,
    text: String,
    range: Range,
    /// 是不是本行的第一个非空白 token。
    first_on_line: bool,
}

/// 扫描结果。
#[derive(Clone, Debug, Default)]
struct ScanResult {
    tokens: Vec<RawToken>,
    diagnostics: Vec<Diagnostic>,
}

/// 一个按 UTF-8 序列前进、同时维护行号与 UTF-16 列的游标。
///
/// 列必须按 **UTF-16 代码单元** 计（LSP 的约定），所以不能直接数字节，也不能数
/// Unicode 标量：非 BMP 字符要算 2 列。
struct Cursor<'a> {
    text: &'a str,
    bytes: &'a [u8],
    index: usize,
    line: usize,
    column: usize,
}

impl<'a> Cursor<'a> {
    /// 用文本构造词法游标，行列计数均从 0 开始。
    fn new(text: &'a str) -> Self {
        Cursor {
            text,
            bytes: text.as_bytes(),
            index: 0,
            line: 0,
            column: 0,
        }
    }

    /// 游标是否已到文本末尾。
    fn eof(&self) -> bool {
        self.index >= self.bytes.len()
    }

    /// 向前看第 `ahead` 个字节；越界返回 0（调用方都只跟 ASCII 比，够用）。
    fn peek(&self, ahead: usize) -> u8 {
        self.bytes
            .get(self.index.saturating_add(ahead))
            .copied()
            .unwrap_or(0)
    }

    /// 前进一个字符（多字节字符整体前进），返回它的首字节。
    fn get(&mut self) -> u8 {
        let Some(&first) = self.bytes.get(self.index) else {
            return 0;
        };
        if first == b'\n' {
            self.index = self.index.saturating_add(1);
            self.line = self.line.saturating_add(1);
            self.column = 0;
            return b'\n';
        }
        self.index = self
            .index
            .saturating_add(utf8_length(first))
            .min(self.bytes.len());
        self.column = self.column.saturating_add(utf16_units(first));
        first
    }

    /// 前进 `count` 个字符。
    fn advance(&mut self, count: usize) {
        for _ in 0..count {
            if self.eof() {
                break;
            }
            self.get();
        }
    }

    /// 前进到指定字节偏移（偏移必须不小于当前偏移）。
    fn advance_to(&mut self, offset: usize) {
        while self.index < offset && !self.eof() {
            self.get();
        }
    }

    /// 返回游标当前所处的行列位置。
    fn position(&self) -> Position {
        Position::new(self.line, self.column)
    }

    /// 返回游标当前的字节偏移。
    fn offset(&self) -> usize {
        self.index
    }

    /// 当前字节偏移往后的原文（`advance_to` 保证落在字符边界上）。
    fn slice(&self, from: usize, to: usize) -> &'a str {
        self.text.get(from..to).unwrap_or("")
    }
}

/// 从 `from` 开始找下一行行首：该行去掉空白后以 `marker` 开头时返回它的偏移。
fn find_marker_line(text: &str, from: usize, marker: &str) -> Option<usize> {
    // 每次按 `\n` 定位行尾；`from` 与 `line_end + 1` 都落在 UTF-8 字符边界上，
    // 仍用 `get` 兜底，避免调用方传入越界偏移时切片 panic。
    let bytes = text.as_bytes();
    let mut offset = from;
    while offset < bytes.len() {
        let rest = text.get(offset..)?;
        let line_end = rest
            .find('\n')
            .map(|index| offset.saturating_add(index))
            .unwrap_or(bytes.len());
        if text
            .get(offset..line_end)
            .is_some_and(|line| trim(line).starts_with(marker))
        {
            return Some(offset);
        }
        offset = line_end.saturating_add(1);
    }
    None
}

/// 段标记后面的尾巴是不是 `include "路径"`。
///
/// 与生成器同一套写法：`include` 与路径之间可以空格、也可以写 `=`，路径用单引号或
/// 双引号都行（`%code include "user.h"` / `%epilogue include="epi.cpp"`）。命中时这一
/// 段的正文来自外部文件，**不需要** `%endcode` 之类的结束标记。
fn is_include_tail(tail: &str) -> bool {
    let bytes = tail.as_bytes();
    let keyword = b"include";
    if !bytes.starts_with(keyword) {
        return false;
    }
    let mut index = keyword.len();
    while index < bytes.len() && bytes[index] == b' ' {
        index += 1;
    }
    if index < bytes.len() && bytes[index] == b'=' {
        index += 1;
        while index < bytes.len() && bytes[index] == b' ' {
            index += 1;
        }
    }
    index < bytes.len() && matches!(bytes[index], b'"' | b'\'')
}

/// 容错扫描：注释、字符串、代码块与 `%指令` 都产出带位置的 token。
///
/// 不假设输入合法：没闭合的注释 / 字符串 / 段只记一条诊断，然后照常收尾。
fn scan_text(text: &str) -> ScanResult {
    let mut result = ScanResult::default();
    let mut cursor = Cursor::new(text);
    // 用 `usize::MAX` 当「还没有任何 token」的哨兵。
    let mut last_token_line = usize::MAX;
    let mut last_directive = String::new();

    /// 把一个原始 token 追加到扫描结果，并按需更新「本行首 token」信息。
    fn emit(
        result: &mut ScanResult,
        last_token_line: &mut usize,
        kind: Raw,
        range: Range,
        content: String,
    ) {
        let first_on_line = range.start.line != *last_token_line;
        if kind != Raw::Comment {
            *last_token_line = range.start.line;
        }
        result.tokens.push(RawToken {
            kind,
            text: content,
            range,
            first_on_line,
        });
    }

    /// 向扫描结果追加一条错误级诊断。
    fn error(result: &mut ScanResult, range: Range, code: &str, message: String) {
        result.diagnostics.push(Diagnostic {
            range,
            severity: Severity::Error,
            code: code.to_string(),
            message,
        });
    }

    // 主扫描按「注释 / 字符串 / 段与代码块 / 标识符与标点」分支推进游标；
    // 未闭合的结构只记一条诊断并收尾，不假设客户端给的是完整文法。
    while !cursor.eof() {
        let current = cursor.peek(0);
        if is_space(current) {
            cursor.get();
            continue;
        }
        let start = cursor.position();

        // 块注释 `/* … */`
        if current == b'/' && cursor.peek(1) == b'*' {
            cursor.advance(2);
            while !cursor.eof() && !(cursor.peek(0) == b'*' && cursor.peek(1) == b'/') {
                cursor.get();
            }
            let closed = !cursor.eof();
            if closed {
                cursor.advance(2);
            }
            let range = Range::new(start, cursor.position());
            emit(&mut result, &mut last_token_line, Raw::Comment, range, String::new());
            if !closed {
                error(
                    &mut result,
                    range,
                    "unterminated-comment",
                    "块注释没有闭合（缺少 */）".to_string(),
                );
            }
            continue;
        }
        // 行注释 `// …`
        if current == b'/' && cursor.peek(1) == b'/' {
            while !cursor.eof() && cursor.peek(0) != b'\n' {
                cursor.get();
            }
            let range = Range::new(start, cursor.position());
            emit(&mut result, &mut last_token_line, Raw::Comment, range, String::new());
            continue;
        }
        // 字符串：正文按原始字节整段收，中文不会被截断
        if current == b'"' {
            let mut value = String::new();
            cursor.get();
            let mut closed = false;
            while !cursor.eof() {
                let peeked = cursor.peek(0);
                if peeked == b'\\' && cursor.peek(1) != 0 {
                    cursor.get(); // 反斜杠本身不要，只留下被转义的那个字符
                    let from = cursor.offset();
                    cursor.get();
                    value.push_str(cursor.slice(from, cursor.offset()));
                    continue;
                }
                if peeked == b'"' {
                    cursor.get();
                    closed = true;
                    break;
                }
                let from = cursor.offset();
                cursor.get();
                value.push_str(cursor.slice(from, cursor.offset()));
            }
            let range = Range::new(start, cursor.position());
            emit(&mut result, &mut last_token_line, Raw::String, range, value);
            if !closed {
                error(
                    &mut result,
                    range,
                    "unterminated-string",
                    "字符串没有闭合（缺少 \"）".to_string(),
                );
            }
            continue;
        }
        // 已禁用的 `%{{ … }}%`：收成一个 Code token 并报错
        if current == b'%' && cursor.peek(1) == b'{' && cursor.peek(2) == b'{' {
            cursor.advance(3);
            let marker = text
                .get(cursor.offset()..)
                .and_then(|rest| rest.find("}}%"))
                .map(|i| cursor.offset().saturating_add(i));
            let closed = marker.is_some();
            cursor.advance_to(marker.unwrap_or(text.len()));
            if closed {
                cursor.advance(3);
            }
            let range = Range::new(start, cursor.position());
            emit(&mut result, &mut last_token_line, Raw::Code, range, "%{{".to_string());
            error(
                &mut result,
                range,
                "disabled-user-code",
                "%{{ ... }}% 语法已禁用；请改用 %code ... %endcode".to_string(),
            );
            continue;
        }
        if current == b'%' {
            if !ident_start(cursor.peek(1)) {
                cursor.get();
                let range = Range::new(start, cursor.position());
                emit(&mut result, &mut last_token_line, Raw::Punct, range, "%".to_string());
                continue;
            }
            cursor.get();
            let mut name = String::new();
            while !cursor.eof() && ident_part(cursor.peek(0)) {
                name.push(cursor.get() as char);
            }
            let directive = format!("%{name}");
            let range = Range::new(start, cursor.position());
            emit(
                &mut result,
                &mut last_token_line,
                Raw::Directive,
                range,
                directive.clone(),
            );
            last_directive = directive.clone();

            // 段标记可以带 `include "路径"`：正文在外部文件里，本行收成一个 Code
            // token 就结束（不找结束标记，也不把 include 那截当文法文本扫）。
            let line_end = text
                .get(cursor.offset()..)
                .and_then(|rest| rest.find('\n'))
                .map(|index| cursor.offset().saturating_add(index))
                .unwrap_or(text.len());
            let tail = text
                .get(cursor.offset()..line_end)
                .map(trim)
                .unwrap_or("");
            if matches!(
                directive.as_str(),
                "%code" | "%class_body" | "%main" | "%epilogue" | "%postlex" | "%posttokens"
            ) && is_include_tail(tail)
            {
                cursor.advance_to(line_end);
                let range = Range::new(start, cursor.position());
                emit(&mut result, &mut last_token_line, Raw::Code, range, directive);
                continue;
            }
            // 段标记：正文原样收集成一个 Code token（不解析里面的内容）。
            if matches!(
                directive.as_str(),
                "%code" | "%class_body" | "%postlex" | "%posttokens"
            ) {
                let terminator = match directive.as_str() {
                    "%posttokens" => "%endposttokens",
                    "%postlex" => "%endpostlex",
                    "%code" => "%endcode",
                    _ => "%endbody",
                };
                let body_start = cursor.offset();
                match find_marker_line(text, body_start, terminator) {
                    Some(marker) => {
                        cursor.advance_to(marker);
                        let range = Range::new(start, cursor.position());
                        emit(&mut result, &mut last_token_line, Raw::Code, range, directive);
                    }
                    None => {
                        cursor.advance_to(text.len());
                        let range = Range::new(start, cursor.position());
                        emit(
                            &mut result,
                            &mut last_token_line,
                            Raw::Code,
                            range,
                            directive.clone(),
                        );
                        error(
                            &mut result,
                            range,
                            "unterminated-section",
                            format!("{directive} 段缺少结束标记 {terminator}"),
                        );
                    }
                }
                continue;
            }
            if directive == "%main" || directive == "%epilogue" {
                let body_start = cursor.offset();
                let mut marker: Option<usize> = None;
                for candidate in [
                    "%main",
                    "%epilogue",
                    "%code",
                    "%class_body",
                    "%postlex",
                    "%posttokens",
                ] {
                    if let Some(found) = find_marker_line(text, body_start, candidate) {
                        marker = Some(match marker {
                            Some(existing) if existing <= found => existing,
                            _ => found,
                        });
                    }
                }
                cursor.advance_to(marker.unwrap_or(text.len()));
                let range = Range::new(start, cursor.position());
                emit(&mut result, &mut last_token_line, Raw::Code, range, directive);
                continue;
            }
            continue;
        }
        // 语义动作 `{ … }`：按大括号配对收成一个 Code token
        if current == b'{' {
            let mut depth: i32 = 0;
            loop {
                let ch = cursor.get();
                if ch == b'{' {
                    depth = depth.saturating_add(1);
                } else if ch == b'}' {
                    depth = depth.saturating_sub(1);
                } else if ch == b'"' || ch == b'\'' {
                    let quote = ch;
                    while !cursor.eof() && cursor.peek(0) != quote && cursor.peek(0) != b'\n' {
                        if cursor.peek(0) == b'\\' {
                            cursor.get();
                        }
                        cursor.get();
                    }
                    if cursor.peek(0) == quote {
                        cursor.get();
                    }
                }
                if cursor.eof() || depth <= 0 {
                    break;
                }
            }
            let range = Range::new(start, cursor.position());
            emit(&mut result, &mut last_token_line, Raw::Code, range, "{".to_string());
            if depth > 0 {
                error(
                    &mut result,
                    range,
                    "unterminated-action",
                    "语义动作的 { 没有配对（缺少 }）".to_string(),
                );
            }
            continue;
        }
        // `%token <成员>` / `%type <成员>` / `%destructor <成员>`
        if current == b'<'
            && matches!(
                last_directive.as_str(),
                "%token" | "%type" | "%destructor"
            )
        {
            cursor.get();
            let mut member = String::new();
            while !cursor.eof() && cursor.peek(0) != b'>' && cursor.peek(0) != b'\n' {
                let from = cursor.offset();
                cursor.get();
                member.push_str(cursor.slice(from, cursor.offset()));
            }
            if cursor.peek(0) == b'>' {
                cursor.get();
            }
            let range = Range::new(start, cursor.position());
            emit(&mut result, &mut last_token_line, Raw::Member, range, member);
            continue;
        }
        if current == b':' && cursor.peek(1) == b'=' {
            cursor.advance(2);
            let range = Range::new(start, cursor.position());
            emit(&mut result, &mut last_token_line, Raw::Assign, range, ":=".to_string());
            continue;
        }
        if current == b'$' {
            cursor.get();
            let mut name = String::from("$");
            while !cursor.eof() && ident_part(cursor.peek(0)) {
                name.push(cursor.get() as char);
            }
            let range = Range::new(start, cursor.position());
            emit(&mut result, &mut last_token_line, Raw::Dollar, range, name);
            continue;
        }
        if ident_start(current) {
            let mut name = String::new();
            while !cursor.eof() && ident_part(cursor.peek(0)) {
                name.push(cursor.get() as char);
            }
            let range = Range::new(start, cursor.position());
            emit(&mut result, &mut last_token_line, Raw::Ident, range, name);
            continue;
        }
        if current.is_ascii_digit() {
            // 与 C++ 版一致：数字收十六进制字符（`0x1f`、以及 `123abc` 这种写坏的
            // 情况都整段吃掉），免得它们散成一堆标点。
            let mut number = String::new();
            while !cursor.eof() && cursor.peek(0).is_ascii_hexdigit() {
                number.push(cursor.get() as char);
            }
            let range = Range::new(start, cursor.position());
            emit(&mut result, &mut last_token_line, Raw::Number, range, number);
            continue;
        }
        cursor.get();
        let range = Range::new(start, cursor.position());
        emit(
            &mut result,
            &mut last_token_line,
            Raw::Punct,
            range,
            (current as char).to_string(),
        );
    }
    result
}

// ---------------------------------------------------------------------------
// 指令说明表（补全与悬停共用）
// ---------------------------------------------------------------------------

/// 指令 → 说明。顺序就是行首补全里的顺序，所以按功能分组排，不要随手插。
const DIRECTIVE_DOCS: &[(&str, &str)] = &[
    ("%token", "声明 Token：`%token NAME`、`%token NAME \"字面量\"`、`%token regex NAME \"正则\"`；可写 `%token <成员> NAME`；`%token NAME include \"表.csv\"` 从 CSV 追加字面量别名"),
    ("%define", "固定字符串 Token（等价 `%token NAME \"字面量\"`），多个候选用 | 分隔"),
    ("%regex", "用正则定义 Token：`%regex NAME \"正则\"`"),
    ("%space", "取 Token 前跳过的空白字符集，缺省 \"\\b\"（全部空白）"),
    ("%start", "起始非终结符，缺省取第一条规则的左部"),
    ("%example", "生成文档里的示例输入：`%example \"符合本文法的文本\"`；支持字符串转义，最多一次"),
    ("%mode", "生成模式：ll1 / lr0 / slr / lalr / lr1 / ielr / lrk / lalrk / slrk / llk / ll0 / glr / earley / cyk / dd / lex，缺省 ielr"),
    ("%lookahead", "展望符长度 k（lrk / lalrk / slrk / llk / ll0 有效）"),
    ("%teach", "打开教学模式（等价命令行 --teach）"),
    ("%mermaid", "生成 Mermaid 状态机图（等价命令行 --mermaid）"),
    ("%glr_max_results", "GLR 一次解析最多缓存几个结果（1..4096，缺省 16；只对 %mode glr 有意义）"),
    ("%lang", "产物语言：c / rust / report，缺省 rust"),
    ("%package", "Rust 模块路径（只对 --lang rust 有效）"),
    ("%import", "Rust use 声明（只对 --lang rust 有效，可重复）"),
    ("%class_body", "段标记：正文原样插进解析器类内部（用 %endbody 收尾）"),
    ("%endbody", "结束 %class_body 段（单独成行，正文不解析）"),
    ("%namespace", "已废弃（原 C++17 专用），当前后端忽略"),
    ("%prefix", "C99 产物的公开符号前缀（等价命令行 --prefix；不能以 Parser / PARSER 开头）"),
    ("%value_type", "语义值类型（生成器补 typedef … ParserValue_T;）"),
    ("%code", "用户代码段，用 %endcode 收尾"),
    ("%endcode", "结束 %code 段（单独成行，正文不解析）"),
    ("%postlex", "词法后处理代码，每个成功匹配的 Token 执行一次，以 %endpostlex 收尾"),
    ("%endpostlex", "结束 %postlex 段（单独成行）"),
    ("%posttokens", "整批 Token 后处理；用 %endposttokens 收尾，或写 %posttokens include \"文件\""),
    ("%endposttokens", "结束 %posttokens 段（单独成行）"),
    ("%union", "语义值联合体，配合 %type / %token <成员> 使用"),
    ("%type", "给非终结符绑定 %union 成员：`%type <成员> a b`"),
    ("%destructor", "给 %union 成员登记清理代码：`%destructor <成员> { … }`"),
    ("%max_stack_depth", "分析栈深度上限（1..65535，缺省 64）"),
    ("%max_errors", "一次解析最多报几条错（1..4096，缺省 8）"),
    ("%error_recovery_tokens", "错误恢复后静默几个 Token（0..4096，缺省 3）"),
    ("%sync", "错误恢复的同步锚点 Token（必须是已声明的 Token）"),
    ("%error_context", "错误里多一段「出错行原文 + ^」"),
    ("%empty", "空产生式（等价右部什么都不写）"),
    ("%if", "条件编译：%if / %elif / %else / %endif，按 --define 决定"),
    ("%elif", "条件编译分支（配合 %if）"),
    ("%else", "条件编译分支（配合 %if）"),
    ("%endif", "结束条件编译"),
    ("%epilogue", "段标记：正文贴到产物末尾"),
    ("%main", "段标记：正文替换产物的 demo main"),
    ("%tree", "生成通用语法树 API（%mode lex 下忽略）"),
    ("%left", "声明 Token 左结合与优先级（行内自左向右递增）"),
    ("%right", "声明 Token 右结合与优先级"),
    ("%nonassoc", "声明 Token 不可结合"),
    ("%prec", "写在产生式右部末尾，覆盖该产生式的优先级来源"),
    ("%expect", "允许保留 N 个未消解的移入/归约冲突"),
    ("%identifier", "声明标识符正则，生成标识符识别与关键字查表接口"),
    ("%commit", "把「识别但不进语法层」的文本收进容器：%commit [类型] \"模式\" / %commit skip \"模式\""),
    ("%trivia", "跳过匹配片段；%trivia keep 保留注释原文及源位置"),
    ("%copy", "把文法目录下的文件/目录拷进产物：%copy [file|dir] 路径"),
    ("%build_files", "是否导出工程构建文件（Makefile / CMakeLists.txt）：%build_files on / off，只能声明一次"),
    ("%naming_style", "C/C++ 产物的命名风格：legacy（默认）或 snake_case，命令行 --naming-style 优先。"),
    ("%lexer", "词法引擎指令：只接受 %lexer dfa（Rust 词法器固定用生成期 DFA）"),
    ("%include", "文件级包含：把被引 .gram 的内容内联进来，`%include \"路径\"`（也接受 `%include='路径'` 与单引号，必须单独成行）。相对路径按包含它的文件所在目录解析，支持递归与循环检测；%code / %class_body / %epilogue / %main 段内不展开。内联后报错行号指向拼接后的文本"),
];

/// 全部 `%mode` 取值名（补全用），顺序固定。
const MODE_NAMES: &[&str] = &[
    "ll1", "lr0", "slr", "lalr", "lr1", "ielr", "lrk", "lalrk", "slrk", "llk", "ll0", "glr",
    "earley", "cyk", "dd", "lex",
];

/// 全部 `--lang` 目标语言名（补全用），顺序固定。
const LANGUAGE_NAMES: &[&str] = &[
    "c", "rust", "report",
];

/// 查一条指令的说明；不认识的指令返回空串。
fn directive_detail(name: &str) -> &'static str {
    DIRECTIVE_DOCS
        .iter()
        .find(|(key, _)| *key == name)
        .map(|(_, detail)| *detail)
        .unwrap_or("")
}

/// 列出一个目录下可被 `%include` 引用的文法文件名（只取文件名，不带目录）。
///
/// 目录读不了就返回空列表——补全拿不到候选是常态，不该报错。
fn grammar_candidates(dir: &str) -> Vec<String> {
    let mut names = Vec::new();
    if dir.is_empty() {
        return names;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return names;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().map(|name| name.to_string_lossy().into_owned()) else {
            continue;
        };
        if name.len() > 5 && name.ends_with(".gram") {
            names.push(name);
        }
    }
    names.sort();
    names
}

// ---------------------------------------------------------------------------
// 文档模型
// ---------------------------------------------------------------------------

/// 一个声明出来的终结符（`%token` / `%define` / `%regex` / 优先级声明）。
#[derive(Clone, Debug)]
pub struct TokenDecl {
    /// Token 名。
    pub name: String,
    /// 正则或字面量原文（没有就是外部产生）。
    pub pattern: String,
    /// `alias "..."` 里的显示别名。
    pub alias: String,
    /// `%token <成员>` 的成员名。
    pub member: String,
    /// `%token NAME include "表.csv"` 里的 CSV 路径（没有就是空）。
    pub csv_path: String,
    /// 来自哪条指令。
    pub directive: String,
    /// 名字的位置（跳转目标）。
    pub range: Range,
    /// 是固定字面量。
    pub literal: bool,
}

/// 一条产生式（同名产生式只留一条，`alternatives` 记录候选数量）。
#[derive(Clone, Debug)]
pub struct RuleDecl {
    /// 产生式名（左部）。
    pub name: String,
    /// 左部名字的位置。
    pub range: Range,
    /// 出现过的行（0 基）。
    pub lines: Vec<usize>,
    /// 右部引用的位置。
    pub references: Vec<Range>,
    /// 候选数量。
    pub alternatives: i32,
    /// 是否带语义动作。
    pub has_action: bool,
    /// 是否被引用到（生成模型时填充）。
    pub used: bool,
}

/// 一条 `%指令`（保留原文参数，悬停与大纲用）。
#[derive(Clone, Debug)]
pub struct DirectiveDecl {
    /// 含 `%` 的指令名。
    pub name: String,
    /// 指令名位置。
    pub range: Range,
    /// 该行剩余文本（去掉注释）。
    pub argument: String,
}

/// 规则右部的一次引用（用于定义跳转、未声明符号检查与占用统计）。
#[derive(Clone, Debug)]
pub struct Reference {
    /// 所属产生式。
    pub from: String,
    /// 引用的名字或字面量。
    pub name: String,
    /// 引用位置。
    pub range: Range,
    /// 是 `"字面量"` 而不是标识符。
    pub literal: bool,
}

/// 可重命名的文法符号出现位置；不包含字符串、注释和语义代码。
#[derive(Clone, Debug)]
pub struct SymbolOccurrence {
    /// 符号名。
    pub name: String,
    /// UTF-16 区间。
    pub range: Range,
    /// 是否为声明。
    pub declaration: bool,
    /// `token` 或 `rule`。
    pub kind: String,
    /// 仅在没有显式声明时用作声明的优先级指令参数。
    pub priority: bool,
}

/// 解析一行是不是顶层的 `%include "路径"`。
///
/// 与生成器的 `parse_top_level_include` 同口径：允许 `%include='路径'` 与单引号，
/// 行尾不能有多余内容。
fn parse_include_line(raw_line: &str) -> Option<String> {
    let bytes = raw_line.as_bytes();
    let mut index = 0;
    while index < bytes.len() && matches!(bytes[index], b' ' | b'\t') {
        index += 1;
    }
    if !bytes.get(index..).is_some_and(|rest| rest.starts_with(b"%include")) {
        return None;
    }
    let mut cursor = index + "%include".len();
    while cursor < bytes.len() && matches!(bytes[cursor], b' ' | b'\t') {
        cursor += 1;
    }
    if cursor < bytes.len() && bytes[cursor] == b'=' {
        cursor += 1;
        while cursor < bytes.len() && matches!(bytes[cursor], b' ' | b'\t') {
            cursor += 1;
        }
    }
    let quote = *bytes.get(cursor)?;
    if quote != b'"' && quote != b'\'' {
        return None;
    }
    cursor = cursor.saturating_add(1);
    let rest = raw_line.get(cursor..)?;
    let end = rest.find(quote as char)?;
    // 行尾（除空白与 `\r`）不能有别的东西，否则这就不是一条纯 include 行。
    let after = rest.get(end.saturating_add(1)..)?;
    if !after.chars().all(|ch| matches!(ch, ' ' | '\t' | '\r')) {
        return None;
    }
    let value = rest.get(..end)?;
    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

/// 词法折叠：去掉 `.`，按需回退 `..`（不做磁盘访问，纯字符串层面）。
fn normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// 把一个可能跨行的 token 区间按行拆成单行语义 token。
///
/// LSP 的语义 token 用 `deltaLine / deltaStart / length` 编码，区间不能跨行；
/// 跨行区间会被编码端当成 `length = 0` 跳过，导致多行块注释、跨行语义动作这类
/// token 整块丢失高亮。这里按行切开：首行从起点列到行末，中间行取整行，末行
/// 从行首到终点列。行末列取该行真实 UTF-16 宽度，保证 `length` 为正。
fn push_token_lines(
    out: &mut Vec<SemanticToken>,
    line_widths: &[usize],
    range: Range,
    type_name: &str,
) {
    let width_at = |line: usize| -> usize {
        line_widths.get(line).copied().unwrap_or(0)
    };
    let start_line = range.start.line;
    let end_line = range.end.line;
    if start_line == end_line {
        // 单行：原样保留（长度必须为正）。
        if range.end.column > range.start.column {
            out.push(SemanticToken {
                range,
                type_name: type_name.to_string(),
            });
        }
        return;
    }
    for line in start_line..=end_line {
        let start_col = if line == start_line {
            range.start.column
        } else {
            0
        };
        let end_col = if line == end_line {
            range.end.column
        } else {
            width_at(line)
        };
        if end_col > start_col {
            out.push(SemanticToken {
                range: Range::new(Position::new(line, start_col), Position::new(line, end_col)),
                type_name: type_name.to_string(),
            });
        }
    }
}

/// `%include` 递归展开的最大层数；超过后静默截断，避免恶性包含链压爆调用栈。
const MAX_INCLUDE_DEPTH: usize = 32;

/// 一块文法文档：一次 [`GrammarDocument::set_text`] 会重扫并重算诊断。
#[derive(Clone, Debug, Default)]
pub struct GrammarDocument {
    scan: ScanResult,
    text: String,
    /// 文档所在目录（空串表示未知）；只给 `%include` 的路径补全与包含解析用。
    base_dir: String,
    /// `%include` 链上声明的 Token / 产生式名。
    included_tokens: BTreeSet<String>,
    included_rules: BTreeSet<String>,
    diagnostics: Vec<Diagnostic>,
    directives: Vec<DirectiveDecl>,
    tokens: Vec<TokenDecl>,
    rules: Vec<RuleDecl>,
    references: Vec<Reference>,
    start_name: String,
    start_range: Range,
    syncs: Vec<(String, Range)>,
    /// `%token` 行内关键字（`include` / `alias`）的出现位置。
    inline_keywords: Vec<Range>,
    rules_start: Position,
    directive_insert: Position,
}

impl GrammarDocument {
    /// 造一份空文档。
    pub fn new() -> Self {
        Self::default()
    }

    /// 记下当前文档所在目录（本地路径，不带结尾分隔符）。
    ///
    /// 只影响 `%include` 的路径补全与包含解析。传空串等价于「不知道在哪」。
    pub fn set_base_dir(&mut self, dir: impl Into<String>) {
        self.base_dir = dir.into();
    }

    /// 当前文档所在目录（空串表示未知）。
    pub fn base_dir(&self) -> &str {
        &self.base_dir
    }

    /// 换掉整份文档文本并重新扫描、重算诊断。
    ///
    /// # Panics
    /// 对任意文本（含未闭合注释、字符串、段标记与深层 `%include` 链）都不 panic；
    /// 残缺结构按诊断回落，包含展开有深度上限。
    pub fn set_text(&mut self, text: impl Into<String>) {
        let mut stack: Vec<String> = Vec::new();
        self.load_with_stack(text.into(), &mut stack);
    }

    /// 当前全文。
    pub fn text(&self) -> &str {
        &self.text
    }

    /// 被 `%include` 链引进来的文件里声明的 Token 名（含嵌套包含的）。
    pub fn included_tokens(&self) -> &BTreeSet<String> {
        &self.included_tokens
    }

    /// 被 `%include` 链引进来的文件里声明的产生式名。
    pub fn included_rules(&self) -> &BTreeSet<String> {
        &self.included_rules
    }

    /// 诊断列表：错误 / 警告 / 提示三级。
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }

    /// 文档里出现的 `%指令`。
    pub fn directives(&self) -> &[DirectiveDecl] {
        &self.directives
    }

    /// 声明出来的终结符。
    pub fn tokens(&self) -> &[TokenDecl] {
        &self.tokens
    }

    /// 产生式列表。
    pub fn rules(&self) -> &[RuleDecl] {
        &self.rules
    }

    /// 规则区（第一条规则）的起始位置；没有规则就是文件开头。
    pub fn rules_section_start(&self) -> Position {
        self.rules_start
    }

    /// 指令区结束（插入新指令的位置），快速修复用。
    pub fn directive_insert_position(&self) -> Position {
        self.directive_insert
    }

    /// 指令说明表（补全与悬停共用）。
    pub fn directive_table() -> &'static [(&'static str, &'static str)] {
        DIRECTIVE_DOCS
    }

    /// 全部 `%mode` 取值名。
    pub fn mode_names() -> &'static [&'static str] {
        MODE_NAMES
    }

    /// 全部 `--lang` 目标语言名。
    pub fn language_names() -> &'static [&'static str] {
        LANGUAGE_NAMES
    }

    /// 用新文本重建整份文档状态；`stack` 记录 `%include` 栈以阻断循环包含。
    fn load_with_stack(&mut self, text: String, stack: &mut Vec<String>) {
        // 顺序不能颠倒：先清掉上一份文档的全部派生状态，再收 `%include` 声明，
        // 然后容错扫描，最后在扫描结果上建模型并生成诊断。
        self.text = text;
        self.scan = ScanResult::default();
        self.diagnostics.clear();
        self.directives.clear();
        self.tokens.clear();
        self.rules.clear();
        self.references.clear();
        self.start_name.clear();
        self.syncs.clear();
        self.inline_keywords.clear();
        self.included_tokens.clear();
        self.included_rules.clear();
        self.rules_start = Position::default();
        self.directive_insert = Position::default();
        self.collect_includes(stack);
        self.scan = scan_text(&self.text);
        self.build_model();
    }

    /// 解析本文顶层 `%include "路径"`，递归读进被引文件，把里面声明的 Token 名与
    /// 产生式名收进集合。
    ///
    /// 被引文件的诊断不并进来——那由被引文件自己打开时报告；循环包含按「当前链上
    /// 已有这个路径」静默截断。
    fn collect_includes(&mut self, stack: &mut Vec<String>) {
        if self.base_dir.is_empty() || stack.len() >= MAX_INCLUDE_DEPTH {
            return;
        }
        let lines: Vec<&str> = self.text.split('\n').collect();
        for line in lines {
            let Some(relative) = parse_include_line(line) else {
                continue;
            };
            let raw = PathBuf::from(&relative);
            let resolved = if raw.is_relative() {
                normalize_path(&Path::new(&self.base_dir).join(&raw))
            } else {
                normalize_path(&raw)
            };
            // 循环包含用「规范路径」判断；canonicalize 失败（文件不存在）就退回折叠后的路径。
            let key = std::fs::canonicalize(&resolved)
                .unwrap_or_else(|_| resolved.clone())
                .to_string_lossy()
                .into_owned();
            if stack.contains(&key) {
                continue;
            }
            let Ok(bytes) = std::fs::read(&resolved) else {
                continue;
            };
            let content = String::from_utf8_lossy(&bytes).into_owned();
            let mut included = GrammarDocument::new();
            included.base_dir = resolved
                .parent()
                .map(|dir| dir.to_string_lossy().into_owned())
                .unwrap_or_default();
            stack.push(key);
            included.load_with_stack(content, stack);
            stack.pop();
            // 直接收名字：被引文件自己声明的 + 它又 include 进来的，合起来都算「已知」。
            for name in included.included_tokens.iter() {
                self.included_tokens.insert(name.clone());
            }
            for token in &included.tokens {
                self.included_tokens.insert(token.name.clone());
            }
            for rule in &included.rules {
                self.included_rules.insert(rule.name.clone());
            }
            for name in included.included_rules.iter() {
                self.included_rules.insert(name.clone());
            }
        }
    }

    /// 向文档追加一条指定级别的诊断。
    fn add_diagnostic(&mut self, range: Range, severity: Severity, code: &str, message: String) {
        self.diagnostics.push(Diagnostic {
            range,
            severity,
            code: code.to_string(),
            message,
        });
    }

    /// 按名字查找已声明的 token。
    fn find_token(&self, name: &str) -> Option<&TokenDecl> {
        self.tokens.iter().find(|token| token.name == name)
    }

    /// 按名字查找已声明的产生式。
    fn find_rule(&self, name: &str) -> Option<&RuleDecl> {
        self.rules.iter().find(|rule| rule.name == name)
    }

    /// 判断给定位置是否为内联关键字（用于抑制重复诊断）。
    fn is_inline_keyword(&self, range: Range) -> bool {
        self.inline_keywords.iter().any(|keyword| {
            keyword.start.line == range.start.line && keyword.start.column == range.start.column
        })
    }

    /// 在扫描结果之上建模型：合并同名产生式、汇总引用与占用、算出规则区与指令
    /// 插入位置，并生成诊断列表。
    fn build_model(&mut self) {
        // 第一段：继承扫描期诊断，逐条解析行首指令与 `Ident :=` 规则，
        // 同时收集声明、引用、%start / %sync 与插入位置。
        self.diagnostics
            .extend(self.scan.diagnostics.iter().cloned());

        let mut declared: BTreeSet<String> = BTreeSet::new();
        let mut tokens: Vec<TokenDecl> = Vec::new();
        let mut first_rule_line: Option<usize> = None;
        let mut mode_name = String::new();
        // 扫描结果的快照：后面要一边读 raw token 一边往模型里写，不能同时借用 self。
        let raw = self.scan.tokens.clone();

        for (i, token) in raw.iter().enumerate() {
            if token.kind == Raw::Directive && token.first_on_line {
                // 同行的参数拼成一段文本，供悬停与大纲显示。
                let mut argument = String::new();
                for next in raw.iter().skip(i + 1) {
                    if next.range.start.line != token.range.start.line || next.kind == Raw::Comment {
                        break;
                    }
                    if !argument.is_empty() {
                        argument.push(' ');
                    }
                    if next.kind == Raw::String {
                        argument.push('"');
                        argument.push_str(&next.text);
                        argument.push('"');
                    } else {
                        argument.push_str(&next.text);
                    }
                }
                self.directives.push(DirectiveDecl {
                    name: token.text.clone(),
                    range: token.range,
                    argument,
                });
                if directive_detail(&token.text).is_empty() {
                    self.add_diagnostic(
                        token.range,
                        Severity::Error,
                        "unknown-directive",
                        format!(
                            "不认识的指令 {}（完整指令表见 doc/07-grammar-usage.md）",
                            token.text
                        ),
                    );
                }
                let name = token.text.as_str();
                let collects = matches!(
                    name,
                    "%token" | "%define" | "%regex" | "%left" | "%right" | "%nonassoc"
                );
                if collects {
                    let mut member = String::new();
                    // 最近一次成功声明的 Token，供 `include "表.csv"` / `alias "显示名"` 回填。
                    let mut last_token: Option<usize> = None;
                    for (k, item) in raw.iter().enumerate().skip(i + 1) {
                        if item.range.start.line != token.range.start.line {
                            break;
                        }
                        if item.kind == Raw::Comment {
                            break;
                        }
                        if item.kind == Raw::Member {
                            member = item.text.clone();
                            continue;
                        }
                        if item.kind != Raw::Ident {
                            continue;
                        }
                        // `regex` 与 `include` 是 `%token` 的行内关键字，后一个词不是
                        // Token 名：它们后面紧跟的那段字符串是**关键字自己的参数**，
                        // 绝不能当成本行声明出来的固定字面量。
                        if name == "%token" && (item.text == "regex" || item.text == "include") {
                            self.inline_keywords.push(item.range);
                            // `include` 后面紧跟的字符串是 CSV 路径，记到最近声明的那个
                            // Token 上（`%token A B include "t.csv"` 绑的是 B，与生成器一致）。
                            // 那个 String token 下一轮会被 `kind != Ident` 跳过，不用手工
                            // 推进下标。
                            if item.text == "include" {
                                if let Some(next) = raw.get(k + 1) {
                                    if next.kind == Raw::String
                                        && next.range.start.line == token.range.start.line
                                    {
                                        if let Some(index) = last_token {
                                            tokens[index].csv_path = next.text.clone();
                                        }
                                    }
                                }
                            }
                            continue;
                        }
                        if item.text == "alias" {
                            self.inline_keywords.push(item.range);
                            if let Some(next) = raw.get(k + 1) {
                                if next.kind == Raw::String
                                    && next.range.start.line == token.range.start.line
                                {
                                    if let Some(index) = last_token {
                                        tokens[index].alias = next.text.clone();
                                    }
                                }
                            }
                            continue;
                        }
                        let mut pattern = String::new();
                        let mut literal = false;
                        if let Some(next) = raw.get(k + 1) {
                            if next.kind == Raw::String
                                && next.range.start.line == token.range.start.line
                            {
                                pattern = next.text.clone();
                                literal = true;
                            }
                        }
                        if declared.insert(item.text.clone()) {
                            tokens.push(TokenDecl {
                                name: item.text.clone(),
                                pattern,
                                alias: String::new(),
                                member: member.clone(),
                                csv_path: String::new(),
                                directive: name.to_string(),
                                range: item.range,
                                literal,
                            });
                            last_token = Some(tokens.len() - 1);
                        }
                    }
                }
                if name == "%mode" || name == "%lang" {
                    let valid = if name == "%mode" {
                        MODE_NAMES
                    } else {
                        LANGUAGE_NAMES
                    };
                    for item in raw.iter().skip(i + 1) {
                        if item.range.start.line != token.range.start.line {
                            break;
                        }
                        if item.kind != Raw::Ident {
                            continue;
                        }
                        if !valid.contains(&item.text.as_str()) {
                            self.add_diagnostic(
                                item.range,
                                Severity::Error,
                                "unknown-value",
                                format!(
                                    "{}{}",
                                    if name == "%mode" {
                                        "未知的生成模式 "
                                    } else {
                                        "未知的产物语言 "
                                    },
                                    item.text
                                ),
                            );
                        } else if name == "%mode" {
                            mode_name = item.text.clone();
                        }
                        break;
                    }
                }
                if name == "%start" {
                    for item in raw.iter().skip(i + 1) {
                        if item.range.start.line != token.range.start.line {
                            break;
                        }
                        if item.kind == Raw::Ident {
                            self.start_name = item.text.clone();
                            self.start_range = item.range;
                            break;
                        }
                    }
                }
                if name == "%sync" {
                    for item in raw.iter().skip(i + 1) {
                        if item.range.start.line != token.range.start.line {
                            break;
                        }
                        if item.kind == Raw::Ident {
                            self.syncs.push((item.text.clone(), item.range));
                        }
                    }
                }
                continue;
            }

            // 规则：`Ident :=`
            if token.kind == Raw::Ident
                && raw.get(i + 1).is_some_and(|next| next.kind == Raw::Assign)
            {
                let mut rule = RuleDecl {
                    name: token.text.clone(),
                    range: token.range,
                    lines: vec![token.range.start.line],
                    references: Vec::new(),
                    alternatives: 1,
                    has_action: false,
                    used: false,
                };
                if first_rule_line.is_none() {
                    first_rule_line = Some(token.range.start.line);
                }
                let mut references: Vec<Reference> = Vec::new();
                let mut k = i + 2;
                while let Some(body) = raw.get(k) {
                    if body.kind == Raw::Punct && body.text == ";" {
                        break;
                    }
                    if body.kind == Raw::Assign {
                        break;
                    }
                    if body.kind == Raw::Ident
                        && body.first_on_line
                        && body.text == rule.name
                        && raw.get(k + 1).is_some_and(|next| next.kind == Raw::Assign)
                    {
                        break; // 下一条规则开始
                    }
                    if body.kind == Raw::Punct && body.text == "|" {
                        rule.alternatives = rule.alternatives.saturating_add(1);
                        k += 1;
                        continue;
                    }
                    if body.kind == Raw::Comment {
                        k += 1;
                        continue;
                    }
                    if body.kind == Raw::Code {
                        rule.has_action = true;
                        k += 1;
                        continue;
                    }
                    if body.kind == Raw::Directive {
                        if body.text == "%prec" {
                            if let Some(argument) = raw.get(k + 1) {
                                if argument.kind == Raw::Ident {
                                    // %prec 的参数是优先级来源 Token：算一次使用，也能跳转定义。
                                    rule.references.push(argument.range);
                                    references.push(Reference {
                                        from: rule.name.clone(),
                                        name: argument.text.clone(),
                                        range: argument.range,
                                        literal: false,
                                    });
                                    k += 2;
                                    continue;
                                }
                            }
                        }
                        k += 1;
                        continue;
                    }
                    if body.kind == Raw::Ident || body.kind == Raw::String {
                        rule.references.push(body.range);
                        references.push(Reference {
                            from: rule.name.clone(),
                            name: body.text.clone(),
                            range: body.range,
                            literal: body.kind == Raw::String,
                        });
                        if rule.lines.last() != Some(&body.range.start.line) {
                            rule.lines.push(body.range.start.line);
                        }
                        k += 1;
                        continue;
                    }
                    k += 1;
                }
                self.references.extend(references);
                // 同名产生式分行写是合法的：合并成一条，候选数与行号累加。
                match self.rules.iter_mut().find(|existing| existing.name == rule.name) {
                    Some(existing) => {
                        existing.alternatives = existing.alternatives.saturating_add(rule.alternatives);
                        existing.has_action = existing.has_action || rule.has_action;
                        existing.lines.extend(rule.lines);
                        existing.references.extend(rule.references);
                    }
                    None => self.rules.push(rule),
                }
                continue;
            }
        }

        self.tokens = tokens;

        // 插入位置：第一条规则之前最后一条指令的下一行行首。
        if let Some(first) = self.directives.first() {
            let mut insert = Position::new(first.range.start.line, 0);
            for directive in &self.directives {
                if let Some(line) = first_rule_line {
                    if directive.range.start.line >= line {
                        break;
                    }
                }
                insert = Position::new(directive.range.start.line.saturating_add(1), 0);
            }
            self.directive_insert = insert;
        }
        self.rules_start = Position::new(first_rule_line.unwrap_or(0), 0);

        // 引用检查与占用统计。
        //
        // 这一段要一边读模型（rules / references / tokens）一边追加诊断，所以诊断先
        // 收进本地的 `checks`，最后一次性并进去——免得同时借 `self` 的两半。
        let rule_names: BTreeSet<String> = self.rules.iter().map(|rule| rule.name.clone()).collect();
        let mut used_tokens: BTreeSet<String> = BTreeSet::new();
        let mut used_rules: BTreeSet<String> = BTreeSet::new();
        let mut checks: Vec<Diagnostic> = Vec::new();
        for reference in &self.references {
            if reference.literal {
                continue;
            }
            let name = reference.name.as_str();
            if name == "error" || name == "%empty" {
                continue;
            }
            // `%include` 链上声明的 Token / 产生式也算已知：这份文法生成时会把被引
            // 文件内联进来，名字在生成期都能对上，LSP 不该报「隐式 Token」。
            if declared.contains(name) || self.included_tokens.contains(name) {
                used_tokens.insert(name.to_string());
                continue;
            }
            if rule_names.contains(name) || self.included_rules.contains(name) {
                used_rules.insert(name.to_string());
                continue;
            }
            if name.as_bytes().first().is_some_and(|first| first.is_ascii_uppercase()) {
                // 生成器和 yacc 一样允许「规则里直接用的大写名」当隐式 Token：不报错，
                // 只提示一句，并给「显式声明」的快速修复。
                used_tokens.insert(name.to_string());
                // 三个**默认 Token**（生成器内建）不需要声明，也就不提示。
                if matches!(name, "NUMBER" | "VARIABLE" | "STRING") {
                    continue;
                }
                checks.push(Diagnostic {
                    range: reference.range,
                    severity: Severity::Information,
                    code: "implicit-token".to_string(),
                    message: format!(
                        "Token {name} 没有显式声明，按隐式 Token 处理（可用 %token {name} 声明）"
                    ),
                });
            } else {
                checks.push(Diagnostic {
                    range: reference.range,
                    severity: Severity::Error,
                    code: "undefined-symbol".to_string(),
                    message: format!("未声明的非终结符 {name}（加一条 {name} := …; 规则）"),
                });
            }
        }
        if !self.start_name.is_empty()
            && !rule_names.contains(&self.start_name)
            && !self.included_rules.contains(&self.start_name)
        {
            checks.push(Diagnostic {
                range: self.start_range,
                severity: Severity::Error,
                code: "unknown-start".to_string(),
                message: format!("%start 指向的 {} 不是一条产生式", self.start_name),
            });
        }
        for (name, range) in &self.syncs {
            if !declared.contains(name) && !self.included_tokens.contains(name) {
                checks.push(Diagnostic {
                    range: *range,
                    severity: Severity::Error,
                    code: "unknown-sync".to_string(),
                    message: format!("%sync 的 {name} 不是已声明的 Token"),
                });
            }
        }
        // `%mode lex` 只有词法、没有规则，谈不上「没用到的 Token」。
        if mode_name != "lex" {
            let first_rule_name = self.rules.first().map(|rule| rule.name.clone());
            for token in &self.tokens {
                if used_tokens.contains(&token.name) || token.directive == "%sync" {
                    continue;
                }
                checks.push(Diagnostic {
                    range: token.range,
                    severity: Severity::Warning,
                    code: "unused-token".to_string(),
                    message: format!("Token {} 声明了但规则里没有用到", token.name),
                });
            }
            for rule in &self.rules {
                if used_rules.contains(&rule.name) {
                    continue;
                }
                if rule.name == self.start_name {
                    continue;
                }
                if first_rule_name.as_deref() == Some(rule.name.as_str()) {
                    continue;
                }
                checks.push(Diagnostic {
                    range: rule.range,
                    severity: Severity::Warning,
                    code: "unused-rule".to_string(),
                    message: format!("产生式 {} 没有被引用（也不是起始符号）", rule.name),
                });
            }
        }
        self.diagnostics.extend(checks);
    }

    /// 文档大纲：指令 / 终结符 / 产生式三类符号。
    pub fn symbols(&self) -> Vec<SymbolInfo> {
        let mut out: Vec<SymbolInfo> = Vec::new();
        for directive in &self.directives {
            out.push(SymbolInfo {
                name: directive.name.clone(),
                kind: "directive".to_string(),
                detail: trim(&directive.argument).to_string(),
                range: directive.range,
            });
        }
        for token in &self.tokens {
            let mut detail = token.directive.clone();
            if !token.pattern.is_empty() {
                detail.push_str(&format!(" \"{}\"", token.pattern));
            }
            if !token.csv_path.is_empty() {
                detail.push_str(&format!(" include \"{}\"", token.csv_path));
            }
            if !token.alias.is_empty() {
                detail.push_str(&format!(" alias \"{}\"", token.alias));
            }
            out.push(SymbolInfo {
                name: token.name.clone(),
                kind: "token".to_string(),
                detail,
                range: token.range,
            });
        }
        for rule in &self.rules {
            let mut detail = format!("{} 个候选", rule.alternatives);
            if rule.name == self.start_name {
                detail.push_str(" · 起始符号");
            }
            out.push(SymbolInfo {
                name: rule.name.clone(),
                kind: "rule".to_string(),
                detail,
                range: rule.range,
            });
        }
        out.sort_by_key(|symbol| symbol.range.start);
        out
    }

    /// 语义高亮的 token 列表（类型名是 LSP 语义类型）。
    ///
    /// LSP 语义 token 不允许跨行：客户端按 `deltaLine / deltaStart / length` 编码，
    /// 跨行区间会被当成 `length = 0` 整块丢弃。像 lepus.gram 这类文法里有大量
    /// 多行块注释与跨行语义动作，必须逐行拆开，否则高亮会整块消失。
    pub fn semantic_tokens(&self) -> Vec<SemanticToken> {
        // 先量出每行的 UTF-16 宽度，再给每个 raw token 定类型并按行拆开，
        // 最后按位置排序；编码端据此生成 deltaLine / deltaStart / length。
        let rule_names: BTreeSet<&str> = self.rules.iter().map(|rule| rule.name.as_str()).collect();
        // 每行的 UTF-16 列宽（LSP 列按 UTF-16 代码单元计），供拆行时取行末列。
        let line_widths: Vec<usize> = self
            .text
            .split('\n')
            .map(|line| line.encode_utf16().count())
            .collect();
        let mut out: Vec<SemanticToken> = Vec::new();
        for token in &self.scan.tokens {
            let type_name = match token.kind {
                Raw::Directive => Some("keyword"),
                Raw::Comment => Some("comment"),
                Raw::String => Some("string"),
                Raw::Number => Some("number"),
                Raw::Dollar => Some("variable"),
                Raw::Member => Some("parameter"),
                Raw::Assign => Some("operator"),
                Raw::Code => Some("macro"),
                Raw::Ident => {
                    // `%token` 的行内关键字（include / alias）按关键字着色。
                    if self.is_inline_keyword(token.range) {
                        Some("keyword")
                    } else {
                        let is_token = self.find_token(&token.text).is_some();
                        let is_rule = rule_names.contains(token.text.as_str());
                        Some(if is_token && !is_rule { "type" } else { "function" })
                    }
                }
                Raw::Punct => None,
            };
            if let Some(type_name) = type_name {
                push_token_lines(&mut out, &line_widths, token.range, type_name);
            }
        }
        out.sort_by_key(|token| token.range.start);
        out
    }

    /// 光标处的悬停信息（Markdown）。
    pub fn hover(&self, position: Position) -> HoverResult {
        for token in &self.scan.tokens {
            if !token.range.contains(position) {
                continue;
            }
            let markdown = match token.kind {
                Raw::Directive => {
                    let mut text = format!("**{}**", token.text);
                    let detail = directive_detail(&token.text);
                    if !detail.is_empty() {
                        text.push_str("\n\n");
                        text.push_str(detail);
                    }
                    text
                }
                Raw::Ident => {
                    if self.is_inline_keyword(token.range) {
                        if token.text == "include" {
                            "**`include`**：从 CSV 追加字面量别名\n\n\
                             写法 `%token NAME include \"表.csv\"`（可带成员：`%token <ival> NUM include \"表.csv\"`）。\
                             打开 CSV 当两列别名表，只取**第一列等于 NAME** 的行，把**第二列**\
                             作为字面量追加到该 Token 的别名列表末尾；等价于逐行写 `%token NAME \"字面量\"`。\n\n\
                             - **只追加别名**：Token 仍要由普通 `%token` 声明，本指令不新建 Token。\n\
                             - 第一列不是被导入的 Token 名（含表头行）→ 整行忽略；第三列及以后一律忽略。\n\
                             - 第二列**按字面量处理，不编译成正则**（要正则请用 `%token regex`）。\n\
                             - CSV 路径相对**声明它的文法文件所在目录**解析。\n\
                             - 别名必须唯一：不同 Token 用同一个别名、或别名撞上已声明的 Token 名都会报错。"
                                .to_string()
                        } else {
                            "**`alias`**：给 Token 一个显示名（`%token NAME \"字面量\" alias \"显示名\"`）。\
                             只改变显示名称，不改变 Token 身份；也能写在 `%token NAME include \"表.csv\"` 后面。"
                                .to_string()
                        }
                    } else if let Some(decl) = self.find_token(&token.text) {
                        let mut text = format!("**Token `{}`**（{}）", decl.name, decl.directive);
                        if !decl.pattern.is_empty() {
                            text.push_str(&format!("\n\n模式：`{}`", decl.pattern));
                        }
                        if decl.literal {
                            text.push_str("\n\n固定字面量");
                        }
                        if !decl.csv_path.is_empty() {
                            text.push_str(&format!(
                                "\n\n字面量别名来自 CSV `{}`（取第一列等于 `{}` 的那些行的第二列）",
                                decl.csv_path, decl.name
                            ));
                        }
                        if !decl.alias.is_empty() {
                            text.push_str(&format!("\n\n显示别名：`{}`", decl.alias));
                        }
                        if !decl.member.is_empty() {
                            text.push_str(&format!("\n\n语义值成员：`{}`", decl.member));
                        }
                        text
                    } else if let Some(rule) = self.find_rule(&token.text) {
                        let mut text = format!(
                            "**非终结符 `{}`**：`{} := …`（{} 个候选）",
                            rule.name, rule.name, rule.alternatives
                        );
                        if rule.name == self.start_name {
                            text.push_str("\n\n起始符号（%start）");
                        }
                        text
                    } else {
                        String::new()
                    }
                }
                Raw::Dollar => {
                    let text = &token.text;
                    if text == "$$" {
                        "**`$$`**：当前产生式的语义值（左部）".to_string()
                    } else if text.starts_with("$line") {
                        "**`$line`**：当前行号".to_string()
                    } else if text.starts_with("$token") {
                        "**`$token`**：当前 Token 文本".to_string()
                    } else if text.starts_with("$code") {
                        "**`$code`**：当前 Token 原始文本".to_string()
                    } else {
                        format!(
                            "**`{text}`**：右部第 {} 个符号的语义值",
                            text.strip_prefix('$').unwrap_or(text)
                        )
                    }
                }
                Raw::Member => format!("**`<{}>`**：%union 成员名", token.text),
                _ => String::new(),
            };
            if !markdown.is_empty() {
                return HoverResult {
                    found: true,
                    range: token.range,
                    markdown,
                };
            }
            return HoverResult {
                found: false,
                range: token.range,
                markdown: String::new(),
            };
        }
        HoverResult::default()
    }

    /// 光标处的补全候选：指令名、指令取值、模式 / 语言名、已声明终结符等。
    pub fn completion(&self, position: Position) -> Vec<CompletionItem> {
        let mut items: Vec<CompletionItem> = Vec::new();
        let mut line_directive = String::new();
        let mut at_line_start = true;
        let mut name_on_line = false;
        for token in &self.scan.tokens {
            if token.range.start.line != position.line || !(token.range.start < position) {
                continue;
            }
            at_line_start = false;
            if token.kind == Raw::Directive {
                line_directive = token.text.clone();
            } else if token.kind == Raw::Ident {
                name_on_line = true;
            }
        }

        if line_directive == "%mode" {
            for name in MODE_NAMES {
                items.push(CompletionItem {
                    label: (*name).to_string(),
                    kind: "enum".to_string(),
                    detail: "生成模式".to_string(),
                    insert_text: (*name).to_string(),
                });
            }
            return items;
        }
        if line_directive == "%lang" {
            for name in LANGUAGE_NAMES {
                items.push(CompletionItem {
                    label: (*name).to_string(),
                    kind: "enum".to_string(),
                    detail: "产物语言".to_string(),
                    insert_text: (*name).to_string(),
                });
            }
            return items;
        }
        if line_directive == "%naming_style" {
            items.push(CompletionItem {
                label: "legacy".to_string(),
                kind: "enum".to_string(),
                detail: "原有命名风格（默认）".to_string(),
                insert_text: "legacy".to_string(),
            });
            items.push(CompletionItem {
                label: "snake_case".to_string(),
                kind: "enum".to_string(),
                detail: "下划线命名风格，C++ 类型使用大驼峰".to_string(),
                insert_text: "snake_case".to_string(),
            });
            return items;
        }
        if line_directive.as_str() == "%lexer" {
            items.push(CompletionItem {
                label: "std".to_string(),
                kind: "enum".to_string(),
                detail: "交给目标语言的标准正则库（缺省）".to_string(),
                insert_text: "std".to_string(),
            });
            items.push(CompletionItem {
                label: "dfa".to_string(),
                kind: "enum".to_string(),
                detail: "等价 ASCII 子集生成期编译成 DFA 表，产物不依赖正则库".to_string(),
                insert_text: "dfa".to_string(),
            });
            return items;
        }
        if line_directive == "%build_files" {
            items.push(CompletionItem {
                label: "on".to_string(),
                kind: "enum".to_string(),
                detail: "导出 Makefile / CMakeLists.txt".to_string(),
                insert_text: "on".to_string(),
            });
            items.push(CompletionItem {
                label: "off".to_string(),
                kind: "enum".to_string(),
                detail: "不导出工程构建文件".to_string(),
                insert_text: "off".to_string(),
            });
            return items;
        }
        if line_directive == "%include" {
            let names = grammar_candidates(&self.base_dir);
            for name in &names {
                items.push(CompletionItem {
                    label: name.clone(),
                    kind: "file".to_string(),
                    detail: "同目录下的文法文件".to_string(),
                    insert_text: format!("\"{name}\""),
                });
            }
            if items.is_empty() {
                items.push(CompletionItem {
                    label: "\"\"".to_string(),
                    kind: "file".to_string(),
                    detail: "%include \"路径\"：被引 .gram 的内容内联进来".to_string(),
                    insert_text: "\"\"".to_string(),
                });
            }
            return items;
        }
        if at_line_start {
            for (name, detail) in DIRECTIVE_DOCS {
                items.push(CompletionItem {
                    label: (*name).to_string(),
                    kind: "keyword".to_string(),
                    detail: (*detail).to_string(),
                    insert_text: (*name).to_string(),
                });
            }
        }
        // `%token NAME ` 之后能接的是两个行内关键字：include（CSV 别名表）/ alias（显示名）。
        if line_directive == "%token" && name_on_line {
            items.push(CompletionItem {
                label: "include".to_string(),
                kind: "keyword".to_string(),
                detail: "%token NAME include \"表.csv\"：从 CSV 追加字面量别名".to_string(),
                insert_text: "include \"\"".to_string(),
            });
            items.push(CompletionItem {
                label: "alias".to_string(),
                kind: "keyword".to_string(),
                detail: "给这个 Token 一个显示名".to_string(),
                insert_text: "alias \"\"".to_string(),
            });
        }
        for token in &self.tokens {
            let mut detail = token.directive.clone();
            if !token.pattern.is_empty() {
                detail.push_str(&format!(" \"{}\"", token.pattern));
            }
            if !token.csv_path.is_empty() {
                detail.push_str(&format!(" include \"{}\"", token.csv_path));
            }
            items.push(CompletionItem {
                label: token.name.clone(),
                kind: "type".to_string(),
                detail,
                insert_text: token.name.clone(),
            });
        }
        for rule in &self.rules {
            items.push(CompletionItem {
                label: rule.name.clone(),
                kind: "function".to_string(),
                detail: "非终结符".to_string(),
                insert_text: rule.name.clone(),
            });
        }
        // `%include` 链上声明的名字也进候选：文法里可以直接用它们。
        for name in &self.included_tokens {
            items.push(CompletionItem {
                label: name.clone(),
                kind: "type".to_string(),
                detail: "来自 %include 的 Token".to_string(),
                insert_text: name.clone(),
            });
        }
        for name in &self.included_rules {
            items.push(CompletionItem {
                label: name.clone(),
                kind: "function".to_string(),
                detail: "来自 %include 的产生式".to_string(),
                insert_text: name.clone(),
            });
        }
        items.push(CompletionItem {
            label: "%empty".to_string(),
            kind: "keyword".to_string(),
            detail: "空产生式".to_string(),
            insert_text: "%empty".to_string(),
        });
        items.push(CompletionItem {
            label: "%prec".to_string(),
            kind: "keyword".to_string(),
            detail: "覆盖优先级来源".to_string(),
            insert_text: "%prec ".to_string(),
        });
        items
    }

    /// 跳转定义：光标在产生式右部引用上时，返回符号声明处的位置。
    pub fn definition(&self, position: Position) -> Vec<Range> {
        for token in &self.scan.tokens {
            if !token.range.contains(position) {
                continue;
            }
            if token.kind != Raw::Ident {
                return Vec::new();
            }
            if let Some(decl) = self.find_token(&token.text) {
                return vec![decl.range];
            }
            if let Some(rule) = self.find_rule(&token.text) {
                return vec![rule.range];
            }
            return Vec::new();
        }
        Vec::new()
    }

    /// 枚举声明、规则引用及指令中的符号引用。
    pub fn occurrences(&self) -> Vec<SymbolOccurrence> {
        let mut result: Vec<SymbolOccurrence> = Vec::new();
        let key = |range: Range| (range.start.line, range.start.column);
        let mut declarations: BTreeSet<(usize, usize)> = BTreeSet::new();
        let mut uses: BTreeSet<(usize, usize)> = BTreeSet::new();
        let mut kinds: Vec<(String, String)> = Vec::new();
        for token in &self.tokens {
            declarations.insert(key(token.range));
            kinds.push((token.name.clone(), "token".to_string()));
        }
        for rule in &self.rules {
            if !kinds.iter().any(|(name, _)| *name == rule.name) {
                kinds.push((rule.name.clone(), "rule".to_string()));
            }
        }
        for reference in &self.references {
            if !reference.literal {
                uses.insert(key(reference.range));
            }
        }
        let kind_of = |name: &str| {
            kinds
                .iter()
                .find(|(candidate, _)| candidate == name)
                .map(|(_, kind)| kind.clone())
                .unwrap_or_default()
        };
        let mut directive = String::new();
        let mut directive_line = usize::MAX;
        for (index, item) in self.scan.tokens.iter().enumerate() {
            if item.kind == Raw::Directive && item.first_on_line {
                directive = item.text.clone();
                directive_line = item.range.start.line;
            }
            if item.kind != Raw::Ident || self.is_inline_keyword(item.range) {
                continue;
            }
            let mut declaration = declarations.contains(&key(item.range));
            let mut use_it = uses.contains(&key(item.range));
            let rule_declaration = self
                .scan
                .tokens
                .get(index + 1)
                .is_some_and(|next| next.kind == Raw::Assign);
            let priority = directive_line == item.range.start.line
                && matches!(
                    directive.as_str(),
                    "%left" | "%right" | "%nonassoc"
                );
            if rule_declaration {
                declaration = true;
            }
            if directive_line == item.range.start.line
                && matches!(directive.as_str(), "%token" | "%regex" | "%define")
            {
                declaration = true;
            }
            if priority {
                declaration = true;
            }
            if directive_line == item.range.start.line
                && matches!(
                    directive.as_str(),
                    "%start"
                        | "%sync"
                        | "%type"
                        | "%left"
                        | "%right"
                        | "%nonassoc"
                )
            {
                use_it = true;
            }
            if declaration || use_it {
                let kind = if rule_declaration {
                    "rule".to_string()
                } else if declaration {
                    "token".to_string()
                } else {
                    kind_of(&item.text)
                };
                result.push(SymbolOccurrence {
                    name: item.text.clone(),
                    range: item.range,
                    declaration,
                    kind,
                    priority,
                });
            }
        }
        result
    }

    /// 提取语义代码原文，供重命名前的保守风险检查。
    pub fn embedded_code(&self) -> Vec<String> {
        let mut result: Vec<String> = Vec::new();
        let mut cursor = Cursor::new(&self.text);
        for item in &self.scan.tokens {
            if item.kind != Raw::Code {
                continue;
            }
            while !cursor.eof() && cursor.position() < item.range.start {
                cursor.get();
            }
            let start = cursor.offset();
            while !cursor.eof() && cursor.position() < item.range.end {
                cursor.get();
            }
            result.push(cursor.slice(start, cursor.offset()).to_string());
        }
        result
    }

    /// 提取顶层包含路径，沿用生成器的引号与等号语法。
    pub fn include_paths(&self) -> Vec<String> {
        let include_lines: BTreeSet<usize> = self
            .directives
            .iter()
            .filter(|directive| directive.name == "%include")
            .map(|directive| directive.range.start.line)
            .collect();
        let mut result: Vec<String> = Vec::new();
        for (number, line) in self.text.split('\n').enumerate() {
            if include_lines.contains(&number) {
                if let Some(path) = parse_include_line(line) {
                    result.push(path);
                }
            }
        }
        result
    }

    /// 快速修复候选（由诊断派生）；目前提供「为隐式终结符补声明」一条。
    pub fn code_actions(&self) -> Vec<CodeAction> {
        let mut actions: Vec<CodeAction> = Vec::new();
        for diagnostic in &self.diagnostics {
            if !matches!(
                diagnostic.code.as_str(),
                "undefined-token" | "implicit-token" | "undefined-symbol"
            ) {
                continue;
            }
            // 从引用的位置反查名字，避免解析诊断文本。
            let Some(reference) = self.references.iter().find(|reference| {
                reference.range.start.line == diagnostic.range.start.line
                    && reference.range.start.column == diagnostic.range.start.column
            }) else {
                continue;
            };
            let name = reference.name.clone();
            if name.is_empty() {
                continue;
            }
            let mut action = CodeAction {
                title: String::new(),
                kind: "quickfix".to_string(),
                edit: TextEdit {
                    range: Range::new(self.directive_insert, self.directive_insert),
                    new_text: String::new(),
                },
            };
            if matches!(diagnostic.code.as_str(), "undefined-token" | "implicit-token") {
                action.title = format!("声明 %token {name}");
                action.edit.new_text = format!("%token {name}\n");
            } else {
                action.title = format!("添加规则 {name} := %empty;");
                let mut end = self.directive_insert;
                for token in &self.scan.tokens {
                    if end < token.range.end {
                        end = token.range.end;
                    }
                }
                action.edit.range = Range::new(end, end);
                action.edit.new_text = format!("\n{name} := %empty;\n");
            }
            actions.push(action);
        }
        actions
    }

    /// 保守格式化：去行尾空白、折叠多余空行、保证单个结尾换行。
    pub fn format(&self) -> String {
        let mut lines: Vec<&str> = Vec::new();
        for line in self.text.split('\n') {
            lines.push(line.trim_end_matches([' ', '\t', '\r']));
        }
        let mut kept: Vec<&str> = Vec::new();
        let mut blank = 0;
        for line in lines {
            if line.is_empty() {
                blank += 1;
                if blank > 1 {
                    continue;
                }
            } else {
                blank = 0;
            }
            kept.push(line);
        }
        while kept.last().is_some_and(|line| line.is_empty()) {
            kept.pop();
        }
        let mut text = String::new();
        for line in kept {
            text.push_str(line);
            text.push('\n');
        }
        text
    }

    /// `--check` 用的文本报告：`FILE:行:列: 级别: 消息`。
    pub fn check_report(&self, path: &str) -> String {
        let mut out = String::new();
        for diagnostic in &self.diagnostics {
            let level = match diagnostic.severity {
                Severity::Error => "error",
                Severity::Warning => "warning",
                _ => "info",
            };
            out.push_str(&format!(
                "{path}:{}:{}: {level}: {} [{}]\n",
                diagnostic.range.start.line.saturating_add(1),
                diagnostic.range.start.column.saturating_add(1),
                diagnostic.message,
                diagnostic.code
            ));
        }
        out
    }

    /// 直接校验一份文法文本（`--check` 与测试用）。
    pub fn check_text(text: &str, path: &str) -> String {
        let mut model = GrammarDocument::new();
        // `--check` 也按文件所在目录解 `%include`，否则被引文件里的声明全是「隐式 Token」。
        let base = Path::new(path)
            .parent()
            .map(|dir| dir.to_string_lossy().into_owned())
            .unwrap_or_default();
        model.set_base_dir(base);
        model.set_text(text);
        model.check_report(path)
    }
}

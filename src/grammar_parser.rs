//! .gram 递归下降解析器（对应 C++ 版 grammar_loader.cpp 的 GramParser）。
//!
//! 错误语义与 C++ 一致：`fail()` 只记录**第一个**错误（后续调用不覆盖），
//! 解析继续走完当前语句、外层循环检查 `failed()` 停机；最后统一把没有显式
//! 行号的错误补上「出错那一刻」的行号。

use std::collections::BTreeMap;

use crate::error::Error;
use crate::grammar_loader::{
    is_cpp_identifier, is_digit, is_id_part, python_keywords, strip, GramToken,
    GramTokenizer, SourceLines,
};
use crate::grammar_types::*;

// %union / %destructor / 动作块扫描都要用 skip_c_trivia，原实现放在
// grammar_loader（与 C++ 版同文件），这里再导出给子模块用。
pub use crate::grammar_loader::skip_c_trivia;

/// 收集动作里引用的 $$ / $n。
///
/// 只按语义动作词法器（action_translator 的 tokenize_action）的规则扫一遍
/// 字符串与字符字面量，剩下的 $ 后跟 $ 或数字就是引用；这里不做表达式解析，
/// 目的是在加载期就能按符号查 %union 成员。
///
/// 返回 (引用文本, 在动作里的字节偏移) 列表，按出现顺序。
pub fn collect_dollar_references(action: &str) -> Vec<(String, usize)> {
    let bytes = action.as_bytes();
    let mut refs = Vec::new();
    let mut index = 0usize;
    while index < bytes.len() {
        let ch = bytes[index];
        // 字符串 / 字符字面量整体跳过（动作里的 "$1" 不是引用）
        if ch == b'"' || ch == b'\'' {
            let quote = ch;
            let mut cursor = index + 1;
            while cursor < bytes.len() {
                if bytes[cursor] == b'\\' {
                    cursor += 2;
                    continue;
                }
                if bytes[cursor] == quote {
                    cursor += 1;
                    break;
                }
                cursor += 1;
            }
            index = cursor;
            continue;
        }
        if ch == b'$' {
            let mut cursor = index + 1;
            if cursor < bytes.len() && bytes[cursor] == b'$' {
                refs.push(("$$".to_string(), index));
                index = cursor + 1;
                continue;
            }
            while cursor < bytes.len() && is_digit(bytes[cursor]) {
                cursor += 1;
            }
            if cursor > index + 1 {
                refs.push((action[index..cursor].to_string(), index));
            }
            index = cursor;
            continue;
        }
        index += 1;
    }
    refs
}

/// 判断用户 %code 代码块里是否自己定义了 ParserValue_T。
///
/// 只看「定义」：typedef / 具名 union、struct、enum、class、using、
/// #define。像 ((ParserValue_T)(x)) 这种使用不算，所以没写 %union 的
/// 现有示例（例如 custom_tree.gram）不会误报。
pub fn user_code_defines_parser_value_t(code: &str) -> bool {
    const TARGET: &str = "ParserValue_T";
    // 先切出「词 / 单字符标点」，注释与字符串整体跳过
    struct Piece {
        text: String,
        word: bool,
    }
    let bytes = code.as_bytes();
    let mut pieces: Vec<Piece> = Vec::new();
    let mut index = 0usize;
    while index < bytes.len() {
        let skipped = skip_c_trivia(bytes, index);
        if skipped != index {
            index = skipped;
            continue;
        }
        let ch = bytes[index];
        if ch.is_ascii_whitespace() {
            index += 1;
            continue;
        }
        if is_id_part(ch) && !is_digit(ch) {
            let mut cursor = index;
            while cursor < bytes.len() && is_id_part(bytes[cursor]) {
                cursor += 1;
            }
            pieces.push(Piece { text: code[index..cursor].to_string(), word: true });
            index = cursor;
            continue;
        }
        pieces.push(Piece { text: (ch as char).to_string(), word: false });
        index += 1;
    }
    for position in 0..pieces.len() {
        if !pieces[position].word || pieces[position].text != TARGET {
            continue;
        }
        // #define ParserValue_T ...
        if position >= 2
            && pieces[position - 1].text == "define"
            && pieces[position - 2].text == "#"
        {
            return true;
        }
        if position == 0 {
            continue;
        }
        let previous = &pieces[position - 1].text;
        // union / struct / enum / class ParserValue_T … 与 using ParserValue_T
        if matches!(previous.as_str(), "union" | "struct" | "enum" | "class" | "using" | "typedef") {
            return true;
        }
        // typedef 的目标名可能隔着 struct { ... } 出现，往前找到同一条
        // 语句（跳过成对花括号里的分号）里的 typedef 才算定义
        let mut depth = 0usize;
        for back in (1..=position).rev() {
            let piece = &pieces[back - 1];
            if !piece.word {
                if piece.text == "}" {
                    depth += 1;
                } else if piece.text == "{" {
                    depth = depth.saturating_sub(1);
                } else if piece.text == ";" && depth == 0 {
                    break;
                }
                continue;
            }
            if piece.text == "typedef" {
                return true;
            }
        }
    }
    false
}

/// 名字文本是不是「分段标识符」（C# 命名空间 / import 名）。
///
/// 形如 `a`、`a.b.c`（C#）、`std::vector`，每个段都是
/// `[A-Za-z_][A-Za-z0-9_]*`；分隔符 `.` 与 `::` 都接受。`allow_star_tail` 为
/// true 时允许最后一段是 `*`（`using System.*;` 这种写法）。
pub fn is_dotted_name_text(text: &str, allow_star_tail: bool) -> bool {
    if text.is_empty() {
        return false;
    }
    let bytes = text.as_bytes();
    let mut start = 0usize;
    while start <= bytes.len() {
        let dot = text[start..].find('.').map(|hit| start + hit);
        let colon = text[start..].find("::").map(|hit| start + hit);
        let mut end = bytes.len();
        let mut next: Option<usize> = None;
        let mut step = 0usize;
        if let Some(dot) = dot {
            end = dot;
            next = Some(dot);
            step = 1;
        }
        if let Some(colon) = colon {
            if colon < end {
                end = colon;
                next = Some(colon);
                step = 2;
            }
        }
        let segment = &text[start..end];
        if segment.is_empty() {
            return false;
        }
        let star = segment == "*";
        if star {
            if !allow_star_tail || end != bytes.len() {
                return false;
            }
        } else {
            let seg_bytes = segment.as_bytes();
            if !(seg_bytes[0].is_ascii_alphabetic() || seg_bytes[0] == b'_') {
                return false;
            }
            if !seg_bytes.iter().all(|&ch| crate::grammar_loader::is_id_part(ch)) {
                return false;
            }
        }
        match next {
            None => break,
            Some(hit) => start = hit + step,
        }
    }
    true
}

/// %prefix 的名字是否合法：C 标识符、不能以 Parser/PARSER 开头且不能是关键字。
pub fn is_valid_c_prefix_name(name: &str) -> bool {
    if name.is_empty() {
        return true;
    }
    if !is_cpp_identifier(name, false) {
        return false;
    }
    !name.starts_with("Parser") && !name.starts_with("PARSER")
}

/// Python 类名是否合法。
pub fn is_valid_python_class_name(name: &str) -> bool {
    if name.is_empty() || python_keywords().contains(name) {
        return false;
    }
    is_cpp_identifier(name, false)
}

/// C++ 命名空间名是否合法（允许空串）。
pub fn is_valid_cpp_namespace_name(name: &str) -> bool {
    is_cpp_identifier(name, true)
}

/// 把 token 流解析成 GrammarConfig 的递归下降解析器。
pub struct GramParser {
    /// 原始文本
    text: String,
    /// 行号换算表（空映射 = 恒等）
    lines: SourceLines,
    /// 出错那一刻的行号（补行号用）
    fail_line: usize,
    /// 自带正则编译器没认下的正则（不含行号的说明 + 行号）
    regex_diagnostics: Vec<Error>,
    /// 去掉用户代码块后的 token
    tokens: Vec<GramToken>,
    /// 用户代码块内容
    user_code_parts: Vec<String>,
    /// 终结符列表
    token_names: Vec<String>,
    token_aliases: BTreeMap<String, String>,
    /// 固定字面量
    token_defs: BTreeMap<String, Vec<String>>,
    /// 字面量归属
    literal_owners: BTreeMap<String, String>,
    /// 起始符号
    start: Option<String>,
    /// %start 取到的符号在预处理文本里的偏移
    start_offset: usize,
    /// %example 解码后的示例输入
    example_input: Option<String>,
    /// 规则表
    rules: BTreeMap<String, Vec<Production>>,
    /// 第一条规则名
    first_rule: Option<String>,
    tree_enabled: bool,
    teach_enabled: bool,
    mermaid_enabled: bool,
    max_stack_depth: Option<i32>,
    max_errors: Option<i32>,
    error_recovery_tokens: Option<i32>,
    /// %sync 的 Token（声明序）
    sync_tokens: Vec<String>,
    /// 是否写过 %sync
    sync_declared: bool,
    /// 文法里是否用了 error 产生式
    uses_error: bool,
    /// %union 成员（声明序）
    union_members: Vec<UnionMember>,
    /// %union 原文（不含最外层花括号）
    union_body: String,
    /// 是否写过 %union
    union_declared: bool,
    has_epilogue: bool,
    epilogue: String,
    epilogue_line: usize,
    main_blocks: Vec<String>,
    main_block_lines: Vec<usize>,
    user_block_lines: Vec<usize>,
    union_line: usize,
    /// 符号 -> 成员
    symbol_value_member: BTreeMap<String, String>,
    /// 符号绑成员的行号
    symbol_member_lines: BTreeMap<String, usize>,
    /// 生成模式（缺省 IELR(1)）
    mode: String,
    /// 是否声明过 %mode
    mode_declared: bool,
    /// %lookahead：LR(k) / LALR(k) 的 k
    lookahead: i32,
    /// 是否声明过 %lookahead
    lookahead_declared: bool,
    /// %error_context：错误里带上下文行
    error_context: bool,
    /// 是否声明过 %error_context
    error_context_declared: bool,
    /// %destructor：成员 -> 清理片段
    destructors: BTreeMap<String, String>,
    /// %destructor 的原文件行号
    destructor_lines: BTreeMap<String, usize>,
    /// 模式名里写的 k（LL(2) / SLR(k)）；-1 = 没写
    mode_lookahead: i32,
    /// 目标语言（c / cpp17）
    lang: String,
    /// 是否声明过 %lang
    lang_declared: bool,
    /// %build_files：是否导出工程构建文件
    build_files: bool,
    /// 是否声明过 %build_files
    build_files_declared: bool,
    /// 是否声明过 %cpp_only
    cpp_only: bool,
    /// %namespace（空 = 退化成现状）
    cpp_namespace: String,
    /// 是否声明过 %namespace
    cpp_namespace_declared: bool,
    /// %prefix（C99）
    c_prefix: String,
    /// 是否声明过 %prefix
    c_prefix_declared: bool,
    /// %lexer（std / dfa / vm，统一声明）
    lexer_declared: bool,
    /// %cpp_lexer（std / dfa / vm）
    cpp_lexer: String,
    /// %rust_lexer（std / dfa）
    rust_lexer: String,
    /// %go_lexer（std / dfa）
    go_lexer: String,
    /// %naming_style 的显式选择
    snake_case: Option<bool>,
    /// 是否声明过 %cpp_lexer
    cpp_lexer_declared: bool,
    /// 是否声明过 %rust_lexer
    rust_lexer_declared: bool,
    /// 是否声明过 %go_lexer
    go_lexer_declared: bool,
    /// %class（空 = 缺省 Parser）
    python_class: String,
    /// 是否声明过 %class
    python_class_declared: bool,
    /// %package（空 = 没写）
    package_name: String,
    /// 是否声明过 %package
    package_declared: bool,
    /// %package 的原文件行号
    package_line: usize,
    /// %import 的名字（按出现顺序）
    imports: Vec<String>,
    /// 每个 %import 的原文件行号
    import_lines: Vec<usize>,
    has_class_body: bool,
    post_tokens: String,
    post_lex: String,
    /// %class_body 正文（原样）
    class_body: String,
    /// %class_body 标记的原文件行号
    class_body_line: usize,
    /// %value_type
    value_type: Option<String>,
    /// Token 优先级
    precedence: BTreeMap<String, i32>,
    /// Token 结合性
    associativity: BTreeMap<String, String>,
    /// %prec 覆盖
    production_prec: BTreeMap<(String, i32), String>,
    /// %expect
    expect_conflicts: Option<i32>,
    /// 当前优先级级别
    precedence_level: i32,
    /// 正则 Token
    regex_defs: BTreeMap<String, String>,
    /// %identifier
    identifier_pattern: Option<String>,
    /// %commit（声明序）
    commits: Vec<CommitSpec>,
    /// Token 名 -> 词法声明序
    token_lex_order: BTreeMap<String, i32>,
    /// 下一个词法声明的序号
    lex_order: i32,
    /// 是否写过 %space
    space_declared: bool,
    /// %space 的跳过字符集（去重）
    space_chars: String,
    /// %copy 指令
    copies: Vec<CopySpec>,
    /// 当前 token 下标
    pos: usize,
    /// 第一个错误
    error: Error,
}

impl GramParser {
    /// 分词并收集用户代码块 token。
    ///
    /// `line_map`：预处理行 -> 原文件行；空表示没有条件编译指令。
    pub fn new(text: &str, line_map: Vec<usize>, base_dir: &str) -> GramParser {
        let lines = SourceLines::build(text, line_map);
        let mut tokenizer = GramTokenizer::new(text, Some(&lines), base_dir);
        // 分词错误必须赶在 tokenizer 字段被逐个 move 走之前取出来：
        // 否则解析会拿半截 token 流跑下去，报出的错对不上号
        let tokenizer_error = tokenizer.take_error();
        let mut parser = GramParser {
            text: text.to_string(),
            lines,
            fail_line: 0,
            regex_diagnostics: Vec::new(),
            tokens: tokenizer.tokens,
            user_code_parts: tokenizer.user_code_parts,
            token_names: DEFAULT_TOKEN_NAMES.iter().map(|s| s.to_string()).collect(),
            token_aliases: BTreeMap::new(),
            token_defs: BTreeMap::new(),
            literal_owners: BTreeMap::new(),
            start: None,
            start_offset: 0,
            example_input: None,
            rules: BTreeMap::new(),
            first_rule: None,
            tree_enabled: false,
            teach_enabled: false,
            mermaid_enabled: false,
            max_stack_depth: None,
            max_errors: None,
            error_recovery_tokens: None,
            sync_tokens: Vec::new(),
            sync_declared: false,
            uses_error: false,
            union_members: Vec::new(),
            union_body: String::new(),
            union_declared: false,
            has_epilogue: tokenizer.has_epilogue,
            epilogue: tokenizer.epilogue,
            epilogue_line: tokenizer.epilogue_line,
            main_blocks: tokenizer.main_blocks,
            main_block_lines: tokenizer.main_block_lines,
            user_block_lines: tokenizer.user_code_lines,
            union_line: 0,
            symbol_value_member: BTreeMap::new(),
            symbol_member_lines: BTreeMap::new(),
            mode: "ielr".to_string(),
            mode_declared: false,
            lookahead: 2,
            lookahead_declared: false,
            error_context: false,
            error_context_declared: false,
            destructors: BTreeMap::new(),
            destructor_lines: BTreeMap::new(),
            mode_lookahead: -1,
            lang: "cpp17".to_string(),
            lang_declared: false,
            build_files: true,
            build_files_declared: false,
            cpp_only: false,
            cpp_namespace: String::new(),
            cpp_namespace_declared: false,
            c_prefix: String::new(),
            c_prefix_declared: false,
            lexer_declared: false,
            cpp_lexer: "std".to_string(),
            rust_lexer: "std".to_string(),
            go_lexer: "std".to_string(),
            snake_case: None,
            cpp_lexer_declared: false,
            rust_lexer_declared: false,
            go_lexer_declared: false,
            python_class: String::new(),
            python_class_declared: false,
            package_name: String::new(),
            package_declared: false,
            package_line: 0,
            imports: Vec::new(),
            import_lines: Vec::new(),
            has_class_body: tokenizer.has_class_body,
            post_tokens: tokenizer.post_tokens,
            post_lex: tokenizer.post_lex,
            class_body: tokenizer.class_body,
            class_body_line: tokenizer.class_body_line,
            value_type: None,
            precedence: BTreeMap::new(),
            associativity: BTreeMap::new(),
            production_prec: BTreeMap::new(),
            expect_conflicts: None,
            precedence_level: 0,
            regex_defs: BTreeMap::new(),
            identifier_pattern: None,
            commits: Vec::new(),
            token_lex_order: BTreeMap::new(),
            lex_order: 0,
            space_declared: false,
            space_chars: String::new(),
            copies: Vec::new(),
            pos: 0,
            error: Error::default(),
        };
        if let Some(tokenizer_error) = tokenizer_error {
            parser.error = tokenizer_error;
        }
        parser
    }

    /// 是否已经出错。
    pub fn failed(&self) -> bool {
        !self.error.message.is_empty()
    }

    /// 取第一个错误。
    pub fn error(&self) -> &Error {
        &self.error
    }

    /// 记录第一个错误（错误槽已满时不覆盖）。
    ///
    /// 没有显式行号时，顺手把「出错那一刻」的 token 行号记下来：不少指令解析
    /// 在发现错误后还会把本行剩下的 token 吃掉（例如 %define 出错后仍会走
    /// end_directive 吃掉换行），等语句结束再取当前行号就会串到下一行去。
    fn fail(&mut self, message: impl Into<String>, line: usize) {
        if self.error.message.is_empty() && line == 0 {
            self.fail_line = self.current_line();
        }
        if self.error.message.is_empty() {
            self.error = Error::new(message, line);
        }
    }

    /// 记录第一个错误（无显式行号的便捷形式）。
    fn fail0(&mut self, message: impl Into<String>) {
        let message = message.into();
        self.fail(message, 0);
    }

    /// 把字节偏移换算成原文件行号。
    fn line_of(&self, offset: usize) -> usize {
        self.lines.line_of(offset)
    }

    /// 取当前位置所对应 token 的原文件行号。
    fn current_line(&self) -> usize {
        match self.peek_token(0) {
            Some(token) => self.line_of(token.start),
            None => {
                if let Some(last) = self.tokens.last() {
                    self.line_of(last.start)
                } else {
                    0
                }
            }
        }
    }

    /// 取相对当前位置偏移的 token。
    fn peek_token(&self, offset: usize) -> Option<&GramToken> {
        self.tokens.get(self.pos + offset)
    }

    /// 取偏移处 token 的原文；越界返回 "None"（与 Python 打印一致）。
    fn peek_text(&self, offset: usize) -> &str {
        match self.peek_token(offset) {
            Some(token) => &token.text,
            None => "None",
        }
    }

    /// 取偏移处 token 类别；越界返回空串。
    fn peek_kind(&self, offset: usize) -> &str {
        match self.peek_token(offset) {
            Some(token) => &token.kind,
            None => "",
        }
    }

    /// 跳过连续的换行 token。
    fn skip_nl(&mut self) {
        while self.peek_text(0) == "\n" {
            self.pos += 1;
        }
    }

    /// 若当前 token 等于给定文本则消耗。
    fn accept(&mut self, text: &str) -> bool {
        if self.peek_text(0) == text {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    /// 期望当前 token 等于给定文本。
    fn expect(&mut self, text: &str) {
        if !self.accept(text) {
            let message = format!("期望 '{}'，实际得到 '{}'", text, self.peek_text(0));
            self.fail0(message);
        }
    }

    /// 记一条「自带正则编译器没认下」的诊断（**不中断解析**）。
    ///
    /// 只有 C99 真的要用自带编译器（regex_dfa）编出来的 DFA 表，所以
    /// 只有 C99 会因为它是硬错误——由 main 按目标语言分流；其余各档把正则
    /// 原样交给各自语言的正则库，只打警告、照常生成。
    fn regex_diagnostic(&mut self, message: String) {
        self.regex_diagnostics.push(Error::new(message, self.current_line()));
    }

    /// 读一行里剩下的原文（%package / %import 的点分名字会被切成多个 token）。
    ///
    /// 返回去掉首尾空白后的整行文本。
    fn read_directive_rest_of_line(&mut self) -> String {
        let first = match self.peek_token(0) {
            Some(token) if token.text != "\n" => token.clone(),
            _ => return String::new(),
        };
        let start_offset = first.start;
        let mut end_offset = first.end;
        while self.pos < self.tokens.len() && self.peek_text(0) != "\n" {
            end_offset = self.tokens[self.pos].end;
            self.pos += 1;
        }
        if self.peek_text(0) == "\n" {
            self.pos += 1;
        }
        strip(&self.text[start_offset..end_offset]).to_string()
    }

    /// 解析整份文件；出错返回 Err。
    pub fn parse(&mut self) -> Result<GrammarConfig, Error> {
        while !self.failed() && self.pos < self.tokens.len() {
            self.skip_nl();
            if self.pos >= self.tokens.len() {
                break;
            }
            self.parse_statement();
            // 让所有文法层报错都能指回**原文件**行号：没有带行号的，用出错那
            // 一刻记下的行号补一个（条件编译会丢掉整行，行号映射在这里生效）
            if self.failed() && self.error.line == 0 {
                self.error.line = self.fail_line;
            }
        }
        if self.failed() {
            return Err(self.error.clone());
        }
        match self.validate_and_build() {
            Some(config) => Ok(config),
            None => Err(self.error.clone()),
        }
    }
}

/// 指令解析（impl GramParser 的其余部分）。
pub(crate) mod directives;

/// 语句分发、产生式解析、交叉校验与公开加载 API。
pub(crate) mod build;

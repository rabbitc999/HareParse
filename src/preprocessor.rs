//! .gram 文本的条件编译预处理（对应 C++ 版 preprocessor.cpp，逐函数忠实移植）。
//!
//! 在文法解析之前跑一遍纯文本处理：逐行扫描、维护 `%if` 栈，条件为假的
//! 整行丢掉，条件为真的整行原样保留。注释、字符串字面量与
//! `%code ... %endcode` 用户代码块里的 `%if` 不当指令看待。
//!
//! 条件只能来自命令行 `--define NAME[=VALUE]`；文法里引用不到的变量一律为假。

use crate::error::Error;
use crate::grammar_types::DefineMap;

/// 预处理结果。
#[derive(Clone, Debug, Default)]
pub struct PreprocessResult {
    /// 处理后的文本。
    ///
    /// 文本里一个条件编译指令都没有时，这里与输入**逐字节相同**（恒等
    /// 快路径，不重组行）；有条件编译指令时，只有条件为假的整行被丢掉。
    pub text: String,
    /// 行号映射：处理后第 i 行（1 起）对应原文件第 line_map[i - 1] 行。
    ///
    /// 没有条件编译指令时为空（此时行号就是恒等的）。
    pub line_map: Vec<usize>,
}

/// 去掉首尾空白（与 C++ 版本模块的 strip 一致，含 \v \f）。
fn strip_local(text: &str) -> &str {
    text.trim_matches(|ch| matches!(ch, ' ' | '\t' | '\n' | '\r' | '\u{b}' | '\u{c}'))
}

/// 按行切分，保留每行原本的行尾（`\n` 或 `\r\n`）。
///
/// 保留行尾是为了「条件为真的行原样回写」——只有这样，没有条件编译指令的
/// 文法才可能与改动前逐字节相同。
fn split_lines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let bytes = text.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        match text[index..].find('\n') {
            Some(offset) => {
                let found = index + offset;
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

/// 去掉行尾的换行符。
fn trim_line_end(line: &str) -> &str {
    line.trim_end_matches(|ch| ch == '\n' || ch == '\r')
}

/// 变量名首字符。
fn is_name_start(ch: u8) -> bool {
    ch == b'_' || ch.is_ascii_alphabetic()
}

/// 变量名后续字符。
fn is_name_part(ch: u8) -> bool {
    is_name_start(ch) || ch.is_ascii_digit()
}

/// 判断一段文本是否以某个指令关键字开头。
///
/// 关键字后面必须是空白或行尾，所以 `%iffoo` / `%endifx` 不会被认成指令。
fn match_keyword(text: &str, keyword: &str) -> bool {
    let Some(rest) = text.strip_prefix(keyword) else {
        return false;
    };
    if rest.is_empty() {
        return true;
    }
    matches!(rest.as_bytes()[0], b' ' | b'\t' | b'\r')
}

/// 判断标记关键字后面只剩空白（即标记单独成行）。
fn is_marker_tail(body: &str, from: usize) -> bool {
    body[from..]
        .bytes()
        .all(|ch| ch == b' ' || ch == b'\t' || ch == b'\r')
}

/// 找出一行里第一个「有意义」的字符位置。
///
/// 跳过空白、`//` 行注释与 C 风格块注释；字符串 / 字符字面量内部的内容一律不当
/// 指令看待。顺带更新跨行状态：块注释与 `%code ... %endcode` 代码块
/// （后者对 `%if` 是不透明区）。
///
/// 返回位置；整行都是空白 / 注释时返回 None。
fn first_meaningful(body: &str, in_block_comment: &mut bool, in_code_block: &mut bool) -> Option<usize> {
    let bytes = body.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        let ch = bytes[index];
        if *in_block_comment {
            let found = body[index..].find("*/")?;
            *in_block_comment = false;
            index = index + found + 2;
            continue;
        }
        if ch == b' ' || ch == b'\t' || ch == b'\r' {
            index += 1;
            continue;
        }
        if ch == b'/' && index + 1 < bytes.len() && bytes[index + 1] == b'/' {
            return None;
        }
        if ch == b'/' && index + 1 < bytes.len() && bytes[index + 1] == b'*' {
            *in_block_comment = true;
            index += 2;
            continue;
        }
        if ch == b'"' || ch == b'\'' {
            let quote = ch;
            let mut cursor = index + 1;
            let mut closed = false;
            while cursor < bytes.len() {
                if bytes[cursor] == b'\\' {
                    cursor += 2;
                    continue;
                }
                if bytes[cursor] == quote {
                    cursor += 1;
                    closed = true;
                    break;
                }
                cursor += 1;
            }
            if !closed {
                return None;
            }
            index = cursor;
            continue;
        }
        if body[index..].starts_with("%code") && is_marker_tail(body, index + 5) {
            // %code ... %endcode：用户代码不透明区
            *in_code_block = true;
            return Some(index);
        }
        if body[index..].starts_with("%endcode") && is_marker_tail(body, index + 8) {
            *in_code_block = false;
            return Some(index);
        }
        return Some(index);
    }
    None
}

/// 去掉条件里的 `//` 行注释与 C 风格块注释，再去掉首尾空白。
fn clean_condition(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut result = String::new();
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == b'/' && index + 1 < bytes.len() && bytes[index + 1] == b'/' {
            break;
        }
        if bytes[index] == b'/' && index + 1 < bytes.len() && bytes[index + 1] == b'*' {
            match text[index + 2..].find("*/") {
                Some(offset) => index = index + 2 + offset + 2,
                None => break,
            }
            continue;
        }
        // 单字节逐个追加（条件里出现多字节字符时按 UTF-8 char 复制）
        if bytes[index] < 0x80 {
            result.push(bytes[index] as char);
            index += 1;
        } else {
            let ch = text[index..].chars().next().unwrap_or('\u{FFFD}');
            result.push(ch);
            index += ch.len_utf8();
        }
    }
    strip_local(&result).to_string()
}

/// 条件表达式递归下降求值器。
///
/// 文法（优先级从低到高）：OR := AND ('||' AND)*；AND := NOT ('&&' NOT)*；
/// NOT := '!' NOT | ATOM；ATOM := NAME | '(' OR ')'。
struct ConditionParser<'a> {
    text: &'a str,
    defines: &'a DefineMap,
    pos: usize,
    error: Option<Error>,
}

impl<'a> ConditionParser<'a> {
    /// 用原文 `text` 与宏表 `defines` 构造条件表达式解析器，位置置于开头。
    fn new(text: &'a str, defines: &'a DefineMap) -> ConditionParser<'a> {
        ConditionParser {
            text,
            defines,
            pos: 0,
            error: None,
        }
    }

    /// 是否已经记录了解析错误。
    fn failed(&self) -> bool {
        self.error.is_some()
    }

    /// 记录第一条错误 `message`；已有错误时不覆盖。
    fn fail(&mut self, message: String) {
        if self.error.is_none() {
            self.error = Some(Error::new(message, 0));
        }
    }

    /// 求值整个表达式；表达式语法错误时返回 None（错误已记录）。
    fn parse(&mut self) -> Option<bool> {
        let value = self.parse_or()?;
        if self.failed() {
            return None;
        }
        self.skip_space();
        if self.pos < self.text.len() {
            let ch = self.text[self.pos..].chars().next()?;
            self.fail(format!("条件表达式里有非法字符 '{}'", ch));
            return None;
        }
        Some(value)
    }

    /// 跳过当前位置的空格、制表符与回车。
    fn skip_space(&mut self) {
        let bytes = self.text.as_bytes();
        while self.pos < bytes.len()
            && (bytes[self.pos] == b' ' || bytes[self.pos] == b'\t' || bytes[self.pos] == b'\r')
        {
            self.pos += 1;
        }
    }

    /// 当前位置是否匹配一段文本（先跳过空白）。
    fn accept(&mut self, text: &str) -> bool {
        self.skip_space();
        if self.text[self.pos..].starts_with(text) {
            self.pos += text.len();
            true
        } else {
            false
        }
    }

    /// 记录「运算符缺少操作数」的错误。
    fn fail_missing_operand(&mut self) {
        self.fail(
            "条件表达式里运算符缺操作数（'&&' / '||' / '!' 两侧都要有变量或括号)".to_string(),
        );
    }

    /// OR := AND ('||' AND)*
    fn parse_or(&mut self) -> Option<bool> {
        let mut value = self.parse_and()?;
        if self.failed() {
            return None;
        }
        while !self.failed() && self.accept("||") {
            let right = self.parse_and()?;
            if self.failed() {
                return None;
            }
            value = value || right;
        }
        Some(value)
    }

    /// AND := NOT ('&&' NOT)*
    fn parse_and(&mut self) -> Option<bool> {
        let mut value = self.parse_not()?;
        if self.failed() {
            return None;
        }
        while !self.failed() && self.accept("&&") {
            let right = self.parse_not()?;
            if self.failed() {
                return None;
            }
            value = value && right;
        }
        Some(value)
    }

    /// NOT := '!' NOT | ATOM
    fn parse_not(&mut self) -> Option<bool> {
        self.skip_space();
        let bytes = self.text.as_bytes();
        if self.pos < bytes.len() && bytes[self.pos] == b'!' {
            self.pos += 1;
            return self.parse_not().map(|value| !value);
        }
        self.parse_atom()
    }

    /// ATOM := NAME | '(' OR ')'
    fn parse_atom(&mut self) -> Option<bool> {
        self.skip_space();
        if self.pos >= self.text.len() {
            self.fail_missing_operand();
            return None;
        }
        let ch = self.text.as_bytes()[self.pos];
        if ch == b'(' {
            self.pos += 1;
            let value = self.parse_or()?;
            if self.failed() {
                return None;
            }
            self.skip_space();
            if self.pos >= self.text.len() || self.text.as_bytes()[self.pos] != b')' {
                self.fail("条件表达式的括号不配平（少了 ')'）".to_string());
                return None;
            }
            self.pos += 1;
            return Some(value);
        }
        if ch == b')' {
            self.fail("条件表达式的括号不配平（多了 ')'）".to_string());
            return None;
        }
        if is_name_start(ch) {
            let begin = self.pos;
            while self.pos < self.text.len() && is_name_part(self.text.as_bytes()[self.pos]) {
                self.pos += 1;
            }
            let name = &self.text[begin..self.pos];
            // 没传 --define 的变量一律为假（不报错）
            return Some(self.defines.get(name).copied().unwrap_or(false));
        }
        if ch == b'&' || ch == b'|' {
            self.fail_missing_operand();
            return None;
        }
        let display = self.text[self.pos..].chars().next()?;
        self.fail(format!(
            "条件表达式里有非法字符 '{}'（只支持 || / && / ! / 括号 / 变量名）",
            display
        ));
        None
    }
}

/// %if 栈里的一层。
#[derive(Clone, Copy, Debug)]
struct IfFrame {
    /// 外层是否生效
    parent_active: bool,
    /// 这一层是否已经有分支命中
    taken: bool,
    /// %else 是否已经出现
    else_seen: bool,
    /// 当前分支是否生效
    active: bool,
    /// %if 的原文件行号
    line: usize,
}

/// 求值一份条件，并把错误挂到指定行。
fn eval_condition(
    text: &str,
    defines: &DefineMap,
    line: usize,
) -> Result<bool, Error> {
    if strip_local(text).is_empty() {
        return Err(Error::new(
            "条件编译指令后面要写条件（例如 `%if DEBUG` 或 `%if DEBUG && !QUIET`）",
            line,
        ));
    }
    // 表达式层的报错没带行号，这里换成指令所在的行
    match Preprocessor::evaluate_condition(text, defines) {
        Ok(value) => Ok(value),
        Err(cause) => Err(Error::new(cause.message, line)),
    }
}

/// 条件编译预处理器。
pub struct Preprocessor;

impl Preprocessor {
    /// 执行条件编译预处理。
    ///
    /// * `text`：.gram 原文（允许带 UTF-8 BOM）。
    /// * `defines`：条件变量表（`--define` 解析出来的结果）。
    ///
    /// 指令配对或条件表达式语法有误时返回错误（带原文件行号）。
    pub fn run(text: &str, defines: &DefineMap) -> Result<PreprocessResult, Error> {
        // 容忍记事本等工具写出的 UTF-8 BOM（与文法加载器的处理一致）
        let body = text.strip_prefix('\u{FEFF}').unwrap_or(text);

        let lines = split_lines(body);
        let mut frames: Vec<IfFrame> = Vec::new();
        let mut output = String::new();
        let mut map: Vec<usize> = Vec::new();
        let mut in_block_comment = false;
        let mut in_code_block = false;
        let mut saw_directive = false;

        let mut post_end = "";
        for (index, line) in lines.iter().enumerate() {
            let content = trim_line_end(line);
            let line_number = index + 1;
            let active = frames.last().map_or(true, |frame| frame.active);

            let mut position: Option<usize> = None;
            if !post_end.is_empty() {
                if strip_local(content) == post_end {
                    post_end = "";
                }
            } else if in_code_block {
                // %code ... %endcode 里原样保留，直到单独成行的 %endcode
                if strip_local(content) == "%endcode" {
                    in_code_block = false;
                }
            } else {
                position = first_meaningful(content, &mut in_block_comment, &mut in_code_block);
                if let Some(found) = position {
                    let marker = strip_local(&content[found..]);
                    if marker == "%postlex" {
                        post_end = "%endpostlex";
                    } else if marker == "%posttokens" {
                        post_end = "%endposttokens";
                    }
                }
                if let Some(found) = position {
                    if content[found..].starts_with("%{{") {
                        return Err(Error::new(
                            "%{{ ... }}% 语法已禁用；请改用单独成行的 %code 与 %endcode",
                            line_number,
                        ));
                    }
                }
            }

            let head = position.map_or("", |found| &content[found..]);
            let is_directive = !in_code_block
                && position.is_some()
                && head.starts_with('%');

            if is_directive && (match_keyword(head, "%ifdef") || match_keyword(head, "%ifndef")) {
                return Err(Error::new(
                    "%ifdef / %ifndef 不支持：请写 `%if NAME` 或 `%if !NAME`",
                    line_number,
                ));
            }

            if is_directive && match_keyword(head, "%if") {
                saw_directive = true;
                let value = eval_condition(&clean_condition(&head[3..]), defines, line_number)?;
                frames.push(IfFrame {
                    parent_active: active,
                    taken: value,
                    else_seen: false,
                    active: active && value,
                    line: line_number,
                });
                continue;
            }
            if is_directive && match_keyword(head, "%elif") {
                saw_directive = true;
                let frame = frames.last_mut().ok_or_else(|| {
                    Error::new(
                        "%elif 没有对应的 %if（每个 %elif 都必须写在某个 %if 块里）",
                        line_number,
                    )
                })?;
                if frame.else_seen {
                    return Err(Error::new(
                        format!(
                            "%elif 不能出现在 %else 之后（第 {} 行的 %if 已经有 %else 分支）",
                            frame.line
                        ),
                        line_number,
                    ));
                }
                let value = eval_condition(&clean_condition(&head[5..]), defines, line_number)?;
                frame.active = frame.parent_active && !frame.taken && value;
                frame.taken = frame.taken || value;
                continue;
            }
            if is_directive && match_keyword(head, "%else") {
                saw_directive = true;
                let frame = frames.last_mut().ok_or_else(|| {
                    Error::new(
                        "%else 没有对应的 %if（每个 %else 都必须写在某个 %if 块里）",
                        line_number,
                    )
                })?;
                if frame.else_seen {
                    return Err(Error::new("%else 一个 %if 块里最多写一次", line_number));
                }
                let tail = clean_condition(&head[5..]);
                if !tail.is_empty() {
                    return Err(Error::new(
                        format!("%else 后面不能再写内容，实际得到 '{}'", tail),
                        line_number,
                    ));
                }
                frame.else_seen = true;
                frame.active = frame.parent_active && !frame.taken;
                frame.taken = true;
                continue;
            }
            if is_directive && match_keyword(head, "%endif") {
                saw_directive = true;
                if frames.is_empty() {
                    return Err(Error::new(
                        "%endif 没有对应的 %if（多余的 %endif）",
                        line_number,
                    ));
                }
                let tail = clean_condition(&head[6..]);
                if !tail.is_empty() {
                    return Err(Error::new(
                        format!("%endif 后面不能再写内容，实际得到 '{}'", tail),
                        line_number,
                    ));
                }
                frames.pop();
                continue;
            }

            if active {
                output.push_str(line);
                map.push(line_number);
            }
        }

        if let Some(frame) = frames.last() {
            return Err(Error::new(
                format!(
                    "%if 未闭合（这个 %if 没有对应的 %endif；{} 层没配对）",
                    frames.len()
                ),
                frame.line,
            ));
        }

        if !saw_directive {
            // 一个条件编译指令都没有：原样返回，保证产物逐字节相同
            return Ok(PreprocessResult {
                text: text.to_string(),
                line_map: Vec::new(),
            });
        }
        Ok(PreprocessResult {
            text: output,
            line_map: map,
        })
    }

    /// 求值一个条件表达式（`||` / `&&` / `!` / 括号 / 变量名）。
    ///
    /// 未定义的变量为假；表达式语法有误时返回错误。
    pub fn evaluate_condition(condition: &str, defines: &DefineMap) -> Result<bool, Error> {
        let text = strip_local(condition);
        if text.is_empty() {
            return Err(Error::new("条件表达式为空", 0));
        }
        let mut parser = ConditionParser::new(text, defines);
        match parser.parse() {
            Some(value) => Ok(value),
            None => Err(parser
                .error
                .unwrap_or_else(|| Error::new("条件表达式求值失败但未记录错误", 0))),
        }
    }

    /// 把 `--define NAME=VALUE` 的 VALUE 解释成真假。
    ///
    /// `0` / `false` / `no` / `off`（大小写不敏感）与空串为假，其余非空为真。
    pub fn parse_define_value(value: &str) -> bool {
        if value.is_empty() {
            return false;
        }
        let lowered = value.to_ascii_lowercase();
        !(lowered == "0" || lowered == "false" || lowered == "no" || lowered == "off")
    }

    /// 变量名是否合法（`[A-Za-z_][A-Za-z0-9_]*`）。
    pub fn is_valid_name(name: &str) -> bool {
        if name.is_empty() {
            return false;
        }
        let bytes = name.as_bytes();
        if !is_name_start(bytes[0]) {
            return false;
        }
        bytes.iter().all(|&ch| is_name_part(ch))
    }

    /// 把 `--define` 的 `NAME` / `NAME=VALUE` 原文拆成名字与真假。
    ///
    /// 变量名不合法时返回错误。
    pub fn parse_define_argument(argument: &str) -> Result<(String, bool), Error> {
        let (name, value) = match argument.find('=') {
            Some(found) => (
                &argument[..found],
                Self::parse_define_value(&argument[found + 1..]),
            ),
            None => (argument, true),
        };
        if !Self::is_valid_name(name) {
            return Err(Error::new(
                format!(
                    "--define 的变量名必须是 [A-Za-z_][A-Za-z0-9_]*，实际得到 '{}'",
                    name
                ),
                0,
            ));
        }
        Ok((name.to_string(), value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 无指令恒等() {
        let text = "%mode lalr\ns := a ;\n";
        let result = Preprocessor::run(text, &DefineMap::new()).expect("预处理失败");
        assert_eq!(result.text, text);
        assert!(result.line_map.is_empty());
    }

    #[test]
    fn 条件分支筛选() {
        let mut defines = DefineMap::new();
        defines.insert("DEBUG".to_string(), true);
        let text = "%if DEBUG\nkept\n%else\ndropped\n%endif\nafter\n";
        let result = Preprocessor::run(text, &defines).expect("预处理失败");
        assert_eq!(result.text, "kept\nafter\n");
        assert_eq!(result.line_map, vec![2, 6]);

        let text = "%if !DEBUG\nno\n%elif QUIET\nno2\n%else\nyes\n%endif\nend\n";
        let result = Preprocessor::run(text, &defines).expect("预处理失败");
        assert_eq!(result.text, "yes\nend\n");
    }

    #[test]
    fn 代码块内不识别指令() {
        let text = "%code\n%if DEBUG\nbody();\n%endcode\n%if DEBUG\nkept\n%endif\n";
        let result = Preprocessor::run(text, &DefineMap::new()).expect("预处理失败");
        // %code ... %endcode 是不透明区：块里的 %if 不是指令，块本身原样保留；
        // 块外的 %if DEBUG 求值为假，kept 行被丢
        assert_eq!(result.text, "%code
%if DEBUG
body();
%endcode
");
    }

    #[test]
    fn 条件表达式求值() {
        let mut defines = DefineMap::new();
        defines.insert("A".to_string(), true);
        defines.insert("B".to_string(), false);
        assert!(Preprocessor::evaluate_condition("A && !B", &defines).unwrap());
        assert!(Preprocessor::evaluate_condition("B || A", &defines).unwrap());
        assert!(!Preprocessor::evaluate_condition("A && (B || !A)", &defines).unwrap());
        assert!(!Preprocessor::evaluate_condition("UNDEFINED", &defines).unwrap());
        assert!(Preprocessor::evaluate_condition("A &&", &defines).is_err());
        assert!(Preprocessor::evaluate_condition("(A", &defines).is_err());
    }

    #[test]
    /// 测试：`%define` 名字/取值参数解析成布尔标志的规则。
    fn define参数解析() {
        assert!(Preprocessor::parse_define_argument("DEBUG").unwrap().1);
        assert!(!Preprocessor::parse_define_argument("DEBUG=0").unwrap().1);
        assert!(!Preprocessor::parse_define_argument("DEBUG=off").unwrap().1);
        assert!(Preprocessor::parse_define_argument("DEBUG=yes").unwrap().1);
        assert!(Preprocessor::parse_define_argument("1BAD").is_err());
    }
}

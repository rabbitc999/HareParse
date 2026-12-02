//! 语义动作翻译：把 `$$` / `$n` 等写法翻译成普通 C 语句。
//!
//! 对应 C++ `action_translator.cpp`。语义值类型由用户提供：`$n` 展开成
//! 分析栈里的语义槽位，`$$` 展开成 `result.value`，其余按普通 C 表达式生成。
//! 词法分析与偏移都按**字节**处理（与 C++ 的 `std::string` 索引一致）；
//! 无法识别的字符（含非 ASCII 字节）按原实现的 finditer 语义直接跳过。

use std::collections::BTreeMap;

use crate::analysis_mode::{is_dd_mode, is_lr_mode};
use crate::error::{expect_internal, Error};

/// 标量类型构造写法：`int32($1)` 之类 -> 对应的 C 类型名。
fn action_type_table(dtype: &str) -> Option<&'static str> {
    match dtype {
        "char" => Some("char"),
        "int8" => Some("int8_t"),
        "uint8" => Some("uint8_t"),
        "int16" => Some("int16_t"),
        "uint16" => Some("uint16_t"),
        "int32" => Some("int32_t"),
        "uint32" => Some("uint32_t"),
        "int64" => Some("int64_t"),
        "uint64" => Some("uint64_t"),
        "float" => Some("float"),
        "double" => Some("double"),
        _ => None,
    }
}

/// C# 的基础类型构造表：`int32($1)` 之类 -> 语言里的基础类型名。
fn csharp_type_table(dtype: &str) -> Option<&'static str> {
    match dtype {
        "char" => Some("char"),
        "int8" => Some("byte"),
        "uint8" => Some("short"),
        "int16" => Some("short"),
        "uint16" => Some("int"),
        "int32" => Some("int"),
        "uint32" => Some("long"),
        "int64" => Some("long"),
        "uint64" => Some("long"),
        "float" => Some("double"),
        "double" => Some("double"),
        _ => None,
    }
}

/// Rust 的基础类型构造表：`int32($1)` 之类 -> Rust 的基础类型名。
fn rust_type_table(dtype: &str) -> Option<&'static str> {
    match dtype {
        "char" => Some("u8"),
        "int8" => Some("i8"),
        "uint8" => Some("u8"),
        "int16" => Some("i16"),
        "uint16" => Some("u16"),
        "int32" => Some("i32"),
        "uint32" => Some("u32"),
        "int64" => Some("i64"),
        "uint64" => Some("u64"),
        "float" => Some("f32"),
        "double" => Some("f64"),
        _ => None,
    }
}

/// Go 的基础类型构造表：`int32($1)` 之类 -> Go 的基础类型名。
fn go_type_table(dtype: &str) -> Option<&'static str> {
    match dtype {
        "char" => Some("byte"),
        "int8" => Some("int8"),
        "uint8" => Some("uint8"),
        "int16" => Some("int16"),
        "uint16" => Some("uint16"),
        "int32" => Some("int32"),
        "uint32" => Some("uint32"),
        "int64" => Some("int64"),
        "uint64" => Some("uint64"),
        "float" => Some("float32"),
        "double" => Some("float64"),
        _ => None,
    }
}

/// 二元运算符优先级（数字越大越先结合）。
fn binary_precedence(op: &str) -> Option<i32> {
    let precedence = match op {
        "||" => 1,
        "&&" => 2,
        "|" => 3,
        "^" => 4,
        "&" => 5,
        "==" | "!=" => 6,
        "<" | ">" | "<=" | ">=" => 7,
        "<<" | ">>" => 8,
        "+" | "-" => 9,
        "*" | "/" | "%" => 10,
        _ => return None,
    };
    Some(precedence)
}

/// Python 产物的二元运算符优先级表（在 C 表上补 and / or）。
fn python_binary_precedence(op: &str) -> Option<i32> {
    match op {
        "or" => Some(1),
        "and" => Some(2),
        _ => binary_precedence(op),
    }
}

fn is_digit_char(ch: u8) -> bool {
    ch.is_ascii_digit()
}

fn is_word_char(ch: u8) -> bool {
    ch.is_ascii_alphanumeric() || ch == b'_'
}

/// 判断一段文本是不是合法标识符（$line / $token 这类伪变量用）。
fn is_identifier_text(text: &str) -> bool {
    if text.is_empty() {
        return false;
    }
    let bytes = text.as_bytes();
    for (index, ch) in bytes.iter().enumerate() {
        let word = ch.is_ascii_alphanumeric() || *ch == b'_';
        if !word || (index == 0 && is_digit_char(*ch)) {
            return false;
        }
    }
    true
}

/// 动作表达式节点类别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExprKind {
    /// C 标量表达式 / 标识符 / 函数实参
    Raw,
    /// 二元运算
    Cbin,
    /// 一元运算
    Cun,
    /// 三元运算
    Ctern,
    /// 成员访问
    Cfield,
    /// 函数调用
    Ccall,
    /// 类型转换
    Ccast,
}

/// 左值类别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LvKind {
    /// 不是左值
    None,
    /// `$$`
    Result,
    /// `$n`
    Slot,
}

/// 动作表达式节点。code 是普通 C 表达式文本；lv_kind 描述能否作为赋值左值。
#[derive(Debug, Clone)]
pub struct ExprNode {
    /// 节点类别
    pub kind: ExprKind,
    /// C 表达式文本
    pub code: String,
    /// 左值类别
    pub lv_kind: LvKind,
    /// `$n` 在动作原文里的字节偏移（报错定位用）
    pub lv_offset: usize,
}

impl Default for ExprNode {
    fn default() -> Self {
        ExprNode {
            kind: ExprKind::Raw,
            code: String::new(),
            lv_kind: LvKind::None,
            lv_offset: 0,
        }
    }
}

impl ExprNode {
    fn raw(code: String) -> Self {
        ExprNode {
            kind: ExprKind::Raw,
            code,
            ..Default::default()
        }
    }
}

/// %union 的按符号成员表（每条产生式一份）。
///
/// 生成器在翻译每条产生式之前填好：符号名到 %union 成员名的映射、左部符号
/// （供 `$$` 用）、以及「第 n 个 $ 对应哪个符号」（供 `$n` 用）。
/// `symbol_member` 为空表示文法没写 %union，翻译器生成裸的
/// values[n] / result.value。
#[derive(Debug, Clone, Default)]
pub struct UnionValueSpec<'a> {
    /// 符号 -> 成员
    pub symbol_member: Option<&'a BTreeMap<String, String>>,
    /// 左部符号（`$$` 用）
    pub lhs_symbol: String,
    /// 第 n 个 $ 对应的符号（0 起）
    pub slot_symbols: Vec<String>,
    /// 产生式编号（报错用；< 0 表示未知）
    pub production_id: i32,
}

/// 动作词法单元。
#[derive(Debug, Clone)]
pub struct Token {
    /// num / str / id / dollar / op
    pub kind: String,
    /// 原文
    pub text: String,
    /// 起始偏移
    pub start: usize,
    /// 结束偏移
    pub end: usize,
}

/// 词法分析一条动作文本（对应 Python 的 _TOKEN_RE.finditer）。
pub fn tokenize_action(action: &str) -> Vec<Token> {
    let bytes = action.as_bytes();
    let size = bytes.len();
    let mut tokens: Vec<Token> = Vec::new();
    let mut index = 0usize;
    while index < size {
        let ch = bytes[index];
        // 空白
        if (ch as char).is_ascii_whitespace() {
            index += 1;
            continue;
        }
        // 数字（含小数与科学计数法）
        let mut cursor = index;
        let numeric = if is_digit_char(ch) {
            while cursor < size && is_digit_char(bytes[cursor]) {
                cursor += 1;
            }
            if cursor < size && bytes[cursor] == b'.' {
                cursor += 1;
                while cursor < size && is_digit_char(bytes[cursor]) {
                    cursor += 1;
                }
            }
            true
        } else if ch == b'.' && index + 1 < size && is_digit_char(bytes[index + 1]) {
            cursor += 1;
            while cursor < size && is_digit_char(bytes[cursor]) {
                cursor += 1;
            }
            true
        } else {
            false
        };
        if numeric {
            if cursor < size && (bytes[cursor] == b'e' || bytes[cursor] == b'E') {
                let mut probe = cursor + 1;
                if probe < size && (bytes[probe] == b'+' || bytes[probe] == b'-') {
                    probe += 1;
                }
                if probe < size && is_digit_char(bytes[probe]) {
                    while probe < size && is_digit_char(bytes[probe]) {
                        probe += 1;
                    }
                    cursor = probe;
                }
            }
            tokens.push(Token {
                kind: "num".to_string(),
                text: action[index..cursor].to_string(),
                start: index,
                end: cursor,
            });
            index = cursor;
            continue;
        }
        // 字符串字面量
        if ch == b'"' || ch == b'\'' {
            let quote = ch;
            cursor = index + 1;
            while cursor < size {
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
            if cursor <= size
                && cursor > index + 1
                && bytes.get(cursor - 1) == Some(&quote)
            {
                tokens.push(Token {
                    kind: "str".to_string(),
                    text: action[index..cursor].to_string(),
                    start: index,
                    end: cursor,
                });
                index = cursor;
                continue;
            }
        }
        // 标识符
        if ch.is_ascii_alphabetic() || ch == b'_' {
            cursor = index + 1;
            while cursor < size && is_word_char(bytes[cursor]) {
                cursor += 1;
            }
            tokens.push(Token {
                kind: "id".to_string(),
                text: action[index..cursor].to_string(),
                start: index,
                end: cursor,
            });
            index = cursor;
            continue;
        }
        // $$ / $n / $line 之类的伪变量
        if ch == b'$' {
            cursor = index + 1;
            if cursor < size && bytes[cursor] == b'$' {
                cursor += 1;
            } else {
                while cursor < size && is_digit_char(bytes[cursor]) {
                    cursor += 1;
                }
                // $line / $column / $token / $code / $message：字母开头的伪变量
                if cursor == index + 1
                    && cursor < size
                    && (bytes[cursor].is_ascii_alphabetic() || bytes[cursor] == b'_')
                {
                    cursor += 1;
                    while cursor < size && is_word_char(bytes[cursor]) {
                        cursor += 1;
                    }
                }
            }
            if cursor > index + 1 {
                tokens.push(Token {
                    kind: "dollar".to_string(),
                    text: action[index..cursor].to_string(),
                    start: index,
                    end: cursor,
                });
                index = cursor;
                continue;
            }
        }
        // 运算符：先试双字符
        const TWO_CHAR_OPS: [&str; 8] =
            ["&&", "||", "<<", ">>", "<=", ">=", "==", "!="];
        let mut matched = false;
        for op in TWO_CHAR_OPS {
            if index + 2 <= size && &action[index..index + 2] == op {
                tokens.push(Token {
                    kind: "op".to_string(),
                    text: op.to_string(),
                    start: index,
                    end: index + 2,
                });
                index += 2;
                matched = true;
                break;
            }
        }
        if matched {
            continue;
        }
        const SINGLE_OPS: &str = "+-*/%^&|!~<>=?:(.)[];,.";
        if SINGLE_OPS.contains(ch as char) {
            tokens.push(Token {
                kind: "op".to_string(),
                text: (ch as char).to_string(),
                start: index,
                end: index + 1,
            });
            index += 1;
            continue;
        }
        // 无法识别的字符被正则的 finditer 直接跳过
        index += 1;
    }
    tokens
}

/// 把 Yacc 风格动作表达式翻译为 C 语句的翻译器。
pub struct ActionTranslator<'a> {
    action: String,
    mode: String,
    slr_mode: bool,
    rhs_length: i32,
    /// 这条产生式右部有几个符号（$n 的上界；0 = 调用方没给，不校验）。
    ///
    /// 与 `rhs_length` 的区别：`rhs_length` 只对 LR 有意义（算槽位下标要用），
    /// 这个是**任何模式**都传的右部符号个数，用来拦 `$3` 写在只有两个符号的
    /// 规则里这种越界引用。
    slot_count: i32,
    tokens: Vec<Token>,
    pos: usize,
    union_spec: Option<&'a UnionValueSpec<'a>>,
    union: bool,
    cpp17: bool,
    python: bool,
    csharp: bool,
    rust: bool,
    go: bool,
    error: Option<Error>,
}

impl<'a> ActionTranslator<'a> {
    /// 构造翻译器并做词法分析。
    pub fn new(
        action: String,
        mode: String,
        union_spec: Option<&'a UnionValueSpec<'a>>,
        cpp17: bool,
        python: bool,
        csharp_style: bool,
        rust_style: bool,
        go_style: bool,
    ) -> Self {
        let union = union_spec.map(|spec| spec.symbol_member.is_some()).unwrap_or(false);
        // LR 家族（含 lr0 / lr1 教学模式）都用 LR 状态栈取 $n
        let slr_mode = is_lr_mode(&mode);
        let tokens = tokenize_action(&action);
        ActionTranslator {
            action,
            mode,
            slr_mode,
            rhs_length: 0,
            slot_count: 0,
            tokens,
            pos: 0,
            union_spec,
            union,
            cpp17,
            python,
            csharp: csharp_style,
            rust: rust_style,
            go: go_style,
            error: None,
        }
    }

    /// 是否已经出错。
    pub fn failed(&self) -> bool {
        self.error.is_some()
    }

    /// 记录第一个错误（错误槽已满时不覆盖）。
    fn fail(&mut self, message: String) {
        if self.error.is_none() {
            self.error = Some(Error::new(message, 0));
        }
    }

    fn member_of(&self, symbol: &str) -> Option<&str> {
        if !self.union {
            return None;
        }
        let spec = expect_internal(self.union_spec, "%union 成员表缺失");
        expect_internal(spec.symbol_member, "%union 成员映射缺失").get(symbol).map(|value| value.as_str())
    }

    /// `$n` 的「.成员」后缀。
    fn slot_member_suffix(&mut self, index: i32) -> String {
        if !self.union {
            return String::new();
        }
        let spec = expect_internal(self.union_spec, "%union 成员表缺失");
        if index < 1 || (index as usize) > spec.slot_symbols.len() {
            return String::new();
        }
        let symbol = spec.slot_symbols[(index - 1) as usize].clone();
        match self.member_of(&symbol) {
            Some(member) => format!(".{}", member),
            None => {
                self.fail(format!(
                    "动作 '{}'：{}的 ${}（符号 {}）没有绑定 %union 成员，写 %union 时每个被 $n 引用的符号都要用 %type <成员> 或 %token <成员> 绑定",
                    self.action,
                    self.production_where(),
                    index,
                    symbol
                ));
                String::new()
            }
        }
    }

    /// `$$` 的「.成员」后缀（取左部符号绑定的成员）。
    fn lhs_member_suffix(&mut self) -> String {
        if !self.union {
            return String::new();
        }
        let lhs = expect_internal(self.union_spec, "%union 成员表缺失")
            .lhs_symbol
            .clone();
        match self.member_of(&lhs) {
            Some(member) => format!(".{}", member),
            None => {
                self.fail(format!(
                    "动作 '{}'：{}的 $$(左部符号 {})没有绑定 %union 成员，请用 %type <成员> 绑定它",
                    self.action,
                    self.production_where(),
                    lhs
                ));
                String::new()
            }
        }
    }

    /// 当前产生式的描述文本（报错定位用）。
    fn production_where(&self) -> String {
        let spec = match self.union_spec {
            Some(spec) => spec,
            None => return String::new(),
        };
        if spec.production_id < 0 {
            return String::new();
        }
        format!("产生式 P{} ", spec.production_id)
    }

    /// 写了 %union 时给内置写法的补充提示。
    fn union_hint(&self) -> String {
        if !self.union {
            return String::new();
        }
        "；写了 %union 时语义值就是联合体本身，直接写 $n.<成员名>".to_string()
    }

    fn peek(&self) -> Option<&str> {
        self.tokens.get(self.pos).map(|token| token.text.as_str())
    }

    fn accept(&mut self, text: &str) -> bool {
        if self.peek() == Some(text) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, text: &str) {
        if !self.accept(text) {
            let current = self.peek().unwrap_or("None").to_string();
            self.fail(format!(
                "动作 '{}' 期望 '{}'，实际遇到 '{}'",
                self.action, text, current
            ));
        }
    }

    /// `$index` 对应的 C 语义值表达式。
    fn custom_value_code(&mut self, index: i32) -> String {
        // $n 越界（含 $0）：右部没有这个符号，生成出来的成员后缀会缺一段，
        // 用户只能对着产物的 C 类型错误猜——这里直接拦在生成期。
        if self.slot_count > 0 && (index < 1 || index > self.slot_count) {
            self.fail(format!(
                "动作 '{}'：{}的 ${} 越界：这条产生式右部只有 {} 个符号{}",
                self.action,
                self.production_where(),
                index,
                self.slot_count,
                if index < 1 { "（$n 从 $1 起）" } else { "" }
            ));
            return String::new();
        }
        let mut code;
        if self.python || self.csharp || self.rust || self.go {
            // Python / C# / Rust / Go 产物：LR 归约时动作看到的是「右部语义值切片」
            // （下标 0 对应 $1），LL 则沿用与 C 目标一致的 1 起下标（帧里第 0 个
            // 槽位留空）
            code = if self.slr_mode {
                format!("values[{}]", index - 1)
            } else {
                format!("values[{}]", index)
            };
            // 写了 %union 时按符号绑定的成员名补上「.成员」（C# / Rust 下
            // 语义值是带成员字段的类 / 结构体，展开方式与 C 一致）
            code += &self.slot_member_suffix(index);
            return code;
        }
        if self.slr_mode {
            code = format!(
                "stack->values[stack->top - {}u + {}u]",
                self.rhs_length,
                index - 1
            );
        } else {
            code = format!("values[{}]", index);
        }
        // 写了 %union 时按符号绑定的成员名补上「.成员」
        code += &self.slot_member_suffix(index);
        if self.failed() {
            String::new()
        } else {
            code
        }
    }

    /// 翻译整条动作。
    pub fn translate(
        mut self,
        mode_in: &str,
        rhs_length: i32,
    ) -> Result<String, Error> {
        let actual_mode = if mode_in.is_empty() {
            self.mode.clone()
        } else {
            mode_in.to_string()
        };
        self.mode = actual_mode;
        // 右部符号个数：LR 用来算槽位，所有模式都用来校验 $n 有没有越界
        self.slot_count = rhs_length.max(0);
        if is_lr_mode(&self.mode) {
            self.slr_mode = true;
            self.rhs_length = rhs_length.max(0);
        } else {
            self.slr_mode = false;
            self.rhs_length = 0;
        }
        let statements = self.translate_statements();
        if let Some(error) = self.error {
            return Err(error);
        }
        Ok(statements)
    }

    /// 逐条翻译成普通 C 语句。
    fn translate_statements(&mut self) -> String {
        let mut statements: Vec<String> = Vec::new();
        while !self.failed() && self.pos < self.tokens.len() {
            if self.peek() == Some("delete")
                && self.pos + 1 < self.tokens.len()
                && self.tokens[self.pos + 1].text == "["
            {
                self.fail(
                    "动作 '".to_string()
                        + &self.action
                        + "'：delete[...] 是内置运行时特有的写法，已随 builtin 运行时移除；请在 %code ... %endcode 里自行实现",
                );
                return String::new();
            }
            // yyerrok / yyclearin：yacc 的恢复伪函数，只能整个语句这么写
            let ident = self.peek().unwrap_or("").to_string();
            if ident == "yyerrok" || ident == "yyclearin" {
                let recovered = self.recovery_call(&ident);
                if self.failed() {
                    return String::new();
                }
                statements.push(recovered);
                continue;
            }
            let lhs = self.parse_ternary();
            if self.failed() {
                return String::new();
            }
            let statement;
            if self.accept("=") {
                let rhs = self.parse_ternary();
                if self.failed() {
                    return String::new();
                }
                statement = self.build_assignment(&lhs, &rhs);
                if self.failed() {
                    return String::new();
                }
            } else if self.python {
                statement = lhs.code;
            } else {
                statement = format!("{};", lhs.code);
            }
            self.expect(";");
            if self.failed() {
                return String::new();
            }
            statements.push(statement);
        }
        if self.pos != self.tokens.len() {
            self.fail(format!(
                "动作 '{}' 存在无法识别的尾部内容：'{}'",
                self.action, self.tokens[self.pos].text
            ));
            return String::new();
        }
        let mut result = String::new();
        for (index, statement) in statements.iter().enumerate() {
            if index != 0 {
                result += "\n        ";
            }
            result += statement;
        }
        result
    }

    /// yyerrok / yyclearin 伪函数：翻译成运行时的恢复控制调用。
    fn recovery_call(&mut self, ident: &str) -> String {
        if self.mode == "ll1" || self.mode == "llk" {
            self.fail(format!(
                "动作 '{}'：{} 只在 LR 家族（lr0 / slr / lalr / lr1 / ielr / lrk / lalrk / slrk）里可用；LL 家族的错误恢复用 %sync 声明同步 Token",
                self.action, ident
            ));
            return String::new();
        }
        if is_dd_mode(&self.mode) {
            self.fail(format!(
                "动作 '{}'：{} 只在 LR 家族（lr0 / slr / lalr / lr1 / ielr / lrk / lalrk / slrk）里可用；DD（递归下降）没有分析栈，错误恢复用 %sync 声明同步 Token",
                self.action, ident
            ));
            return String::new();
        }
        self.pos += 1;
        self.expect(";");
        if self.failed() {
            return String::new();
        }
        let is_err_ok = ident == "yyerrok";
        if self.python {
            // Python 产物里它们是解析器的方法（动作代码就写在 Parser 类里）
            return if is_err_ok {
                "self._yy_err_ok()".to_string()
            } else {
                "self._yy_clearin()".to_string()
            };
        }
        if self.csharp {
            // C# 产物里它们同样是解析器类的方法（动作代码就写在类里）
            return if is_err_ok {
                "yyErrOk();".to_string()
            } else {
                "yyClearIn();".to_string()
            };
        }
        if self.rust {
            // Rust 产物里它们是解析器的方法（动作代码写在 impl 里，要带 self.）
            return if is_err_ok {
                "self.yy_err_ok();".to_string()
            } else {
                "self.yy_clearin();".to_string()
            };
        }
        if self.go {
            // Go 产物里它们是 *Parser 的方法（动作代码写在方法里，接收者固定叫 p）
            return if is_err_ok {
                "p.YyErrOk()".to_string()
            } else {
                "p.YyClearIn()".to_string()
            };
        }
        if self.cpp17 {
            // C++17 产物里它们是 Engine::Private 的成员函数
            return if is_err_ok {
                "yyErrOk();".to_string()
            } else {
                "yyClearIn();".to_string()
            };
        }
        if is_err_ok {
            "Parser_LrYyErrOk(pCtx);".to_string()
        } else {
            "Parser_LrYyClearIn(pCtx);".to_string()
        }
    }

    /// 运算数文本：复合节点加括号。
    fn operand(node: &ExprNode) -> String {
        if matches!(
            node.kind,
            ExprKind::Cbin | ExprKind::Cun | ExprKind::Ctern
        ) {
            format!("({})", node.code)
        } else {
            node.code.clone()
        }
    }

    fn custom_binary(op: &str, left: &ExprNode, right: &ExprNode) -> ExprNode {
        ExprNode {
            kind: ExprKind::Cbin,
            code: format!(
                "{} {} {}",
                Self::operand(left),
                op,
                Self::operand(right)
            ),
            ..Default::default()
        }
    }

    /// ternary := binary ('?' ternary ':' ternary)?
    fn parse_ternary(&mut self) -> ExprNode {
        let condition = self.parse_binary(1);
        if self.failed() {
            return ExprNode::default();
        }
        if self.accept("?") {
            let then_node = self.parse_ternary();
            self.expect(":");
            let else_node = self.parse_ternary();
            return self.make_ternary(&condition, &then_node, &else_node);
        }
        condition
    }

    /// Pratt 二元表达式解析。
    fn parse_binary(&mut self, min_prec: i32) -> ExprNode {
        let mut left = self.parse_unary();
        loop {
            let op = match self.peek() {
                Some(value) => value.to_string(),
                None => break,
            };
            let table = if self.python {
                python_binary_precedence
            } else {
                binary_precedence
            };
            let prec = match table(&op) {
                Some(value) => value,
                None => break,
            };
            if prec < min_prec {
                break;
            }
            self.pos += 1;
            let right = self.parse_binary(prec + 1);
            left = Self::custom_binary(&op, &left, &right);
        }
        left
    }

    /// 一元前缀：! - + ~（Python 额外接受 not）
    fn parse_unary(&mut self) -> ExprNode {
        let op = match self.peek() {
            Some(value) => value.to_string(),
            None => return self.parse_postfix(),
        };
        if op == "!" || op == "-" || op == "+" || op == "~" || (self.python && op == "not") {
            self.pos += 1;
            let node = self.parse_unary();
            return self.make_unary(&op, node);
        }
        self.parse_postfix()
    }

    /// 后缀字段访问：$1.成员名。
    fn parse_postfix(&mut self) -> ExprNode {
        let mut node = self.parse_primary();
        while !self.failed() {
            if self.peek() != Some(".") {
                break;
            }
            let next = self
                .tokens
                .get(self.pos + 1)
                .map(|token| token.text.clone());
            // $n.<DSL 类型> 是内置运行时的写法，已随 builtin 移除；
            // 其余 .字段名 按普通 C 成员访问原样生成。
            if let Some(next_text) = &next {
                if action_type_table(next_text).is_some() {
                    self.fail(format!(
                        "动作 '{}'：$n.{} 类型字段访问是内置运行时特有的写法，已随 builtin 运行时移除；自定义结构体请直接用 $n.<字段名>{}",
                        self.action,
                        next_text,
                        self.union_hint()
                    ));
                    return ExprNode::default();
                }
            }
            let next_is_id = self
                .tokens
                .get(self.pos + 1)
                .map(|token| token.kind == "id")
                .unwrap_or(false);
            let next = match next {
                Some(value) if next_is_id => value,
                _ => break,
            };
            self.pos += 2;
            // 成员访问不改变左值性质：$$.字段 可赋值，$n.字段 仍不能赋（$n 归它自己）
            node = ExprNode {
                kind: ExprKind::Cfield,
                code: format!("{}.{}", node.code, next),
                lv_kind: node.lv_kind,
                lv_offset: node.lv_offset,
            };
        }
        node
    }

    /// 原子：数字、$$、$n、类型构造、函数调用、括号。
    fn parse_primary(&mut self) -> ExprNode {
        let token = match self.peek() {
            Some(value) => value.to_string(),
            None => {
                self.fail(format!("动作 '{}' 意外结束", self.action));
                return ExprNode::default();
            }
        };
        let kind = self.tokens[self.pos].kind.clone();
        if kind == "num" || kind == "str" {
            // 字符串字面量（"+" / 'x'）：各目标语言的字符串写法一致，原样带过去即可。
            // 词法器已经把转义连同两侧引号收进一个 str token，这里不能再拆开，
            // 否则 M_BinOp("+", $1, $3) 这类调用会被判成「无法解析 '"+"'」。
            let text = self.tokens[self.pos].text.clone();
            self.pos += 1;
            return ExprNode::raw(text);
        }
        if token == "(" {
            self.pos += 1;
            let node = self.parse_ternary();
            self.expect(")");
            return node;
        }
        if token == "$$" {
            self.pos += 1;
            let suffix = self.lhs_member_suffix();
            return ExprNode {
                kind: ExprKind::Raw,
                code: format!("result.value{}", suffix),
                lv_kind: LvKind::Result,
                lv_offset: 0,
            };
        }
        // $line / $column / $token / $code / $message：错误现场信息，可以写进
        // 动作里交给 printf 之类的调用（$code / $message 只在 error 产生式里有意义）
        if token.len() > 1
            && token.starts_with('$')
            && is_identifier_text(&token[1..])
        {
            let name = token[1..].to_string();
            // 注：$code / $message 只在 error 产生式里有意义，这条限制在
            // grammar_loader 的生成期校验里查（那里能看到右部符号表）
            let code = match name.as_str() {
                "line" => {
                    if self.python {
                        "self.current_location().line"
                    } else if self.rust {
                        "self.current_line()"
                    } else if self.go {
                        "p.CurrentLine()"
                    } else if self.csharp {
                        "currentLine()"
                    } else if self.cpp17 {
                        "currentLocation().line"
                    } else {
                        "pCtx->current.line"
                    }
                }
                "column" => {
                    if self.python {
                        "self.current_location().column"
                    } else if self.rust {
                        "self.current_column()"
                    } else if self.go {
                        "p.CurrentColumn()"
                    } else if self.csharp {
                        "currentColumn()"
                    } else if self.cpp17 {
                        "currentLocation().column"
                    } else {
                        "pCtx->current.column"
                    }
                }
                "token" => {
                    if self.python {
                        "(self._current.text or \"\")"
                    } else if self.rust {
                        "self.current_token_text()"
                    } else if self.go {
                        "p.CurrentTokenText()"
                    } else if self.csharp || self.cpp17 {
                        "currentTokenText()"
                    } else {
                        "Parser_CurrentTokenText(pCtx)"
                    }
                }
                "code" => {
                    if self.python {
                        "(self._errors[-1].code if self._errors else 0)"
                    } else if self.rust {
                        "self.last_error_code()"
                    } else if self.go {
                        "p.LastErrorCode()"
                    } else if self.csharp || self.cpp17 {
                        "lastErrorCode()"
                    } else {
                        "Parser_GetLastError()->code"
                    }
                }
                "message" => {
                    if self.python {
                        "(self._errors[-1].message if self._errors else \"\")"
                    } else if self.rust {
                        "self.last_error_message()"
                    } else if self.go {
                        "p.LastErrorMessage()"
                    } else if self.csharp || self.cpp17 {
                        "lastErrorMessage()"
                    } else {
                        "Parser_GetLastError()->message"
                    }
                }
                _ => {
                    self.fail(format!(
                        "动作 '{}'：不认识的 ${}（可用的有 $line / $column / $token / $code / $message）",
                        self.action, name
                    ));
                    return ExprNode::default();
                }
            };
            self.pos += 1;
            return ExprNode::raw(code.to_string());
        }
        if token.len() > 1
            && token.starts_with('$')
            && token[1..].bytes().all(is_digit_char)
        {
            let offset = self.tokens[self.pos].start;
            self.pos += 1;
            // 手写十进制解析：超大下标只报错，不触发整型溢出；上限与 int 一致
            const K_MAX_INDEX: i64 = 2147483647;
            let mut index: i64 = 0;
            let mut too_large = false;
            for ch in token[1..].bytes() {
                let digit = (ch - b'0') as i64;
                if index > (K_MAX_INDEX - digit) / 10 {
                    too_large = true;
                    break;
                }
                index = index * 10 + digit;
            }
            if too_large {
                self.fail(format!(
                    "动作 '{}'：${} 下标超出 int 范围；请检查 $n 引用",
                    self.action,
                    &token[1..]
                ));
                return ExprNode::default();
            }
            let code = self.custom_value_code(index as i32);
            return ExprNode {
                kind: ExprKind::Raw,
                code,
                lv_kind: LvKind::Slot,
                lv_offset: offset,
            };
        }
        if token == "[" {
            self.fail(format!(
                "动作 '{}'：[$n] 变量引用是内置运行时特有的写法，已随 builtin 运行时移除；请在 %code ... %endcode 里自行实现变量表{}",
                self.action,
                self.union_hint()
            ));
            return ExprNode::default();
        }
        if kind == "id" {
            let ident = token;
            self.pos += 1;
            if ident == "def" && self.peek() == Some("[") {
                self.fail(format!(
                    "动作 '{}'：def[...] 是内置运行时特有的写法，已随 builtin 运行时移除；请在 %code ... %endcode 里自行实现{}",
                    self.action,
                    self.union_hint()
                ));
                return ExprNode::default();
            }
            if ident == "yyerrok" || ident == "yyclearin" {
                self.fail(format!(
                    "动作 '{}'：{} 只能单独成句（yyerrok; / yyclearin;），不能写在表达式里；LR 家族里它们分别「清除错误状态」与「丢弃当前 lookahead」",
                    self.action, ident
                ));
                return ExprNode::default();
            }
            if self.peek() == Some("(") {
                if action_type_table(&ident).is_some() {
                    self.pos += 1;
                    let arg = self.parse_ternary();
                    self.expect(")");
                    return self.make_constructor(&ident, arg);
                }
                return self.make_custom_call(&ident);
            }
            // 未跟 '(' 的标识符按普通 C 标识符 / 常量处理
            return ExprNode::raw(ident);
        }
        self.fail(format!("动作 '{}'：无法解析 '{}'", self.action, token));
        ExprNode::default()
    }

    /// 普通 C 函数调用。
    fn make_custom_call(&mut self, ident: &str) -> ExprNode {
        let mut arguments: Vec<ExprNode> = Vec::new();
        self.expect("(");
        if !self.failed() && self.peek().unwrap_or(")") != ")" {
            loop {
                arguments.push(self.parse_ternary());
                if !self.accept(",") {
                    break;
                }
            }
        }
        self.expect(")");
        let mut joined = String::new();
        for (index, argument) in arguments.iter().enumerate() {
            if index != 0 {
                joined += ", ";
            }
            joined += &argument.code;
        }
        ExprNode {
            kind: ExprKind::Ccall,
            code: format!("{}({})", ident, joined),
            ..Default::default()
        }
    }

    /// 类型构造 int32(0) / float($1) -> C 强制转换。
    fn make_constructor(&mut self, dtype: &str, arg: ExprNode) -> ExprNode {
        if self.go {
            // Go 的转换写成 `T(x)`（函数式），参数一律加括号免得优先级意外
            let target = match go_type_table(dtype) {
                Some(value) => value,
                None => {
                    self.fail(format!("动作 '{}'：未知类型 {}", self.action, dtype));
                    return ExprNode::default();
                }
            };
            return ExprNode {
                kind: ExprKind::Ccast,
                code: format!("{}(({}))", target, arg.code),
                ..Default::default()
            };
        }
        if self.rust {
            // Rust 没有 C 风格的强制转换：写成 `((x) as i32)`（操作数一律加括号，
            // 免得 `a + b as i32` 这种优先级意外）
            let target = match rust_type_table(dtype) {
                Some(value) => value,
                None => {
                    self.fail(format!("动作 '{}'：未知类型 {}", self.action, dtype));
                    return ExprNode::default();
                }
            };
            return ExprNode {
                kind: ExprKind::Ccast,
                code: format!("(({}) as {})", arg.code, target),
                ..Default::default()
            };
        }
        let target = if self.csharp {
            csharp_type_table(dtype)
        } else {
            action_type_table(dtype)
        };
        let ctype = match target {
            Some(value) => value,
            None => {
                self.fail(format!("动作 '{}'：未知类型 {}", self.action, dtype));
                return ExprNode::default();
            }
        };
        let operand = if matches!(
            arg.kind,
            ExprKind::Cbin | ExprKind::Cun | ExprKind::Ctern
        ) {
            format!("({})", arg.code)
        } else {
            arg.code.clone()
        };
        ExprNode {
            kind: ExprKind::Ccast,
            code: format!("({}){}", ctype, operand),
            ..Default::default()
        }
    }

    /// 三元表达式。
    fn make_ternary(
        &self,
        condition: &ExprNode,
        then_node: &ExprNode,
        else_node: &ExprNode,
    ) -> ExprNode {
        ExprNode {
            kind: ExprKind::Ctern,
            code: format!(
                "{} ? {} : {}",
                Self::operand(condition),
                Self::operand(then_node),
                Self::operand(else_node)
            ),
            ..Default::default()
        }
    }

    /// 一元运算符。
    fn make_unary(&mut self, op: &str, node_in: ExprNode) -> ExprNode {
        let operand = if matches!(
            node_in.kind,
            ExprKind::Cbin | ExprKind::Cun | ExprKind::Ctern
        ) {
            format!("({})", node_in.code)
        } else {
            node_in.code.clone()
        };
        ExprNode {
            kind: ExprKind::Cun,
            code: format!("{}{}", op, operand),
            ..Default::default()
        }
    }

    /// 根据左值的种类生成赋值语句。
    fn build_assignment(&mut self, lhs: &ExprNode, rhs: &ExprNode) -> String {
        if lhs.lv_kind == LvKind::None {
            self.fail(format!("动作 '{}'：'=' 左侧不是可赋值目标", self.action));
            return String::new();
        }
        if lhs.lv_kind == LvKind::Slot {
            // yacc 也不允许给 $n 赋值：右部符号的语义值归它自己
            let where_text = if self.production_where().is_empty() {
                format!("（动作里第 {} 个字符）", lhs.lv_offset + 1)
            } else {
                format!(
                    "（{}动作里第 {} 个字符）",
                    self.production_where(),
                    lhs.lv_offset + 1
                )
            };
            self.fail(format!(
                "动作 '{}'：$n 不能出现在赋值左边{}；请写 $$ = 表达式",
                self.action, where_text
            ));
            return String::new();
        }
        if self.python {
            format!("{} = {}", lhs.code, rhs.code)
        } else {
            format!("{} = {};", lhs.code, rhs.code)
        }
    }
}

/// 对外入口：把一条动作文本翻译成可生成的 C 语句。
///
/// * `mode`："ll1" / "lr0" / "slr" / "lalr" / "lr1" / "ielr" / "lrk" /
///   "lalrk" / "slrk" / "dd"。
/// * `rhs_length`：右部长度（仅 LR 模式有意义）。
/// * `union_spec`：%union 成员表；没写 %union 时传 `None`。
/// * `cpp17` / `python` / `csharp_style` / `rust_style` / `go_style`：
///   目标语言风格（互斥）。
pub fn translate_action(
    action: &str,
    mode: &str,
    rhs_length: i32,
    union_spec: Option<&UnionValueSpec<'_>>,
    cpp17: bool,
    python: bool,
    csharp_style: bool,
    rust_style: bool,
    go_style: bool,
) -> Result<String, Error> {
    let translator = ActionTranslator::new(
        action.to_string(),
        mode.to_string(),
        union_spec,
        cpp17,
        python,
        csharp_style,
        rust_style,
        go_style,
    );
    translator.translate(mode, rhs_length)
}

/// 把 %destructor 的清理片段展开成 C 语句（$$ → 正在被丢弃的值）。
///
/// %destructor 的花括号正文和语义动作一样是「原样收集」的 C 语句，但这里
/// 没有右部符号：只认 `$$`、`$<成员>$` 之外的 $n / $line 之类写着没有意义，
/// 遇到就报错。字符串字面量里的 $$ 原样保留。
pub fn translate_destructor_body(
    body: &str,
    member: &str,
    value_expr: &str,
) -> Result<String, Error> {
    let tokens = tokenize_action(body);
    let mut result = String::new();
    let mut position = 0usize;
    for token in &tokens {
        if token.kind != "dollar" {
            continue;
        }
        if token.text != "$$" {
            return Err(Error::new(
                format!(
                    "%destructor <{}> 里只能写 $$（正在被丢弃的那个值），不能写 '{}'：清理片段没有右部符号可指",
                    member, token.text
                ),
                0,
            ));
        }
        result += &body[position..token.start];
        result += value_expr;
        position = token.end;
    }
    result += &body[position..];
    Ok(result)
}

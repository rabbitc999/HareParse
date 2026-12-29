//! 极简 JSON：只依赖标准库，够 LSP 的 JSON-RPC 报文用。
//!
//! 与 `library/json` 那种「完整的 JSON 库」不同，这份是**为语言服务器写的**
//! 最小实现，刻意保留两个特性：
//!
//! * **对象保持插入顺序**——`dump()` 输出稳定，测试与差分才好写；
//! * **整数不带小数点**——`line` / `character` / `id` 都是整数，输出成 `3` 而不是
//!   `3.0`，避免不同格式化实现带来的差异。

/// 一个 JSON 值。
///
/// 数值统一按 `f64` 存（协议里的行列、id 都远小于 2^53，不会丢精度），
/// 序列化时整数形态不带小数点，见 [`Json::dump`]。
#[derive(Clone, Debug, PartialEq)]
pub enum Json {
    /// `null`。
    Null,
    /// `true` / `false`。
    Bool(bool),
    /// 数字。整数与浮点共用这一支，靠值本身区分输出形态。
    Number(f64),
    /// 字符串（UTF-8）。
    String(String),
    /// 数组。
    Array(Vec<Json>),
    /// 对象；`Vec` 而不是 `HashMap`，为了保住插入顺序。
    Object(Vec<(String, Json)>),
}

impl Json {
    /// 造一个 JSON `null`（报文里的显式 null，与「成员不存在」是两回事）。
    pub fn null() -> Self {
        Json::Null
    }

    /// 造一个布尔值。
    pub fn boolean(value: bool) -> Self {
        Json::Bool(value)
    }

    /// 造一个整数；`dump()` 输出不带小数点。
    pub fn integer(value: i64) -> Self {
        Json::Number(value as f64)
    }

    /// 造一个浮点值。
    pub fn number(value: f64) -> Self {
        Json::Number(value)
    }

    /// 造一个字符串值（`dump()` 按 JSON 规则转义）。
    pub fn string(value: impl Into<String>) -> Self {
        Json::String(value.into())
    }

    /// 造一个空数组，随后用 [`Json::push`] 追加元素。
    pub fn array() -> Self {
        Json::Array(Vec::new())
    }

    /// 造一个空对象，随后用 [`Json::set`] 写成员。
    pub fn object() -> Self {
        Json::Object(Vec::new())
    }

    /// 用「键值对列表」一次造出对象，保持给出的顺序。
    ///
    /// 报文里的对象几乎都是一把写完的，这个构造器比连着写十行 `set` 清楚得多。
    pub fn from_pairs(pairs: impl IntoIterator<Item = (&'static str, Json)>) -> Self {
        Json::Object(
            pairs
                .into_iter()
                .map(|(key, value)| (key.to_string(), value))
                .collect(),
        )
    }

    /// 对象：按键写入（重复键覆盖，保留首次插入的位置）。
    ///
    /// 当前值不是对象时先换成空对象——与 C++ 版同名方法的宽松语义一致。
    pub fn set(&mut self, key: &str, value: Json) -> &mut Self {
        if !matches!(self, Json::Object(_)) {
            *self = Json::Object(Vec::new());
        }
        if let Json::Object(members) = self {
            if let Some(slot) = members.iter_mut().find(|(name, _)| name == key) {
                slot.1 = value;
            } else {
                members.push((key.to_string(), value));
            }
        }
        self
    }

    /// 数组：追加一个元素；当前值不是数组时先换成空数组。
    pub fn push(&mut self, value: Json) -> &mut Self {
        if !matches!(self, Json::Array(_)) {
            *self = Json::Array(Vec::new());
        }
        if let Json::Array(items) = self {
            items.push(value);
        }
        self
    }

    /// 是不是 `null`。
    pub fn is_null(&self) -> bool {
        matches!(self, Json::Null)
    }

    /// 是不是布尔。
    pub fn is_bool(&self) -> bool {
        matches!(self, Json::Bool(_))
    }

    /// 是不是数字。
    pub fn is_number(&self) -> bool {
        matches!(self, Json::Number(_))
    }

    /// 是不是字符串。
    pub fn is_string(&self) -> bool {
        matches!(self, Json::String(_))
    }

    /// 是不是数组。
    pub fn is_array(&self) -> bool {
        matches!(self, Json::Array(_))
    }

    /// 是不是对象。
    pub fn is_object(&self) -> bool {
        matches!(self, Json::Object(_))
    }

    /// 取字符串内容；当前值不是字符串时返回空串（要区分就先看 [`Json::is_string`]）。
    pub fn as_string(&self) -> &str {
        match self {
            Json::String(text) => text,
            _ => "",
        }
    }

    /// 取浮点值，整数值自动提升；不是数字时返回 `fallback`。
    pub fn as_number(&self, fallback: f64) -> f64 {
        match self {
            Json::Number(value) => *value,
            _ => fallback,
        }
    }

    /// 取整数值；浮点会截断（编辑器偶尔发 `3.0` 这种行列写法）。
    pub fn as_integer(&self, fallback: i64) -> i64 {
        match self {
            Json::Number(value) => *value as i64,
            _ => fallback,
        }
    }

    /// 取布尔值；不是布尔时返回 `fallback`。
    pub fn as_bool(&self, fallback: bool) -> bool {
        match self {
            Json::Bool(value) => *value,
            _ => fallback,
        }
    }

    /// 对象成员（插入顺序）；非对象返回空切片。
    pub fn members(&self) -> &[(String, Json)] {
        match self {
            Json::Object(members) => members,
            _ => &[],
        }
    }

    /// 数组元素；非数组返回空切片。
    pub fn items(&self) -> &[Json] {
        match self {
            Json::Array(items) => items,
            _ => &[],
        }
    }

    /// 元素个数：数组是元素数、对象是成员数，其他类型返回 0。
    pub fn size(&self) -> usize {
        match self {
            Json::Array(items) => items.len(),
            Json::Object(members) => members.len(),
            _ => 0,
        }
    }

    /// 查找对象成员，返回引用，以便区分「成员存在但值为 null」与「成员不存在」。
    pub fn find(&self, key: &str) -> Option<&Json> {
        self.members()
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
    }

    /// 取对象成员；不存在或不是对象时返回 `null`。
    pub fn get(&self, key: &str) -> Json {
        self.find(key).cloned().unwrap_or(Json::Null)
    }

    /// 取对象成员的字符串值；成员不存在或不是字符串时返回 `fallback`。
    pub fn get_string(&self, key: &str, fallback: &str) -> String {
        match self.find(key) {
            Some(Json::String(text)) => text.clone(),
            _ => fallback.to_string(),
        }
    }

    /// 取对象成员的整数值；成员不存在或不是数字时返回 `fallback`。
    pub fn get_integer(&self, key: &str, fallback: i64) -> i64 {
        match self.find(key) {
            Some(Json::Number(value)) => *value as i64,
            _ => fallback,
        }
    }

    /// 序列化成一个紧凑的单行报文（LSP 就吃这个）。
    pub fn dump(&self) -> String {
        let mut out = String::new();
        self.dump_into(&mut out, None, 0);
        out
    }

    /// 序列化并美化（`indent` 是每层的空格数）；排错时看得清楚。
    pub fn dump_pretty(&self, indent: usize) -> String {
        let mut out = String::new();
        self.dump_into(&mut out, Some(indent), 0);
        out
    }

    /// 把 JSON 值递归序列化追加到 `out`；`indent`/`depth` 控制美化缩进。
    fn dump_into(&self, out: &mut String, indent: Option<usize>, depth: usize) {
        match self {
            Json::Null => out.push_str("null"),
            Json::Bool(value) => out.push_str(if *value { "true" } else { "false" }),
            Json::Number(value) => out.push_str(&format_number(*value)),
            Json::String(text) => append_escaped(out, text),
            Json::Array(items) => {
                if items.is_empty() {
                    out.push_str("[]");
                    return;
                }
                out.push('[');
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        out.push(',');
                    }
                    if let Some(width) = indent {
                        out.push('\n');
                        out.push_str(&" ".repeat(width.saturating_mul(depth.saturating_add(1))));
                    }
                    item.dump_into(out, indent, depth.saturating_add(1));
                }
                if let Some(width) = indent {
                    out.push('\n');
                    out.push_str(&" ".repeat(width.saturating_mul(depth)));
                }
                out.push(']');
            }
            Json::Object(members) => {
                if members.is_empty() {
                    out.push_str("{}");
                    return;
                }
                out.push('{');
                for (index, (key, value)) in members.iter().enumerate() {
                    if index > 0 {
                        out.push(',');
                    }
                    if let Some(width) = indent {
                        out.push('\n');
                        out.push_str(&" ".repeat(width.saturating_mul(depth.saturating_add(1))));
                    }
                    append_escaped(out, key);
                    out.push(':');
                    if indent.is_some() {
                        out.push(' ');
                    }
                    value.dump_into(out, indent, depth.saturating_add(1));
                }
                if let Some(width) = indent {
                    out.push('\n');
                    out.push_str(&" ".repeat(width.saturating_mul(depth)));
                }
                out.push('}');
            }
        }
    }

    /// 解析一段 JSON 文本；失败时返回带偏移的中文原因，便于直接把报文回给客户端。
    ///
    /// # Errors
    /// 报文提前结束、字面量或转义非法、嵌套超过 [`MAX_JSON_DEPTH`] 层，或尾部有
    /// 多余内容时返回带字节偏移的错误；任何输入都不会 panic 或栈溢出。
    pub fn parse(text: &str) -> Result<Json, String> {
        // 先解析一个完整值，再要求末尾只剩空白；嵌套深度在 Parser 内限制，
        // 避免客户端用一长串 '[' 把递归解析压爆调用栈。
        let mut parser = Parser {
            bytes: text.as_bytes(),
            index: 0,
            depth: 0,
        };
        parser.skip_space();
        let value = parser.value()?;
        parser.skip_space();
        if parser.index != parser.bytes.len() {
            return Err(parser.describe("多余的尾部内容"));
        }
        Ok(value)
    }
}

/// JSON 容器的最大嵌套层数；超过这个深度的报文直接拒绝，防止递归解析耗尽栈。
const MAX_JSON_DEPTH: usize = 128;

/// 数字的序列化形态：整数值不带小数点，其余用最短往返表示。
fn format_number(value: f64) -> String {
    if !value.is_finite() {
        // JSON 没有 inf / nan；协议里也不该出现，退化成 null 而不是造出非法报文。
        return "null".to_string();
    }
    if value.fract() == 0.0 && value.abs() < 9.0e15 {
        return format!("{}", value as i64);
    }
    format!("{value}")
}

/// 按 JSON 规则转义字符串：控制字符走 `\uXXXX`，非 ASCII 原样输出（报文本身就是 UTF-8）。
fn append_escaped(out: &mut String, text: &str) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if (ch as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out.push('"');
}

/// 递归下降的 JSON 解析器；出错位置记在字节偏移 `index` 里。
struct Parser<'a> {
    bytes: &'a [u8],
    index: usize,
    /// 当前容器嵌套层数，用来限制递归深度。
    depth: usize,
}

impl<'a> Parser<'a> {
    /// 生成带字节偏移的错误说明，便于定位报文出错位置。
    fn describe(&self, what: &str) -> String {
        format!("{what}（第 {} 字节）", self.index)
    }

    /// 查看当前字节；越界返回 0。
    fn peek(&self) -> u8 {
        self.bytes.get(self.index).copied().unwrap_or(0)
    }

    /// 当前位置起是否恰好匹配给定文本；越界视为不匹配。
    fn starts_with(&self, text: &str) -> bool {
        self.bytes
            .get(self.index..)
            .is_some_and(|rest| rest.starts_with(text.as_bytes()))
    }

    /// 跳过 JSON 空白（空格、制表符、换行、回车）。
    fn skip_space(&mut self) {
        while matches!(self.peek(), b' ' | b'\t' | b'\n' | b'\r') {
            self.index = self.index.saturating_add(1);
        }
    }

    /// 解析一个 JSON 值（对象、数组、字符串、字面量或数字）。
    ///
    /// # Errors
    /// 报文提前结束、字面量非法、嵌套超过 [`MAX_JSON_DEPTH`] 或类型不符时
    /// 返回带位置的错误字符串。
    fn value(&mut self) -> Result<Json, String> {
        if self.index >= self.bytes.len() {
            return Err(self.describe("报文提前结束"));
        }
        match self.peek() {
            b'{' => self.object(),
            b'[' => self.array(),
            b'"' => Ok(Json::String(self.string()?)),
            b't' | b'f' => self.literal(),
            b'n' => {
                if !self.starts_with("null") {
                    return Err(self.describe("非法字面量"));
                }
                self.index = self.index.saturating_add(4);
                Ok(Json::Null)
            }
            _ => self.number(),
        }
    }

    /// 解析 `true` / `false` 字面量；先用 `starts_with` 确认剩余字节足够。
    fn literal(&mut self) -> Result<Json, String> {
        if self.starts_with("true") {
            self.index = self.index.saturating_add(4);
            return Ok(Json::Bool(true));
        }
        if self.starts_with("false") {
            self.index = self.index.saturating_add(5);
            return Ok(Json::Bool(false));
        }
        Err(self.describe("非法字面量"))
    }

    /// 解析 JSON 数字并转换为 `f64`（支持负号与小数）。
    fn number(&mut self) -> Result<Json, String> {
        // 按「符号 → 整数 → 小数 → 指数」四段扫完数字字面量，再交给标准库转 f64。
        let start = self.index;
        if matches!(self.peek(), b'-' | b'+') {
            self.index = self.index.saturating_add(1);
        }
        let mut digits = false;
        while self.peek().is_ascii_digit() {
            self.index = self.index.saturating_add(1);
            digits = true;
        }
        if self.peek() == b'.' {
            self.index = self.index.saturating_add(1);
            while self.peek().is_ascii_digit() {
                self.index = self.index.saturating_add(1);
                digits = true;
            }
        }
        if !digits {
            return Err(self.describe("非法数字"));
        }
        if matches!(self.peek(), b'e' | b'E') {
            self.index = self.index.saturating_add(1);
            if matches!(self.peek(), b'-' | b'+') {
                self.index = self.index.saturating_add(1);
            }
            let mut exponent = false;
            while self.peek().is_ascii_digit() {
                self.index = self.index.saturating_add(1);
                exponent = true;
            }
            if !exponent {
                return Err(self.describe("非法指数"));
            }
        }
        let text = self
            .bytes
            .get(start..self.index)
            .and_then(|slice| std::str::from_utf8(slice).ok())
            .ok_or_else(|| self.describe("非法数字"))?;
        text.parse::<f64>()
            .map(Json::Number)
            .map_err(|_| self.describe("非法数字"))
    }

    /// 解析带双引号的字符串，处理转义序列与 UTF-8 字节。
    fn string(&mut self) -> Result<String, String> {
        if self.peek() != b'"' {
            return Err(self.describe("这里应该是字符串"));
        }
        self.index = self.index.saturating_add(1);
        let mut out = String::new();
        while let Some(&byte) = self.bytes.get(self.index) {
            self.index = self.index.saturating_add(1);
            match byte {
                b'"' => return Ok(out),
                b'\\' => out.push(self.escape()?),
                byte if byte < 0x80 => out.push(byte as char),
                _ => {
                    // 多字节 UTF-8：回退到起始字节，按首字节推断的宽度取整段解码；
                    // 非法字节序列只会替换成一个 U+FFFD，不会越界或停在字符中间。
                    let from = self.index.saturating_sub(1);
                    let width = utf8_length(byte);
                    let to = from.saturating_add(width).min(self.bytes.len());
                    let chunk = self.bytes.get(from..to).unwrap_or(&[]);
                    match std::str::from_utf8(chunk) {
                        Ok(text) => out.push_str(text),
                        Err(_) => out.push('\u{fffd}'),
                    }
                    self.index = to;
                }
            }
        }
        Err(self.describe("字符串没有闭合"))
    }

    /// 解析反斜杠后的转义字符（含 u 转义与 UTF-16 代理对）。
    fn escape(&mut self) -> Result<char, String> {
        let byte = *self
            .bytes
            .get(self.index)
            .ok_or_else(|| self.describe("转义序列不完整"))?;
        self.index = self.index.saturating_add(1);
        let ch = match byte {
            b'"' => '"',
            b'\\' => '\\',
            b'/' => '/',
            b'b' => '\u{8}',
            b'f' => '\u{c}',
            b'n' => '\n',
            b'r' => '\r',
            b't' => '\t',
            b'u' => {
                let mut code = self.hex4()?;
                // 代理对：`\uD800-\uDBFF` 后面跟 `\uDC00-\uDFFF` 才是完整的一个字符。
                if (0xD800..=0xDBFF).contains(&code) && self.starts_with("\\u") {
                    let save = self.index;
                    self.index = self.index.saturating_add(2);
                    match self.hex4() {
                        Ok(low) if (0xDC00..=0xDFFF).contains(&low) => {
                            code = 0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00);
                        }
                        _ => self.index = save,
                    }
                }
                return Ok(char::from_u32(code).unwrap_or('\u{fffd}'));
            }
            _ => return Err(self.describe("不认识的转义")),
        };
        Ok(ch)
    }

    /// 读取 4 位十六进制数，供 u 转义使用。
    fn hex4(&mut self) -> Result<u32, String> {
        if self.index.saturating_add(4) > self.bytes.len() {
            return Err(self.describe("\\u 转义不完整"));
        }
        let mut value = 0u32;
        for _ in 0..4 {
            let byte = *self
                .bytes
                .get(self.index)
                .ok_or_else(|| self.describe("\\u 转义不完整"))?;
            self.index = self.index.saturating_add(1);
            value <<= 4;
            match byte {
                b'0'..=b'9' => value |= u32::from(byte - b'0'),
                b'a'..=b'f' => value |= u32::from(byte - b'a') + 10,
                b'A'..=b'F' => value |= u32::from(byte - b'A') + 10,
                _ => return Err(self.describe("\\u 转义不完整")),
            }
        }
        Ok(value)
    }

    /// 进入一层容器前检查嵌套上限，防止恶意深层报文压爆调用栈。
    fn enter_container(&mut self) -> Result<(), String> {
        if self.depth >= MAX_JSON_DEPTH {
            return Err(self.describe("JSON 嵌套过深"));
        }
        self.depth = self.depth.saturating_add(1);
        Ok(())
    }

    /// 解析 JSON 对象，并保留成员的书写顺序。
    fn object(&mut self) -> Result<Json, String> {
        self.enter_container()?;
        self.index = self.index.saturating_add(1); // '{'
        let mut out = Json::object();
        self.skip_space();
        if self.peek() == b'}' {
            self.index = self.index.saturating_add(1);
            self.depth = self.depth.saturating_sub(1);
            return Ok(out);
        }
        loop {
            self.skip_space();
            let key = self.string()?;
            self.skip_space();
            if self.peek() != b':' {
                return Err(self.describe("这里应该是 ':'"));
            }
            self.index = self.index.saturating_add(1);
            self.skip_space();
            let value = self.value()?;
            out.set(&key, value);
            self.skip_space();
            match self.peek() {
                b',' => {
                    self.index = self.index.saturating_add(1);
                }
                b'}' => {
                    self.index = self.index.saturating_add(1);
                    self.depth = self.depth.saturating_sub(1);
                    return Ok(out);
                }
                _ => return Err(self.describe("这里应该是 ',' 或 '}'")),
            }
        }
    }

    /// 解析 JSON 数组。
    fn array(&mut self) -> Result<Json, String> {
        self.enter_container()?;
        self.index = self.index.saturating_add(1); // '['
        let mut out = Json::array();
        self.skip_space();
        if self.peek() == b']' {
            self.index = self.index.saturating_add(1);
            self.depth = self.depth.saturating_sub(1);
            return Ok(out);
        }
        loop {
            self.skip_space();
            let item = self.value()?;
            out.push(item);
            self.skip_space();
            match self.peek() {
                b',' => {
                    self.index = self.index.saturating_add(1);
                }
                b']' => {
                    self.index = self.index.saturating_add(1);
                    self.depth = self.depth.saturating_sub(1);
                    return Ok(out);
                }
                _ => return Err(self.describe("这里应该是 ',' 或 ']'")),
            }
        }
    }
}

/// 按首字节推断 UTF-8 序列长度（遇到非法首字节时退化成 1，扫描不因此卡住）。
pub(crate) fn utf8_length(first: u8) -> usize {
    match first {
        0x00..=0x7f => 1,
        0xc0..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf7 => 4,
        _ => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    /// 测试：序列化后再解析可还原值，且字符串转义正确。
    fn dump_and_parse_round_trip() {
        let mut value = Json::object();
        value.set("jsonrpc", Json::string("2.0"));
        value.set("id", Json::integer(7));
        value.set("ok", Json::boolean(true));
        let mut items = Json::array();
        items.push(Json::number(1.5));
        items.push(Json::string("中文\n\"引号\" \\ 反斜杠"));
        value.set("items", items);

        let text = value.dump();
        assert!(text.starts_with("{\"jsonrpc\":\"2.0\",\"id\":7,\"ok\":true,"), "{text}");
        let parsed = Json::parse(&text).expect("解析失败");
        assert_eq!(parsed.get_string("jsonrpc", ""), "2.0");
        assert_eq!(parsed.get_integer("id", 0), 7);
        assert_eq!(parsed.get("items").items().len(), 2);
        assert_eq!(
            parsed.get("items").items()[1].as_string(),
            "中文\n\"引号\" \\ 反斜杠"
        );
        assert_eq!(parsed.get("items").items()[0].as_number(0.0), 1.5);
        assert_eq!(parsed.dump(), text);
    }

    #[test]
    /// 测试：转义与 UTF-16 代理对被正确解析，非法报文被拒绝。
    fn parses_escapes_and_surrogate_pairs() {
        let value = Json::parse("{\"a\":\"\\u4e2d\\u6587\\ud83d\\ude00\"}").expect("解析失败");
        assert_eq!(value.get_string("a", ""), "中文😀");
        assert!(Json::parse("{\"a\":}").is_err());
        assert!(Json::parse("").is_err());
        assert!(Json::parse("{} x").is_err());
    }

    #[test]
    /// 测试：对象保持成员书写顺序，重复 set 原位覆盖。
    fn keeps_member_order_and_overwrites_in_place() {
        let mut value = Json::object();
        value.set("a", Json::integer(1));
        value.set("b", Json::integer(2));
        value.set("a", Json::integer(3));
        assert_eq!(value.dump(), "{\"a\":3,\"b\":2}");
    }

    #[test]
    /// 测试：带缩进的美化输出符合预期格式。
    fn pretty_print_is_readable() {
        let mut value = Json::object();
        value.set("a", Json::integer(1));
        let mut items = Json::array();
        items.push(Json::null());
        value.set("items", items);
        assert_eq!(
            value.dump_pretty(2),
            "{\n  \"a\": 1,\n  \"items\": [\n    null\n  ]\n}"
        );
    }

    #[test]
    /// 测试：数字序列化格式稳定（整数不额外带 `.0`）。
    fn number_formats_are_stable() {
        assert_eq!(Json::integer(-3).dump(), "-3");
        assert_eq!(Json::number(0.5).dump(), "0.5");
        assert_eq!(Json::number(2.0).dump(), "2");
    }
}

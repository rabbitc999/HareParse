//! 模板引擎本体：`tmpl::TemplateEngine` 的 Rust 实现。
//!
//! 只做代码生成够用的那一小套，刻意不做表达式求值：
//!
//! ```text
//! {{ path.to.value }}      变量替换：缺失输出空串，不报错
//! {% if cond %} … {% else %} … {% endif %}    单路径真值判断，可无限嵌套
//! {% for item in list %} … {% endfor %}       遍历数组，循环体里能访问外层变量
//!                                             （loop_index / loop_first /
//!                                              loop_last / loop_count 可用）
//! {% include "名字" %}     插入另一段模板：片段表由调用方给，片段里还能再 include
//! {% raw %} … {% endraw %}                   原样输出：里面的 {{ }} / {% %} 不当标签
//! {# 注释 #}               解析时直接丢掉
//! ```
//!
//! 额外的"整行删除"规则：块标签（`{% %}` / `{# #}`）如果**独占一行**
//! （前面只有缩进、后面只有行尾空白），这一行连同换行一起删掉。
//!
//! 与 C++ 版的对应关系：
//!
//!   - `tmpl::Value` / `Array` / `Object` → [`Value`]（对象保序）；
//!   - `Model` / `ValueModel` / `MapModel` / `ChildModel` → [`Model`] trait
//!     与三个实现（Rust 版生成器一律先把模型编码成 [`Value`]，不再需要
//!     `TEMPLATE_MODEL` 那套编译期绑定，所以 `bind.hpp` 不移植）；
//!   - `TemplateEngine::render` → [`render_with_snippets`]；
//!   - `tmpl::renderValues` → [`render_values_with_snippets`] / [`render_values`]；
//!   - 配对位置记忆表（`MatchMemo`）同样保留：键 =（模板首地址、起点、块种类），
//!     一次渲染共用一张，渲染结束即销毁；
//!   - `TMPL_THROW` → `Err(String)`：C++ 生成器在 `-fno-exceptions` 下模板
//!     错误会 abort，Rust 版由调用方（code_gen）把 `Err` 转 [`fatal_internal`]，
//!     语义一致——模板都来自生成器自己的内联表，正常不会命中。
//!
//! [`fatal_internal`]: crate::error::fatal_internal

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};

// ---------------------------------------------------------------------------
//  Value：模板引擎自己的动态值
// ---------------------------------------------------------------------------

/// 模板引擎的值：null / string / int64 / bool / array / object 六态互斥。
///
/// 对象成员**保持插入顺序**（模板遍历顺序必须稳定），查找是线性的——
/// 模型字段就那几个，保序比 O(1) 更值。
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Value {
    /// 空（缺变量、路径断开时的结果）。
    #[default]
    Null,
    /// 字符串。
    Str(String),
    /// 64 位整数（代码生成里够用，省掉浮点格式化的一堆坑）。
    Int(i64),
    /// 布尔。
    Bool(bool),
    /// 数组：一串 `Value`，顺序就是要遍历的顺序。
    Array(Vec<Value>),
    /// 对象：成员按插入顺序的"名字 → 值"表。
    Object(Vec<(String, Value)>),
}

impl Value {
    /// 空值。
    pub fn new() -> Self {
        Value::Null
    }

    /// 字符串值。
    pub fn str(text: impl Into<String>) -> Self {
        Value::Str(text.into())
    }

    /// 整数值。
    pub fn int(number: i64) -> Self {
        Value::Int(number)
    }

    /// 布尔值。
    pub fn bool(flag: bool) -> Self {
        Value::Bool(flag)
    }

    /// 追加一个对象成员（对 `Value::Object` 才有意义；其它类型忽略）。
    pub fn insert(&mut self, key: impl Into<String>, value: Value) {
        if let Value::Object(members) = self {
            members.push((key.into(), value));
        }
    }

    /// 是不是 null。
    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }

    /// 是不是字符串。
    pub fn is_string(&self) -> bool {
        matches!(self, Value::Str(_))
    }

    /// 是不是整数。
    pub fn is_int(&self) -> bool {
        matches!(self, Value::Int(_))
    }

    /// 是不是布尔。
    pub fn is_bool(&self) -> bool {
        matches!(self, Value::Bool(_))
    }

    /// 是不是数组。
    pub fn is_array(&self) -> bool {
        matches!(self, Value::Array(_))
    }

    /// 是不是对象。
    pub fn is_object(&self) -> bool {
        matches!(self, Value::Object(_))
    }

    /// 取字符串。
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(text) => Some(text.as_str()),
            _ => None,
        }
    }

    /// 取整数。
    pub fn as_int(&self) -> Option<i64> {
        match self {
            Value::Int(number) => Some(*number),
            _ => None,
        }
    }

    /// 取布尔。
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(flag) => Some(*flag),
            _ => None,
        }
    }

    /// 取数组；不是数组返回 `None`。
    pub fn as_array(&self) -> Option<&Vec<Value>> {
        match self {
            Value::Array(items) => Some(items),
            _ => None,
        }
    }

    /// 取对象成员表；不是对象返回 `None`。
    pub fn as_object(&self) -> Option<&Vec<(String, Value)>> {
        match self {
            Value::Object(members) => Some(members),
            _ => None,
        }
    }

    /// `{% if cond %}` 的真值判断。
    ///
    /// 规则：bool 按值；string 非空为真；array 非空为真；object 非空为真；
    /// 整数 0 为假；null 为假。
    pub fn truthy(&self) -> bool {
        match self {
            Value::Bool(flag) => *flag,
            Value::Str(text) => !text.is_empty(),
            Value::Int(number) => *number != 0,
            Value::Array(items) => !items.is_empty(),
            Value::Object(members) => !members.is_empty(),
            Value::Null => false,
        }
    }

    /// `{{ value }}` 的文本化。
    ///
    /// 规则：string 原样；bool → `"true"` / `"false"`；int → 十进制；
    /// 其它（null / array / object）→ 空串。
    pub fn to_text(&self) -> String {
        match self {
            Value::Str(text) => text.clone(),
            Value::Bool(flag) => if *flag { "true" } else { "false" }.to_string(),
            Value::Int(number) => number.to_string(),
            Value::Null | Value::Array(_) | Value::Object(_) => String::new(),
        }
    }
}

impl From<&str> for Value {
    /// 把字符串切片转成 `Value::Str`。
    fn from(text: &str) -> Self {
        Value::Str(text.to_string())
    }
}

impl From<String> for Value {
    /// 把 `String` 转成 `Value::Str`。
    fn from(text: String) -> Self {
        Value::Str(text)
    }
}

impl From<i64> for Value {
    /// 把 `i64` 转成 `Value::Int`。
    fn from(number: i64) -> Self {
        Value::Int(number)
    }
}

impl From<usize> for Value {
    /// 把 `usize` 转成 `Value::Int`（按 `i64` 存储）。
    fn from(number: usize) -> Self {
        Value::Int(number as i64)
    }
}

impl From<bool> for Value {
    /// 把布尔值转成 `Value::Bool`。
    fn from(flag: bool) -> Self {
        Value::Bool(flag)
    }
}

/// 按名字找对象成员；没有这个成员返回 `None`。
fn object_try_get<'a>(members: &'a [(String, Value)], key: &str) -> Option<&'a Value> {
    members.iter().find(|(name, _)| name == key).map(|(_, v)| v)
}

// ---------------------------------------------------------------------------
//  Model：取数抽象
// ---------------------------------------------------------------------------

/// 模板引擎的取数接口：一个名字 → 一个值。
///
/// 引擎只依赖这个 trait，所以动态值（[`ValueModel`]）、名字表（[`MapModel`]）、
/// 循环子上下文（[`ChildModel`]）可以用同一套模板语法。
pub trait Model {
    /// 按名字取值；没有这个字段返回空 `Value`。
    fn get(&self, key: &str) -> Value;
}

/// 把一个已经造好的 `Value`（对象）包成 `Model`。
///
/// 用途：`resolve()` 处理 `"a.b.c"` 这种多级路径时，中间几级拿到的是
/// `Value` 而不是模型对象，需要再往下一层一层地取；生成器侧也直接用它
/// 渲染 `Value` 树。
pub struct ValueModel<'a> {
    value: &'a Value,
}

impl<'a> ValueModel<'a> {
    /// 绑定一个值。
    pub fn new(value: &'a Value) -> Self {
        ValueModel { value }
    }
}

impl Model for ValueModel<'_> {
    /// 按名字取对象成员；非对象或缺成员返回 `Value::Null`。
    fn get(&self, key: &str) -> Value {
        match self.value.as_object() {
            Some(members) => object_try_get(members, key).cloned().unwrap_or(Value::Null),
            None => Value::Null,
        }
    }
}

/// 用"名字 → 值"的表当模型：给还没做专门模型类的模板用
/// （对应 C++ 的 `MapModel` / `renderValues`）。
pub struct MapModel {
    entries: Vec<(String, Value)>,
}

impl MapModel {
    /// 用现成的表建模型。
    pub fn new(entries: Vec<(String, Value)>) -> Self {
        MapModel { entries }
    }

    /// 加一项（同名后加的覆盖前面的）。
    pub fn set(&mut self, key: impl Into<String>, value: Value) {
        let key = key.into();
        for entry in &mut self.entries {
            if entry.0 == key {
                entry.1 = value;
                return;
            }
        }
        self.entries.push((key, value));
    }
}

impl Model for MapModel {
    /// 按名字取表项；未命中返回 `Value::Null`。
    fn get(&self, key: &str) -> Value {
        for (name, value) in &self.entries {
            if name == key {
                return value.clone();
            }
        }
        Value::Null
    }
}

/// 循环体的子上下文：`item` 自己的值 + 指向外层的引用。
///
/// `{% for m in methods %}` 每轮构造一个 [`ChildModel`]：`get("m")` 命中当前
/// 元素，其它名字顺着 `parent` 往上找。这就是"循环体里还能用外层变量"的
/// 实现——一个手写的动态作用域链，不需要额外的符号表。
struct ChildModel<'a> {
    parent: &'a dyn Model,
    item_name: &'a str,
    item_value: Value,
    item_index: i64,
    item_count: i64,
}

impl Model for ChildModel<'_> {
    /// 循环体上下文取数：当前元素与 `loop_*` 元变量，其余名字透传给外层。
    fn get(&self, key: &str) -> Value {
        if key == self.item_name {
            return self.item_value.clone();
        }
        if key == "loop_index" {
            return Value::Int(self.item_index);
        }
        if key == "loop_first" {
            return Value::Bool(self.item_index == 0);
        }
        if key == "loop_last" {
            return Value::Bool((self.item_count > 0) && (self.item_index + 1 == self.item_count));
        }
        if key == "loop_count" {
            return Value::Int(self.item_count);
        }
        self.parent.get(key) // 作用域链向上查找
    }
}

/// 求值一条点号路径：`"a.b.c"`。
///
/// 逐段取值；除了最后一段之外，每一段的结果都必须是对象，否则说明路径
/// 走不通，直接返回空值。空路径、空段、缺失字段一律返回空 `Value`——
/// 模板里只会输出空串，不报错。
pub fn resolve(root: &dyn Model, path: &str) -> Value {
    if path.is_empty() {
        return Value::Null;
    }

    let mut it = path.split('.').peekable();
    let mut holder = Value::Null;
    let mut first = true;

    while let Some(segment) = it.next() {
        let value = if first {
            first = false;
            root.get(segment)
        } else {
            // 后面还有段：这一级必须是对象，否则路径断开。
            match object_try_get(holder.as_object().unwrap_or(&Vec::new()), segment) {
                Some(v) => v.clone(),
                None => Value::Null,
            }
        };

        if it.peek().is_none() {
            return value; // 最后一段：找到什么就是什么（空值也算结果）
        }
        if !value.is_object() {
            return Value::Null;
        }
        holder = value;
    }
    Value::Null
}

// ---------------------------------------------------------------------------
//  命名转换（naming.hpp）
// ---------------------------------------------------------------------------

/** 是不是小写字母或数字。 */
fn is_lower_or_digit(ch: u8) -> bool {
    ch.is_ascii_lowercase() || ch.is_ascii_digit()
}

/// 驼峰 / 帕斯卡转下划线：`MyParser` → `my_parser`。
///
/// 规则（生成文件名、宏名前缀时都按这一套）：
///   - 遇到大写字母，前面是小写字母或数字，或者它后面跟着小写字母且自己
///     前面也是大写字母（缩写的最后一个字母），就插一个下划线；
///   - `_`、`-`、空格、`.` 一律当分隔符，连续分隔符合并成一个下划线；
///   - 结果全小写，首尾不留分隔符。
pub fn to_snake_case(name: &str) -> String {
    let bytes = name.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len() + 4);
    for index in 0..bytes.len() {
        let ch = bytes[index];
        if ch.is_ascii_uppercase() {
            let after_word = (index > 0) && is_lower_or_digit(bytes[index - 1]);
            let acronym_end = (index > 0)
                && bytes[index - 1].is_ascii_uppercase()
                && ((index + 1) < bytes.len())
                && bytes[index + 1].is_ascii_lowercase();
            if (after_word || acronym_end) && !out.is_empty() && (out.last() != Some(&b'_')) {
                out.push(b'_');
            }
            out.push(ch - b'A' + b'a');
        } else if (ch == b'_') || (ch == b'-') || (ch == b' ') || (ch == b'.') {
            if !out.is_empty() && (out.last() != Some(&b'_')) {
                out.push(b'_');
            }
        } else {
            out.push(ch);
        }
    }
    while matches!(out.last(), Some(&b'_')) {
        out.pop();
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// 下划线转帕斯卡（大驼峰）：`my_parser` → `MyParser`。
pub fn to_camel_case(name: &str) -> String {
    let bytes = name.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut upper_next = true;
    for &ch in bytes {
        if (ch == b'_') || (ch == b'-') || (ch == b' ') || (ch == b'.') {
            upper_next = true;
            continue;
        }
        if upper_next && ch.is_ascii_lowercase() {
            out.push(ch - b'a' + b'A');
        } else {
            out.push(ch);
        }
        upper_next = false;
    }
    String::from_utf8_lossy(&out).into_owned()
}

// ---------------------------------------------------------------------------
//  引擎本体
// ---------------------------------------------------------------------------

/// `{% include %}` 的片段表：名字 → 片段正文（保序，对应 C++ 的 `std::map`）。
pub type SnippetTable = BTreeMap<String, String>;

/// `{% include %}` 的嵌套深度上限：片段互相包含（哪怕绕了好几层）在此打住。
pub const MAX_INCLUDE_DEPTH: usize = 32;

/** 配对位置记忆表：键 =（模板首地址、起点、块种类），值 = 配对标签的位置。 */
type MatchMemo = HashMap<(usize, usize, usize), usize>;

/// 渲染一趟的"外部环境"：片段表 + include 嵌套深度 + 配对记忆表。
///
/// 每进一层 `{% include %}` 换一个 `include_depth + 1` 的副本（记忆表则
/// 共用同一张），这就是循环包含的刹车。
struct Env<'s, 'm> {
    snippets: &'s SnippetTable,
    include_depth: usize,
    memo: &'m RefCell<MatchMemo>,
}

/** 是不是空白字符（模板里的空白按 ASCII 处理，不认 locale）。 */
fn is_space(ch: u8) -> bool {
    ch == b' ' || ch == b'\t' || ch == b'\n' || ch == b'\r' || ch == 0x0c || ch == 0x0b
}

/// 去掉两端的空白（只挪指针，不分配）。
fn trim_view(text: &str) -> &str {
    let bytes = text.as_bytes();
    let mut begin = 0usize;
    let mut end = bytes.len();
    while begin < end && is_space(bytes[begin]) {
        begin += 1;
    }
    while end > begin && is_space(bytes[end - 1]) {
        end -= 1;
    }
    // begin/end 都停在 ASCII 边界上（空白都是单字节）
    &text[begin..end]
}

/// 去掉 `text` 右端的**行内空白**（空格 / 制表符），就地截断。
///
/// 块标签独占一行时要"整行删掉"：标签左边那点缩进在发现标签之前就已经
/// 写进 `out` 了，用它把缩进收回来（换行要留着，否则两行会粘在一起）。
fn trim_right_in_place(text: &mut String) {
    let bytes = text.as_bytes();
    let mut end = bytes.len();
    while end > 0 && (bytes[end - 1] == b' ' || bytes[end - 1] == b'\t') {
        end -= 1;
    }
    text.truncate(end);
}

/// 判断 `[tagStart, tagEnd)` 这个块标签是不是**独占一行**。
///
/// 条件：标签前面（本行内）只有空格 / 制表符，标签后面只有空格 / 制表符
/// 然后就是换行或模板结束。这种标签通常只是"给模板用的"，整行删掉才不会
/// 在生成代码里留一堆空行。
fn is_standalone_line(source: &str, tag_start: usize, tag_end: usize) -> bool {
    let bytes = source.as_bytes();

    // 前面：往左退到行首，中间只能有空格 / 制表符。碰到第一个非空白立刻判负。
    let mut index = tag_start;
    while index > 0 && bytes[index - 1] != b'\n' {
        if !is_space(bytes[index - 1]) {
            return false;
        }
        index -= 1;
    }

    // 后面：往右退到行尾，中间只能有空格 / 制表符。
    index = tag_end;
    while index < bytes.len() {
        if bytes[index] == b'\n' {
            return true;
        }
        if !is_space(bytes[index]) {
            return false;
        }
        index += 1;
    }
    true
}

/// 吃掉 `pos` 起的行尾行内空白与一个换行。
fn skip_line_end(source: &str, pos: usize) -> usize {
    let bytes = source.as_bytes();
    let mut pos = pos;
    while pos < bytes.len() && (bytes[pos] == b' ' || bytes[pos] == b'\t' || bytes[pos] == b'\r') {
        pos += 1;
    }
    if pos < bytes.len() && bytes[pos] == b'\n' {
        pos += 1;
    }
    pos
}

/// 块标签之后该从哪继续：独占一行时连行尾空白与换行一起跳过。
fn next_pos_after_tag(source: &str, tag_start: usize, tag_end: usize) -> usize {
    if !is_standalone_line(source, tag_start, tag_end) {
        return tag_end;
    }
    skip_line_end(source, tag_end)
}

/// 已经处理完一个块标签：独占一行时把这一行整行删掉。
///
/// 两件事：把 `out` 末尾已经写出去的本行缩进收回来，再把标签之后到行尾的
/// 空白连同换行吃掉。
fn consume_block_tag_line(source: &str, tag_start: usize, tag_end: usize, out: &mut String) -> usize {
    if !is_standalone_line(source, tag_start, tag_end) {
        return tag_end;
    }
    trim_right_in_place(out); // 收回本行的缩进（换行保留）
    skip_line_end(source, tag_end)
}

/// 从 `tagPos`（`{%` 的位置）出发，返回这个标签之后该继续的位置。
fn after_tag(source: &str, tag_pos: usize) -> usize {
    let end = match source[tag_pos..].find("%}") {
        Some(offset) => tag_pos + offset,
        None => return source.len(),
    };
    next_pos_after_tag(source, tag_pos, end + 2)
}

/// 从 `pos` 开始找下一个**标签起点**（`{{` / `{%` / `{#`）。
///
/// 只扫一次 `{`：普通花括号（比如 C 代码里的大括号）接着找下一个。
/// 注意：`{` 是模板最后一个字符时直接返回 `None`（与 C++ 一致）。
fn next_marker(source: &str, pos: usize) -> Option<usize> {
    let bytes = source.as_bytes();
    let mut at = source[pos..].find('{').map(|offset| pos + offset)?;
    while at < bytes.len() {
        if at + 1 >= bytes.len() {
            return None;
        }
        let kind = bytes[at + 1];
        if kind == b'{' || kind == b'%' || kind == b'#' {
            return Some(at);
        }
        at = source[at + 1..].find('{').map(|offset| at + 1 + offset)?;
    }
    None
}

/// 从 `pos` 开始找下一个 `{% … %}` 标签，沿途跳过 `{# … #}` 注释。
///
/// `{{`（变量）不是块标签：只跳过这一个 `{` 接着找——不能跳过两个字符，
/// 否则会把紧跟的 `{%` 吃掉。
fn next_tag(source: &str, mut pos: usize, limit: usize) -> Option<usize> {
    while pos < limit {
        let marker_pos = next_marker(source, pos)?;

        // 注释里的 {% endif %} 之类的文字不算标签。
        if source.as_bytes()[marker_pos + 1] == b'#' {
            let end = source[marker_pos..].find("#}")?; // 注释没闭合：后面都不算标签
            pos = marker_pos + end + 2;
            continue;
        }

        if source.as_bytes()[marker_pos + 1] == b'{' {
            pos = marker_pos + 1;
            continue;
        }

        if marker_pos >= limit {
            return None;
        }
        return Some(marker_pos);
    }
    None
}

/// 把字面标签拆成指令名：`"{% endif %}"` → `"endif"`。
fn tag_command(tag: &str) -> &str {
    let mut out = trim_view(tag);
    if out.len() >= 2 && &out.as_bytes()[0..2] == b"{%" {
        out = &out[2..];
    }
    if out.len() >= 2 && &out.as_bytes()[out.len() - 2..] == b"%}" {
        out = &out[..out.len() - 2];
    }
    trim_view(out)
}

/// 标签（已 trim）的指令名是不是 `command`。
///
/// `command_is("if has_ctor", "if")` 为真，`command_is("endif", "if")` 为假
/// ——多了个 `end` 前缀就是另一条指令。
fn command_is(tag: &str, command: &str) -> bool {
    if tag == command {
        return true;
    }
    tag.len() > command.len()
        && tag.starts_with(command)
        && is_space(tag.as_bytes()[command.len()])
}

/// 从 `{% include … %}` 的标签里取出**片段名**。
///
/// 三种写法都认：双引号 / 单引号 / 不带引号（取到空白为止）。
/// 名字里不认转义；`include` 后面什么都没有、或者引号没闭合，都返回空串
/// ——调用方按"取不到片段"处理（输出空串，不报错）。
fn include_name(tag: &str) -> String {
    let blank = match tag.find([' ', '\t', '\r', '\n']) {
        Some(at) => at,
        None => return String::new(), // 光有指令名，没写名字
    };
    let rest = trim_view(&tag[blank..]);
    if rest.is_empty() {
        return String::new();
    }

    let bytes = rest.as_bytes();
    let quote = bytes[0];
    if quote == b'"' || quote == b'\'' {
        let close = match rest[1..].find(quote as char) {
            Some(offset) => 1 + offset,
            None => return String::new(), // 引号没闭合
        };
        return rest[1..close].to_string();
    }
    let stop = rest.find([' ', '\t', '\r', '\n']);
    match stop {
        Some(at) => rest[..at].to_string(),
        None => rest.to_string(),
    }
}

/// 判断 `source` 的 `pos` 处是不是 `stopTag`。
///
/// `stopTag` 传的是字面标签（`"{% endif %}"`），但这里同时接受
/// `{%endif%}` 这种不留空格的写法：字面匹配失败时，把标签内容 trim 出来
/// 再和 `stopTag` 的指令名比一次。
fn is_stop_tag(source: &str, pos: usize, stop_tag: &str) -> bool {
    if source[pos..].starts_with(stop_tag) {
        return true;
    }
    if !source[pos..].starts_with("{%") {
        return false;
    }
    let end = match source[pos + 2..].find("%}") {
        Some(offset) => pos + 2 + offset,
        None => return false,
    };
    let command = trim_view(&source[pos + 2..end]);
    command == tag_command(stop_tag)
}

/// 找与 `openTag` 配对的 `closeTag`，按**嵌套深度**取最外层那个。
///
/// 例如从 `{% if a %}` 之后找 `{% endif %}`：中间每遇到一个 `{% if … %}`
/// 深度 +1、每遇到一个 `{% endif %}` 深度 -1，深度回到 0 的那个才是要的
/// ——内层的 endif 不会被当成外层的结束。
fn find_matching(source: &str, pos: usize, open_tag: &str, close_tag: &str) -> Result<usize, String> {
    let open = tag_command(open_tag);
    let close = tag_command(close_tag);
    let mut depth: i32 = 1;
    let mut cur = pos;

    loop {
        let tag_pos = match next_tag(source, cur, source.len()) {
            Some(at) => at,
            None => return Err(format!("未闭合标签: {}", close_tag)),
        };
        let end = match source[tag_pos..].find("%}") {
            Some(offset) => tag_pos + offset,
            None => return Err(format!("未闭合标签: {}", close_tag)),
        };

        let command = trim_view(&source[tag_pos + 2..end]);
        if !open.is_empty() && command_is(command, open) {
            depth += 1; // 又开了一层
        } else if command == close {
            depth -= 1; // 关掉一层
            if depth == 0 {
                return Ok(tag_pos);
            }
        }

        cur = end + 2;
    }
}

/// 找 `[from, to)` 之间**顶层**的第一个 `{% else %}`。
///
/// "顶层"= `if` 嵌套深度为 0：内层 if 自己的 else 不算。
fn find_top_level_else(source: &str, from: usize, to: usize) -> Option<usize> {
    let mut depth: i32 = 0;
    let mut pos = from;

    loop {
        let tag_pos = next_tag(source, pos, to)?;
        let end = source[tag_pos..].find("%}")? + tag_pos;

        let command = trim_view(&source[tag_pos + 2..end]);
        if command_is(command, "if") {
            depth += 1; // 内层 if
        } else if command == "endif" {
            if depth > 0 {
                depth -= 1; // 内层 endif
            }
        } else if command == "else" && depth == 0 {
            return Some(tag_pos); // 外层等着的那个
        }

        pos = end + 2;
    }
}

/// 块配对位置的取值口：先查记忆表，查不到才真扫一遍并存进去。
///
/// 表格模板里"每个单元格一次 `{% if loop_first %}`"这种写法，同一个标签体
/// 会被求值几十万次；配对位置只跟"模板内容 + 起点"有关，一次渲染里记住就行。
fn match_or_scan(
    source: &str,
    pos: usize,
    open_tag: &str,
    close_tag: &str,
    kind: usize,
    env: &Env<'_, '_>,
) -> Result<usize, String> {
    let key = (source.as_ptr() as usize, pos, kind);
    if let Some(&found) = env.memo.borrow().get(&key) {
        return Ok(found);
    }
    let result = find_matching(source, pos, open_tag, close_tag)?;
    env.memo.borrow_mut().insert(key, result);
    Ok(result)
}

/// `{% if %}` 顶层 `{% else %}` 位置的取值口：同样先查记忆表。
fn else_or_scan(source: &str, from: usize, to: usize, env: &Env<'_, '_>) -> Option<usize> {
    let key = (source.as_ptr() as usize, from, 3usize);
    if let Some(&found) = env.memo.borrow().get(&key) {
        return if found == usize::MAX { None } else { Some(found) };
    }
    let result = find_top_level_else(source, from, to);
    let stored = result.unwrap_or(usize::MAX);
    env.memo.borrow_mut().insert(key, stored);
    result
}

/// 从 `pos` 开始渲染，直到模板结束或撞上 `stopTag`。
///
/// 这是整个引擎的心脏：`if` / `for` 的分支内容都是"再用一个 `stopTag`
/// 调用一次自己"渲染出来的，所以嵌套是天然的，不需要建语法树。
///
/// `pos` 返回时停在**停下来的那个标签之后**（没停就是 `source.len()`）。
fn render_block(
    out: &mut String,
    source: &str,
    pos: &mut usize,
    ctx: &dyn Model,
    stop_tag: &str,
    env: &Env<'_, '_>,
) -> Result<(), String> {
    while *pos < source.len() {
        // 1. 到达停止标签（比如 {% endif %}）：吃掉它，把控制权交回上层。
        if !stop_tag.is_empty() && is_stop_tag(source, *pos, stop_tag) {
            let end = match source[*pos..].find("%}") {
                Some(offset) => *pos + offset,
                None => return Err(format!("未闭合标签: {}", stop_tag)),
            };
            *pos = consume_block_tag_line(source, *pos, end + 2, out);
            return Ok(());
        }

        // 2. 找下一个 {{ / {% / {#，取最近的那个（一趟扫描）。
        let next_pos = match next_marker(source, *pos) {
            Some(at) => at,
            // 3. 后面没有标签了：剩下的全是纯文本。
            None => {
                out.push_str(&source[*pos..]);
                *pos = source.len();
                break;
            }
        };

        // 4. 先把标签之前的纯文本原样输出。
        out.push_str(&source[*pos..next_pos]);
        *pos = next_pos;

        // 5. 按标签种类分发（种类就看 `{` 后面那个字符）。
        let marker = source.as_bytes()[*pos + 1];
        if marker == b'#' {
            // ---- 注释：{# … #} 整段丢掉，不输出 ----
            let end = match source[*pos..].find("#}") {
                Some(offset) => *pos + offset,
                None => return Err("未闭合注释: {#".to_string()),
            };
            *pos = consume_block_tag_line(source, *pos, end + 2, out);
        } else if marker == b'{' {
            // ---- 变量：{{ path.to.value }} ----
            let end = match source[*pos..].find("}}") {
                Some(offset) => *pos + offset,
                None => return Err("未闭合变量标签: {{".to_string()),
            };
            let path = trim_view(&source[*pos + 2..end]).to_string();
            out.push_str(&resolve(ctx, &path).to_text()); // 缺失变量 → 空串
            *pos = end + 2;
        } else {
            // ---- 块标签：{% … %} ----
            let end = match source[*pos..].find("%}") {
                Some(offset) => *pos + offset,
                None => return Err("未闭合标签: {%".to_string()),
            };
            let tag_start = *pos;
            let tag_end = end + 2;
            let tag = trim_view(&source[tag_start + 2..end]);

            // 内容式停止判定：{%endif%} 这种不留空格的写法也能停住。
            if !stop_tag.is_empty() && tag == tag_command(stop_tag) {
                *pos = consume_block_tag_line(source, tag_start, tag_end, out);
                return Ok(());
            }

            // 标签独占一行时整行删掉；bodyStart 就是"标签之后该从哪继续"。
            let body_start = consume_block_tag_line(source, tag_start, tag_end, out);

            if command_is(tag, "if") {
                // ---- 条件：{% if cond %} … {% else %} … {% endif %} ----
                let cond_path = trim_view(&tag[2..]).to_string();
                let cond = resolve(ctx, &cond_path).truthy();

                // 配对的 endif：按嵌套深度找；与它配对的第一个顶层 else（没有就 None）。
                let endif_pos = match_or_scan(source, body_start, "{% if ", "{% endif %}", 0, env)?;
                let else_pos = else_or_scan(source, body_start, endif_pos, env);

                if cond {
                    // then 分支：渲染到 {% else %} 或 {% endif %} 为止。
                    let mut branch_pos = body_start;
                    match else_pos {
                        Some(_) => render_block(out, source, &mut branch_pos, ctx, "{% else %}", env)?,
                        None => render_block(out, source, &mut branch_pos, ctx, "{% endif %}", env)?,
                    }
                }
                if !cond {
                    if let Some(else_at) = else_pos {
                        // else 分支：从 {% else %} 之后渲染到 {% endif %} 为止。
                        let mut branch_pos = after_tag(source, else_at);
                        render_block(out, source, &mut branch_pos, ctx, "{% endif %}", env)?;
                    }
                }

                // 不管走了哪条分支，都从配对的 {% endif %} 之后接着渲染。
                *pos = after_tag(source, endif_pos);
            } else if command_is(tag, "for") {
                // ---- 循环：{% for item in list.path %} … {% endfor %} ----
                let endfor_pos = match_or_scan(source, body_start, "{% for ", "{% endfor %}", 1, env)?;
                let spec = trim_view(&tag[3..]); // "item in list.path"
                let in_pos = spec.find(" in ");

                let in_pos = match in_pos {
                    Some(at) => at,
                    // 写坏的 for：整块跳过（不能只跳标签，否则会连着把后面吃掉）。
                    None => {
                        *pos = after_tag(source, endfor_pos);
                        continue;
                    }
                };

                let item_name = trim_view(&spec[..in_pos]).to_string();
                let list_path = trim_view(&spec[in_pos + 4..]).to_string();
                let list = resolve(ctx, &list_path);

                // 列表不存在或为空：整块跳过（但位置要挪到 endfor 之后）。
                if let Value::Array(elements) = &list {
                    if !elements.is_empty() {
                        let element_count = elements.len() as i64;
                        for (index, element) in elements.iter().enumerate() {
                            // 每轮只换"当前元素 + 下标"，其余走作用域链。
                            let child = ChildModel {
                                parent: ctx,
                                item_name: &item_name,
                                item_value: element.clone(),
                                item_index: index as i64,
                                item_count: element_count,
                            };
                            let mut body_pos = body_start;
                            render_block(out, source, &mut body_pos, &child, "{% endfor %}", env)?;
                        }
                    }
                }
                *pos = after_tag(source, endfor_pos);
            } else if command_is(tag, "raw") {
                // ---- 原样段：{% raw %} … {% endraw %} ----
                // 里面的 {{ }} / {% %} / {# #} 一个字都不当标签，直接抄进产物。
                let raw_end = match_or_scan(source, body_start, "{% raw %}", "{% endraw %}", 2, env)?;
                out.push_str(&source[body_start..raw_end]);
                *pos = after_tag(source, raw_end);
            } else if command_is(tag, "include") {
                // ---- 片段：{% include "名字" %} ----
                // 片段正文取自调用方给的片段表，**按模板渲染**：用的是同一个
                // ctx，所以片段里能用外层变量、放进循环体里也能取到循环变量。
                let name = include_name(tag);
                if !name.is_empty() {
                    if let Some(body) = env.snippets.get(&name) {
                        if env.include_depth >= MAX_INCLUDE_DEPTH {
                            // 片段互相包含（哪怕绕了好几层）在此打住，别把栈转爆。
                            return Err(format!(
                                "{{% include %}} 嵌套过深（疑似片段互相包含）: {}",
                                name
                            ));
                        }
                        // 独占一行时，这一行前面的缩进已经被 consumeBlockTagLine
                        // 从 out 末尾收回去了——片段正文接在"收干净之后"的 out 后面。
                        let nested = Env {
                            snippets: env.snippets,
                            include_depth: env.include_depth + 1,
                            memo: env.memo,
                        };
                        let mut snippet_pos = 0usize;
                        render_block(out, body, &mut snippet_pos, ctx, "", &nested)?;
                    }
                }
                // 表里没这个名字 / 没给表 / 标签里没写名字：输出空串，安全跳过。
                *pos = body_start;
            } else {
                // {% else %} / {% endif %} / {% endfor %} 走到这里说明配对错乱，
                // 不认识的指令也在这里：安全跳过（只删标签本身，不删内容）。
                *pos = body_start;
            }
        }
    }
    Ok(())
}

/// 渲染整份模板（带片段表）。
///
/// 有标签没闭合（`{%`、`{{`、`{#` 找不到对应的结束标记），或
/// `{% include %}` 嵌套超过 [`MAX_INCLUDE_DEPTH`] 时返回 `Err`；
/// 其余（缺变量、空列表、缺片段、不认识的指令）一律安全跳过。
pub fn render_with_snippets(
    source: &str,
    root: &dyn Model,
    snippets: &SnippetTable,
) -> Result<String, String> {
    let memo = RefCell::new(MatchMemo::new());
    let env = Env {
        snippets,
        include_depth: 0,
        memo: &memo,
    };
    let mut pos = 0usize;
    let mut out = String::with_capacity(source.len() + 64);
    render_block(&mut out, source, &mut pos, root, "", &env)?;
    Ok(out)
}

/// 渲染整份模板（没有片段表，`{% include %}` 一律输出空串）。
pub fn render(source: &str, root: &dyn Model) -> Result<String, String> {
    render_with_snippets(source, root, &SnippetTable::new())
}

/// 直接按"名字 → 值"渲染模板（带片段表）。
pub fn render_values_with_snippets(
    source: &str,
    entries: Vec<(String, Value)>,
    snippets: &SnippetTable,
) -> Result<String, String> {
    let model = MapModel::new(entries);
    render_with_snippets(source, &model, snippets)
}

/// 直接按"名字 → 值"渲染模板（没有片段表）。
pub fn render_values(source: &str, entries: Vec<(String, Value)>) -> Result<String, String> {
    render_values_with_snippets(source, entries, &SnippetTable::new())
}

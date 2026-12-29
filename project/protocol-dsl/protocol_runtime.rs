//! 二进制协议描述语言的运行时库：协议模型、语义校验与多目标代码生成。
//!
//! 本模块只依赖 Rust 标准库，零外部 crate；解析错误、语义错误与文件读写错误
//! 一律通过 `Result` 返回，请求路径不使用 `unwrap()` / `expect()` / `panic!()`
//! 以及可能越界的下标访问。

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

/// 协议定义错误（语法之外的语义约束违反）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProtocolDefinitionError {
    /// 面向用户的中文错误说明。
    pub message: String,
}

impl ProtocolDefinitionError {
    /// 构造一条协议定义错误。
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for ProtocolDefinitionError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(&self.message)
    }
}

impl Error for ProtocolDefinitionError {}

/// 具体语法树的叶节点（终结符词素原文与所在行号）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TokenLeaf {
    /// 终结符词素原文。
    pub text: String,
    /// 词素所在行号（从 1 开始）。
    pub line: i32,
}

/// 顶层声明的类别。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeclKind {
    /// 枚举声明。
    Enum,
    /// 数据包声明。
    Packet,
}

/// 数据包字段的类别。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKind {
    /// 普通整数或命名类型字段。
    Value,
    /// 字节串字段。
    Bytes,
}

/// 字节串长度的来源。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Length {
    /// 定长字节数。
    Fixed(u64),
    /// 同一数据包中更早声明的无符号整数字段名。
    FieldRef(String),
}

/// 枚举项定义。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnumItem {
    /// 枚举项名称。
    pub name: String,
    /// 枚举项数值。
    pub value: u64,
    /// 声明所在行号。
    pub line: i32,
}

/// 数据包字段定义。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    /// 字段类别。
    pub kind: FieldKind,
    /// 字段名称。
    pub name: String,
    /// 值字段的类型名，字节串字段为空串。
    pub ty: String,
    /// 字节串长度，值字段为 `None`。
    pub length: Option<Length>,
    /// 声明所在行号。
    pub line: i32,
}

/// 顶层声明（枚举或数据包）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decl {
    /// 声明类别。
    pub kind: DeclKind,
    /// 类型名称。
    pub name: String,
    /// 枚举底层类型名，数据包为空串。
    pub base: String,
    /// 枚举项列表。
    pub items: Vec<EnumItem>,
    /// 数据包字段列表。
    pub fields: Vec<Field>,
    /// 声明所在行号。
    pub line: i32,
    /// 该结构体是否包含借用输入缓冲区的字节串。
    pub borrowed: bool,
}

/// 校验后的完整协议模型。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Schema {
    /// 协议名称。
    pub name: String,
    /// 字节序，`little` 或 `big`。
    pub endian: String,
    /// 按声明顺序排列的顶层声明。
    pub declarations: Vec<Decl>,
    /// 以类型名为键的已声明类型表。
    pub types: BTreeMap<String, Decl>,
    /// 由协议名转换出的蛇形模块名。
    pub module: String,
}

/// 内建整数类型的字节宽度。
const INTEGER_WIDTHS: [(&str, usize, bool); 8] = [
    ("u8", 1, false),
    ("u16", 2, false),
    ("u32", 4, false),
    ("u64", 8, false),
    ("i8", 1, true),
    ("i16", 2, true),
    ("i32", 4, true),
    ("i64", 8, true),
];

/// Python 关键字集合，用于避免生成的 Python 产物与语言保留字冲突。
const PYTHON_KEYWORDS: &[&str] = &[
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class",
    "continue", "def", "del", "elif", "else", "except", "finally", "for", "from", "global",
    "if", "import", "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return",
    "try", "while", "with", "yield",
];

/// C++17 关键字集合，用于避免生成的 C++17 产物与语言保留字冲突。
const CPP_KEYWORDS: &[&str] = &[
    "alignas", "alignof", "and", "and_eq", "asm", "auto", "bitand", "bitor", "bool", "break",
    "case", "catch", "char", "class", "compl", "concept", "const", "consteval", "constexpr",
    "constinit", "const_cast", "continue", "co_await", "co_return", "co_yield", "decltype",
    "default", "delete", "do", "double", "dynamic_cast", "else", "enum", "explicit", "export",
    "extern", "false", "float", "for", "friend", "goto", "if", "inline", "int", "long",
    "mutable", "namespace", "new", "noexcept", "not", "not_eq", "nullptr", "operator", "or",
    "or_eq", "private", "protected", "public", "register", "reinterpret_cast", "requires",
    "return", "short", "signed", "sizeof", "static", "static_assert", "static_cast", "struct",
    "switch", "template", "this", "thread_local", "throw", "true", "try", "typedef", "typeid",
    "typename", "union", "unsigned", "using", "virtual", "void", "volatile", "wchar_t",
    "while", "xor", "xor_eq",
];

/// 不允许用作类型名的生成辅助名。
const TYPE_RESERVED: &[&str] = &[
    "DecodeError",
    "EncodeError",
    "ProtocolDecodeError",
    "ProtocolEncodeError",
    "IntEnum",
    "dataclass",
    "detail",
];

/// 不允许用作字段名的生成方法名。
const FIELD_RESERVED: &[&str] = &["decode", "decode_from", "encode", "encode_to"];

/// 返回内建整数类型的字节宽度，非整数类型返回 `None`。
pub fn integer_width(name: &str) -> Option<usize> {
    INTEGER_WIDTHS
        .iter()
        .find(|(candidate, _, _)| *candidate == name)
        .map(|(_, width, _)| *width)
}

/// 返回内建整数类型是否为有符号，非整数类型返回 `None`。
pub fn integer_signed(name: &str) -> Option<bool> {
    INTEGER_WIDTHS
        .iter()
        .find(|(candidate, _, _)| *candidate == name)
        .map(|(_, _, signed)| *signed)
}

/// 判断类型名是否为内建整数类型。
pub fn is_integer_type(name: &str) -> bool {
    integer_width(name).is_some()
}

/// 判断类型名是否为内建无符号整数类型。
pub fn is_unsigned_type(name: &str) -> bool {
    integer_signed(name) == Some(false)
}

/// 检查标识符是否以下划线开头或使用目标语言保留字。
fn check_identifier(
    name: &str,
    what: &str,
    line: i32,
) -> Result<(), ProtocolDefinitionError> {
    if name.starts_with('_') {
        return Err(ProtocolDefinitionError::new(format!(
            "第 {} 行：{} `{}` 不能以下划线开头",
            line, what, name
        )));
    }
    if PYTHON_KEYWORDS.contains(&name) || CPP_KEYWORDS.contains(&name) {
        return Err(ProtocolDefinitionError::new(format!(
            "第 {} 行：{} `{}` 是目标语言保留字",
            line, what, name
        )));
    }
    Ok(())
}

/// 把驼峰或连字符风格的名称转换为蛇形名称。
pub fn snake(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut out = String::with_capacity(name.len() + 4);
    for (index, ch) in chars.iter().enumerate() {
        if index > 0
            && ch.is_ascii_uppercase()
            && chars
                .get(index.saturating_sub(1))
                .map(|prev| prev.is_ascii_lowercase() || prev.is_ascii_digit())
                .unwrap_or(false)
        {
            out.push('_');
        }
        out.push(if *ch == '-' { '_' } else { *ch });
    }
    out.to_ascii_lowercase()
}

/// 把协议名转换成全大写宏前缀。
pub fn upper(name: &str) -> String {
    snake(name).to_ascii_uppercase()
}

/// 按产生式顺序消费具体语法树叶节点的光标。
struct Cursor<'a> {
    /// 全部终结符词素及其行号。
    leaves: &'a [TokenLeaf],
    /// 当前读位置。
    pos: usize,
}

impl<'a> Cursor<'a> {
    /// 构造叶节点光标。
    fn new(leaves: &'a [TokenLeaf]) -> Self {
        Self { leaves, pos: 0 }
    }

    /// 是否已经消费完所有叶节点。
    fn done(&self) -> bool {
        self.pos >= self.leaves.len()
    }

    /// 当前叶节点所在行号，末尾返回 0。
    fn line(&self) -> i32 {
        self.leaves.get(self.pos).map(|leaf| leaf.line).unwrap_or(0)
    }

    /// 读取下一个词素原文。
    fn take(&mut self) -> Result<&'a str, ProtocolDefinitionError> {
        match self.leaves.get(self.pos) {
            Some(leaf) => {
                self.pos = self.pos.saturating_add(1);
                Ok(leaf.text.as_str())
            }
            None => Err(ProtocolDefinitionError::new("协议意外结束")),
        }
    }

    /// 读取并核对一个固定词素。
    fn expect(&mut self, expected: &str) -> Result<(), ProtocolDefinitionError> {
        let line = self.line();
        let actual = self.take()?;
        if actual == expected {
            Ok(())
        } else {
            Err(ProtocolDefinitionError::new(format!(
                "第 {} 行：期望 `{}`，实际为 `{}`",
                line, expected, actual
            )))
        }
    }
}

/// 从具体语法树叶节点构造并校验协议模型。
///
/// 语法本身由 HareParse 生成的 LALR(1) 解析器保证，这里只负责按产生式组装模型并
/// 执行语义校验；行号取自叶节点，因此诊断能精确指向声明位置。
pub fn build_schema(leaves: &[TokenLeaf]) -> Result<Schema, ProtocolDefinitionError> {
    let mut cursor = Cursor::new(leaves);
    cursor.expect("protocol")?;
    let name = cursor.take()?.to_string();
    check_identifier(&name, "协议名", 1)?;
    cursor.expect(";")?;

    cursor.expect("endian")?;
    let endian = cursor.take()?.to_string();
    if endian != "little" && endian != "big" {
        return Err(ProtocolDefinitionError::new(format!(
            "字节序 `{}` 无效，只支持 little 或 big",
            endian
        )));
    }
    cursor.expect(";")?;

    let mut declarations = Vec::new();
    while !cursor.done() {
        let decl_line = cursor.line();
        let kind_word = cursor.take()?;
        let kind = match kind_word {
            "enum" => DeclKind::Enum,
            "packet" => DeclKind::Packet,
            other => {
                return Err(ProtocolDefinitionError::new(format!(
                    "第 {} 行：期望 enum 或 packet，实际为 `{}`",
                    decl_line, other
                )))
            }
        };
        let name_line = cursor.line();
        let decl_name = cursor.take()?.to_string();
        check_identifier(&decl_name, "类型名", name_line)?;

        let mut decl = Decl {
            kind,
            name: decl_name,
            base: String::new(),
            items: Vec::new(),
            fields: Vec::new(),
            line: decl_line,
            borrowed: false,
        };
        match kind {
            DeclKind::Enum => {
                cursor.expect(":")?;
                decl.base = cursor.take()?.to_string();
                cursor.expect("{")?;
                loop {
                    let item_line = cursor.line();
                    let item_name = cursor.take()?;
                    if item_name == "}" {
                        break;
                    }
                    check_identifier(item_name, "枚举项", item_line)?;
                    cursor.expect("=")?;
                    let value_line = cursor.line();
                    let raw = cursor.take()?;
                    let value = raw.parse::<u64>().map_err(|_| {
                        ProtocolDefinitionError::new(format!(
                            "第 {} 行：枚举值 `{}` 超出 64 位无符号整数范围",
                            value_line, raw
                        ))
                    })?;
                    cursor.expect(";")?;
                    decl.items.push(EnumItem {
                        name: item_name.to_string(),
                        value,
                        line: item_line,
                    });
                }
                cursor.expect(";")?;
            }
            DeclKind::Packet => {
                cursor.expect("{")?;
                loop {
                    let field_line = cursor.line();
                    let first = cursor.take()?;
                    if first == "}" {
                        break;
                    }
                    let mut field = Field {
                        kind: FieldKind::Value,
                        name: String::new(),
                        ty: String::new(),
                        length: None,
                        line: field_line,
                    };
                    if first == "bytes" {
                        field.kind = FieldKind::Bytes;
                        let field_name_line = cursor.line();
                        field.name = cursor.take()?.to_string();
                        check_identifier(&field.name, "字段名", field_name_line)?;
                        cursor.expect("[")?;
                        let raw_length = cursor.take()?;
                        if raw_length.chars().all(|ch| ch.is_ascii_digit()) {
                            let value = raw_length.parse::<u64>().map_err(|_| {
                                ProtocolDefinitionError::new(format!(
                                    "第 {} 行：字节数组长度 `{}` 超出范围",
                                    field_line, raw_length
                                ))
                            })?;
                            field.length = Some(Length::Fixed(value));
                        } else {
                            field.length = Some(Length::FieldRef(raw_length.to_string()));
                        }
                        cursor.expect("]")?;
                        cursor.expect(";")?;
                    } else {
                        field.ty = first.to_string();
                        let field_name_line = cursor.line();
                        field.name = cursor.take()?.to_string();
                        check_identifier(&field.name, "字段名", field_name_line)?;
                        cursor.expect(";")?;
                    }
                    decl.fields.push(field);
                }
                cursor.expect(";")?;
            }
        }
        declarations.push(decl);
    }

    let mut schema = Schema {
        name,
        endian,
        declarations,
        types: BTreeMap::new(),
        module: String::new(),
    };
    validate_schema(&mut schema)?;
    Ok(schema)
}

/// 校验声明顺序、类型引用与二进制布局约束，并填充类型表和模块名。
///
/// # Errors
///
/// 返回 [`ProtocolDefinitionError`]：包含保留字、重复定义、未知或前向类型、
/// 枚举值越界、字节数组长度非法等语义诊断。
pub fn validate_schema(schema: &mut Schema) -> Result<(), ProtocolDefinitionError> {
    if schema.declarations.is_empty() {
        return Err(ProtocolDefinitionError::new(
            "协议至少要声明一个 enum 或 packet",
        ));
    }
    check_identifier(&schema.name, "协议名", 1)?;

    let mut known: BTreeMap<String, Decl> = BTreeMap::new();
    for decl in &mut schema.declarations {
        let line = decl.line;
        check_identifier(&decl.name, "类型名", line)?;
        if known.contains_key(&decl.name)
            || is_integer_type(&decl.name)
            || decl.name == "bytes"
            || TYPE_RESERVED.contains(&decl.name.as_str())
        {
            return Err(ProtocolDefinitionError::new(format!(
                "第 {} 行：类型 `{}` 重复定义",
                line, decl.name
            )));
        }
        match decl.kind {
            DeclKind::Enum => {
                let width = integer_width(&decl.base).ok_or_else(|| {
                    ProtocolDefinitionError::new(format!(
                        "第 {} 行：枚举底层类型 `{}` 无效",
                        line, decl.base
                    ))
                })?;
                if integer_signed(&decl.base) == Some(true) {
                    return Err(ProtocolDefinitionError::new(format!(
                        "第 {} 行：枚举底层类型必须是无符号整数",
                        line
                    )));
                }
                let bits = width.saturating_mul(8);
                let limit = if bits >= 64 {
                    u64::MAX
                } else {
                    1u64.checked_shl(bits as u32)
                        .map(|value| value.saturating_sub(1))
                        .unwrap_or(u64::MAX)
                };
                let mut item_names = BTreeSet::new();
                let mut item_values = BTreeSet::new();
                for item in &decl.items {
                    check_identifier(&item.name, "枚举项", item.line)?;
                    if !item_names.insert(item.name.clone()) {
                        return Err(ProtocolDefinitionError::new(format!(
                            "第 {} 行：枚举项 `{}` 重复",
                            item.line, item.name
                        )));
                    }
                    if !item_values.insert(item.value) {
                        return Err(ProtocolDefinitionError::new(format!(
                            "第 {} 行：枚举值 {} 重复",
                            item.line, item.value
                        )));
                    }
                    if item.value > limit {
                        return Err(ProtocolDefinitionError::new(format!(
                            "第 {} 行：{} 容不下枚举值 {}",
                            item.line, decl.base, item.value
                        )));
                    }
                }
            }
            DeclKind::Packet => {
                let mut field_names: BTreeMap<String, &Field> = BTreeMap::new();
                for field in &decl.fields {
                    check_identifier(&field.name, "字段名", field.line)?;
                    if FIELD_RESERVED.contains(&field.name.as_str()) {
                        return Err(ProtocolDefinitionError::new(format!(
                            "第 {} 行：字段 `{}` 与生成方法重名",
                            field.line, field.name
                        )));
                    }
                    if field_names.contains_key(&field.name) {
                        return Err(ProtocolDefinitionError::new(format!(
                            "第 {} 行：字段 `{}` 重复",
                            field.line, field.name
                        )));
                    }
                    match field.kind {
                        FieldKind::Value => {
                            if !is_integer_type(&field.ty) && !known.contains_key(&field.ty) {
                                return Err(ProtocolDefinitionError::new(format!(
                                    "第 {} 行：未知或前向引用的类型 `{}`",
                                    field.line, field.ty
                                )));
                            }
                        }
                        FieldKind::Bytes => match field.length.as_ref() {
                            Some(Length::Fixed(value)) => {
                                if *value == 0 {
                                    return Err(ProtocolDefinitionError::new(format!(
                                        "第 {} 行：字节数组长度必须大于 0",
                                        field.line
                                    )));
                                }
                            }
                            Some(Length::FieldRef(reference)) => match field_names.get(reference) {
                                None => {
                                    return Err(ProtocolDefinitionError::new(format!(
                                        "第 {} 行：长度字段 `{}` 必须在字节数组之前声明",
                                        field.line, reference
                                    )))
                                }
                                Some(previous) => {
                                    if !is_unsigned_type(&previous.ty) {
                                        return Err(ProtocolDefinitionError::new(format!(
                                            "第 {} 行：长度字段 `{}` 必须是无符号整数",
                                            field.line, reference
                                        )));
                                    }
                                }
                            },
                            None => {
                                return Err(ProtocolDefinitionError::new(format!(
                                    "第 {} 行：字节数组缺少长度定义",
                                    field.line
                                )))
                            }
                        },
                    }
                    field_names.insert(field.name.clone(), field);
                }
                decl.borrowed = decl.fields.iter().any(|field| match field.kind {
                    FieldKind::Bytes => true,
                    FieldKind::Value => known
                        .get(&field.ty)
                        .map(|nested| nested.borrowed)
                        .unwrap_or(false),
                });
            }
        }
        known.insert(decl.name.clone(), decl.clone());
    }
    schema.types = known;
    schema.module = snake(&schema.name);
    Ok(())
}

/// 把布尔值格式化为 Python 字面量。
fn py_bool(value: bool) -> &'static str {
    if value {
        "True"
    } else {
        "False"
    }
}

/// 把布尔值格式化为 C / C++ / Rust 字面量。
fn c_bool(value: bool) -> &'static str {
    if value {
        "true"
    } else {
        "false"
    }
}

/// 生成 Python 字符串字面量表示。
fn py_repr(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 2);
    out.push('\'');
    for ch in name.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out.push('\'');
    out
}

/// 返回字段的 Python 注解类型名。
fn python_type(field: &Field) -> &str {
    match field.kind {
        FieldKind::Bytes => "bytes",
        FieldKind::Value => {
            if is_integer_type(&field.ty) {
                "int"
            } else {
                &field.ty
            }
        }
    }
}

/// 生成 Python 数据类与编解码方法定义。
fn python_declarations(schema: &Schema) -> String {
    let mut blocks: Vec<String> = Vec::new();
    let known = &schema.types;
    let little = schema.endian == "little";
    for decl in &schema.declarations {
        if decl.kind == DeclKind::Enum {
            let mut lines = vec![format!("class {}(IntEnum):", decl.name)];
            for item in &decl.items {
                lines.push(format!("    {} = {}", item.name, item.value));
            }
            blocks.push(lines.join("\n"));
            continue;
        }
        let mut lines = vec!["@dataclass".to_string(), format!("class {}:", decl.name)];
        for field in &decl.fields {
            lines.push(format!("    {}: {}", field.name, python_type(field)));
        }
        lines.extend([
            String::new(),
            "    @classmethod".to_string(),
            "    def decode_from(cls, data, offset=0):".to_string(),
        ]);
        let mut decode: Vec<String> = Vec::new();
        let mut ctor: Vec<String> = Vec::new();
        for field in &decl.fields {
            let name = &field.name;
            ctor.push(format!("{}={}", name, name));
            match field.kind {
                FieldKind::Bytes => {
                    let length = length_literal(field.length.as_ref());
                    decode.push(format!(
                        "{}, offset = _read_bytes(data, offset, int({}))",
                        name, length
                    ));
                }
                FieldKind::Value => {
                    if let (Some(size), Some(signed)) =
                        (integer_width(&field.ty), integer_signed(&field.ty))
                    {
                        decode.push(format!(
                            "{}, offset = _read_integer(data, offset, {}, {}, {})",
                            name,
                            size,
                            py_bool(signed),
                            py_bool(little)
                        ));
                    } else if known.get(&field.ty).map(|item| item.kind) == Some(DeclKind::Enum) {
                        let base = known
                            .get(&field.ty)
                            .map(|item| item.base.as_str())
                            .unwrap_or("u8");
                        let size = integer_width(base).unwrap_or(1);
                        let signed = integer_signed(base).unwrap_or(false);
                        decode.push(format!(
                            "_{}, offset = _read_integer(data, offset, {}, {}, {})",
                            name,
                            size,
                            py_bool(signed),
                            py_bool(little)
                        ));
                        decode.push(format!("{} = _as_enum({}, _{})", name, field.ty, name));
                    } else {
                        decode.push(format!(
                            "{}, offset = {}.decode_from(data, offset)",
                            name, field.ty
                        ));
                    }
                }
            }
        }
        decode.push(format!("return cls({}), offset", ctor.join(", ")));
        for line in decode {
            lines.push(format!("        {}", line));
        }
        lines.extend([
            String::new(),
            "    @classmethod".to_string(),
            "    def decode(cls, data):".to_string(),
            "        value, offset = cls.decode_from(data, 0)".to_string(),
            "        if offset != len(data):".to_string(),
            "            raise ProtocolDecodeError(\"trailing bytes: %d\" % (len(data) - offset))"
                .to_string(),
            "        return value".to_string(),
            String::new(),
            "    def encode(self):".to_string(),
            "        out = bytearray()".to_string(),
        ]);
        let mut encode: Vec<String> = Vec::new();
        for field in &decl.fields {
            let name = &field.name;
            let expr = format!("self.{}", name);
            match field.kind {
                FieldKind::Bytes => {
                    let expected = match field.length.as_ref() {
                        Some(Length::Fixed(value)) => value.to_string(),
                        Some(Length::FieldRef(reference)) => format!("int(self.{})", reference),
                        None => "0".to_string(),
                    };
                    encode.push(format!("_{} = bytes({})", name, expr));
                    encode.push(format!("if len(_{}) != {}:", name, expected));
                    encode.push(format!(
                        "    raise ProtocolEncodeError(\"{} must contain %d bytes\" % {})",
                        name, expected
                    ));
                    encode.push(format!("out += _{}", name));
                }
                FieldKind::Value => {
                    if let (Some(size), Some(signed)) =
                        (integer_width(&field.ty), integer_signed(&field.ty))
                    {
                        encode.push(format!(
                            "out += _write_integer({}, {}, {}, {}, {})",
                            expr,
                            size,
                            py_bool(signed),
                            py_bool(little),
                            py_repr(name)
                        ));
                    } else if known.get(&field.ty).map(|item| item.kind) == Some(DeclKind::Enum) {
                        let base = known
                            .get(&field.ty)
                            .map(|item| item.base.as_str())
                            .unwrap_or("u8");
                        let size = integer_width(base).unwrap_or(1);
                        let signed = integer_signed(base).unwrap_or(false);
                        encode.push(format!(
                            "out += _write_integer(_enum_value({}, {}, {}), {}, {}, {}, {})",
                            field.ty,
                            expr,
                            py_repr(name),
                            size,
                            py_bool(signed),
                            py_bool(little),
                            py_repr(name)
                        ));
                    } else {
                        encode.push(format!("out += {}.encode()", expr));
                    }
                }
            }
        }
        encode.push("return bytes(out)".to_string());
        for line in encode {
            lines.push(format!("        {}", line));
        }
        blocks.push(lines.join("\n"));
    }
    blocks.join("\n\n\n")
}

/// 返回字节串长度在生成代码里的字面形式（定长数值或长度字段名）。
fn length_literal(length: Option<&Length>) -> String {
    match length {
        Some(Length::Fixed(value)) => value.to_string(),
        Some(Length::FieldRef(name)) => name.clone(),
        None => "0".to_string(),
    }
}

/// 返回整数类型名对应的 C++17 类型名。
fn cpp_base_type(name: &str) -> &str {
    match name {
        "u8" => "std::uint8_t",
        "u16" => "std::uint16_t",
        "u32" => "std::uint32_t",
        "u64" => "std::uint64_t",
        "i8" => "std::int8_t",
        "i16" => "std::int16_t",
        "i32" => "std::int32_t",
        "i64" => "std::int64_t",
        other => other,
    }
}

/// 返回字段对应的 C++17 类型名。
fn cpp_type(field: &Field) -> &str {
    match field.kind {
        FieldKind::Bytes => "std::vector<std::uint8_t>",
        FieldKind::Value => cpp_base_type(&field.ty),
    }
}

/// 返回字段对应的 C99 类型名。
fn c_type(schema: &Schema, field: &Field) -> String {
    match field.kind {
        FieldKind::Bytes => format!("{}_bytes", schema.module),
        FieldKind::Value => match field.ty.as_str() {
            "u8" => "uint8_t".to_string(),
            "u16" => "uint16_t".to_string(),
            "u32" => "uint32_t".to_string(),
            "u64" => "uint64_t".to_string(),
            "i8" => "int8_t".to_string(),
            "i16" => "int16_t".to_string(),
            "i32" => "int32_t".to_string(),
            "i64" => "int64_t".to_string(),
            other => format!("{}_{}", schema.module, other),
        },
    }
}

/// 生成 C++17 枚举校验函数和数据包编解码定义。
fn cpp_declarations(schema: &Schema) -> String {
    let mut blocks: Vec<String> = Vec::new();
    let known = &schema.types;
    let little = c_bool(schema.endian == "little");
    for decl in &schema.declarations {
        if decl.kind == DeclKind::Enum {
            let items = decl
                .items
                .iter()
                .map(|item| format!("    {} = {}", item.name, item.value))
                .collect::<Vec<_>>()
                .join(",\n");
            let valid = decl
                .items
                .iter()
                .map(|item| format!("    case {}: return true;", item.value))
                .collect::<Vec<_>>()
                .join("\n");
            blocks.push(format!(
                "enum class {} : {} {{\n{}\n}};\n\ninline bool is_valid_{}({} value)\n{{\n    switch (static_cast<std::uint64_t>(value)) {{\n{}\n    default: return false;\n    }}\n}}",
                decl.name,
                cpp_base_type(&decl.base),
                items,
                decl.name,
                decl.name,
                valid
            ));
            continue;
        }
        let name = &decl.name;
        let mut lines = vec![format!("struct {}", name), "{".to_string()];
        for field in &decl.fields {
            lines.push(format!("    {} {}{{}};", cpp_type(field), field.name));
        }
        lines.extend([
            String::new(),
            format!(
                "    static {} decode_from(const std::vector<std::uint8_t>& data, std::size_t& offset)",
                name
            ),
            "    {".to_string(),
            format!("        {} value;", name),
        ]);
        let mut decode: Vec<String> = Vec::new();
        for field in &decl.fields {
            let fname = &field.name;
            match field.kind {
                FieldKind::Bytes => {
                    let length = match field.length.as_ref() {
                        Some(Length::Fixed(value)) => value.to_string(),
                        Some(Length::FieldRef(reference)) => {
                            format!("static_cast<std::size_t>(value.{})", reference)
                        }
                        None => "0".to_string(),
                    };
                    decode.push(format!(
                        "value.{} = detail::read_bytes(data, offset, {});",
                        fname, length
                    ));
                }
                FieldKind::Value => {
                    if is_integer_type(&field.ty) {
                        decode.push(format!(
                            "value.{} = detail::read_integer<{}>(data, offset, {});",
                            fname,
                            cpp_type(field),
                            little
                        ));
                    } else if known.get(&field.ty).map(|item| item.kind) == Some(DeclKind::Enum) {
                        let base = known
                            .get(&field.ty)
                            .map(|item| item.base.as_str())
                            .unwrap_or("u8");
                        let base_cpp = cpp_base_type(base);
                        decode.push(format!(
                            "const auto raw_{} = detail::read_integer<{}>(data, offset, {});",
                            fname, base_cpp, little
                        ));
                        decode.push(format!(
                            "value.{} = static_cast<{}>(raw_{});",
                            fname, field.ty, fname
                        ));
                        decode.push(format!(
                            "if (!is_valid_{}(value.{}))",
                            field.ty, fname
                        ));
                        decode.push(format!(
                            "    throw DecodeError(\"invalid {} value\");",
                            field.ty
                        ));
                    } else {
                        decode.push(format!(
                            "value.{} = {}::decode_from(data, offset);",
                            fname, field.ty
                        ));
                    }
                }
            }
        }
        for line in decode {
            lines.push(format!("        {}", line));
        }
        lines.extend([
            "        return value;".to_string(),
            "    }".to_string(),
            String::new(),
            format!(
                "    static {} decode(const std::vector<std::uint8_t>& data)",
                name
            ),
            "    {".to_string(),
            "        std::size_t offset = 0;".to_string(),
            "        auto value = decode_from(data, offset);".to_string(),
            "        if (offset != data.size()) throw DecodeError(\"trailing bytes\");".to_string(),
            "        return value;".to_string(),
            "    }".to_string(),
            String::new(),
            "    void encode_to(std::vector<std::uint8_t>& out) const".to_string(),
            "    {".to_string(),
        ]);
        let mut encode: Vec<String> = Vec::new();
        for field in &decl.fields {
            let fname = &field.name;
            match field.kind {
                FieldKind::Bytes => {
                    let expected = match field.length.as_ref() {
                        Some(Length::Fixed(value)) => value.to_string(),
                        Some(Length::FieldRef(reference)) => {
                            format!("static_cast<std::size_t>({})", reference)
                        }
                        None => "0".to_string(),
                    };
                    encode.push(format!("if ({}.size() != {})", fname, expected));
                    encode.push(format!(
                        "    throw EncodeError(\"{} has an invalid length\");",
                        fname
                    ));
                    encode.push(format!(
                        "out.insert(out.end(), {}.begin(), {}.end());",
                        fname, fname
                    ));
                }
                FieldKind::Value => {
                    if is_integer_type(&field.ty) {
                        encode.push(format!(
                            "detail::write_integer<{}>(out, {}, {});",
                            cpp_type(field),
                            fname,
                            little
                        ));
                    } else if known.get(&field.ty).map(|item| item.kind) == Some(DeclKind::Enum) {
                        let base = known
                            .get(&field.ty)
                            .map(|item| item.base.as_str())
                            .unwrap_or("u8");
                        let base_cpp = cpp_base_type(base);
                        encode.push(format!("if (!is_valid_{}({}))", field.ty, fname));
                        encode.push(format!(
                            "    throw EncodeError(\"invalid {} value\");",
                            field.ty
                        ));
                        encode.push(format!(
                            "detail::write_integer<{}>(out, static_cast<{}>({}), {});",
                            base_cpp, base_cpp, fname, little
                        ));
                    } else {
                        encode.push(format!("{}.encode_to(out);", fname));
                    }
                }
            }
        }
        for line in encode {
            lines.push(format!("        {}", line));
        }
        lines.extend([
            "    }".to_string(),
            String::new(),
            "    std::vector<std::uint8_t> encode() const".to_string(),
            "    {".to_string(),
            "        std::vector<std::uint8_t> out;".to_string(),
            "        encode_to(out);".to_string(),
            "        return out;".to_string(),
            "    }".to_string(),
            "};".to_string(),
        ]);
        blocks.push(lines.join("\n"));
    }
    blocks.join("\n\n")
}

/// 生成 C99 零堆分配编解码定义。
fn c_declarations(schema: &Schema) -> String {
    let prefix = &schema.module;
    let macro_prefix = upper(&schema.name);
    let little = c_bool(schema.endian == "little");
    let known = &schema.types;
    let mut blocks: Vec<String> = Vec::new();
    for decl in &schema.declarations {
        let cname = format!("{}_{}", prefix, decl.name);
        if decl.kind == DeclKind::Enum {
            let constants = decl
                .items
                .iter()
                .map(|item| {
                    format!(
                        "#define {}_{}_{} (({}){})",
                        macro_prefix,
                        upper(&decl.name),
                        upper(&item.name),
                        cname,
                        item.value
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            let valid = decl
                .items
                .iter()
                .map(|item| {
                    format!(
                        "    case {}_{}_{}: return true;",
                        macro_prefix,
                        upper(&decl.name),
                        upper(&item.name)
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            let base_c = c_type(
                schema,
                &Field {
                    kind: FieldKind::Value,
                    name: String::new(),
                    ty: decl.base.clone(),
                    length: None,
                    line: 0,
                },
            );
            blocks.push(format!(
                "typedef {} {};\n{}\n\nstatic inline bool {}_is_valid({} value)\n{{\n    switch (value) {{\n{}\n    default: return false;\n    }}\n}}",
                base_c, cname, constants, cname, cname, valid
            ));
            continue;
        }
        let mut lines = vec![format!("typedef struct {}", cname), "{".to_string()];
        for field in &decl.fields {
            lines.push(format!("    {} {};", c_type(schema, field), field.name));
        }
        lines.extend([
            format!("}} {};", cname),
            String::new(),
            format!(
                "static inline bool {}_decode_from(const uint8_t *data, size_t size, size_t *offset,",
                cname
            ),
            format!(
                "                                      {} *out, {}_error *error)",
                cname, prefix
            ),
            "{".to_string(),
        ]);
        let mut decode: Vec<String> = Vec::new();
        for field in &decl.fields {
            let fname = &field.name;
            match field.kind {
                FieldKind::Bytes => {
                    let length = match field.length.as_ref() {
                        Some(Length::Fixed(value)) => value.to_string(),
                        Some(Length::FieldRef(reference)) => {
                            format!("(size_t)out->{}", reference)
                        }
                        None => "0".to_string(),
                    };
                    decode.push(format!(
                        "if (!{}_read_bytes(data, size, offset, {}, &out->{}, error)) return false;",
                        prefix, length, fname
                    ));
                }
                FieldKind::Value => {
                    if let Some(width) = integer_width(&field.ty) {
                        let signed = integer_signed(&field.ty).unwrap_or(false);
                        let expression = if signed {
                            format!("{}_sign_extend(raw_{}, {})", prefix, fname, width)
                        } else {
                            format!("raw_{}", fname)
                        };
                        decode.push(format!("uint64_t raw_{};", fname));
                        decode.push(format!(
                            "if (!{}_read_u(data, size, offset, {}, {}, &raw_{}, error)) return false;",
                            prefix, width, little, fname
                        ));
                        decode.push(format!(
                            "out->{} = ({}){};",
                            fname,
                            c_type(schema, field),
                            expression
                        ));
                    } else if known.get(&field.ty).map(|item| item.kind) == Some(DeclKind::Enum) {
                        let enum_decl = known.get(&field.ty);
                        let width = enum_decl
                            .and_then(|item| integer_width(&item.base))
                            .unwrap_or(1);
                        let etype = format!("{}_{}", prefix, field.ty);
                        decode.push(format!("uint64_t raw_{};", fname));
                        decode.push(format!(
                            "if (!{}_read_u(data, size, offset, {}, {}, &raw_{}, error)) return false;",
                            prefix, width, little, fname
                        ));
                        decode.push(format!("out->{} = ({})raw_{};", fname, etype, fname));
                        decode.push(format!(
                            "if (!{}_is_valid(out->{})) {{ *error = {}_ERROR_ENUM; return false; }}",
                            etype, fname, macro_prefix
                        ));
                    } else {
                        let nested = format!("{}_{}", prefix, field.ty);
                        decode.push(format!(
                            "if (!{}_decode_from(data, size, offset, &out->{}, error)) return false;",
                            nested, fname
                        ));
                    }
                }
            }
        }
        for line in decode {
            lines.push(format!("    {}", line));
        }
        lines.extend([
            "    return true;".to_string(),
            "}".to_string(),
            String::new(),
            format!(
                "static inline bool {}_decode(const uint8_t *data, size_t size, {} *out, {}_error *error)",
                cname, cname, prefix
            ),
            "{".to_string(),
            "    size_t offset = 0;".to_string(),
            format!(
                "    if (!{}_decode_from(data, size, &offset, out, error)) return false;",
                cname
            ),
            format!(
                "    if (offset != size) {{ *error = {}_ERROR_TRAILING; return false; }}",
                macro_prefix
            ),
            "    return true;".to_string(),
            "}".to_string(),
            String::new(),
            format!(
                "static inline bool {}_encode_to(const {} *value, uint8_t *out, size_t capacity,",
                cname, cname
            ),
            format!(
                "                                    size_t *offset, {}_error *error)",
                prefix
            ),
            "{".to_string(),
        ]);
        let mut encode: Vec<String> = Vec::new();
        for field in &decl.fields {
            let fname = &field.name;
            match field.kind {
                FieldKind::Bytes => {
                    let expected = match field.length.as_ref() {
                        Some(Length::Fixed(value)) => value.to_string(),
                        Some(Length::FieldRef(reference)) => {
                            format!("(size_t)value->{}", reference)
                        }
                        None => "0".to_string(),
                    };
                    encode.push(format!(
                        "if (value->{}.size != {}) {{ *error = {}_ERROR_LENGTH; return false; }}",
                        fname, expected, macro_prefix
                    ));
                    encode.push(format!(
                        "if (!{}_write_bytes(out, capacity, offset, value->{}.data, value->{}.size, error)) return false;",
                        prefix, fname, fname
                    ));
                }
                FieldKind::Value => {
                    if let Some(width) = integer_width(&field.ty) {
                        encode.push(format!(
                            "if (!{}_write_u(out, capacity, offset, (uint64_t)value->{}, {}, {}, error)) return false;",
                            prefix, fname, width, little
                        ));
                    } else if known.get(&field.ty).map(|item| item.kind) == Some(DeclKind::Enum) {
                        let width = known
                            .get(&field.ty)
                            .and_then(|item| integer_width(&item.base))
                            .unwrap_or(1);
                        let etype = format!("{}_{}", prefix, field.ty);
                        encode.push(format!(
                            "if (!{}_is_valid(value->{})) {{ *error = {}_ERROR_ENUM; return false; }}",
                            etype, fname, macro_prefix
                        ));
                        encode.push(format!(
                            "if (!{}_write_u(out, capacity, offset, (uint64_t)value->{}, {}, {}, error)) return false;",
                            prefix, fname, width, little
                        ));
                    } else {
                        let nested = format!("{}_{}", prefix, field.ty);
                        encode.push(format!(
                            "if (!{}_encode_to(&value->{}, out, capacity, offset, error)) return false;",
                            nested, fname
                        ));
                    }
                }
            }
        }
        for line in encode {
            lines.push(format!("    {}", line));
        }
        lines.extend([
            "    return true;".to_string(),
            "}".to_string(),
            String::new(),
            format!(
                "static inline bool {}_encode(const {} *value, uint8_t *out, size_t capacity,",
                cname, cname
            ),
            format!(
                "                               size_t *written, {}_error *error)",
                prefix
            ),
            "{".to_string(),
            "    *written = 0;".to_string(),
            format!(
                "    return {}_encode_to(value, out, capacity, written, error);",
                cname
            ),
            "}".to_string(),
        ]);
        blocks.push(lines.join("\n"));
    }
    blocks.join("\n\n")
}

/// 返回字段对应的 Rust 类型名。
fn rust_type(schema: &Schema, field: &Field) -> String {
    match field.kind {
        FieldKind::Bytes => "&'a [u8]".to_string(),
        FieldKind::Value => {
            if is_integer_type(&field.ty) {
                field.ty.clone()
            } else {
                let lifetime = if schema
                    .types
                    .get(&field.ty)
                    .map(|decl| decl.borrowed)
                    .unwrap_or(false)
                {
                    "<'a>"
                } else {
                    ""
                };
                format!("{}{}", field.ty, lifetime)
            }
        }
    }
}

/// 生成 `no_std` Rust 枚举与数据包编解码定义。
fn rust_declarations(schema: &Schema) -> String {
    let little = c_bool(schema.endian == "little");
    let known = &schema.types;
    let mut blocks: Vec<String> = Vec::new();
    for decl in &schema.declarations {
        if decl.kind == DeclKind::Enum {
            let variants = decl
                .items
                .iter()
                .map(|item| format!("    {} = {},", item.name, item.value))
                .collect::<Vec<_>>()
                .join("\n");
            let matches = decl
                .items
                .iter()
                .map(|item| format!("            {} => Ok(Self::{}),", item.value, item.name))
                .collect::<Vec<_>>()
                .join("\n");
            blocks.push(format!(
                "#[repr({})]\n#[allow(non_camel_case_types)]\n#[derive(Debug, Clone, Copy, PartialEq, Eq)]\npub enum {} {{\n{}\n}}\n\nimpl core::convert::TryFrom<{}> for {} {{\n    type Error = DecodeError;\n    fn try_from(value: {}) -> Result<Self, Self::Error> {{\n        match value {{\n{}\n            _ => Err(DecodeError::InvalidEnum),\n        }}\n    }}\n}}",
                decl.base, decl.name, variants, decl.base, decl.name, decl.base, matches
            ));
            continue;
        }
        let name = &decl.name;
        let lifetime = if decl.borrowed { "<'a>" } else { "" };
        let data_ref = if decl.borrowed { "&'a " } else { "&" };
        let mut lines = vec![
            "#[derive(Debug, Clone, PartialEq, Eq)]".to_string(),
            format!("pub struct {}{} {{", name, lifetime),
        ];
        for field in &decl.fields {
            lines.push(format!("    pub {}: {},", field.name, rust_type(schema, field)));
        }
        lines.extend([
            "}".to_string(),
            String::new(),
            format!("impl{} {}{} {{", lifetime, name, lifetime),
            format!(
                "    pub fn decode_from(data: {}[u8], offset: &mut usize) -> Result<Self, DecodeError> {{",
                data_ref
            ),
        ]);
        let mut decode: Vec<String> = Vec::new();
        let mut fields: Vec<&str> = Vec::new();
        for field in &decl.fields {
            let fname = &field.name;
            fields.push(fname.as_str());
            match field.kind {
                FieldKind::Bytes => {
                    let length = match field.length.as_ref() {
                        Some(Length::Fixed(value)) => value.to_string(),
                        Some(Length::FieldRef(reference)) => format!("{} as usize", reference),
                        None => "0".to_string(),
                    };
                    decode.push(format!("let {} = read_bytes(data, offset, {})?;", fname, length));
                }
                FieldKind::Value => {
                    if let Some(width) = integer_width(&field.ty) {
                        decode.push(format!(
                            "let {} = read_u(data, offset, {}, {})? as {};",
                            fname, width, little, field.ty
                        ));
                    } else if known.get(&field.ty).map(|item| item.kind) == Some(DeclKind::Enum) {
                        let base = known
                            .get(&field.ty)
                            .map(|item| item.base.as_str())
                            .unwrap_or("u8");
                        let width = integer_width(base).unwrap_or(1);
                        decode.push(format!(
                            "let {} = {}::try_from(read_u(data, offset, {}, {})? as {})?;",
                            fname, field.ty, width, little, base
                        ));
                    } else {
                        decode.push(format!(
                            "let {} = {}::decode_from(data, offset)?;",
                            fname, field.ty
                        ));
                    }
                }
            }
        }
        for line in decode {
            lines.push(format!("        {}", line));
        }
        lines.extend([
            format!("        Ok(Self {{ {} }})", fields.join(", ")),
            "    }".to_string(),
            String::new(),
            format!(
                "    pub fn decode(data: {}[u8]) -> Result<Self, DecodeError> {{",
                data_ref
            ),
            "        let mut offset = 0;".to_string(),
            "        let value = Self::decode_from(data, &mut offset)?;".to_string(),
            "        if offset != data.len() { return Err(DecodeError::TrailingBytes); }".to_string(),
            "        Ok(value)".to_string(),
            "    }".to_string(),
            String::new(),
            "    pub fn encode_into(&self, out: &mut [u8], offset: &mut usize) -> Result<(), EncodeError> {"
                .to_string(),
        ]);
        let mut encode: Vec<String> = Vec::new();
        for field in &decl.fields {
            let fname = &field.name;
            match field.kind {
                FieldKind::Bytes => {
                    let expected = match field.length.as_ref() {
                        Some(Length::Fixed(value)) => value.to_string(),
                        Some(Length::FieldRef(reference)) => format!("self.{} as usize", reference),
                        None => "0".to_string(),
                    };
                    encode.push(format!(
                        "if self.{}.len() != {} {{ return Err(EncodeError::LengthMismatch); }}",
                        fname, expected
                    ));
                    encode.push(format!("write_bytes(out, offset, self.{})?;", fname));
                }
                FieldKind::Value => {
                    if let Some(width) = integer_width(&field.ty) {
                        encode.push(format!(
                            "write_u(out, offset, self.{} as u64, {}, {})?;",
                            fname, width, little
                        ));
                    } else if known.get(&field.ty).map(|item| item.kind) == Some(DeclKind::Enum) {
                        let base = known
                            .get(&field.ty)
                            .map(|item| item.base.as_str())
                            .unwrap_or("u8");
                        let width = integer_width(base).unwrap_or(1);
                        encode.push(format!(
                            "write_u(out, offset, self.{} as {} as u64, {}, {})?;",
                            fname, base, width, little
                        ));
                    } else {
                        encode.push(format!("self.{}.encode_into(out, offset)?;", fname));
                    }
                }
            }
        }
        for line in encode {
            lines.push(format!("        {}", line));
        }
        lines.extend([
            "        Ok(())".to_string(),
            "    }".to_string(),
            String::new(),
            "    pub fn encode(&self, out: &mut [u8]) -> Result<usize, EncodeError> {".to_string(),
            "        let mut offset = 0;".to_string(),
            "        self.encode_into(out, &mut offset)?;".to_string(),
            "        Ok(offset)".to_string(),
            "    }".to_string(),
            "}".to_string(),
        ]);
        blocks.push(lines.join("\n"));
    }
    blocks.join("\n\n")
}

/// 生成协议字段表的 Markdown 内容。
fn doc_tables(schema: &Schema) -> String {
    let mut sections: Vec<String> = Vec::new();
    for decl in &schema.declarations {
        if decl.kind == DeclKind::Enum {
            let mut rows = vec![
                "| 名称 | 值 |".to_string(),
                "| --- | ---: |".to_string(),
            ];
            for item in &decl.items {
                rows.push(format!("| `{}` | `{}` |", item.name, item.value));
            }
            sections.push(format!(
                "## enum `{} : {}`\n\n{}",
                decl.name,
                decl.base,
                rows.join("\n")
            ));
        } else {
            let mut rows = vec![
                "| 顺序 | 字段 | 类型 | 长度 |".to_string(),
                "| ---: | --- | --- | --- |".to_string(),
            ];
            for (index, field) in decl.fields.iter().enumerate() {
                let (type_name, size) = match field.kind {
                    FieldKind::Bytes => (
                        "bytes".to_string(),
                        match field.length.as_ref() {
                            Some(Length::Fixed(value)) => value.to_string(),
                            Some(Length::FieldRef(reference)) => format!("字段 `{}`", reference),
                            None => String::new(),
                        },
                    ),
                    FieldKind::Value => {
                        if let Some(width) = integer_width(&field.ty) {
                            (field.ty.clone(), format!("{} 字节", width))
                        } else {
                            (field.ty.clone(), "嵌套".to_string())
                        }
                    }
                };
                rows.push(format!(
                    "| {} | `{}` | `{}` | {} |",
                    index.saturating_add(1),
                    field.name,
                    type_name,
                    size
                ));
            }
            sections.push(format!("## packet `{}`\n\n{}", decl.name, rows.join("\n")));
        }
    }
    sections.join("\n\n")
}

/// 生成 Mermaid 类图内容。
fn mermaid(schema: &Schema) -> String {
    let mut lines = vec!["classDiagram".to_string()];
    for decl in &schema.declarations {
        lines.push(format!("    class {} {{", decl.name));
        if decl.kind == DeclKind::Enum {
            lines.push("        <<enumeration>>".to_string());
            for item in &decl.items {
                lines.push(format!("        {} = {}", item.name, item.value));
            }
        } else {
            for field in &decl.fields {
                let type_name = match field.kind {
                    FieldKind::Bytes => "bytes",
                    FieldKind::Value => &field.ty,
                };
                lines.push(format!("        {} {}", type_name, field.name));
            }
        }
        lines.push("    }".to_string());
    }
    for decl in &schema.declarations {
        if decl.kind != DeclKind::Packet {
            continue;
        }
        for field in &decl.fields {
            if field.kind == FieldKind::Value && schema.types.contains_key(&field.ty) {
                lines.push(format!(
                    "    {} --> {} : {}",
                    decl.name, field.ty, field.name
                ));
            }
        }
    }
    lines.join("\n")
}

/// 渲染简化版 `string.Template` 模板，支持 `$name` 与 `${name}` 形式。
///
/// # Errors
///
/// 模板引用未提供的变量名或出现非法 `$` 转义时返回错误描述。
fn render_template(template: &str, values: &BTreeMap<&str, &str>) -> Result<String, String> {
    let chars: Vec<char> = template.chars().collect();
    let mut out = String::with_capacity(template.len());
    let mut index = 0usize;
    while let Some(current) = chars.get(index) {
        if *current != '$' {
            out.push(*current);
            index = index.saturating_add(1);
            continue;
        }
        let next = index.saturating_add(1);
        if chars.get(next) == Some(&'$') {
            out.push('$');
            index = next.saturating_add(1);
            continue;
        }
        let (name, end) = if chars.get(next) == Some(&'{') {
            let mut cursor = next.saturating_add(1);
            let mut name = String::new();
            while let Some(ch) = chars.get(cursor) {
                if *ch == '}' {
                    break;
                }
                name.push(*ch);
                cursor = cursor.saturating_add(1);
            }
            if chars.get(cursor) != Some(&'}') {
                return Err("模板变量缺少右花括号".to_string());
            }
            (name, cursor.saturating_add(1))
        } else {
            let mut cursor = next;
            let mut name = String::new();
            if let Some(first) = chars.get(cursor) {
                if first.is_ascii_alphabetic() || *first == '_' {
                    name.push(*first);
                    cursor = cursor.saturating_add(1);
                    while let Some(ch) = chars.get(cursor) {
                        if ch.is_ascii_alphanumeric() || *ch == '_' {
                            name.push(*ch);
                            cursor = cursor.saturating_add(1);
                        } else {
                            break;
                        }
                    }
                }
            }
            (name, cursor)
        };
        if name.is_empty() {
            return Err("模板中出现孤立的 `$`".to_string());
        }
        match values.get(name.as_str()) {
            Some(value) => out.push_str(value),
            None => return Err(format!("模板变量 `{}` 未提供", name)),
        }
        index = end;
    }
    Ok(out)
}

/// 按目标生成所有产物并返回写入的文件路径列表。
///
/// # Errors
///
/// 读取模板、渲染变量或写入输出文件失败时返回错误描述。
pub fn generate(
    schema: &Schema,
    output_dir: &Path,
    target: &str,
    template_dir: &Path,
) -> Result<Vec<PathBuf>, String> {
    let mut values: BTreeMap<&str, &str> = BTreeMap::new();
    let macro_prefix = upper(&schema.name);
    let python_declarations = python_declarations(schema);
    let cpp_declarations = cpp_declarations(schema);
    let c_declarations = c_declarations(schema);
    let rust_declarations = rust_declarations(schema);
    let doc_tables = doc_tables(schema);
    let mermaid = mermaid(schema);
    values.insert("protocol_name", &schema.name);
    values.insert("module_name", &schema.module);
    values.insert("namespace", &schema.module);
    values.insert("macro_prefix", &macro_prefix);
    values.insert("endian", &schema.endian);
    values.insert("python_declarations", &python_declarations);
    values.insert("cpp_declarations", &cpp_declarations);
    values.insert("c_declarations", &c_declarations);
    values.insert("rust_declarations", &rust_declarations);
    values.insert("doc_tables", &doc_tables);
    values.insert("mermaid", &mermaid);

    let mut specs: Vec<(String, &'static str)> = Vec::new();
    if target == "all" || target == "python" {
        specs.push((
            format!("{}_protocol.py", schema.module),
            "python_module.py.tmpl",
        ));
    }
    if target == "all" || target == "cpp17" {
        specs.push((
            format!("{}_protocol.hpp", schema.module),
            "cpp17_header.hpp.tmpl",
        ));
    }
    if target == "all" || target == "c99" {
        specs.push((format!("{}_protocol.h", schema.module), "c99_header.h.tmpl"));
    }
    if target == "all" || target == "rust" {
        specs.push((
            format!("{}_protocol.rs", schema.module),
            "rust_module.rs.tmpl",
        ));
    }
    if target == "all" || target == "docs" {
        specs.push(("PROTOCOL.md".to_string(), "protocol.md.tmpl"));
        specs.push(("protocol.mmd".to_string(), "protocol.mmd.tmpl"));
    }

    fs::create_dir_all(output_dir)
        .map_err(|error| format!("无法创建输出目录 {}: {}", output_dir.display(), error))?;
    let mut files: Vec<PathBuf> = Vec::new();
    for (output_name, template_name) in specs {
        let template_path = template_dir.join(template_name);
        let raw = fs::read_to_string(&template_path)
            .map_err(|error| format!("无法读取模板 {}: {}", template_path.display(), error))?;
        let rendered = render_template(&raw.replace("\r\n", "\n"), &values)?;
        let path = output_dir.join(output_name);
        fs::write(&path, rendered)
            .map_err(|error| format!("无法写入 {}: {}", path.display(), error))?;
        files.push(path);
    }
    Ok(files)
}

/// 定位随产物一起拷贝的 `templates/` 目录：优先当前目录，再沿可执行文件向上查找。
///
/// # Errors
///
/// 所有候选路径都不存在时返回错误描述。
pub fn find_template_dir(exe_path: Option<&Path>, cwd: Option<&Path>) -> Result<PathBuf, String> {
    if let Some(dir) = cwd {
        let candidate = dir.join("templates");
        if candidate.is_dir() {
            return Ok(candidate);
        }
    }
    if let Some(exe) = exe_path {
        for ancestor in exe.ancestors() {
            let candidate = ancestor.join("templates");
            if candidate.is_dir() {
                return Ok(candidate);
            }
        }
    }
    Err("找不到 templates 模板目录".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 把词素序列包装成带行号的叶节点，便于单元测试。
    fn leaves(words: &[&str]) -> Vec<TokenLeaf> {
        words
            .iter()
            .enumerate()
            .map(|(index, text)| TokenLeaf {
                text: (*text).to_string(),
                line: (index + 1) as i32,
            })
            .collect()
    }

    #[test]
    fn 构建并校验遥测协议() {
        let tokens = leaves(&[
            "protocol", "Telemetry", ";", "endian", "little", ";", "enum", "MessageKind", ":",
            "u8", "{", "heartbeat", "=", "1", ";", "sample", "=", "2", ";", "}", ";", "packet",
            "Header", "{", "u16", "sequence", ";", "MessageKind", "kind", ";", "u8", "flags", ";",
            "}", ";", "packet", "Sample", "{", "Header", "header", ";", "u32", "timestamp", ";",
            "u16", "payload_length", ";", "bytes", "payload", "[", "payload_length", "]", ";",
            "u16", "checksum", ";", "}", ";",
        ]);
        match build_schema(&tokens) {
            Ok(schema) => {
                assert_eq!(schema.name, "Telemetry");
                assert_eq!(schema.module, "telemetry");
                assert_eq!(schema.declarations.len(), 3);
                assert_eq!(
                    schema.types.get("Sample").map(|decl| decl.borrowed),
                    Some(true)
                );
                assert_eq!(
                    schema.types.get("Header").map(|decl| decl.borrowed),
                    Some(false)
                );
            }
            Err(error) => assert!(false, "{}", error),
        }
    }

    #[test]
    fn 拒绝前向长度引用() {
        let tokens = leaves(&[
            "protocol", "InvalidLength", ";", "endian", "big", ";", "packet", "Frame", "{",
            "bytes", "payload", "[", "length", "]", ";", "u16", "length", ";", "}", ";",
        ]);
        match build_schema(&tokens) {
            Ok(_) => assert!(false, "前向长度引用应当被拒绝"),
            Err(error) => assert!(error.message.contains("必须在字节数组之前声明")),
        }
    }

    #[test]
    fn 模板变量替换() {
        let mut values = BTreeMap::new();
        values.insert("name", "Telemetry");
        match render_template("Hello $name, ${name}, $$", &values) {
            Ok(text) => assert_eq!(text, "Hello Telemetry, Telemetry, $"),
            Err(error) => assert!(false, "{}", error),
        }
    }
}

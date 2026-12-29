//! 原生 Rust 协议编译器：遍历 HareParse 生成的具体语法树，生成 `no_std` Rust 编解码器。
//!
//! 本文件在构建时被拷贝进 `build/native-rust-parser/src/main.rs`，作为生成器
//! `protocol_syntax.gram` 的 `%main` 入口；不调用 Python，也不依赖外部 crate。

mod parser;
mod token;

use parser::{Parser, Tree};
use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

/// 具体语法树叶节点：词素原文与所在行号。
#[derive(Clone)]
struct Tok {
    /// 词素原文。
    text: String,
    /// 所在行号。
    line: i32,
}

/// 枚举项模型。
#[derive(Clone)]
struct EnumItem {
    /// 枚举项名称。
    name: String,
    /// 枚举项数值。
    value: u64,
}

/// 数据包字段模型。
#[derive(Clone)]
struct Field {
    /// 字段名称。
    name: String,
    /// 字段类型名（字节串字段为空串）。
    ty: String,
    /// 字节串长度或长度字段名。
    length: String,
    /// 是否为字节串字段。
    bytes: bool,
    /// 字节串长度是否为定长数值。
    fixed: bool,
}

/// 顶层声明模型。
#[derive(Clone)]
struct Decl {
    /// 声明类别，`enum` 或 `packet`。
    kind: String,
    /// 类型名称。
    name: String,
    /// 枚举底层类型名。
    base: String,
    /// 枚举项列表。
    items: Vec<EnumItem>,
    /// 数据包字段列表。
    fields: Vec<Field>,
    /// 结构体是否需要借用输入缓冲区的生命周期。
    borrowed: bool,
}

/// 协议模型。
struct Schema {
    /// 协议名称。
    name: String,
    /// 字节序，`little` 或 `big`。
    endian: String,
    /// 按声明顺序排列的顶层声明。
    decls: Vec<Decl>,
}

/// 递归收集具体语法树的终结符词素与行号。
fn leaves(node: &Tree, out: &mut Vec<Tok>) {
    if node.children.is_empty() {
        if !node.text.is_empty() {
            out.push(Tok {
                text: node.text.clone(),
                line: node.location().map(|loc| loc.line).unwrap_or(0),
            });
        }
        return;
    }
    for child in &node.children {
        leaves(child, out);
    }
}

/// 按顺序消费叶节点词素的光标。
struct Cursor {
    /// 词素序列。
    tokens: Vec<Tok>,
    /// 当前读位置。
    pos: usize,
}

impl Cursor {
    /// 构造词素光标。
    fn new(tokens: Vec<Tok>) -> Self {
        Self { tokens, pos: 0 }
    }

    /// 是否已经读完所有词素。
    fn done(&self) -> bool {
        self.pos >= self.tokens.len()
    }

    /// 读取下一个词素，结束时返回错误描述。
    fn take(&mut self) -> Result<String, String> {
        match self.tokens.get(self.pos) {
            Some(token) => {
                self.pos = self.pos.saturating_add(1);
                Ok(token.text.clone())
            }
            None => Err("unexpected end of protocol".into()),
        }
    }

    /// 读取并核对一个固定词素。
    fn expect(&mut self, expected: &str) -> Result<(), String> {
        let line = self
            .tokens
            .get(self.pos)
            .map(|token| token.line)
            .unwrap_or(0);
        let actual = self.take()?;
        if actual == expected {
            Ok(())
        } else {
            Err(format!(
                "line {}: expected `{}`, got `{}`",
                line, expected, actual
            ))
        }
    }
}

/// 判断类型名是否为内建整数类型。
fn integer_type(s: &str) -> bool {
    matches!(
        s,
        "u8" | "u16" | "u32" | "u64" | "i8" | "i16" | "i32" | "i64"
    )
}

/// 判断类型名是否为内建无符号整数类型。
fn unsigned_type(s: &str) -> bool {
    matches!(s, "u8" | "u16" | "u32" | "u64")
}

/// 检查标识符是否为 Rust 关键字或生成方法名。
fn check_name(s: &str, what: &str) -> Result<(), String> {
    const RESERVED: &[&str] = &[
        "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum",
        "extern", "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move",
        "mut", "pub", "ref", "return", "self", "Self", "static", "struct", "super", "trait",
        "true", "type", "unsafe", "use", "where", "while", "decode", "decode_from", "encode",
        "encode_into",
    ];
    if s.starts_with('_') || RESERVED.contains(&s) {
        Err(format!("{} `{}` is reserved", what, s))
    } else {
        Ok(())
    }
}

/// 返回整数类型的字节宽度。
fn width(s: &str) -> usize {
    match s {
        "u8" | "i8" => 1,
        "u16" | "i16" => 2,
        "u32" | "i32" => 4,
        _ => 8,
    }
}

/// 把驼峰风格协议名转换为蛇形模块名。
fn snake(s: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = s.chars().collect();
    for (index, ch) in chars.iter().enumerate() {
        if index > 0
            && ch.is_uppercase()
            && chars.get(index.saturating_sub(1)).map(|prev| prev.is_lowercase()) == Some(true)
        {
            out.push('_');
        }
        out.extend(ch.to_lowercase());
    }
    out
}

/// 按产生式消费词素序列，构建协议模型并做语义校验。
fn build_schema(c: &mut Cursor) -> Result<Schema, String> {
    c.expect("protocol")?;
    let name = c.take()?;
    check_name(&name, "protocol name")?;
    c.expect(";")?;
    c.expect("endian")?;
    let endian = c.take()?;
    if endian != "little" && endian != "big" {
        return Err(format!("invalid endian `{}`", endian));
    }
    c.expect(";")?;

    let mut decls = Vec::new();
    let mut known: BTreeMap<String, Decl> = BTreeMap::new();
    while !c.done() {
        let kind = c.take()?;
        let dname = c.take()?;
        check_name(&dname, "type name")?;
        if known.contains_key(&dname) || integer_type(&dname) || dname == "bytes" {
            return Err(format!("duplicate type `{}`", dname));
        }
        let mut d = Decl {
            kind: kind.clone(),
            name: dname.clone(),
            base: String::new(),
            items: Vec::new(),
            fields: Vec::new(),
            borrowed: false,
        };
        if kind == "enum" {
            c.expect(":")?;
            d.base = c.take()?;
            c.expect("{")?;
            let mut names = BTreeSet::new();
            let mut values = BTreeSet::new();
            let limit = if width(&d.base) >= 8 {
                u64::MAX
            } else {
                1u64
                    .checked_shl((width(&d.base).saturating_mul(8)) as u32)
                    .map(|value| value.saturating_sub(1))
                    .unwrap_or(u64::MAX)
            };
            loop {
                let n = c.take()?;
                if n == "}" {
                    break;
                }
                check_name(&n, "enum item")?;
                c.expect("=")?;
                let v = c.take()?.parse::<u64>().map_err(|e| e.to_string())?;
                c.expect(";")?;
                if !names.insert(n.clone()) || !values.insert(v) {
                    return Err("duplicate enum item".into());
                }
                if v > limit {
                    return Err(format!("enum value does not fit {}", d.base));
                }
                d.items.push(EnumItem { name: n, value: v });
            }
            c.expect(";")?;
        } else if kind == "packet" {
            c.expect("{")?;
            let mut fields: BTreeMap<String, String> = BTreeMap::new();
            loop {
                let ty = c.take()?;
                if ty == "}" {
                    break;
                }
                let mut f = Field {
                    name: String::new(),
                    ty: String::new(),
                    length: String::new(),
                    bytes: false,
                    fixed: false,
                };
                if ty == "bytes" {
                    f.bytes = true;
                    f.name = c.take()?;
                    c.expect("[")?;
                    f.length = c.take()?;
                    c.expect("]")?;
                    c.expect(";")?;
                    f.fixed = f.length.chars().all(|x| x.is_ascii_digit());
                    if f.fixed {
                        let parsed = f.length.parse::<u64>().map_err(|e| e.to_string())?;
                        if parsed == 0 {
                            return Err("byte length must be positive".into());
                        }
                    } else if !fields
                        .get(&f.length)
                        .map(|x| unsigned_type(x))
                        .unwrap_or(false)
                    {
                        return Err(format!(
                            "length field `{}` must be an earlier unsigned integer",
                            f.length
                        ));
                    }
                    d.borrowed = true;
                } else {
                    f.ty = ty.clone();
                    f.name = c.take()?;
                    c.expect(";")?;
                    if !integer_type(&ty) && !known.contains_key(&ty) {
                        return Err(format!("unknown or forward type `{}`", ty));
                    }
                    if known.get(&ty).map(|x| x.borrowed).unwrap_or(false) {
                        d.borrowed = true;
                    }
                }
                check_name(&f.name, "field name")?;
                if fields.contains_key(&f.name) {
                    return Err(format!("duplicate field `{}`", f.name));
                }
                fields.insert(f.name.clone(), f.ty.clone());
                d.fields.push(f);
            }
            c.expect(";")?;
        } else {
            return Err("expected enum or packet".into());
        }
        known.insert(dname, d.clone());
        decls.push(d);
    }
    Ok(Schema {
        name,
        endian,
        decls,
    })
}

/// 返回字段在生成 Rust 代码中的类型名。
fn field_type(f: &Field, known: &BTreeMap<String, Decl>) -> String {
    if f.bytes {
        "&'a [u8]".into()
    } else if integer_type(&f.ty) {
        f.ty.clone()
    } else {
        let lifetime = if known.get(&f.ty).map(|x| x.borrowed).unwrap_or(false) {
            "<'a>"
        } else {
            ""
        };
        format!("{}{}", f.ty, lifetime)
    }
}

/// 生成所有 Rust 枚举与数据包的声明和编解码实现。
fn declarations(s: &Schema) -> Result<String, String> {
    let little = if s.endian == "little" {
        "true"
    } else {
        "false"
    };
    let mut known: BTreeMap<String, Decl> = BTreeMap::new();
    let mut o = String::new();
    for d in &s.decls {
        if d.kind == "enum" {
            o += &format!(
                "#[repr({})]\n#[allow(non_camel_case_types)]\n#[derive(Debug, Clone, Copy, PartialEq, Eq)]\npub enum {} {{\n",
                d.base, d.name
            );
            for x in &d.items {
                o += &format!("    {} = {},\n", x.name, x.value);
            }
            o += "}\n\n";
            o += &format!(
                "impl core::convert::TryFrom<{}> for {} {{\n    type Error = DecodeError;\n    fn try_from(value: {}) -> Result<Self, Self::Error> {{\n        match value {{\n",
                d.base, d.name, d.base
            );
            for x in &d.items {
                o += &format!("            {} => Ok(Self::{}),\n", x.value, x.name);
            }
            o += "            _ => Err(DecodeError::InvalidEnum),\n        }\n    }\n}\n\n";
            known.insert(d.name.clone(), d.clone());
            continue;
        }
        let lt = if d.borrowed { "<'a>" } else { "" };
        let data_ref = if d.borrowed { "&'a " } else { "&" };
        o += &format!(
            "#[derive(Debug, Clone, PartialEq, Eq)]\npub struct {}{} {{\n",
            d.name, lt
        );
        for f in &d.fields {
            o += &format!("    pub {}: {},\n", f.name, field_type(f, &known));
        }
        o += "}\n\n";
        o += &format!(
            "impl{} {}{} {{\n    pub fn decode_from(data: {}[u8], offset: &mut usize) -> Result<Self, DecodeError> {{\n",
            lt, d.name, lt, data_ref
        );
        for f in &d.fields {
            if f.bytes {
                let length = if f.fixed {
                    f.length.clone()
                } else {
                    format!("{} as usize", f.length)
                };
                o += &format!(
                    "        let {} = read_bytes(data, offset, {})?;\n",
                    f.name, length
                );
            } else if integer_type(&f.ty) {
                o += &format!(
                    "        let {} = read_u(data, offset, {}, {})? as {};\n",
                    f.name,
                    width(&f.ty),
                    little,
                    f.ty
                );
            } else if known.get(&f.ty).map(|x| x.kind.as_str()) == Some("enum") {
                let base = known
                    .get(&f.ty)
                    .map(|x| x.base.as_str())
                    .ok_or_else(|| format!("missing enum `{}`", f.ty))?;
                o += &format!(
                    "        let {} = {}::try_from(read_u(data, offset, {}, {})? as {})?;\n",
                    f.name,
                    f.ty,
                    width(base),
                    little,
                    base
                );
            } else {
                o += &format!(
                    "        let {} = {}::decode_from(data, offset)?;\n",
                    f.name, f.ty
                );
            }
        }
        o += "        Ok(Self { ";
        for (index, f) in d.fields.iter().enumerate() {
            if index > 0 {
                o += ", ";
            }
            o += &f.name;
        }
        o += " })\n    }\n\n";
        o += &format!(
            "    pub fn decode(data: {}[u8]) -> Result<Self, DecodeError> {{ let mut offset=0; let value=Self::decode_from(data,&mut offset)?; if offset!=data.len() {{return Err(DecodeError::TrailingBytes);}} Ok(value) }}\n\n",
            data_ref
        );
        o += "    pub fn encode_into(&self, out: &mut [u8], offset: &mut usize) -> Result<(), EncodeError> {\n";
        for f in &d.fields {
            if f.bytes {
                let expected = if f.fixed {
                    f.length.clone()
                } else {
                    format!("self.{} as usize", f.length)
                };
                o += &format!(
                    "        if self.{}.len() != {} {{return Err(EncodeError::LengthMismatch);}}\n        write_bytes(out,offset,self.{})?;\n",
                    f.name, expected, f.name
                );
            } else if integer_type(&f.ty) {
                o += &format!(
                    "        write_u(out,offset,self.{} as u64,{}, {})?;\n",
                    f.name,
                    width(&f.ty),
                    little
                );
            } else if known.get(&f.ty).map(|x| x.kind.as_str()) == Some("enum") {
                let base = known
                    .get(&f.ty)
                    .map(|x| x.base.as_str())
                    .ok_or_else(|| format!("missing enum `{}`", f.ty))?;
                o += &format!(
                    "        write_u(out,offset,self.{} as {} as u64,{}, {})?;\n",
                    f.name,
                    base,
                    width(base),
                    little
                );
            } else {
                o += &format!("        self.{}.encode_into(out,offset)?;\n", f.name);
            }
        }
        o += "        Ok(())\n    }\n\n    pub fn encode(&self, out: &mut [u8]) -> Result<usize, EncodeError> { let mut offset=0; self.encode_into(out,&mut offset)?; Ok(offset) }\n}\n\n";
        known.insert(d.name.clone(), d.clone());
    }
    Ok(o)
}

/// 定位 `rust_module.rs.tmpl` 模板：优先当前目录，再沿可执行文件向上查找。
fn find_template(exe: Option<&Path>) -> Result<PathBuf, String> {
    let local = PathBuf::from("templates/rust_module.rs.tmpl");
    if local.is_file() {
        return Ok(local);
    }
    if let Some(exe_path) = exe {
        for ancestor in exe_path.ancestors() {
            let candidate = ancestor.join("templates/rust_module.rs.tmpl");
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    Err("cannot find templates/rust_module.rs.tmpl".into())
}

/// 执行原生编译流程，返回写入的产物路径。
fn run() -> Result<PathBuf, String> {
    let args: Vec<String> = env::args().collect();
    if args.len() != 4 || args.get(2).map(|s| s.as_str()) != Some("--out-dir") {
        return Err("usage: protocol-dsl-rust INPUT --out-dir DIR".into());
    }
    let input = args
        .get(1)
        .ok_or_else(|| "missing input file".to_string())?;
    let out_dir = args
        .get(3)
        .ok_or_else(|| "missing --out-dir argument".to_string())?;
    let text = fs::read_to_string(input).map_err(|e| e.to_string())?;
    let mut parser = Parser::new();
    let tree = parser.parse_tree(&text).map_err(|_failure| {
        parser
            .last_error()
            .map(|e| format!("{}:{}:{}: {}", input, e.line, e.column, e.message))
            .unwrap_or_else(|| format!("{}: syntax error", input))
    })?;
    let mut tokens = Vec::new();
    leaves(&tree, &mut tokens);
    let schema = build_schema(&mut Cursor::new(tokens))?;
    let module = snake(&schema.name);
    let template = find_template(env::current_exe().ok().as_deref())?;
    let mut output = fs::read_to_string(template).map_err(|e| e.to_string())?;
    output = output.replace("\r\n", "\n");
    output = output.replace("$protocol_name", &schema.name);
    output = output.replace("$rust_declarations", &declarations(&schema)?);
    let dir = Path::new(out_dir);
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!("{}_protocol.rs", module));
    fs::write(&path, output).map_err(|e| e.to_string())?;
    Ok(path)
}

/// 命令行入口：成功时打印产物路径，失败时打印诊断并返回非零退出码。
fn main() {
    match run() {
        Ok(path) => println!("{}", path.display()),
        Err(e) => {
            eprintln!("{}", e);
            std::process::exit(1);
        }
    }
}

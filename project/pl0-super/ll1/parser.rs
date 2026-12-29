//! LL(1) 手写前端：递归下降语法分析器，顺带做名字、类型与标号检查。
//!
//! 对应原先 `ll1/parser.cpp`。两处刻意的表示约定：
//! 结构体按字段扁平化（`var p: Point;` 落成 `main$p$x`、`main$p$y`）；
//! 引用是"绑定一次的名字别名"（每次使用都展开成目标表达式的一份克隆）。

use std::collections::BTreeMap;

use crate::ast::{
    Decl, DeclKind, Expr, ExprKind, Field, Program, Stmt, StmtKind, StructDef, Token, TokKind,
    TypeKind,
};
use crate::detail::{line_error, make_float, make_number};
use crate::lexer::tokenize;

/// 名字里分隔"过程 → 变量 → 字段"的记号。
const SEP: char = '$';

/// 一个类型的描述：整数 / 浮点 / 字符串 / 结构体。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct TypeSpec {
    kind: TypeKind,
    struct_name: String,
}

impl TypeSpec {
    fn is_text(&self) -> bool {
        self.kind == TypeKind::Str
    }
    fn is_float(&self) -> bool {
        self.kind == TypeKind::Float
    }
}

/// 符号表里的一条。
#[derive(Clone, Debug, Default)]
struct Symbol {
    kind: SymbolKind,
    type_spec: TypeSpec,
    value: i64,
    mangled: String,
    struct_name: String,
    ref_target: Option<Expr>,
}

/// 符号种类。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum SymbolKind {
    Const,
    #[default]
    Var,
    Array,
    Str,
    StructVar,
    StructArray,
    Proc,
    Ref,
}

/// 递归下降语法分析器（LL(1) 的直接编码）。
pub struct Parser<'a> {
    tokens: &'a [Token],
    at: usize,
    scopes: Vec<BTreeMap<String, Symbol>>,
    structs: BTreeMap<String, StructDef>,
    prefix: String,
    labels: Vec<(String, i32)>,
    gotos: Vec<(String, i32)>,
    eof: Token,
    error: Option<String>,
}

impl<'a> Parser<'a> {
    /// 用记号流构造一个分析器。
    pub fn new(tokens: &'a [Token]) -> Self {
        Parser {
            tokens,
            at: 0,
            scopes: vec![BTreeMap::new()],
            structs: BTreeMap::new(),
            prefix: String::new(),
            labels: Vec::new(),
            gotos: Vec::new(),
            eof: Token {
                kind: TokKind::End,
                ..Token::default()
            },
            error: None,
        }
    }

    /// 解析整棵程序；失败时返回带行号的中文错误说明。
    ///
    /// # Errors
    ///
    /// 语法不符、名字未定义、重复定义、类型不符或标号缺失时返回 `Err(中文说明)`。
    pub fn run(mut self) -> Result<Program, String> {
        let mut out = Program::default();
        self.expect_keyword("program")?;
        self.expect_ident(&mut out.name, "程序名")?;
        self.expect_symbol(";")?;
        self.parse_decls(&mut out.decls, "main")?;
        self.expect_keyword("begin")?;
        self.parse_stmts(&mut out.body)?;
        self.expect_keyword("end")?;
        self.expect_symbol(".")?;
        self.check_labels()?;
        for entry in self.structs.values() {
            out.structs.push(entry.clone());
        }
        match self.error {
            Some(message) => Err(message),
            None => Ok(out),
        }
    }

    fn peek(&self) -> &Token {
        let last = self.tokens.len().saturating_sub(1);
        self.tokens
            .get(self.at.min(last))
            .unwrap_or(&self.eof)
    }

    fn take(&mut self) -> &Token {
        let last = self.tokens.len().saturating_sub(1);
        let index = self.at.min(last);
        if self.at < self.tokens.len() {
            self.at += 1;
        }
        self.tokens.get(index).unwrap_or(&self.eof)
    }

    fn at_end(&self) -> bool {
        self.peek().kind == TokKind::End
    }

    fn fail(&mut self, what: &str) -> String {
        let line = self.peek().line;
        let message = line_error(line, what);
        if self.error.is_none() {
            self.error = Some(message.clone());
        }
        message
    }

    fn is_keyword(&self, text: &str) -> bool {
        self.peek().kind == TokKind::Keyword && self.peek().text == text
    }

    fn is_symbol(&self, text: &str) -> bool {
        self.peek().kind == TokKind::Symbol && self.peek().text == text
    }

    fn take_keyword(&mut self, text: &str) -> bool {
        if !self.is_keyword(text) {
            return false;
        }
        self.at = self.at.saturating_add(1);
        true
    }

    fn take_symbol(&mut self, text: &str) -> bool {
        if !self.is_symbol(text) {
            return false;
        }
        self.at = self.at.saturating_add(1);
        true
    }

    fn expect_keyword(&mut self, text: &str) -> Result<(), String> {
        if self.take_keyword(text) {
            Ok(())
        } else {
            Err(self.fail(&format!("这里要关键字 {}", text)))
        }
    }

    fn expect_symbol(&mut self, text: &str) -> Result<(), String> {
        if self.take_symbol(text) {
            Ok(())
        } else {
            Err(self.fail(&format!("这里要符号 {}", text)))
        }
    }

    fn expect_ident(&mut self, out: &mut String, what: &str) -> Result<(), String> {
        if self.peek().kind != TokKind::Ident {
            return Err(self.fail(&format!("这里要{}", what)));
        }
        *out = self.take().text.clone();
        Ok(())
    }

    fn lookup(&self, name: &str) -> Option<&Symbol> {
        for scope in self.scopes.iter().rev() {
            if let Some(found) = scope.get(name) {
                return Some(found);
            }
        }
        None
    }

    fn defined_here(&self, name: &str) -> bool {
        self.scopes.last().is_some_and(|scope| scope.contains_key(name))
    }

    /// 类型：`int` / `float` / `str` / 结构体名。
    fn parse_type(&mut self, what: &str) -> Result<TypeSpec, String> {
        if self.peek().kind != TokKind::Ident && self.peek().kind != TokKind::Keyword {
            return Err(self.fail(&format!("这里要{}的类型", what)));
        }
        let name = self.take().text.clone();
        let mut type_spec = TypeSpec::default();
        if name == "int" {
            type_spec.kind = TypeKind::Int;
            return Ok(type_spec);
        }
        if name == "float" {
            type_spec.kind = TypeKind::Float;
            return Ok(type_spec);
        }
        if name == "str" {
            type_spec.kind = TypeKind::Str;
            return Ok(type_spec);
        }
        if self.structs.contains_key(&name) {
            type_spec.kind = TypeKind::Struct;
            type_spec.struct_name = name;
            return Ok(type_spec);
        }
        Err(self.fail(&format!("不认的类型：{}", name)))
    }

    /// 常量（数组长度、const 初值）。
    fn parse_const_expr(&mut self, what: &str) -> Result<i64, String> {
        let expr = self.parse_expr()?;
        if expr.kind == ExprKind::Number {
            return Ok(expr.number);
        }
        Err(self.fail(&format!("{}要是整数常量（不能是变量或浮点）", what)))
    }

    /// 把一个结构体声明的字段抄成可嵌套的树（字段类型也在这里查）。
    fn parse_struct_fields(&mut self) -> Result<Vec<Field>, String> {
        // 字段表用 `( … )`：`{ }` 与 `(* *)` 在本语言里是注释，留给注释用。
        self.expect_symbol("(")?;
        let mut fields = Vec::new();
        while !self.take_symbol(")") {
            let mut field = Field::default();
            self.expect_ident(&mut field.name, "字段名")?;
            self.expect_symbol(":")?;
            let type_spec = self.parse_type(&format!("字段 {}", field.name))?;
            if type_spec.kind == TypeKind::Str {
                return Err(self.fail("结构体字段暂时不能是 str（要文本请用引用指向外部变量）"));
            }
            if type_spec.kind == TypeKind::Struct {
                field.kind = TypeKind::Struct;
                field.struct_name = type_spec.struct_name.clone();
                if let Some(def) = self.structs.get(&type_spec.struct_name) {
                    field.subs = def.fields.clone();
                } else {
                    return Err(self.fail(&format!("不认的类型：{}", type_spec.struct_name)));
                }
            } else {
                field.kind = if type_spec.kind == TypeKind::Float {
                    TypeKind::Float
                } else {
                    TypeKind::Int
                };
            }
            fields.push(field);
            self.expect_symbol(";")?;
        }
        Ok(fields)
    }

    /// 声明组：struct / const / var / array / str / ref / procedure。
    fn parse_decls(&mut self, out: &mut Vec<Decl>, proc_prefix: &str) -> Result<(), String> {
        while !self.at_end() {
            if self.is_keyword("begin") {
                return Ok(());
            }
            if self.take_keyword("struct") {
                let mut name = String::new();
                self.expect_ident(&mut name, "结构体名")?;
                if self.structs.contains_key(&name) {
                    return Err(self.fail(&format!("结构体重复定义：{}", name)));
                }
                if self.defined_here(&name) {
                    return Err(self.fail(&format!("名字和已有的东西重了：{}", name)));
                }
                let line = self.peek().line;
                let fields = self.parse_struct_fields()?;
                self.expect_symbol(";")?;
                if fields.is_empty() {
                    return Err(self.fail(&format!("结构体 {} 至少要有一个字段", name)));
                }
                self.structs.insert(
                    name.clone(),
                    StructDef {
                        name,
                        fields,
                        line,
                    },
                );
                continue;
            }
            if self.take_keyword("const") {
                let mut name = String::new();
                self.expect_ident(&mut name, "常量名")?;
                self.expect_symbol(":=")?;
                let value = self.parse_const_expr(&format!("常量 {} 的值", name))?;
                self.expect_symbol(";")?;
                if self.defined_here(&name) {
                    return Err(self.fail(&format!("同名重复定义：{}", name)));
                }
                let line = self.peek().line;
                self.scopes.last_mut().map(|scope| {
                    scope.insert(
                        name.clone(),
                        Symbol {
                            kind: SymbolKind::Const,
                            value,
                            mangled: format!("{}{}{}", proc_prefix, SEP, name),
                            ..Symbol::default()
                        },
                    )
                });
                out.push(Decl {
                    kind: DeclKind::Const,
                    name,
                    value,
                    line,
                    ..Decl::default()
                });
                continue;
            }
            if self.is_keyword("str") || self.is_keyword("var") {
                let is_str = self.take_keyword("str");
                if !is_str {
                    self.take_keyword("var");
                }
                let mut names = Vec::new();
                let mut name = String::new();
                self.expect_ident(&mut name, "变量名")?;
                names.push(name.clone());
                while self.take_symbol(",") {
                    name.clear();
                    self.expect_ident(&mut name, "变量名")?;
                    names.push(name.clone());
                }
                let mut type_spec = TypeSpec::default();
                if is_str {
                    type_spec.kind = TypeKind::Str;
                    if self.take_symbol(":") {
                        let mut given = String::new();
                        self.expect_ident(&mut given, "类型名")?;
                        if given != "str" {
                            return Err(self.fail("str 声明的类型只能写 str"));
                        }
                    }
                } else if !self.take_symbol(":") {
                    return Err(self.fail("var 要写类型：`var x: float;` / `var p: Point;`"));
                } else {
                    type_spec = self.parse_type("变量")?;
                }
                self.expect_symbol(";")?;
                let line = self.peek().line;
                for each in names {
                    if self.defined_here(&each) {
                        return Err(self.fail(&format!("同名重复定义：{}", each)));
                    }
                    let mangled = format!("{}{}{}", proc_prefix, SEP, each);
                    let mut symbol = Symbol {
                        type_spec: type_spec.clone(),
                        mangled: mangled.clone(),
                        ..Symbol::default()
                    };
                    if type_spec.kind == TypeKind::Struct {
                        symbol.kind = SymbolKind::StructVar;
                        symbol.struct_name = type_spec.struct_name.clone();
                    } else {
                        symbol.kind = if type_spec.kind == TypeKind::Str {
                            SymbolKind::Str
                        } else {
                            SymbolKind::Var
                        };
                    }
                    let decl_kind = match symbol.kind {
                        SymbolKind::StructVar => DeclKind::StructVar,
                        SymbolKind::Str => DeclKind::Str,
                        _ => DeclKind::Var,
                    };
                    self.scopes.last_mut().map(|scope| scope.insert(each, symbol));
                    out.push(Decl {
                        kind: decl_kind,
                        name: mangled,
                        is_float: type_spec.is_float(),
                        struct_name: type_spec.struct_name.clone(),
                        line,
                        ..Decl::default()
                    });
                }
                continue;
            }
            if self.take_keyword("array") {
                let mut name = String::new();
                self.expect_ident(&mut name, "数组名")?;
                self.expect_symbol("[")?;
                let length = self.parse_const_expr("数组长度")?;
                self.expect_symbol("]")?;
                self.expect_symbol(":")?;
                let type_spec = self.parse_type("数组元素")?;
                self.expect_symbol(";")?;
                if length <= 0 {
                    return Err(self.fail(&format!("数组 {} 的长度要大于 0", name)));
                }
                if self.defined_here(&name) {
                    return Err(self.fail(&format!("同名重复定义：{}", name)));
                }
                let line = self.peek().line;
                let mangled = format!("{}{}{}", proc_prefix, SEP, name);
                let mut symbol = Symbol {
                    type_spec: type_spec.clone(),
                    mangled: mangled.clone(),
                    ..Symbol::default()
                };
                let decl_kind = if type_spec.kind == TypeKind::Struct {
                    symbol.kind = SymbolKind::StructArray;
                    symbol.struct_name = type_spec.struct_name.clone();
                    DeclKind::StructArray
                } else {
                    symbol.kind = SymbolKind::Array;
                    DeclKind::Array
                };
                self.scopes.last_mut().map(|scope| scope.insert(name, symbol));
                out.push(Decl {
                    kind: decl_kind,
                    name: mangled,
                    length,
                    is_float: type_spec.is_float(),
                    struct_name: type_spec.struct_name,
                    line,
                    ..Decl::default()
                });
                continue;
            }
            if self.take_keyword("ref") {
                let mut name = String::new();
                self.expect_ident(&mut name, "引用名")?;
                if self.defined_here(&name) {
                    return Err(self.fail(&format!("同名重复定义：{}", name)));
                }
                self.expect_symbol(":=")?;
                let (target, type_spec, writable) = self.parse_designator()?;
                if !writable {
                    return Err(self.fail("引用的目标要能读写"));
                }
                self.expect_symbol(";")?;
                self.scopes.last_mut().map(|scope| {
                    scope.insert(
                        name,
                        Symbol {
                            kind: SymbolKind::Ref,
                            type_spec,
                            ref_target: Some(target),
                            mangled: String::new(),
                            ..Symbol::default()
                        },
                    )
                });
                continue;
            }
            if self.take_keyword("procedure") {
                let mut name = String::new();
                self.expect_ident(&mut name, "过程名")?;
                self.expect_symbol(";")?;
                if self.defined_here(&name) {
                    return Err(self.fail(&format!("同名重复定义：{}", name)));
                }
                let mangled = format!("{}{}{}", proc_prefix, SEP, name);
                let line = self.peek().line;
                self.scopes.last_mut().map(|scope| {
                    scope.insert(
                        name,
                        Symbol {
                            kind: SymbolKind::Proc,
                            mangled: mangled.clone(),
                            ..Symbol::default()
                        },
                    )
                });
                let mut decl = Decl {
                    kind: DeclKind::Proc,
                    name: mangled.clone(),
                    line,
                    ..Decl::default()
                };
                let saved_prefix = std::mem::replace(&mut self.prefix, mangled);
                let saved_labels = std::mem::take(&mut self.labels);
                let saved_gotos = std::mem::take(&mut self.gotos);
                self.scopes.push(BTreeMap::new());
                let decl_ok = self.parse_decls(&mut decl.decls, &self.prefix.clone());
                let mut body_ok = decl_ok.is_ok();
                if body_ok
                    && (self.expect_keyword("begin").is_err()
                        || self.parse_stmts(&mut decl.body).is_err()
                        || self.expect_keyword("end").is_err()
                        || self.expect_symbol(";").is_err())
                {
                    body_ok = false;
                }
                let labels_ok = if body_ok { self.check_labels() } else { Ok(()) };
                self.scopes.pop();
                self.prefix = saved_prefix;
                self.labels = saved_labels;
                self.gotos = saved_gotos;
                decl_ok?;
                if !body_ok {
                    return Err(self.error.clone().unwrap_or_else(|| "过程体有误".to_string()));
                }
                labels_ok?;
                out.push(decl);
                continue;
            }
            return Err(self.fail("声明部分只认 struct / const / var / array / str / ref / procedure"));
        }
        Ok(())
    }

    /// 语句组。
    fn parse_stmts(&mut self, out: &mut Vec<Stmt>) -> Result<(), String> {
        loop {
            while self.take_symbol(";") {
                // 空语句
            }
            if self.is_keyword("end") || self.at_end() {
                return Ok(());
            }
            let stmt = self.parse_stmt()?;
            out.push(stmt);
            if !self.take_symbol(";") {
                return Ok(());
            }
        }
    }

    /// **强制语句块**：`if` / `while` / `for` 的分支只能写成 `begin … end`。
    fn parse_block_stmt(&mut self, what: &str) -> Result<Stmt, String> {
        if !self.is_keyword("begin") {
            return Err(self.fail(&format!("{}要用 `begin … end` 包起来（本语言强制语句块）", what)));
        }
        self.parse_stmt()
    }

    fn parse_stmt(&mut self) -> Result<Stmt, String> {
        let mut out = Stmt {
            line: self.peek().line,
            ..Stmt::default()
        };
        if self.take_keyword("begin") {
            out.kind = StmtKind::Block;
            self.parse_stmts(&mut out.body)?;
            self.expect_keyword("end")?;
            return Ok(out);
        }
        if self.take_keyword("write") {
            out.kind = StmtKind::Write;
            let (value, type_spec, _) = self.parse_designator_or_expr()?;
            if type_spec.kind == TypeKind::Struct {
                return Err(self.fail("write 不能打印整个结构体（请写字段）"));
            }
            out.args.push(value);
            return Ok(out);
        }
        if self.take_keyword("if") {
            out.kind = StmtKind::If;
            let cond = self.parse_expr()?;
            if cond.is_text {
                return Err(self.fail("if 的条件不能是字符串"));
            }
            out.args.push(cond);
            self.expect_keyword("then")?;
            out.body.push(self.parse_block_stmt("if 的 then 分支")?);
            if self.take_keyword("else") {
                out.otherwise = Some(Box::new(self.parse_block_stmt("if 的 else 分支")?));
            }
            return Ok(out);
        }
        if self.take_keyword("while") {
            out.kind = StmtKind::While;
            let cond = self.parse_expr()?;
            if cond.is_text {
                return Err(self.fail("while 的条件不能是字符串"));
            }
            out.args.push(cond);
            self.expect_keyword("do")?;
            out.body.push(self.parse_block_stmt("while 的循环体")?);
            return Ok(out);
        }
        if self.take_keyword("for") {
            out.kind = StmtKind::For;
            let mut name = String::new();
            self.expect_ident(&mut name, "循环变量")?;
            let symbol = match self.lookup(&name) {
                Some(symbol) => symbol.clone(),
                None => return Err(self.fail(&format!("循环变量 {} 没有定义", name))),
            };
            if symbol.kind != SymbolKind::Var {
                return Err(self.fail(&format!("for 的循环变量要是普通变量：{}", name)));
            }
            out.target = Some(Expr {
                kind: ExprKind::Var,
                text: symbol.mangled,
                is_float: symbol.type_spec.is_float(),
                line: out.line,
                ..Expr::default()
            });
            self.expect_symbol(":=")?;
            let from = self.parse_expr()?;
            if from.is_text {
                return Err(self.fail("for 的初值不能是字符串"));
            }
            // 先看 downto，再看 to：写成 `take("to") || take("downto")` 会把 downto 短路掉。
            let down = self.take_keyword("downto");
            if !down && !self.take_keyword("to") {
                return Err(self.fail("for 里要 to 或 downto"));
            }
            out.down = down;
            let to = self.parse_expr()?;
            if to.is_text {
                return Err(self.fail("for 的终值不能是字符串"));
            }
            self.expect_keyword("do")?;
            out.args.push(from);
            out.args.push(to);
            out.body.push(self.parse_block_stmt("for 的循环体")?);
            return Ok(out);
        }
        if self.take_keyword("goto") {
            out.kind = StmtKind::Goto;
            self.expect_ident(&mut out.name, "标号名")?;
            self.gotos.push((out.name.clone(), out.line));
            return Ok(out);
        }
        if self.take_keyword("label") {
            out.kind = StmtKind::Label;
            let mut name = String::new();
            self.expect_ident(&mut name, "标号名")?;
            if self.labels.iter().any(|(declared, _)| declared == &name) {
                return Err(self.fail(&format!("标号重复定义：{}", name)));
            }
            self.labels.push((name.clone(), out.line));
            out.name = name;
            return Ok(out);
        }
        if self.take_keyword("call") {
            out.kind = StmtKind::Call;
            let mut name = String::new();
            self.expect_ident(&mut name, "过程名")?;
            let symbol = match self.lookup(&name) {
                Some(symbol) => symbol.clone(),
                None => return Err(self.fail(&format!("过程 {} 没有定义", name))),
            };
            if symbol.kind != SymbolKind::Proc {
                return Err(self.fail(&format!("{} 不是过程", name)));
            }
            out.name = symbol.mangled;
            return Ok(out);
        }
        self.parse_assign()
    }

    /// 赋值：`设计式 := 表达式`；结构体变量整体赋值按字段复制。
    fn parse_assign(&mut self) -> Result<Stmt, String> {
        if self.peek().kind != TokKind::Ident {
            return Err(self.fail("认不出的语句"));
        }
        let back = self.at;
        let (target, type_spec, _) = self.parse_designator()?;
        let line = target.line;
        if self.expect_symbol(":=").is_err() {
            self.at = back;
            return Err(self.fail("认不出的语句（赋值要写 `:=`）"));
        }
        let mut out = Stmt {
            kind: StmtKind::Assign,
            target: Some(target.clone()),
            line,
            ..Stmt::default()
        };
        if type_spec.kind == TypeKind::Struct {
            let value_back = self.at;
            let (source, value_type, _) = self.parse_designator()?;
            if value_type.kind == TypeKind::Struct
                && value_type.struct_name == type_spec.struct_name
            {
                out.copy_struct = type_spec.struct_name;
                out.args.push(source);
                return Ok(out);
            }
            self.at = value_back;
            return Err(self.fail("结构体只能整体复制另一个同类型结构体（或按字段赋值）"));
        }
        let value = self.parse_expr()?;
        let what = target.text;
        self.assignable(&type_spec, &value, &what)?;
        out.args.push(value);
        Ok(out)
    }

    /// 赋值相容性：整数 → 浮点自动提升；浮点 → 整数要写 `int(...)`。
    fn assignable(&mut self, target: &TypeSpec, value: &Expr, what: &str) -> Result<(), String> {
        if target.is_text() != value.is_text {
            return Err(self.fail(&format!("{} 的类型不符：两边要都是字符串或都是数字", what)));
        }
        if !target.is_text() && !target.is_float() && value.is_float {
            return Err(self.fail(&format!("{} 是整数，右值是浮点（要转换请写 int(...)）", what)));
        }
        Ok(())
    }

    /// **设计式**：变量 / 字段 / 数组元素（可作左值）。
    fn parse_designator(&mut self) -> Result<(Expr, TypeSpec, bool), String> {
        let mut name = String::new();
        self.expect_ident(&mut name, "名字")?;
        let symbol = match self.lookup(&name) {
            Some(symbol) => symbol.clone(),
            None => return Err(self.fail(&format!("名字 {} 没有定义", name))),
        };
        let line = self.peek().line;
        if symbol.kind == SymbolKind::Const {
            return Ok((make_number(symbol.value, line), TypeSpec::default(), false));
        }
        if symbol.kind == SymbolKind::Proc {
            return Err(self.fail(&format!("过程名不能当值用：{}", name)));
        }
        if symbol.kind == SymbolKind::Ref {
            let target = symbol.ref_target.clone().unwrap_or_default();
            return Ok((target, symbol.type_spec, true));
        }
        let mut base = symbol.mangled;
        let mut current = symbol.type_spec.clone();
        if symbol.kind == SymbolKind::StructVar || symbol.kind == SymbolKind::StructArray {
            current.kind = TypeKind::Struct;
            current.struct_name = symbol.struct_name.clone();
        }
        let mut out = if symbol.kind == SymbolKind::Array || symbol.kind == SymbolKind::StructArray {
            self.expect_symbol("[")?;
            let index = self.parse_expr()?;
            if index.is_text || index.is_float {
                return Err(self.fail("数组下标要是整数"));
            }
            self.expect_symbol("]")?;
            let index_line = index.line;
            let mut node = Expr {
                kind: ExprKind::Index,
                is_float: symbol.type_spec.is_float(),
                line: index_line,
                ..Expr::default()
            };
            node.args.push(Expr {
                kind: ExprKind::Var,
                text: base.clone(),
                is_float: symbol.type_spec.is_float(),
                line: index_line,
                ..Expr::default()
            });
            node.args.push(index);
            base.clear();
            node
        } else {
            Expr {
                kind: ExprKind::Var,
                text: base.clone(),
                is_float: current.is_float(),
                is_text: current.is_text(),
                line,
                ..Expr::default()
            }
        };
        let mut writable = symbol.kind != SymbolKind::StructVar
            && symbol.kind != SymbolKind::StructArray;
        while self.take_symbol(".") {
            let mut field_name = String::new();
            self.expect_ident(&mut field_name, "字段名")?;
            if current.kind != TypeKind::Struct {
                return Err(self.fail(&format!("只有结构体才有字段：{}", field_name)));
            }
            let def = match self.structs.get(&current.struct_name) {
                Some(def) => def.clone(),
                None => {
                    return Err(self.fail(&format!("结构体 {} 没有定义", current.struct_name)))
                }
            };
            let found = match find_field(&def.fields, &field_name) {
                Some(field) => field.clone(),
                None => {
                    return Err(self.fail(&format!(
                        "结构体 {} 没有字段 {}",
                        current.struct_name, field_name
                    )))
                }
            };
            let leaf = flatten_field_name(&field_name, &found);
            match out.kind {
                ExprKind::Var => {
                    out.text.push(SEP);
                    out.text.push_str(&leaf);
                    out.is_float = found.kind == TypeKind::Float;
                    out.is_text = false;
                }
                ExprKind::Index => {
                    if let Some(first) = out.args.first_mut() {
                        first.text.push(SEP);
                        first.text.push_str(&leaf);
                    }
                    out.is_float = found.kind == TypeKind::Float;
                }
                _ => return Err(self.fail(&format!("这个设计式不能取字段：{}", field_name))),
            }
            if found.kind == TypeKind::Struct {
                current = TypeSpec {
                    kind: TypeKind::Struct,
                    struct_name: found.struct_name,
                };
            } else {
                current = TypeSpec {
                    kind: if found.kind == TypeKind::Float {
                        TypeKind::Float
                    } else {
                        TypeKind::Int
                    },
                    struct_name: String::new(),
                };
            }
            writable = current.kind != TypeKind::Struct;
        }
        Ok((out, current, writable))
    }

    /// 表达式里也能用设计式（`write(p.x)` / `a[i] + 1`）。
    fn parse_designator_or_expr(&mut self) -> Result<(Expr, TypeSpec, bool), String> {
        if self.peek().kind == TokKind::Ident {
            let back = self.at;
            if let Ok((expr, local_type, local_writable)) = self.parse_designator() {
                if !self.is_symbol(".") && !self.is_symbol("[") {
                    return Ok((expr, local_type, local_writable));
                }
            }
            self.at = back;
        }
        let expr = self.parse_expr()?;
        let type_spec = TypeSpec {
            kind: if expr.is_text {
                TypeKind::Str
            } else if expr.is_float {
                TypeKind::Float
            } else {
                TypeKind::Int
            },
            struct_name: String::new(),
        };
        Ok((expr, type_spec, false))
    }

    fn parse_expr(&mut self) -> Result<Expr, String> {
        self.parse_or()
    }

    fn parse_or(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_and()?;
        while self.take_keyword("or") {
            let right = self.parse_and()?;
            if left.is_text || right.is_text {
                return Err(self.fail("or 的两侧要是数字（0/1）"));
            }
            left = make_binary("or", left, right);
        }
        Ok(left)
    }

    fn parse_and(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_compare()?;
        while self.take_keyword("and") {
            let right = self.parse_compare()?;
            if left.is_text || right.is_text {
                return Err(self.fail("and 的两侧要是数字（0/1）"));
            }
            left = make_binary("and", left, right);
        }
        Ok(left)
    }

    fn parse_compare(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_add()?;
        while ["<", "<=", ">", ">=", "=", "<>"]
            .iter()
            .any(|op| self.is_symbol(op))
        {
            let op = self.take().text.clone();
            let right = self.parse_add()?;
            if left.is_text != right.is_text {
                return Err(self.fail("比较的两边类型不同（字符串与数字不能比）"));
            }
            left = make_binary(&op, left, right);
        }
        Ok(left)
    }

    fn parse_add(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_mul()?;
        while self.is_symbol("+") || self.is_symbol("-") {
            let op = self.take().text.clone();
            let right = self.parse_mul()?;
            if left.is_text || right.is_text {
                if op != "+" {
                    return Err(self.fail("字符串只支持 +（拼接）"));
                }
                if !left.is_text || !right.is_text {
                    return Err(self.fail("字符串拼接的两边都要是字符串"));
                }
            }
            left = make_binary(&op, left, right);
        }
        Ok(left)
    }

    fn parse_mul(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_unary()?;
        while self.is_symbol("*") || self.is_symbol("/") || self.is_symbol("%") {
            let op = self.take().text.clone();
            let right = self.parse_unary()?;
            if left.is_text || right.is_text {
                return Err(self.fail(&format!("{} 不能用在字符串上", op)));
            }
            if op == "%" && (left.is_float || right.is_float) {
                return Err(self.fail("% 只支持整数"));
            }
            left = make_binary(&op, left, right);
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<Expr, String> {
        if self.is_symbol("-") {
            self.at = self.at.saturating_add(1);
            let inner = self.parse_unary()?;
            if inner.is_text {
                return Err(self.fail("负号不能用在字符串上"));
            }
            if inner.kind == ExprKind::Number {
                return Ok(make_number(-inner.number, inner.line));
            }
            if inner.kind == ExprKind::Float {
                return Ok(make_float(-inner.real, inner.line));
            }
            let line = inner.line;
            return Ok(Expr {
                kind: ExprKind::Unary,
                op: "neg".to_string(),
                is_float: inner.is_float,
                line,
                args: vec![inner],
                ..Expr::default()
            });
        }
        if self.take_keyword("not") {
            let inner = self.parse_unary()?;
            if inner.is_text {
                return Err(self.fail("not 不能用在字符串上"));
            }
            let line = inner.line;
            return Ok(Expr {
                kind: ExprKind::Unary,
                op: "not".to_string(),
                line,
                args: vec![inner],
                ..Expr::default()
            });
        }
        self.parse_primary()
    }

    fn parse_primary(&mut self) -> Result<Expr, String> {
        if self.peek().kind == TokKind::Number {
            let token = self.take().clone();
            return Ok(if token.is_float {
                make_float(token.real, token.line)
            } else {
                make_number(token.number, token.line)
            });
        }
        if self.peek().kind == TokKind::Text {
            let token = self.take().clone();
            return Ok(Expr {
                kind: ExprKind::Text,
                text: token.text,
                is_text: true,
                line: token.line,
                ..Expr::default()
            });
        }
        if self.take_symbol("(") {
            let expr = self.parse_expr()?;
            self.expect_symbol(")")?;
            return Ok(expr);
        }
        // 类型转换：`int(x)` / `float(x)`。
        let convert_name = if (self.is_keyword("int") || self.is_keyword("float"))
            && matches!(self.tokens.get(self.at + 1), Some(next) if next.kind == TokKind::Symbol && next.text == "(")
        {
            let token = self.take().clone();
            self.expect_symbol("(")?;
            Some((token.text, token.line))
        } else if self.peek().kind == TokKind::Ident
            && matches!(self.peek().text.as_str(), "int" | "float")
            && matches!(self.tokens.get(self.at + 1), Some(next) if next.kind == TokKind::Symbol && next.text == "(")
        {
            let token = self.peek().clone();
            self.at = self.at.saturating_add(2);
            Some((token.text, token.line))
        } else {
            None
        };
        if let Some((target, line)) = convert_name {
            let inner = self.parse_expr()?;
            self.expect_symbol(")")?;
            if inner.is_text {
                return Err(self.fail(&format!("{}(...) 不能用在字符串上", target)));
            }
            return Ok(make_convert(&target, inner, line));
        }
        if self.peek().kind == TokKind::Ident {
            let (expr, type_spec, _) = self.parse_designator()?;
            if type_spec.kind == TypeKind::Struct {
                return Err(self.fail("结构体整体不能当值用（请写字段，或者整体赋值给另一个同类型变量）"));
            }
            return Ok(expr);
        }
        Err(self.fail("这里要一个表达式"))
    }

    fn check_labels(&self) -> Result<(), String> {
        for (jump, jump_line) in &self.gotos {
            if !self.labels.iter().any(|(declared, _)| declared == jump) {
                return Err(line_error(*jump_line, &format!("goto {} 没有对应的 label", jump)));
            }
        }
        Ok(())
    }
}

/// 字段名 → 扁平名（嵌套结构体用 `$` 连起来）。
fn flatten_field_name(name: &str, field: &Field) -> String {
    if field.subs.is_empty() {
        return name.to_string();
    }
    let mut out = String::new();
    for sub in &field.subs {
        if !out.is_empty() {
            out.push(SEP);
        }
        out.push_str(&flatten_field_name(&format!("{}{}{}", name, SEP, sub.name), sub));
    }
    out
}

/// 在字段树里找名字（一层）。
fn find_field<'a>(fields: &'a [Field], name: &str) -> Option<&'a Field> {
    fields.iter().find(|field| field.name == name)
}

/// 造一个二元表达式节点。
fn make_binary(op: &str, left: Expr, right: Expr) -> Expr {
    let line = left.line;
    let is_text = left.is_text || right.is_text;
    Expr {
        kind: ExprKind::Binary,
        op: op.to_string(),
        line,
        is_text,
        is_float: !is_text && (left.is_float || right.is_float),
        args: vec![left, right],
        ..Expr::default()
    }
}

/// 造一个类型转换节点；操作数是常量时直接折成常量。
fn make_convert(target: &str, inner: Expr, line: i32) -> Expr {
    if inner.kind == ExprKind::Number && target == "float" {
        return make_float(inner.number as f64, line);
    }
    if inner.kind == ExprKind::Float && target == "int" {
        return make_number(inner.real as i64, line);
    }
    Expr {
        kind: ExprKind::Convert,
        text: target.to_string(),
        is_float: target == "float",
        line,
        args: vec![inner],
        ..Expr::default()
    }
}

/// 语法分析：记号流 → 简化语法树。
///
/// # Errors
///
/// 语法错误或名字 / 类型 / 标号检查失败时返回中文错误说明。
pub fn parse(tokens: &[Token]) -> Result<Program, String> {
    Parser::new(tokens).run()
}

/// 便利函数：源码 → 语法树（词法 + 语法 + 类型标注 + 名字检查）。
///
/// # Errors
///
/// 词法或语法分析失败时返回中文错误说明。
pub fn parse_source(source: &str) -> Result<Program, String> {
    let tokens = tokenize(source)?;
    parse(&tokens)
}

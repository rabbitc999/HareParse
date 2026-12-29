//! 具体语法树（CST）遍历：把 `lalr1/pl0-super.gram` 的生成树编译成程序并简化、出汇编。
//!
//! 生成器 Rust 产物的语义值必须满足 `Copy + Default + Debug`，符号表、作用域栈与
//! AST 不能塞进语义动作；因此这里按 CST 的子节点从左到右遍历，复现原先
//! 自底向上归约时的语义动作顺序，完成 AST 构造、名字与类型检查、符号表维护，
//! 再调用 `simplify` 与 `codegen` 完成后续编译。

use std::collections::BTreeMap;

use crate::ast::{
    CompileResult, Decl, DeclKind, Expr, ExprKind, Field, Program, Stmt, StmtKind,
    StructDef, TypeKind,
};
use crate::detail::{line_error, make_float, make_number};
use crate::{codegen, simplify};

/// 与生成器 `Tree` 对应的轻量 CST 节点（由 `%main` 转换而来）。
#[derive(Clone, Debug, Default)]
pub struct CstNode {
    /// 终结符或非终结符名字。
    pub name: String,
    /// 终结符词素；非终结符为空。
    pub text: String,
    /// 行号（终结符自带，非终结符由子节点推导）。
    pub line: i32,
    /// 子节点。
    pub children: Vec<CstNode>,
}

impl CstNode {
    /// 取第 `index` 个子节点；越界返回 `None`。
    pub fn child(&self, index: usize) -> Option<&CstNode> {
        self.children.get(index)
    }

    /// 终结符节点的名字都是大写，非终结符都是小写。
    pub fn is_terminal(&self) -> bool {
        self.name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_uppercase())
    }

    /// 自身或第一个带行号的子节点的行号。
    pub fn line_of(&self) -> i32 {
        if self.line > 0 {
            return self.line;
        }
        for child in &self.children {
            let line = child.line_of();
            if line > 0 {
                return line;
            }
        }
        0
    }
}

/// 类型描述：`kind` 为 0=int、1=float、2=str、3=结构体。
#[derive(Clone, Debug, Default)]
struct TypeDef {
    kind: i32,
    struct_name: String,
}

/// 符号条目。
#[derive(Clone, Debug, Default)]
struct Symbol {
    /// 0=const 1=var 2=array 3=str 4=structvar 5=structarray 6=proc 7=ref
    kind: i32,
    type_index: usize,
    mangled: String,
    value: i64,
    struct_name: String,
    ref_target: Option<Expr>,
}

/// 一个设计式（左值或可引用位置）。
#[derive(Clone, Debug, Default)]
struct Place {
    expr: Option<Expr>,
    type_index: usize,
    writable: bool,
}

/// 表达式编译结果；`place` 非空表示它直接来自一个设计式。
struct ExprResult {
    expr: Expr,
    place: Option<Place>,
}

/// CST 遍历的语义上下文。
struct Semantic {
    scopes: Vec<BTreeMap<String, Symbol>>,
    structs: BTreeMap<String, StructDef>,
    types: Vec<TypeDef>,
    field_stack: Vec<Field>,
    labels: Vec<(String, i32)>,
    gotos: Vec<(String, i32)>,
    prefix: String,
    error: Option<String>,
}

impl Semantic {
    fn new() -> Self {
        Semantic {
            scopes: vec![BTreeMap::new()],
            structs: BTreeMap::new(),
            types: vec![
                TypeDef {
                    kind: 0,
                    struct_name: String::new(),
                },
                TypeDef {
                    kind: 1,
                    struct_name: String::new(),
                },
                TypeDef {
                    kind: 2,
                    struct_name: String::new(),
                },
            ],
            field_stack: Vec::new(),
            labels: Vec::new(),
            gotos: Vec::new(),
            prefix: "main".to_string(),
            error: None,
        }
    }

    /// 只保留第一条错误，复现原语义动作 `Fail()` 的行为。
    fn fail(&mut self, what: String) -> String {
        if self.error.is_none() {
            self.error = Some(what.clone());
        }
        what
    }

    fn fail_at(&mut self, line: i32, what: &str) -> String {
        self.fail(line_error(line, what))
    }

    fn type_def(&self, index: usize) -> TypeDef {
        self.types.get(index).cloned().unwrap_or(TypeDef {
            kind: 0,
            struct_name: String::new(),
        })
    }

    fn is_text(&self, index: usize) -> bool {
        self.type_def(index).kind == 2
    }

    fn is_float(&self, index: usize) -> bool {
        self.type_def(index).kind == 1
    }

    fn is_struct(&self, index: usize) -> bool {
        self.type_def(index).kind == 3
    }

    fn add_type(&mut self, kind: i32, struct_name: String) -> usize {
        self.types.push(TypeDef { kind, struct_name });
        self.types.len().saturating_sub(1)
    }

    fn lookup(&self, name: &str) -> Option<&Symbol> {
        for scope in self.scopes.iter().rev() {
            if let Some(symbol) = scope.get(name) {
                return Some(symbol);
            }
        }
        None
    }

    fn defined_here(&self, name: &str) -> bool {
        self.scopes
            .last()
            .is_some_and(|scope| scope.contains_key(name))
    }

    fn insert_symbol(&mut self, name: String, symbol: Symbol) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name, symbol);
        }
    }

    fn mangled(&self, name: &str) -> String {
        format!("{}${}", self.prefix, name)
    }

    fn check_labels(&mut self) -> Result<(), String> {
        let gotos = self.gotos.clone();
        for (name, line) in gotos {
            if !self.labels.iter().any(|(declared, _)| declared == &name) {
                return Err(self.fail_at(line, &format!("goto {} 没有对应的 label", name)));
            }
        }
        Ok(())
    }

    /// 编译整棵 `program` 子树。
    fn compile_program(&mut self, root: &CstNode) -> Result<Program, String> {
        let name = root
            .child(1)
            .map(|node| node.text.clone())
            .unwrap_or_default();
        let mut program = Program {
            name,
            ..Program::default()
        };
        if let Some(block) = root.child(3) {
            self.compile_block(block, &mut program.decls, &mut program.body)?;
        }
        for def in self.structs.values() {
            program.structs.push(def.clone());
        }
        match &self.error {
            Some(err) => Err(err.clone()),
            None => Ok(program),
        }
    }

    /// 编译 `block := decls BEGIN stmts END`。
    fn compile_block(
        &mut self,
        node: &CstNode,
        decls: &mut Vec<Decl>,
        body: &mut Vec<Stmt>,
    ) -> Result<(), String> {
        if let Some(decl_node) = node.child(0) {
            self.compile_decls(decl_node, decls)?;
        }
        if let Some(stmts_node) = node.child(2) {
            self.compile_stmts(stmts_node, body)?;
        }
        Ok(())
    }

    fn compile_decls(&mut self, node: &CstNode, out: &mut Vec<Decl>) -> Result<(), String> {
        if node.children.is_empty() {
            return Ok(());
        }
        if node.children.len() == 1 {
            if let Some(decl) = node.child(0) {
                self.compile_decl(decl, out)?;
            }
        } else {
            if let Some(head) = node.child(0) {
                self.compile_decls(head, out)?;
            }
            if let Some(decl) = node.child(1) {
                self.compile_decl(decl, out)?;
            }
        }
        Ok(())
    }

    fn compile_decl(&mut self, node: &CstNode, out: &mut Vec<Decl>) -> Result<(), String> {
        let inner = node.child(0).unwrap_or(node);
        match inner.name.as_str() {
            "struct_decl" => self.compile_struct_decl(inner),
            "const_decl" => self.compile_const_decl(inner, out),
            "var_decl" => self.compile_var_decl(inner, out),
            "array_decl" => self.compile_array_decl(inner, out),
            "str_decl" => self.compile_str_decl(inner, out),
            "ref_decl" => self.compile_ref_decl(inner),
            "proc_decl" => self.compile_proc_decl(inner, out),
            _ => Ok(()),
        }
    }

    /// 结构体声明：字段表 `( … )`，字段类型在这里查。
    fn compile_struct_decl(&mut self, node: &CstNode) -> Result<(), String> {
        self.field_stack.clear();
        let name = node
            .child(0)
            .and_then(|head| head.child(1))
            .map(|leaf| leaf.text.clone())
            .unwrap_or_default();
        let line = node
            .child(0)
            .and_then(|head| head.child(1))
            .map(|leaf| leaf.line_of())
            .unwrap_or(0);
        if let Some(fields) = node.child(1) {
            self.compile_fields(fields, line)?;
        }
        if self.field_stack.is_empty() {
            return Err(self.fail_at(line, &format!("结构体 {} 至少要有一个字段", name)));
        }
        if self.structs.contains_key(&name) {
            return Err(self.fail_at(line, &format!("结构体重复定义：{}", name)));
        }
        self.structs.insert(
            name.clone(),
            StructDef {
                name,
                fields: std::mem::take(&mut self.field_stack),
                line,
            },
        );
        Ok(())
    }

    fn compile_fields(&mut self, node: &CstNode, line: i32) -> Result<(), String> {
        if node.children.len() == 1 {
            if let Some(field) = node.child(0) {
                self.compile_field(field, line)?;
            }
        } else {
            if let Some(fields) = node.child(0) {
                self.compile_fields(fields, line)?;
            }
            if let Some(field) = node.child(1) {
                self.compile_field(field, line)?;
            }
        }
        Ok(())
    }

    fn compile_field(&mut self, node: &CstNode, line: i32) -> Result<(), String> {
        let name = node
            .child(0)
            .map(|leaf| leaf.text.clone())
            .unwrap_or_default();
        let type_index = match node.child(2) {
            Some(type_node) => self.compile_type(type_node)?,
            None => 0,
        };
        let type_spec = self.type_def(type_index);
        let mut field = Field {
            name,
            ..Field::default()
        };
        if type_spec.kind == 3 {
            field.kind = TypeKind::Struct;
            field.struct_name = type_spec.struct_name.clone();
            if let Some(def) = self.structs.get(&type_spec.struct_name) {
                field.subs = def.fields.clone();
            } else {
                return Err(
                    self.fail_at(line, &format!("字段用了没定义的结构体：{}", type_spec.struct_name))
                );
            }
        } else if type_spec.kind == 2 {
            return Err(self.fail_at(line, "结构体字段暂时不能是 str"));
        } else {
            field.kind = if type_spec.kind == 1 {
                TypeKind::Float
            } else {
                TypeKind::Int
            };
        }
        self.field_stack.push(field);
        Ok(())
    }

    fn compile_type(&mut self, node: &CstNode) -> Result<usize, String> {
        let token = node.child(0).map(|leaf| leaf.name.as_str()).unwrap_or("");
        match token {
            "INT" => Ok(0),
            "FLOAT" => Ok(1),
            "STR" => Ok(2),
            "VARIABLE" => {
                let name = node
                    .child(0)
                    .map(|leaf| leaf.text.clone())
                    .unwrap_or_default();
                Ok(self.add_type(3, name))
            }
            _ => Ok(0),
        }
    }

    fn compile_const_decl(&mut self, node: &CstNode, out: &mut Vec<Decl>) -> Result<(), String> {
        let name = node
            .child(1)
            .map(|leaf| leaf.text.clone())
            .unwrap_or_default();
        let line = node.line_of();
        let expr = match node.child(3) {
            Some(expr_node) => self.compile_expr(expr_node)?.expr,
            None => Expr::default(),
        };
        let value = match const_eval(&expr) {
            Ok(value) => value,
            Err(Some(err)) => return Err(self.fail(err)),
            Err(None) => {
                return Err(self.fail_at(line, &format!("常量 {} 的值要是整数常量", name)))
            }
        };
        if self.defined_here(&name) {
            return Err(self.fail_at(line, &format!("同名重复定义：{}", name)));
        }
        let symbol = Symbol {
            kind: 0,
            type_index: 0,
            mangled: self.mangled(&name),
            value,
            ..Symbol::default()
        };
        self.insert_symbol(name.clone(), symbol);
        out.push(Decl {
            kind: DeclKind::Const,
            name,
            value,
            line,
            ..Decl::default()
        });
        Ok(())
    }

    fn compile_id_list(&self, node: &CstNode, out: &mut Vec<String>) {
        if node.children.len() == 1 {
            if let Some(leaf) = node.child(0) {
                out.push(leaf.text.clone());
            }
        } else {
            if let Some(head) = node.child(0) {
                self.compile_id_list(head, out);
            }
            if let Some(leaf) = node.child(2) {
                out.push(leaf.text.clone());
            }
        }
    }

    fn compile_var_decl(&mut self, node: &CstNode, out: &mut Vec<Decl>) -> Result<(), String> {
        let mut names = Vec::new();
        if let Some(id_list) = node.child(1) {
            self.compile_id_list(id_list, &mut names);
        }
        let type_index = match node.child(3) {
            Some(type_node) => self.compile_type(type_node)?,
            None => 0,
        };
        let type_spec = self.type_def(type_index);
        let line = node.line_of();
        for name in names {
            if self.defined_here(&name) {
                return Err(self.fail_at(line, &format!("同名重复定义：{}", name)));
            }
            let mangled = self.mangled(&name);
            let mut symbol = Symbol {
                type_index,
                mangled: mangled.clone(),
                ..Symbol::default()
            };
            let mut decl = Decl {
                name: mangled,
                line,
                ..Decl::default()
            };
            if type_spec.kind == 3 {
                symbol.kind = 4;
                symbol.struct_name = type_spec.struct_name.clone();
                decl.kind = DeclKind::StructVar;
                decl.struct_name = type_spec.struct_name.clone();
            } else {
                symbol.kind = 1;
                decl.kind = DeclKind::Var;
                decl.is_float = type_spec.kind == 1;
            }
            self.insert_symbol(name, symbol);
            out.push(decl);
        }
        Ok(())
    }

    fn compile_str_decl(&mut self, node: &CstNode, out: &mut Vec<Decl>) -> Result<(), String> {
        let mut names = Vec::new();
        if let Some(id_list) = node.child(1) {
            self.compile_id_list(id_list, &mut names);
        }
        let line = node.line_of();
        for name in names {
            if self.defined_here(&name) {
                return Err(self.fail_at(line, &format!("同名重复定义：{}", name)));
            }
            let mangled = self.mangled(&name);
            let symbol = Symbol {
                kind: 3,
                type_index: 2,
                mangled: mangled.clone(),
                ..Symbol::default()
            };
            self.insert_symbol(name, symbol);
            out.push(Decl {
                kind: DeclKind::Str,
                name: mangled,
                line,
                ..Decl::default()
            });
        }
        Ok(())
    }

    fn compile_array_decl(&mut self, node: &CstNode, out: &mut Vec<Decl>) -> Result<(), String> {
        let name = node
            .child(1)
            .map(|leaf| leaf.text.clone())
            .unwrap_or_default();
        let line = node.line_of();
        let length_expr = match node.child(3) {
            Some(expr_node) => self.compile_expr(expr_node)?.expr,
            None => Expr::default(),
        };
        let length = match const_eval(&length_expr) {
            Ok(value) => value,
            Err(Some(err)) => return Err(self.fail(err)),
            Err(None) => {
                return Err(self.fail_at(line, &format!("数组 {} 的长度要是整数常量", name)))
            }
        };
        if length <= 0 {
            return Err(self.fail_at(line, &format!("数组 {} 的长度要大于 0", name)));
        }
        if self.defined_here(&name) {
            return Err(self.fail_at(line, &format!("同名重复定义：{}", name)));
        }
        let type_index = match node.child(6) {
            Some(type_node) => self.compile_type(type_node)?,
            None => 0,
        };
        let type_spec = self.type_def(type_index);
        let mangled = self.mangled(&name);
        let mut symbol = Symbol {
            type_index,
            mangled: mangled.clone(),
            ..Symbol::default()
        };
        let mut decl = Decl {
            name: mangled,
            length,
            line,
            ..Decl::default()
        };
        if type_spec.kind == 3 {
            symbol.kind = 5;
            symbol.struct_name = type_spec.struct_name.clone();
            decl.kind = DeclKind::StructArray;
            decl.struct_name = type_spec.struct_name;
        } else {
            symbol.kind = 2;
            decl.kind = DeclKind::Array;
            decl.is_float = type_spec.kind == 1;
        }
        self.insert_symbol(name, symbol);
        out.push(decl);
        Ok(())
    }

    fn compile_ref_decl(&mut self, node: &CstNode) -> Result<(), String> {
        let name = node
            .child(1)
            .map(|leaf| leaf.text.clone())
            .unwrap_or_default();
        let line = node.line_of();
        if self.defined_here(&name) {
            return Err(self.fail_at(line, &format!("同名重复定义：{}", name)));
        }
        let place = match node.child(3) {
            Some(designator) => self.compile_designator(designator)?,
            None => Place::default(),
        };
        if !place.writable || place.expr.is_none() {
            return Err(self.fail_at(line, &format!("引用的目标要能读写：{}", name)));
        }
        let symbol = Symbol {
            kind: 7,
            type_index: place.type_index,
            mangled: self.mangled(&name),
            ref_target: place.expr,
            ..Symbol::default()
        };
        self.insert_symbol(name, symbol);
        Ok(())
    }

    fn compile_proc_decl(&mut self, node: &CstNode, out: &mut Vec<Decl>) -> Result<(), String> {
        let head = node.child(0);
        let name = head
            .and_then(|item| item.child(1))
            .map(|leaf| leaf.text.clone())
            .unwrap_or_default();
        let line = head.map(|item| item.line_of()).unwrap_or(0);
        if self.defined_here(&name) {
            return Err(self.fail_at(line, &format!("同名重复定义：{}", name)));
        }
        let mangled = self.mangled(&name);
        let symbol = Symbol {
            kind: 6,
            mangled: mangled.clone(),
            ..Symbol::default()
        };
        self.insert_symbol(name, symbol);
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
        let mut decls = Vec::new();
        let mut body = Vec::new();
        let result = match node.child(1) {
            Some(block) => self.compile_block(block, &mut decls, &mut body),
            None => Ok(()),
        };
        let label_result = if result.is_ok() {
            self.check_labels()
        } else {
            Ok(())
        };
        decl.decls = decls;
        decl.body = body;
        self.scopes.pop();
        self.prefix = saved_prefix;
        self.labels = saved_labels;
        self.gotos = saved_gotos;
        result?;
        label_result?;
        out.push(decl);
        Ok(())
    }

    fn compile_stmts(&mut self, node: &CstNode, out: &mut Vec<Stmt>) -> Result<(), String> {
        if node.children.is_empty() {
            return Ok(());
        }
        if node.children.len() == 1 {
            if let Some(stmt) = node.child(0) {
                if stmt.is_terminal() {
                    return Ok(()); // `stmts SEMI`
                }
                out.push(self.compile_stmt(stmt)?);
            }
        } else {
            if let Some(head) = node.child(0) {
                self.compile_stmts(head, out)?;
            }
            if let Some(stmt) = node.child(1) {
                if !stmt.is_terminal() {
                    out.push(self.compile_stmt(stmt)?);
                }
            }
        }
        Ok(())
    }

    fn compile_block_stmt(&mut self, node: &CstNode) -> Result<Stmt, String> {
        let mut body = Vec::new();
        if let Some(stmts) = node.child(1) {
            self.compile_stmts(stmts, &mut body)?;
        }
        Ok(Stmt {
            kind: StmtKind::Block,
            body,
            ..Stmt::default()
        })
    }

    fn compile_stmt(&mut self, node: &CstNode) -> Result<Stmt, String> {
        let mut stmt = Stmt {
            line: node.line_of(),
            ..Stmt::default()
        };
        let head = node.child(0).map(|item| item.name.as_str()).unwrap_or("");
        match head {
            "designator" => {
                let place = self.compile_designator(node.child(0).unwrap_or(node))?;
                let value = match node.child(2) {
                    Some(expr_node) => self.compile_expr(expr_node)?,
                    None => ExprResult {
                        expr: Expr::default(),
                        place: None,
                    },
                };
                let line = stmt.line;
                self.make_assign(&mut stmt, place, value, line)?;
                Ok(stmt)
            }
            "WRITE" => {
                stmt.kind = StmtKind::Write;
                let value = match node.child(1) {
                    Some(expr_node) => self.compile_expr(expr_node)?.expr,
                    None => Expr::default(),
                };
                stmt.args.push(value);
                Ok(stmt)
            }
            "IF" => {
                stmt.kind = StmtKind::If;
                let cond = match node.child(1) {
                    Some(expr_node) => self.compile_expr(expr_node)?.expr,
                    None => Expr::default(),
                };
                stmt.args.push(cond);
                if let Some(then_node) = node.child(3) {
                    stmt.body.push(self.compile_block_stmt(then_node)?);
                }
                if node.children.len() >= 6 {
                    if let Some(else_node) = node.child(5) {
                        stmt.otherwise = Some(Box::new(self.compile_block_stmt(else_node)?));
                    }
                }
                Ok(stmt)
            }
            "WHILE" => {
                stmt.kind = StmtKind::While;
                let cond = match node.child(1) {
                    Some(expr_node) => self.compile_expr(expr_node)?.expr,
                    None => Expr::default(),
                };
                stmt.args.push(cond);
                if let Some(body_node) = node.child(3) {
                    stmt.body.push(self.compile_block_stmt(body_node)?);
                }
                Ok(stmt)
            }
            "FOR" => {
                stmt.kind = StmtKind::For;
                let name = node
                    .child(1)
                    .map(|leaf| leaf.text.clone())
                    .unwrap_or_default();
                let down = node
                    .child(4)
                    .map(|leaf| leaf.name == "DOWNTO")
                    .unwrap_or(false);
                stmt.down = down;
                let symbol = self.lookup(&name).cloned();
                let valid = matches!(&symbol, Some(sym) if sym.kind == 1);
                if !valid {
                    return Err(
                        self.fail_at(stmt.line, &format!("for 的循环变量要是普通变量：{}", name))
                    );
                }
                if let Some(sym) = symbol {
                    stmt.target = Some(Expr {
                        kind: ExprKind::Var,
                        text: sym.mangled,
                        is_float: self.is_float(sym.type_index),
                        line: stmt.line,
                        ..Expr::default()
                    });
                }
                let from = match node.child(3) {
                    Some(expr_node) => self.compile_expr(expr_node)?.expr,
                    None => Expr::default(),
                };
                let to = match node.child(5) {
                    Some(expr_node) => self.compile_expr(expr_node)?.expr,
                    None => Expr::default(),
                };
                stmt.args.push(from);
                stmt.args.push(to);
                if let Some(body_node) = node.child(7) {
                    stmt.body.push(self.compile_block_stmt(body_node)?);
                }
                Ok(stmt)
            }
            "GOTO" => {
                stmt.kind = StmtKind::Goto;
                stmt.name = node
                    .child(1)
                    .map(|leaf| leaf.text.clone())
                    .unwrap_or_default();
                self.gotos.push((stmt.name.clone(), stmt.line));
                Ok(stmt)
            }
            "LABEL" => {
                stmt.kind = StmtKind::Label;
                let name = node
                    .child(1)
                    .map(|leaf| leaf.text.clone())
                    .unwrap_or_default();
                if self.labels.iter().any(|(declared, _)| declared == &name) {
                    return Err(self.fail_at(stmt.line, &format!("标号重复定义：{}", name)));
                }
                self.labels.push((name.clone(), stmt.line));
                stmt.name = name;
                Ok(stmt)
            }
            "CALL" => {
                stmt.kind = StmtKind::Call;
                let name = node
                    .child(1)
                    .map(|leaf| leaf.text.clone())
                    .unwrap_or_default();
                let symbol = self.lookup(&name).cloned();
                match symbol {
                    Some(sym) if sym.kind == 6 => {
                        stmt.name = sym.mangled;
                        Ok(stmt)
                    }
                    _ => Err(self.fail_at(stmt.line, &format!("过程 {} 没有定义", name))),
                }
            }
            "BEGIN" => {
                stmt.kind = StmtKind::Block;
                if let Some(stmts) = node.child(1) {
                    self.compile_stmts(stmts, &mut stmt.body)?;
                }
                Ok(stmt)
            }
            _ => Ok(stmt),
        }
    }

    fn make_assign(
        &mut self,
        stmt: &mut Stmt,
        place: Place,
        value: ExprResult,
        line: i32,
    ) -> Result<(), String> {
        stmt.kind = StmtKind::Assign;
        stmt.line = line;
        stmt.target = place.expr.clone();
        if self.is_struct(place.type_index) {
            // 结构体整体赋值：右值也要是同类型结构体的设计式。
            let from = match value.place {
                Some(from) if self.is_struct(from.type_index) => from,
                _ => {
                    return Err(self.fail_at(
                        line,
                        "结构体只能整体复制另一个同类型结构体（或按字段赋值）",
                    ))
                }
            };
            let target_struct = self.type_def(place.type_index).struct_name;
            if self.type_def(from.type_index).struct_name != target_struct {
                return Err(self.fail_at(line, "结构体整体赋值要同类型"));
            }
            stmt.copy_struct = target_struct;
            if let Some(expr) = from.expr {
                stmt.args.push(expr);
            }
            return Ok(());
        }
        if !place.writable {
            return Err(self.fail_at(line, "这个设计式不能赋值"));
        }
        let target_expr = place.expr.unwrap_or_default();
        if target_expr.is_text != value.expr.is_text {
            return Err(self.fail_at(line, "赋值两边类型不同"));
        }
        if !target_expr.is_text && !target_expr.is_float && value.expr.is_float {
            return Err(self.fail_at(
                line,
                "目标是整数，右值是浮点（要转换请写 int(...)）",
            ));
        }
        stmt.args.push(value.expr);
        Ok(())
    }

    /// 编译 `designator := VARIABLE | designator DOT VARIABLE | designator LBRACK expr RBRACK`。
    fn compile_designator(&mut self, node: &CstNode) -> Result<Place, String> {
        if node.children.len() == 1 {
            return self.make_name(node.child(0), node.line_of());
        }
        let head = node.child(0).map(|item| item.name.as_str()).unwrap_or("");
        match head {
            "designator" => {
                let base = self.compile_designator(node.child(0).unwrap_or(node))?;
                let op = node.child(1).map(|item| item.name.as_str()).unwrap_or("");
                let line = node.line_of();
                if op == "DOT" {
                    let field = node
                        .child(2)
                        .map(|leaf| leaf.text.clone())
                        .unwrap_or_default();
                    self.make_field(base, &field, line)
                } else {
                    let index = match node.child(2) {
                        Some(expr_node) => self.compile_expr(expr_node)?.expr,
                        None => Expr::default(),
                    };
                    self.make_index(base, index, line)
                }
            }
            _ => Ok(Place::default()),
        }
    }

    fn make_name(&mut self, leaf: Option<&CstNode>, line: i32) -> Result<Place, String> {
        let name = leaf.map(|item| item.text.clone()).unwrap_or_default();
        let symbol = match self.lookup(&name).cloned() {
            Some(symbol) => symbol,
            None => {
                return Err(self.fail_at(line, &format!("名字 {} 没有定义", name)));
            }
        };
        if symbol.kind == 0 {
            return Ok(Place {
                expr: Some(make_number(symbol.value, line)),
                type_index: 0,
                writable: false,
            });
        }
        if symbol.kind == 6 {
            return Err(self.fail_at(line, &format!("过程名不能当值用：{}", name)));
        }
        if symbol.kind == 7 {
            return Ok(Place {
                expr: symbol.ref_target.clone(),
                type_index: symbol.type_index,
                writable: true,
            });
        }
        let mut place = Place {
            expr: Some(Expr {
                kind: ExprKind::Var,
                text: symbol.mangled,
                is_float: self.is_float(symbol.type_index),
                is_text: self.is_text(symbol.type_index),
                line,
                ..Expr::default()
            }),
            type_index: symbol.type_index,
            writable: symbol.kind == 1 || symbol.kind == 3,
        };
        if symbol.kind == 4 || symbol.kind == 5 {
            place.writable = false; // 结构体整体要先取字段
        }
        Ok(place)
    }

    fn make_field(&mut self, mut place: Place, field: &str, line: i32) -> Result<Place, String> {
        if !self.is_struct(place.type_index) {
            return Err(self.fail_at(line, &format!("只有结构体才有字段：{}", field)));
        }
        let struct_name = self.type_def(place.type_index).struct_name;
        let def = match self.structs.get(&struct_name) {
            Some(def) => def.clone(),
            None => return Err(self.fail_at(line, &format!("结构体 {} 没有定义", struct_name))),
        };
        let found = match find_field(&def.fields, field) {
            Some(found) => found.clone(),
            None => {
                return Err(self.fail_at(
                    line,
                    &format!("结构体 {} 没有字段 {}", struct_name, field),
                ))
            }
        };
        let leaf = flatten_field_name(field, &found);
        match place.expr.as_mut() {
            Some(Expr {
                kind: ExprKind::Var,
                text,
                ..
            }) => {
                text.push('$');
                text.push_str(&leaf);
            }
            Some(Expr {
                kind: ExprKind::Index,
                args,
                ..
            }) => {
                if let Some(base) = args.first_mut() {
                    base.text.push('$');
                    base.text.push_str(&leaf);
                }
            }
            _ => return Err(self.fail_at(line, &format!("这个设计式不能取字段：{}", field))),
        }
        if found.kind == TypeKind::Struct {
            place.type_index = self.add_type(3, found.struct_name);
            place.writable = false;
        } else {
            place.type_index = self.add_type(
                if found.kind == TypeKind::Float { 1 } else { 0 },
                String::new(),
            );
            place.writable = true;
            if let Some(expr) = place.expr.as_mut() {
                expr.is_float = found.kind == TypeKind::Float;
                expr.is_text = false;
            }
        }
        Ok(place)
    }

    fn make_index(&mut self, place: Place, index: Expr, line: i32) -> Result<Place, String> {
        if index.is_text || index.is_float {
            return Err(self.fail_at(line, "数组下标要是整数"));
        }
        let base = match place.expr.as_ref() {
            Some(expr) if expr.kind == ExprKind::Var => expr.text.clone(),
            _ => return Err(self.fail_at(line, "下标要写在数组上")),
        };
        let is_float = self.is_float(place.type_index);
        let base_node = Expr {
            kind: ExprKind::Var,
            text: base,
            is_float,
            line,
            ..Expr::default()
        };
        let node = Expr {
            kind: ExprKind::Index,
            is_float,
            line,
            args: vec![base_node, index],
            ..Expr::default()
        };
        Ok(Place {
            expr: Some(node),
            type_index: place.type_index,
            writable: !self.is_struct(place.type_index),
        })
    }

    /// 编译表达式，同时保留"直接来自设计式"的信息（用于结构体整体赋值）。
    fn compile_expr(&mut self, node: &CstNode) -> Result<ExprResult, String> {
        if node.children.len() == 1 {
            let leaf = node.child(0).unwrap_or(node);
            match leaf.name.as_str() {
                "NUMBER" | "DECIMAL" => {
                    let text = &leaf.text;
                    let line = leaf.line_of();
                    let expr = if leaf.name == "DECIMAL" || text.contains('.') {
                        make_float(text.parse::<f64>().unwrap_or(0.0), line)
                    } else {
                        make_number(text.parse::<i64>().unwrap_or(0), line)
                    };
                    return Ok(ExprResult {
                        expr,
                        place: None,
                    });
                }
                "STRING" => {
                    return Ok(ExprResult {
                        expr: Expr {
                            kind: ExprKind::Text,
                            text: leaf.text.clone(),
                            is_text: true,
                            line: leaf.line_of(),
                            ..Expr::default()
                        },
                        place: None,
                    });
                }
                "designator" => {
                    let place = self.compile_designator(leaf)?;
                    return Ok(ExprResult {
                        expr: place.expr.clone().unwrap_or_default(),
                        place: Some(place),
                    });
                }
                "expr" => return self.compile_expr(leaf),
                _ => {}
            }
        }
        if node.children.len() == 2 {
            let op_leaf = node.child(0).unwrap_or(node);
            let inner = match node.child(1) {
                Some(item) => self.compile_expr(item)?,
                None => ExprResult {
                    expr: Expr::default(),
                    place: None,
                },
            };
            let line = op_leaf.line_of();
            let op = match op_leaf.name.as_str() {
                "MINUS" => "neg",
                "NOT" => "not",
                _ => "neg",
            };
            if inner.expr.is_text {
                return Err(self.fail_at(line, &format!("{} 不能用在字符串上", op)));
            }
            return Ok(ExprResult {
                expr: Expr {
                    kind: ExprKind::Unary,
                    op: op.to_string(),
                    line,
                    is_float: inner.expr.is_float,
                    args: vec![inner.expr],
                    ..Expr::default()
                },
                place: None,
            });
        }
        if node.children.len() == 3 {
            // `( expr )`：透传内部表达式及其设计式来源。
            if node.child(0).map(|item| item.name.as_str()) == Some("LPAREN") {
                if let Some(inner) = node.child(1) {
                    return self.compile_expr(inner);
                }
            }
        }
        if node.children.len() == 4 {
            let head = node.child(0).map(|item| item.name.as_str()).unwrap_or("");
            if head == "INT" || head == "FLOAT" {
                let target = head.to_ascii_lowercase();
                let inner = match node.child(2) {
                    Some(item) => self.compile_expr(item)?,
                    None => ExprResult {
                        expr: Expr::default(),
                        place: None,
                    },
                };
                let line = node.child(0).map(|item| item.line_of()).unwrap_or(0);
                if inner.expr.is_text {
                    return Err(self.fail_at(line, &format!("{}(...) 不能用在字符串上", target)));
                }
                return Ok(ExprResult {
                    expr: Expr {
                        kind: ExprKind::Convert,
                        text: target.clone(),
                        is_float: target == "float",
                        line,
                        args: vec![inner.expr],
                        ..Expr::default()
                    },
                    place: None,
                });
            }
        }
        // 二元运算：`expr OP expr`
        let left = match node.child(0) {
            Some(item) => self.compile_expr(item)?,
            None => ExprResult {
                expr: Expr::default(),
                place: None,
            },
        };
        let right = match node.child(2) {
            Some(item) => self.compile_expr(item)?,
            None => ExprResult {
                expr: Expr::default(),
                place: None,
            },
        };
        let op = node
            .child(1)
            .map(|item| item.text.clone())
            .unwrap_or_default();
        let line = left.expr.line;
        let is_text = left.expr.is_text || right.expr.is_text;
        if is_text {
            if op != "+" {
                return Err(self.fail_at(line, "字符串只支持 +（拼接）"));
            }
            if !left.expr.is_text || !right.expr.is_text {
                return Err(self.fail_at(line, "字符串拼接的两边都要是字符串"));
            }
        }
        if !is_text && op == "%" && (left.expr.is_float || right.expr.is_float) {
            return Err(self.fail_at(line, "% 只支持整数"));
        }
        Ok(ExprResult {
            expr: Expr {
                kind: ExprKind::Binary,
                op,
                line,
                is_text,
                is_float: !is_text && (left.expr.is_float || right.expr.is_float),
                args: vec![left.expr, right.expr],
                ..Expr::default()
            },
            place: None,
        })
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
            out.push('$');
        }
        out.push_str(&flatten_field_name(&format!("{}${}", name, sub.name), sub));
    }
    out
}

fn find_field<'a>(fields: &'a [Field], name: &str) -> Option<&'a Field> {
    fields.iter().find(|field| field.name == name)
}

/// 常量求值：声明里的数组长度、const 初值。
///
/// `Err(Some(msg))` 表示除数是常量 0（原语义动作会先记下这条错误），
/// `Err(None)` 表示不是整数常量表达式。
fn const_eval(expr: &Expr) -> Result<i64, Option<String>> {
    match expr.kind {
        ExprKind::Number => Ok(expr.number),
        ExprKind::Unary => {
            let first = expr.args.first().ok_or(None)?;
            let inner = const_eval(first)?;
            Ok(if expr.op == "neg" {
                inner.saturating_neg()
            } else if inner == 0 {
                1
            } else {
                0
            })
        }
        ExprKind::Binary => {
            let left = expr.args.first().ok_or(None)?;
            let right = expr.args.get(1).ok_or(None)?;
            let a = const_eval(left)?;
            let b = const_eval(right)?;
            match expr.op.as_str() {
                "+" => Ok(a.saturating_add(b)),
                "-" => Ok(a.saturating_sub(b)),
                "*" => Ok(a.saturating_mul(b)),
                "%" => a.checked_rem(b).ok_or(None),
                "/" => {
                    if b == 0 {
                        Err(Some(line_error(expr.line, "除数是常量 0")))
                    } else {
                        a.checked_div(b).ok_or(None)
                    }
                }
                _ => Err(None),
            }
        }
        _ => Err(None),
    }
}

/// 从 CST 根编译：建 AST 与符号表 → 三趟简化 → 目标机汇编。
///
/// # Errors
///
/// 语法树含语义错误（未定义名字、重复定义、类型不符、标号缺失、常量除零）时返回中文说明。
pub fn compile_tree(root: &CstNode) -> Result<CompileResult, String> {
    let mut semantic = Semantic::new();
    let program = semantic.compile_program(root)?;
    let mut out = CompileResult {
        program,
        ..CompileResult::default()
    };
    simplify::simplify(&mut out.program, Some(&mut out.stats))?;
    codegen::generate(&out.program, &mut out.code)?;
    out.stats.peephole = codegen::peephole_lines(&mut out.code.lines);
    out.code.asm_text = codegen::join_lines(&out.code.lines);
    out.ok = true;
    Ok(out)
}

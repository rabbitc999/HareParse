//! 代码生成器：语法树 → 栈式目标机汇编（一条指令一个栈动作）。
//!
//! 对应原先 `codegen.cpp`。没有寄存器分配、没有活跃分析——表达式一律走后缀式压栈，
//! 指令流上的窥孔负责把"算了等于没算"的相邻两条删掉。这就是这一版的取舍：**简化代替优化**。

use crate::ast::{
    CodegenResult, CompileResult, Decl, DeclKind, Expr, ExprKind, Field, Program, Stmt, StmtKind,
    TypeKind,
};
use crate::detail::format_float;

/// 代码生成器内部状态。
struct Generator {
    out: CodegenResult,
    program: Option<Program>,
    label_serial: usize,
    temp_serial: usize,
    error: Option<String>,
}

impl Generator {
    fn new(program: &Program) -> Self {
        Generator {
            out: CodegenResult::default(),
            program: Some(program.clone()),
            label_serial: 0,
            temp_serial: 0,
            error: None,
        }
    }

    fn emit(&mut self, line: String) {
        self.out.lines.push(line);
    }

    fn fail(&mut self, what: &str) -> String {
        let message = what.to_string();
        if self.error.is_none() {
            self.error = Some(message.clone());
        }
        message
    }

    fn new_label(&mut self, tag: &str) -> String {
        let serial = self.label_serial;
        self.label_serial = self.label_serial.saturating_add(1);
        format!("L_{}{}", tag, serial)
    }

    /// 字符串常量去重：同样的文本只留一份，代码里引 `sN`。
    fn string_label(&mut self, text: &str) -> String {
        if let Some(index) = self.out.strings.iter().position(|item| item == text) {
            return format!("s{}", index);
        }
        self.out.strings.push(text.to_string());
        format!("s{}", self.out.strings.len().saturating_sub(1))
    }

    /// 汇编里的字符串字面量（带引号与转义）。
    fn quote(text: &str) -> String {
        let mut out = String::from("\"");
        for c in text.chars() {
            if c == '"' || c == '\\' {
                out.push('\\');
            }
            if c == '\n' {
                out.push_str("\\n");
                continue;
            }
            out.push(c);
        }
        out.push('"');
        out
    }

    fn collect_strings(&mut self, program: &Program) {
        self.walk_stmts(&program.body);
        for decl in &program.decls {
            self.collect_decl(decl);
        }
    }

    fn collect_decl(&mut self, decl: &Decl) {
        self.walk_stmts(&decl.body);
        for inner in &decl.decls {
            self.collect_decl(inner);
        }
    }

    fn walk_stmts(&mut self, stmts: &[Stmt]) {
        for stmt in stmts {
            for expr in &stmt.args {
                self.walk_expr(expr);
            }
            if let Some(target) = &stmt.target {
                self.walk_expr(target);
            }
            self.walk_stmts(&stmt.body);
            if let Some(otherwise) = &stmt.otherwise {
                self.walk_stmts(std::slice::from_ref(otherwise));
            }
        }
    }

    fn walk_expr(&mut self, expr: &Expr) {
        if expr.kind == ExprKind::Text {
            let label = self.string_label(&expr.text);
            drop(label);
        }
        for child in &expr.args {
            self.walk_expr(child);
        }
    }

    /// 生成整棵程序：先数据段（字符串常量），再各过程，最后主程序。
    fn run(&mut self) -> Result<(), String> {
        let program = self.program.clone().unwrap_or_default();
        self.collect_strings(&program);
        self.emit(".data".to_string());
        let strings = self.out.strings.clone();
        for (i, text) in strings.iter().enumerate() {
            self.emit(format!("s{}: .str {}", i, Self::quote(text)));
        }
        self.emit(".text".to_string());
        self.emit_procs(&program.decls)?;
        self.emit("p_main:".to_string());
        self.emit_scope(&program.decls);
        self.emit_stmts(&program.body)?;
        self.emit("halt".to_string());
        Ok(())
    }

    /// 过程：先发里层的过程（声明顺序），再发自己那一段。
    fn emit_procs(&mut self, decls: &[Decl]) -> Result<(), String> {
        for decl in decls {
            if decl.kind != DeclKind::Proc {
                continue;
            }
            self.emit_procs(&decl.decls)?;
            self.emit(format!("p_{}:", decl.name));
            self.emit_scope(&decl.decls);
            self.emit_stmts(&decl.body)?;
            self.emit("ret".to_string());
        }
        Ok(())
    }

    /// 进过程时的声明：变量给初值、字符串给空串、数组开格子。
    fn emit_scope(&mut self, decls: &[Decl]) {
        for decl in decls {
            match decl.kind {
                DeclKind::Var => {
                    self.emit(if decl.is_float {
                        "pushf 0".to_string()
                    } else {
                        "push 0".to_string()
                    });
                    self.emit(format!("decl {}", decl.name));
                }
                DeclKind::Str => {
                    self.emit("pushs \"\"".to_string());
                    self.emit(format!("decl {}", decl.name));
                }
                DeclKind::Array => {
                    self.emit(format!("decla {} {}", decl.name, decl.length));
                }
                DeclKind::StructVar => {
                    // 结构体变量：每个字段一个变量（`main$p$x`）。
                    let leaves = self.struct_leaves(&decl.struct_name);
                    for (leaf, is_float) in leaves {
                        self.emit(if is_float {
                            "pushf 0".to_string()
                        } else {
                            "push 0".to_string()
                        });
                        self.emit(format!("decl {}${}", decl.name, leaf));
                    }
                }
                DeclKind::StructArray => {
                    // 结构体数组：每个字段一条数组（`main$pts$x`）。
                    let leaves = self.struct_leaves(&decl.struct_name);
                    for (leaf, _) in leaves {
                        self.emit(format!("decla {}${} {}", decl.name, leaf, decl.length));
                    }
                }
                DeclKind::Const | DeclKind::Proc => {}
            }
        }
    }

    /// 结构体字段表 → 扁平叶子表（嵌套结构体展开成 `名字$子名字`）。
    fn flatten_fields(prefix: &str, fields: &[Field], out: &mut Vec<(String, bool)>) {
        for field in fields {
            let name = if prefix.is_empty() {
                field.name.clone()
            } else {
                format!("{}${}", prefix, field.name)
            };
            if !field.subs.is_empty() {
                Self::flatten_fields(&name, &field.subs, out);
                continue;
            }
            out.push((name, field.kind == TypeKind::Float));
        }
    }

    /// 找一个结构体声明的字段叶子表（找不到就空表）。
    fn struct_leaves(&self, struct_name: &str) -> Vec<(String, bool)> {
        let mut out = Vec::new();
        if let Some(program) = &self.program {
            if let Some(def) = program.structs.iter().find(|def| def.name == struct_name) {
                Self::flatten_fields("", &def.fields, &mut out);
            }
        }
        out
    }

    fn emit_stmts(&mut self, stmts: &[Stmt]) -> Result<(), String> {
        for stmt in stmts {
            self.emit_stmt(stmt)?;
        }
        Ok(())
    }

    fn emit_stmt(&mut self, stmt: &Stmt) -> Result<(), String> {
        match stmt.kind {
            StmtKind::Block => self.emit_stmts(&stmt.body),
            StmtKind::Assign => {
                if !stmt.copy_struct.is_empty() {
                    // 结构体整体赋值 = 逐字段复制。
                    let source = stmt
                        .args
                        .first()
                        .map(struct_name_of)
                        .unwrap_or_default();
                    let target = stmt
                        .target
                        .as_ref()
                        .map(struct_name_of)
                        .unwrap_or_default();
                    if source.is_empty() || target.is_empty() {
                        return Err(self.fail("结构体整体复制要写成名字路径"));
                    }
                    let leaves = self.struct_leaves(&stmt.copy_struct);
                    for (leaf, _) in leaves {
                        self.emit(format!("load {}${}", source, leaf));
                        self.emit(format!("store {}${}", target, leaf));
                    }
                    return Ok(());
                }
                let value = stmt.args.first().cloned().unwrap_or_default();
                self.emit_expr(&value)?;
                match stmt.target.as_ref() {
                    Some(Expr {
                        kind: ExprKind::Var,
                        text,
                        ..
                    }) => {
                        self.emit(format!("store {}", text));
                        Ok(())
                    }
                    Some(target) => {
                        // 数组元素：值先压、下标后压（astore 先弹下标、再弹值）。
                        let index = target.args.get(1).cloned().unwrap_or_default();
                        self.emit_expr(&index)?;
                        let base = target
                            .args
                            .first()
                            .map(|item| item.text.as_str())
                            .unwrap_or("");
                        self.emit(format!("astore {}", base));
                        Ok(())
                    }
                    None => Err(self.fail("空表达式")),
                }
            }
            StmtKind::Write => {
                let value = stmt.args.first().cloned().unwrap_or_default();
                self.emit_expr(&value)?;
                self.emit("write".to_string());
                Ok(())
            }
            StmtKind::If => {
                let cond = stmt.args.first().cloned().unwrap_or_default();
                self.emit_expr(&cond)?;
                let else_label = self.new_label("else");
                let end_label = self.new_label("endif");
                self.emit(format!("jz {}", else_label));
                self.emit_stmts(&stmt.body)?;
                self.emit(format!("jmp {}", end_label));
                self.emit(format!("label {}:", else_label));
                if let Some(otherwise) = &stmt.otherwise {
                    self.emit_stmt(otherwise)?;
                }
                self.emit(format!("label {}:", end_label));
                Ok(())
            }
            StmtKind::While => {
                let top = self.new_label("while");
                let end = self.new_label("wend");
                self.emit(format!("label {}:", top));
                let cond = stmt.args.first().cloned().unwrap_or_default();
                self.emit_expr(&cond)?;
                self.emit(format!("jz {}", end));
                self.emit_stmts(&stmt.body)?;
                self.emit(format!("jmp {}", top));
                self.emit(format!("label {}:", end));
                Ok(())
            }
            StmtKind::For => {
                // 终值只求一次，存进隐藏变量；循环体末尾把循环变量 ±1。
                let serial = self.temp_serial;
                self.temp_serial = self.temp_serial.saturating_add(1);
                let limit = format!("__limit{}", serial);
                let to = stmt.args.get(1).cloned().unwrap_or_default();
                self.emit_expr(&to)?;
                self.emit(format!("decl {}", limit)); // decl 会弹掉刚压上去的值并存进这一帧
                let from = stmt.args.first().cloned().unwrap_or_default();
                self.emit_expr(&from)?;
                let target = stmt.target.as_ref().map(|item| item.text.clone()).unwrap_or_default();
                self.emit(format!("store {}", target));
                let top = self.new_label("for");
                let end = self.new_label("fend");
                self.emit(format!("label {}:", top));
                self.emit(format!("load {}", target));
                self.emit(format!("load {}", limit));
                self.emit(if stmt.down { "ge" } else { "le" }.to_string());
                self.emit(format!("jz {}", end));
                self.emit_stmts(&stmt.body)?;
                self.emit(format!("load {}", target));
                self.emit("push 1".to_string());
                self.emit(if stmt.down { "sub" } else { "add" }.to_string());
                self.emit(format!("store {}", target));
                self.emit(format!("jmp {}", top));
                self.emit(format!("label {}:", end));
                Ok(())
            }
            StmtKind::Goto => {
                self.emit(format!("jmp {}", stmt.name));
                Ok(())
            }
            StmtKind::Label => {
                self.emit(format!("label {}:", stmt.name));
                Ok(())
            }
            StmtKind::Call => {
                self.emit(format!("call {}", stmt.name));
                Ok(())
            }
        }
    }

    /// 表达式 → 一段后缀式栈指令。
    fn emit_expr(&mut self, node: &Expr) -> Result<(), String> {
        match node.kind {
            ExprKind::Number => {
                self.emit(format!("push {}", node.number));
                Ok(())
            }
            ExprKind::Float => {
                self.emit(format!("pushf {}", format_float(node.real)));
                Ok(())
            }
            ExprKind::Text => {
                let label = self.string_label(&node.text);
                self.emit(format!("pushs {}", label));
                Ok(())
            }
            ExprKind::Var => {
                self.emit(format!("load {}", node.text));
                Ok(())
            }
            ExprKind::Index => {
                let index = node.args.get(1).cloned().unwrap_or_default();
                self.emit_expr(&index)?;
                let base = node
                    .args
                    .first()
                    .map(|item| item.text.as_str())
                    .unwrap_or("");
                self.emit(format!("aload {}", base));
                Ok(())
            }
            ExprKind::Convert => {
                let inner = node.args.first().cloned().unwrap_or_default();
                self.emit_expr(&inner)?;
                self.emit(if node.text == "float" { "tof" } else { "toi" }.to_string());
                Ok(())
            }
            ExprKind::Unary => {
                let inner = node.args.first().cloned().unwrap_or_default();
                self.emit_expr(&inner)?;
                self.emit(if node.op == "neg" { "neg" } else { "not" }.to_string());
                Ok(())
            }
            ExprKind::Binary => {
                let left = node.args.first().cloned().unwrap_or_default();
                let right = node.args.get(1).cloned().unwrap_or_default();
                self.emit_expr(&left)?;
                self.emit_expr(&right)?;
                self.emit(binary_op(&node.op));
                Ok(())
            }
        }
    }
}

/// 源码运算符 → 目标机助记符（`+` → `add`、`<>` → `ne`…）。
fn binary_op(op: &str) -> String {
    match op {
        "+" => "add".to_string(),
        "-" => "sub".to_string(),
        "*" => "mul".to_string(),
        "/" => "div".to_string(),
        "%" => "mod".to_string(),
        "=" => "eq".to_string(),
        "<>" => "ne".to_string(),
        "<" => "lt".to_string(),
        "<=" => "le".to_string(),
        ">" => "gt".to_string(),
        ">=" => "ge".to_string(),
        _ => op.to_string(), // and / or 同名
    }
}

/// 取一个设计式的"基名"（结构体变量是 `前缀$名字`，数组元素不支持整体复制）。
fn struct_name_of(expr: &Expr) -> String {
    if expr.kind == ExprKind::Var {
        expr.text.clone()
    } else {
        String::new()
    }
}

/// 指令流窥孔：把"算了等于没算"的相邻两条删掉（都保持语义）。
///
/// - `push 0` + `add` / `sub`：加零减零等于没算；
/// - `push 1` + `mul` / `div`：乘一除一等于没算；
/// - `push N` + `drop`：压了马上丢；
/// - `load X` + `store X`：同名的自我赋值。
///
/// 返回删掉的对数。
pub fn peephole_lines(lines: &mut Vec<String>) -> i32 {
    let mut removed = 0;
    let mut out = Vec::with_capacity(lines.len());
    let mut i = 0usize;
    while i < lines.len() {
        let next = lines.get(i + 1);
        if let Some(second) = next {
            let first = &lines[i];
            let identity = (first == "push 0" && (second == "add" || second == "sub"))
                || (first == "push 1" && (second == "mul" || second == "div"));
            let wasted = first.starts_with("push ") && second == "drop";
            let self_store = first.starts_with("load ")
                && first.get(5..).is_some_and(|name| second == &format!("store {}", name));
            if identity || wasted || self_store {
                removed += 1;
                i = i.saturating_add(2);
                continue;
            }
        }
        if let Some(line) = lines.get(i) {
            out.push(line.clone());
        }
        i = i.saturating_add(1);
    }
    *lines = out;
    removed
}

/// 把指令行拼回文本（末尾统一换行）。
pub fn join_lines(lines: &[String]) -> String {
    let mut text = String::new();
    for line in lines {
        text.push_str(line);
        text.push('\n');
    }
    text
}

/// 代码生成：语法树 → 目标机汇编（栈式，一条指令一个栈动作）。
///
/// 约定：每个过程一段 `p_<名字>:`；变量访问是"名字 + 帧"（`load a.i` 从最近的 `i`
/// 那一层的帧里取），所以递归与嵌套作用域不需要显式静态链。
///
/// # Errors
///
/// 生成过程遇到无效语句或表达式时返回中文错误说明。
pub fn generate(program: &Program, out: &mut CodegenResult) -> Result<(), String> {
    *out = CodegenResult::default();
    let mut generator = Generator::new(program);
    generator.run()?;
    out.lines = generator.out.lines;
    out.strings = generator.out.strings;
    out.asm_text = join_lines(&out.lines);
    Ok(())
}

/// 便利函数：源码 → 语法树 → 简化 → 汇编（整条编译流程）。
///
/// # Errors
///
/// 词法、语法、简化或代码生成任一步失败时返回中文错误说明。
pub fn compile(source: &str) -> Result<CompileResult, String> {
    let mut out = CompileResult {
        program: crate::ll1_parser::parse_source(source)?,
        ..CompileResult::default()
    };
    crate::simplify::simplify(&mut out.program, Some(&mut out.stats))?;
    generate(&out.program, &mut out.code)?;
    out.stats.peephole = peephole_lines(&mut out.code.lines); // 窥孔在生成之后
    out.code.asm_text = join_lines(&out.code.lines);
    out.ok = true;
    Ok(out)
}

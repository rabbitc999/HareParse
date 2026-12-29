//! pl0-super 的公共数据结构：词法记号、简化语法树、声明表与编译产物。
//!
//! 这一模块对应原先 `pl0super.hpp` 的接口，但改用 Rust 所有权表达：
//! 表达式与语句的子节点直接按值放进 `Vec`，因此引用展开时天然是一份独立副本，
//! 简化器可以原地修改树而不用担心多个设计式共享同一棵子树。

/// 词法记号种类。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TokKind {
    /// 结束记号。
    #[default]
    End,
    /// 标识符。
    Ident,
    /// 数字字面量（整数或浮点，由 `is_float` 区分）。
    Number,
    /// 字符串字面量（`text` 是去掉引号后的内容）。
    Text,
    /// 关键字。
    Keyword,
    /// 符号（`:=` / `+` / `(` 等）。
    Symbol,
}

/// 一个词法记号。
#[derive(Clone, Debug, Default)]
pub struct Token {
    /// 记号种类。
    pub kind: TokKind,
    /// 词素原文；字符串字面量为去掉引号后的内容。
    pub text: String,
    /// 整数字面量的值。
    pub number: i64,
    /// 浮点字面量的值（`is_float` 为真时有效）。
    pub real: f64,
    /// 这个数字字面量是不是浮点。
    pub is_float: bool,
    /// 行号，用于报错。
    pub line: i32,
}

/// 表达式种类。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ExprKind {
    /// 整数字面量。
    #[default]
    Number,
    /// 浮点字面量。
    Float,
    /// 字符串字面量。
    Text,
    /// 变量（`text` 是扁平化后的名字）。
    Var,
    /// 数组下标：`args[0]` 是数组基名，`args[1]` 是下标。
    Index,
    /// 二元运算（`op` 加 `args[0]`、`args[1]`）。
    Binary,
    /// 一元运算（`op` 加 `args[0]`）。
    Unary,
    /// 类型转换 `int(x)` / `float(x)`（`text` 是目标类型名）。
    Convert,
}

/// 表达式节点。
#[derive(Clone, Debug, Default)]
pub struct Expr {
    /// 节点种类。
    pub kind: ExprKind,
    /// 变量或字符串字面量的文本，以及转换目标类型名。
    pub text: String,
    /// 整数字面量的值。
    pub number: i64,
    /// 浮点字面量的值。
    pub real: f64,
    /// 运算符文本。
    pub op: String,
    /// 子节点（按值持有，避免共享子树）。
    pub args: Vec<Expr>,
    /// 结果是不是字符串。
    pub is_text: bool,
    /// 结果是不是浮点。
    pub is_float: bool,
    /// 行号。
    pub line: i32,
}

/// 语句种类。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum StmtKind {
    /// 赋值：`target` 是 Var / Index，`args[0]` 是右值。
    #[default]
    Assign,
    /// `write 表达式`。
    Write,
    /// `if`：`args[0]` 是条件，`body` 是 then 块，`otherwise` 是 else 块。
    If,
    /// `while`：`args[0]` 是条件，`body` 是循环体。
    While,
    /// `for`：初值与终值在 `args` 中，`target` 是循环变量。
    For,
    /// `goto 标签`。
    Goto,
    /// `label 标签;`。
    Label,
    /// `begin … end`。
    Block,
    /// `call 过程名`。
    Call,
}

/// 语句节点。
#[derive(Clone, Debug, Default)]
pub struct Stmt {
    /// 语句种类。
    pub kind: StmtKind,
    /// 赋值目标或 `for` 的循环变量。
    pub target: Option<Expr>,
    /// 条件、右值或 `for` 的初值与终值。
    pub args: Vec<Expr>,
    /// 语句序列（块、分支体、循环体）。
    pub body: Vec<Stmt>,
    /// `if` 的 else 分支。
    pub otherwise: Option<Box<Stmt>>,
    /// `call` 的过程名或 `goto` / `label` 的标签名。
    pub name: String,
    /// `for` 是不是 `downto`。
    pub down: bool,
    /// 非空表示结构体整体赋值（按字段复制）的结构体名。
    pub copy_struct: String,
    /// 行号。
    pub line: i32,
}

/// 声明的种类。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum DeclKind {
    /// `const N := 10;`。
    Const,
    /// `var i, j: int;`（一条多个名字会展开成多条）。
    #[default]
    Var,
    /// `array a[N]: int;`（一维定长）。
    Array,
    /// `str s;`。
    Str,
    /// `procedure p; 声明… begin … end;`。
    Proc,
    /// 结构体变量（按字段扁平化）。
    StructVar,
    /// 结构体数组（每个字段一条数组）。
    StructArray,
}

/// 字段的类型。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TypeKind {
    /// 整数。
    #[default]
    Int,
    /// 浮点。
    Float,
    /// 字符串。
    Str,
    /// 另一个结构体。
    Struct,
}

/// 一条字段声明。
#[derive(Clone, Debug, Default)]
pub struct Field {
    /// 字段名。
    pub name: String,
    /// 字段类型。
    pub kind: TypeKind,
    /// `kind == Struct` 时的结构体名。
    pub struct_name: String,
    /// 嵌套结构体的字段。
    pub subs: Vec<Field>,
}

/// 一个结构体声明。
#[derive(Clone, Debug, Default)]
pub struct StructDef {
    /// 结构体名。
    pub name: String,
    /// 字段表。
    pub fields: Vec<Field>,
    /// 声明所在行。
    pub line: i32,
}

/// 一条声明。
#[derive(Clone, Debug, Default)]
pub struct Decl {
    /// 声明种类。
    pub kind: DeclKind,
    /// 扁平化后的名字。
    pub name: String,
    /// `Const` 的值。
    pub value: i64,
    /// `Array` 的长度。
    pub length: i64,
    /// `Var` / `Array` 的元素是不是浮点。
    pub is_float: bool,
    /// `StructVar` / `StructArray` 的结构体名。
    pub struct_name: String,
    /// 行号。
    pub line: i32,
    /// `Proc` 自己的声明。
    pub decls: Vec<Decl>,
    /// `Proc` 的体。
    pub body: Vec<Stmt>,
}

/// 一棵程序：`program 名字; 声明… begin 体 end.`。
#[derive(Clone, Debug, Default)]
pub struct Program {
    /// 程序名。
    pub name: String,
    /// 结构体声明表（字段扁平化要用）。
    pub structs: Vec<StructDef>,
    /// 声明表。
    pub decls: Vec<Decl>,
    /// 主程序体。
    pub body: Vec<Stmt>,
}

/// 各趟简化各做了多少次（`--stats` 打印它）。
#[derive(Clone, Copy, Debug, Default)]
pub struct SimplifyStats {
    /// 常量折叠（含字符串拼接与类型转换）。
    pub folded: i32,
    /// 代数化简（`x+0`、`x*1` 等）。
    pub algebra: i32,
    /// 常量条件死分支。
    pub dead_branch: i32,
    /// 窥孔（多余的压栈、自我赋值等）。
    pub peephole: i32,
}

/// 代码生成的产物。
#[derive(Clone, Debug, Default)]
pub struct CodegenResult {
    /// 目标机汇编文本。
    pub asm_text: String,
    /// 拆好的每一行，窥孔直接对它做。
    pub lines: Vec<String>,
    /// 用到的字符串常量（去重）。
    pub strings: Vec<String>,
}

/// 目标机跑一遍的结果。
#[derive(Clone, Debug, Default)]
pub struct VmResult {
    /// 正常跑到 `halt` 为 true。
    pub ok: bool,
    /// 程序打印出来的内容（每个值一行）。
    pub output: String,
    /// 运行时错误（中文）。
    pub error: String,
    /// 执行的指令条数。
    pub steps: i64,
    /// 输出按空白切开的结果（样例套件比对用）。
    pub tokens: Vec<String>,
}

/// 一次完整编译的产物。
#[derive(Clone, Debug, Default)]
pub struct CompileResult {
    /// 是否成功。
    pub ok: bool,
    /// 出错时的中文说明。
    pub error: String,
    /// 简化语法树。
    pub program: Program,
    /// 汇编产物与简化计数。
    pub code: CodegenResult,
    /// 各趟简化计数。
    pub stats: SimplifyStats,
}

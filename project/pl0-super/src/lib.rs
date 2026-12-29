//! pl0-super：PL/0 超集 → 简化 → 栈式目标机汇编 → 目标机执行。
//!
//! 这是零外部依赖的 Rust 库，包含手写 LL(1) 前端（`ll1/`）与共享的简化、代码生成、
//! 目标机和 CST 编译层。生成器产物（`build/`）通过 `%code` 引入本库的模块，
//! 用 CST 遍历复现同一套语义，因此两条前端路径共用同一套后端实现。

/// 公共数据结构：词法记号、简化语法树、声明表与编译产物。
pub mod ast;
/// 内部小工具：关键字表、字符分类、报错格式与浮点打印。
pub mod detail;
/// LL(1) 前端的词法分析器。
#[path = "../ll1/lexer.rs"]
pub mod lexer;
/// LL(1) 手写前端的递归下降语法分析器。
#[path = "../ll1/parser.rs"]
pub mod ll1_parser;
/// 树上简化：常量折叠 / 代数化简 / 死分支。
pub mod simplify;
/// 代码生成：后缀式发射与窥孔。
pub mod codegen;
/// 栈式目标机解释器。
pub mod vm;
/// 命令行入口。
pub mod cli;
/// 具体语法树遍历：供生成器 CST 前端使用。
pub mod cst;

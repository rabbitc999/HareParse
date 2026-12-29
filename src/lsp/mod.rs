//! `.gram` 语言服务器（`HareParse lsp`）。
//!
//! 编辑器侧的全部能力都在这一层：诊断、悬停、补全、跳转定义、文档大纲、语义
//! 高亮、保守格式化、快速修复，以及 VS Code 工作区索引用的 `hareparse/symbolIndex`。
//!
//! # 用法
//!
//! ```text
//! HareParse lsp --stdio            在标准输入输出上跑 LSP（编辑器默认用法）
//! HareParse lsp --check FILE...    直接校验文法，输出 FILE:行:列: 级别: 消息
//! HareParse lsp --version          版本
//! HareParse lsp --help             帮助
//! ```
//!
//! # 模块分工
//!
//! * [`json`] —— 报文用的极简 JSON（对象保序、整数不带小数点）；
//! * [`types`] —— 位置 / 区间 / 诊断 / 悬停 / 补全这些值类型；
//! * [`grammar`] —— `.gram` 的容错扫描与分析（**不含**解析器生成）；
//! * [`server`] —— `Content-Length` 帧、JSON-RPC 分派、命令行入口。
//!
//! 语言服务器与生成器共用同一份文法知识，但走的是两条不同的路：生成器要求输入
//! 完整合法（错了就 `Err`），这里要求「写了一半也能给出有用的提示」，所以
//! [`grammar`] 自带一套容错扫描，不复用 `crate::grammar_loader`。

/// `.gram` 的容错扫描与分析模型（诊断、悬停、补全、语义高亮等）。
pub mod grammar;
/// LSP 报文用的极简 JSON（对象保序、整数不带小数点）。
pub mod json;
/// `Content-Length` 帧、JSON-RPC 分派、命令行入口。
pub mod server;
/// 位置 / 区间 / 诊断 / 悬停 / 补全这些值类型。
pub mod types;

#[cfg(test)]
mod tests;

pub use grammar::GrammarDocument;
pub use server::{frame_message, read_message, run_command_line, run_stdio, Server};

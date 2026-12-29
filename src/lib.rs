//! HareParse 生成器（Rust 重写）。
//!
//! 从 C++ 版逐模块移植：同一套功能、同一套模板、同一套错误语义。
//! 错误处理约定见 [`error`]：用户输入错误一律 `Result<T, Error>`，
//! `panic!` 仅限生成器自身一致性错误的兜底。
//!
//! # 请求路径的错误处理约定
//!
//! 无论是命令行生成请求还是 [`lsp`] 的 JSON-RPC 请求，入口到出口的整条路径
//! 都不允许出现 `unwrap()` / `expect()` / `panic!()`，也不允许用可能越界的
//! 字典下标 `map[key]` 访问外部输入派生的数据：查表改用 `get` 并转成
//! [`error::Error`] 或安全降级，算术与切片先做边界检查。这样畸形文法、异常
//! 参数或半截报文只会得到一条可读诊断，而不会让进程终止。

/// 分析模式枚举与模式／目标语言能力表。
pub mod analysis_mode;
/// 语义动作到 C99 / Rust 代码的翻译。
pub mod action_translator;
/// 文法分析：LL / LR / GLR / DD 的项集、分析表与报告。
pub mod analysis;
/// 模板渲染与分段替换的公共引擎。
pub mod code_gen;
/// C99 目标代码生成。
pub mod code_gen_c99;
/// Rust 目标代码生成。
pub mod code_gen_rust;
/// 命令行参数解析与主流程。
pub mod cli;
/// 命令行帮助文案。
pub mod cli_usage;
/// 控制台编码与输出辅助。
pub mod console;
/// 生成器错误类型与结果别名。
pub mod error;
/// 增量生成缓存。
pub mod generation_cache;
/// 内嵌手册查询。
pub mod manual;
/// 内嵌手册数据。
pub mod manual_data;
/// Mermaid 状态机渲染。
pub mod mermaid;
/// 产物包封装。
pub mod package;
/// 文法类型定义（Token、产生式、优先级等）。
pub mod grammar_types;
/// 多语言提示文案加载。
pub mod i18n;
/// 内嵌多语言提示文案表。
pub mod i18n_messages;
/// `.gram` 加载管线与文件级 include 展开。
pub mod grammar_loader;
/// `.gram` 语法解析器（解析到 [`grammar_types`]）。
pub mod grammar_parser;
/// `.gram` 语言服务器（JSON-RPC 请求处理）。
pub mod lsp;
/// 条件编译预处理（`%if` / `%elif` / `%else` / `%endif`）。
pub mod preprocessor;
/// 示例工程与项目级产物操作。
pub mod project;
/// 正则兼容性检查。
pub mod regex_check;
/// 正则兼容性报告。
pub mod regex_compatibility;
/// 正则 AST、字符类划分与极小 DFA 编译。
pub mod regex_dfa;
/// Unicode 属性区间数据。
pub mod regex_unicode_data;
/// 有序正则虚拟机（含上下文断言）。
pub mod regex_vm;
/// 构建期内嵌的模板文本表。
pub mod templates_data;
/// 模板占位符与分段引擎。
pub mod template_engine;
/// `%token NAME include "csv"` 展开。
pub mod token_dict;
/// 模板读取、路径与字符串通用工具。
pub mod utils;

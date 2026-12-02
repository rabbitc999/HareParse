//! HareParse 生成器（Rust 重写）。
//!
//! 从 C++ 版逐模块移植：同一套功能、同一套模板、同一套错误语义。
//! 错误处理约定见 [`error`]：用户输入错误一律 `Result<T, Error>`，
//! `panic!` 仅限生成器自身一致性错误的兜底。

pub mod analysis_mode;
pub mod action_translator;
pub mod analysis;
pub mod code_gen;
pub mod code_gen_c99;
pub mod code_gen_cpp17;
pub mod code_gen_java;
pub mod code_gen_js;
pub mod cli;
pub mod cli_usage;
pub mod code_gen_lepus;
pub mod console;
pub mod code_gen_narrow;
pub mod error;
pub mod generation_cache;
pub mod manual;
pub mod manual_data;
pub mod mermaid;
pub mod package;
pub mod grammar_types;
pub mod i18n;
pub mod i18n_messages;
pub mod grammar_loader;
pub mod grammar_parser;
pub mod lsp;
pub mod preprocessor;
pub mod project;
pub mod code_gen_python;
pub mod code_gen_go;
pub mod code_gen_csharp;
pub mod code_gen_rust;
pub mod regex_check;
pub mod regex_compatibility;
pub mod regex_dfa;
pub mod regex_unicode_data;
pub mod regex_vm;
pub mod templates_data;
pub mod template_engine;
pub mod token_dict;
pub mod utils;

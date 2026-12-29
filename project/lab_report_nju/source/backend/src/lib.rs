//! 南京大学编译原理实验的 Rust 后端工具链。
//!
//! `core` 是随工程一起复制的四元式后端；`ir` 定义全模块共用的带位数三地址
//! 指令（TT3）；其余模块分别实现数据流分析、SSA、寄存器分配、IR 桥接与
//! 构建器；`pipeline` 把四元式一路走到语义对照。所有公开类型与函数都带
//! 中文文档注释，错误通过 `Result` 返回。

pub mod dataflow;
pub mod ir;
pub mod irbridge;
pub mod irbuild;
pub mod pipeline;
pub mod regalloc;
pub mod ssa;

pub use quad_transfer as core;

/// 工具链版本字符串。
pub const VERSION: &str = "1.0.0";

//! 生成器内部的错误值。
//!
//! 生成器**不 panic**：会失败的函数一律 `Result<T, Error>` 返回，出错时把
//! 说明写进 `Error` 并用 `?` 原样向上传播，调用方立刻向上返回。
//! `panic!` 只允许出现在 [`fatal_internal`]（生成器自身一致性错误的兜底），
//! 用户输入错误一律走 [`Error`]，绝不在那里终止。

use std::fmt;

/// 一条错误：说明文本 + 原文件行号。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Error {
    /// 错误说明
    pub message: String,
    /// 原文件行号（1 起）；0 = 位置未知
    pub line: usize,
}

impl Error {
    /// 构造一条错误。
    pub fn new(message: impl Into<String>, line: usize) -> Self {
        Error { message: message.into(), line }
    }
}

impl fmt::Display for Error {
    /// 格式化错误：无行号时只输出消息，有行号时附上「（第 N 行）」。
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.line == 0 {
            write!(f, "{}", self.message)
        } else {
            write!(f, "{}（第 {} 行）", self.message, self.line)
        }
    }
}

impl std::error::Error for Error {}

/// 生成器统一的结果类型。
pub type Result<T> = std::result::Result<T, Error>;

/// 生成器内部一致性错误的兜底：打印后立即终止（panic）。
///
/// 只用于「按设计不可能发生」的场合：内联模板缺失、分段标记对不上这类
/// 生成器自身的问题。用户输入错误一律走 [`Error`]，绝不在这里终止。
/// 这是整个生成器里唯一允许 panic 的入口。
///
/// # Panics
/// 调用即 panic；请求路径（命令行入口、`lsp` 报文分派及其调用的分析／生成
/// 管线）严禁触达本函数，只由预先校验过的生成器内部装配数据使用。
pub fn fatal_internal(message: &str) -> ! {
    panic!(
        "生成器内部错误：{}\n（这属于生成器自身的问题，不是文法错误；请确认生成器版本与 \
         templates/ 一致，可用 tools/embed_templates.py 重新生成内联表）",
        message
    )
}

/// 对 `Option` 取值，取不到按内部一致性错误终止。
///
/// 只允许用于「按设计不可能为 None」的生成器自身数据；处理用户输入的
/// 代码禁止使用本函数。
#[track_caller]
pub fn expect_internal<T>(value: Option<T>, message: &str) -> T {
    match value {
        Some(v) => v,
        None => fatal_internal(message),
    }
}

/// [`expect_internal`] 的链式形式：`opt.expect_internal("说明")`。
pub trait ExpectInternal<T> {
    /// 取值，取不到按内部一致性错误终止。
    #[track_caller]
    fn expect_internal(self, message: &str) -> T;
}

impl<T> ExpectInternal<T> for Option<T> {
    #[track_caller]
    /// 取出 `Option` 中的值；为 `None` 时按内部错误终止。
    /// # Panics
    /// 值为 `None` 时终止（仅允许用于生成器自身组装错误的场景）。
    fn expect_internal(self, message: &str) -> T {
        expect_internal(self, message)
    }
}

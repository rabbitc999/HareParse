//! main.rs —— 演示入口（Rust，LALR(1)）
//!
//! 由 HareParse 自动生成，请勿手工修改。
//!
//! 文法里写了 `%main` 时，用户正文整段替换内建 demo（外壳不变：文件头注释与
//! `mod` / `use` 都还在；正文通常自己写一个 `fn main()`）。

#![allow(dead_code, non_snake_case, unused_variables, unused_mut)]
#![allow(unused_imports, unused_assignments)]

mod parser;
mod token;

// `parser::*` 让 `%code ... %endcode` 里定义的 pub 项（辅助函数 / 类型）直接可用；
// 显式项优先于 glob，所以这里也保留 `Parser` 的显式导入。
use parser::*;
use token::Token;


/// 从标准输入读一行（读到换行或 EOF 为止，去掉行尾换行）。
fn read_line() -> String
{
    let mut line = String::new();
    let _ = std::io::stdin().read_line(&mut line);
    // 1) 去掉行尾的 \n / \r，兼容 CRLF 与 LF 两种换行。
    while line.ends_with('\n') || line.ends_with('\r')
    {
        line.pop();
    }
    line
}

/// 演示程序入口：读一行输入（到换行或 EOF）后开始解析。
fn main()
{
    // 1) 读取一行输入并打印，便于对照解析结果。
    let input_text = read_line();
    println!("解析输入: {}", input_text);
    // 2) 调用公开解析入口；失败时使用 first() 安全取首条错误，不做下标访问。
    let mut engine = Parser::new();
    if let Err(failure) = engine.run_text(&input_text)
    {
        match failure.first()
        {
            Some(error) => println!(
                "解析失败: code={} line={} column={} message={}",
                error.code, error.line, error.column, error.message
            ),
            None => println!("解析失败: {}", parser::status_name(failure.status)),
        }
        std::process::exit(1);
    }
    // 3) 打印成功信息、%commit 片段与最终解析结果 / 语法树。
    println!("解析成功");

    println!("解析结果: {:?}", engine.result());

    std::process::exit(0);
}


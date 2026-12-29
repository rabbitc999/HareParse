//! main.rs —— 词法模式演示：读标准输入到 EOF，逐个打印 Token 类型（Rust，LEX(词法模式)）
//!
//! 由 HareParse 自动生成，请勿手工修改。
//!
//! 文法里写了 `%main` 时，用户正文整段替换内建 demo（外壳不变）。

#![allow(dead_code, non_snake_case, unused_variables, unused_mut)]
#![allow(unused_imports, unused_assignments)]

mod parser;
mod token;

// `parser::*` 让 `%code ... %endcode` 里定义的 pub 项（辅助函数 / 类型）直接可用。
use parser::*;
use token::Token;


/// 把标准输入整个读进来（读到 EOF）。
fn read_all() -> String
{
    let mut text = String::new();
    let _ = std::io::Read::read_to_string(&mut std::io::stdin(), &mut text);
    text
}

/// 读标准输入到 EOF，逐个打印 Token 的类型与词素。
fn main()
{
    // 1) 读取全部输入并调用词法器；失败时通过 first() 安全读取首条错误。
    let text = read_all();
    let mut lexer = Parser::new();
    let tokens = match lexer.tokenize(&text)
    {
        Ok(tokens) => tokens,
        Err(failure) => {
            match failure.first()
            {
                Some(error) => println!(
                    "词法错误: code={} line={} column={} message={}",
                    error.code, error.line, error.column, error.message
                ),
                None => println!("词法错误: {}", parser::status_name(failure.status)),
            }
            std::process::exit(1);
        }
    };
    // 2) 逐项打印 Token（token_name 对越界类型返回 "INVALID"）。
    for item in &tokens
    {
        println!(
            "{:<12} {:<12} {}:{}",
            Token::token_name(item.kind),
            format!("\"{}\"", item.text),
            item.line,
            item.column
        );
    }
    // 3) 末尾的 TOKEN_END 不计入 Token 数；saturating_sub 防止空列表下溢。
    println!("共 {} 个 Token", tokens.len().saturating_sub(1));
    std::process::exit(0);
}


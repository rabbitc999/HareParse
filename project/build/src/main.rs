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



// ---------- %main（用户正文）----------
// 在 ../pl0-ir/pl0.gram 的第 1144 行
/// 命令行入口：读 PL/0 源文件 → 检查注释 → 生成 CST → 打印三元式。
fn main()
{
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 2
    {
        eprintln!(
            "用法: {} <PL/0 源文件>",
            args.first().map(|item| item.as_str()).unwrap_or("parser_demo")
        );
        std::process::exit(2);
    }
    let path = &args[1];
    let text = match std::fs::read_to_string(path)
    {
        Ok(content) => content,
        Err(_) =>
        {
            eprintln!("打不开文件: {}", path);
            std::process::exit(2);
        }
    };

    // 注释由文法的 %trivia 在词法器里跳过；这里只把「没闭合」报得更清楚。
    if Pl0Compiler::check_comments(&text)
    {
        std::process::exit(1);
    }

    let mut engine = Parser::new();
    match engine.parse_tree(&text)
    {
        Ok(tree) =>
        {
            let mut compiler = Pl0Compiler::new();
            compiler.compile(&tree);
            if compiler.has_error()
            {
                std::process::exit(1);
            }
            compiler.print_ir();
            std::process::exit(0);
        }
        Err(failure) =>
        {
            match failure.first()
            {
                Some(error) => eprintln!(
                    "语法错误: code={} line={} column={} message={}",
                    error.code, error.line, error.column, error.message
                ),
                None => eprintln!("语法错误: {}", status_name(failure.status)),
            }
            std::process::exit(1);
        }
    }
}
// 继续 main.rs 的正文



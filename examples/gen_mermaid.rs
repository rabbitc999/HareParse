//! Mermaid 产物转储工具（与 C++ 版对拍用）。
//!
//! 用法：`gen_mermaid <file.gram> <outdir>`
//! 按文法里的 `%mode` / `%mermaid` 生成 `mermaid/` 下的文件，写到 `<outdir>`
//! 里；把输出与 C++ 版 `--out-dir` 的 `mermaid/` 目录 diff，逐字一致即对拍通过。

use std::fs;
use std::path::Path;
use std::process::ExitCode;

use hareparse::analysis;
use hareparse::grammar_loader::GrammarLoader;
use hareparse::grammar_types::LexSpec;
use hareparse::mermaid::Mermaid;

/// 程序入口。
fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() != 2 {
        eprintln!("用法: gen_mermaid <file.gram> <outdir>");
        return ExitCode::from(2);
    }
    let config = match GrammarLoader::load_grammar_file(&args[0]) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("文法加载失败：{error}");
            return ExitCode::FAILURE;
        }
    };
    let analysis = match analysis::analyze(
        &config.grammar,
        &config.tokens,
        &config.mode,
        Some(&config.priority),
        config.teach,
        config.lookahead,
    ) {
        Ok(result) => result,
        Err(error) => {
            eprintln!("分析失败：{error}");
            return ExitCode::FAILURE;
        }
    };
    let lex_spec = LexSpec {
        regex: config.regex_defs.clone(),
        identifier: config.identifier_pattern.clone(),
        commits: config.commits.clone(),
        token_lex_order: config.token_lex_order.clone(),
        token_aliases: config.token_aliases.clone(),
        post_lex: config.post_lex.clone(),
        post_tokens: config.post_tokens.clone(),
    };
    let files = match Mermaid::project_files(&analysis, &lex_spec, &config.token_defs, config.mermaid)
    {
        Ok(files) => files,
        Err(error) => {
            eprintln!("生成图示失败：{error}");
            return ExitCode::FAILURE;
        }
    };
    let root = Path::new(&args[1]);
    for (name, text) in &files {
        let path = root.join(name);
        if let Some(parent) = path.parent() {
            if let Err(error) = fs::create_dir_all(parent) {
                eprintln!("建目录失败：{error}");
                return ExitCode::FAILURE;
            }
        }
        if let Err(error) = fs::write(&path, text) {
            eprintln!("写文件失败：{error}");
            return ExitCode::FAILURE;
        }
        println!("{name}\t{} 字节", text.len());
    }
    ExitCode::SUCCESS
}

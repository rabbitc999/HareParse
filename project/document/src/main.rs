//! 文档维护工具命令行入口，只使用标准库。

use document::{generator, json};

use std::env;
use std::process::ExitCode;

use generator::{Error, DEFAULT_CONFIG};
use json::Json;

const USAGE: &str = "用法：generate [--config 配置路径] [--check]\n\n\
从 JSON 内容和 Markdown 模板生成文档或更新受管理片段。\n\n\
选项：\n  --config  仓库相对路径的 JSON 配置（默认 project/document/documentation.json）\n  --check   只检查过期文档，不写文件\n  -h, --help  显示帮助信息";

/// 将长选项及其前缀缩写解析为标准选项名和可选的 `=` 值。
fn resolve_option(arg: &str) -> Option<(&'static str, Option<&str>)> {
    if arg == "-h" {
        return Some(("--help", None));
    }
    let rest = arg.strip_prefix("--")?;
    let (name, inline) = match rest.split_once('=') {
        Some((name, value)) => (name, Some(value)),
        None => (rest, None),
    };
    let prefix = format!("--{}", name);
    let matched: Vec<&'static str> = ["--config", "--check", "--help"]
        .into_iter()
        .filter(|option| option.starts_with(&prefix))
        .collect();
    match matched.as_slice() {
        [option] => Some((option, inline)),
        _ => None,
    }
}

/// 解析命令行参数，返回 `None` 表示用户请求帮助。
fn parse_args(args: &[String]) -> Result<Option<(String, bool)>, Error> {
    let mut config: Option<String> = None;
    let mut check = false;
    let mut index = 0;
    if args.first().map(String::as_str) == Some("generate") {
        index = 1;
    }
    while index < args.len() {
        let (option, inline) = match resolve_option(&args[index]) {
            Some(resolved) => resolved,
            None => return Err(Error(format!("无法识别的参数：{}", args[index]))),
        };
        match option {
            "--help" => return Ok(None),
            "--check" => {
                if inline.is_some() {
                    return Err(Error("参数 --check 不接受值".to_string()));
                }
                check = true;
                index += 1;
            }
            "--config" => {
                let value = match inline {
                    Some(value) => value.to_string(),
                    None => {
                        index += 1;
                        match args.get(index) {
                            Some(value) => value.clone(),
                            None => return Err(Error("参数 --config 需要一个值".to_string())),
                        }
                    }
                };
                config = Some(value);
                index += 1;
            }
            _ => return Err(Error(format!("无法识别的参数：{}", args[index]))),
        }
    }
    Ok(Some((config.unwrap_or_else(|| DEFAULT_CONFIG.to_string()), check)))
}

fn run() -> Result<i32, Error> {
    let args: Vec<String> = env::args().skip(1).collect();
    let (config_value, check) = match parse_args(&args)? {
        Some(parsed) => parsed,
        None => {
            println!("{}", USAGE);
            return Ok(0);
        }
    };
    let root = generator::repository_root()?;
    let config = generator::repository_path(&root, &Json::String(config_value))?;
    generator::generate(&root, &config, check)
}

fn main() -> ExitCode {
    match run() {
        Ok(0) => ExitCode::SUCCESS,
        Ok(_) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("文档生成失败：{}", error);
            ExitCode::from(2)
        }
    }
}

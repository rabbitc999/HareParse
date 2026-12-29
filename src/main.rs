//! HareParse 命令行入口。
//!
//! 真正的逻辑在 [`hareparse::cli::run`]：这里只把退出码交给进程。控制台
//! UTF-8 守卫由 `run` 内部构造，保证 `--help` 这类早期输出也是 UTF-8。

fn main() -> std::process::ExitCode {
    let code = hareparse::cli::run();
    std::process::ExitCode::from(code as u8)
}

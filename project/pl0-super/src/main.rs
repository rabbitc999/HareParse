//! pl0-super 的独立可执行入口（手写 LL(1) 前端）。

fn main() {
    std::process::exit(pl0_super::cli::run_cli(pl0_super::codegen::compile));
}

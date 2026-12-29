# PL/0 解析器演示（Rust 工程）

本目录是 PL/0 的 Rust 解析器演示工程，由仓库生成器对 `../pl0-ir/pl0.gram` 执行
`--lang rust` 生成。生成器产出零外部依赖的 `Cargo.toml` 与 `src/parser.rs`、
`src/token.rs`、`src/main.rs`，可直接离线编译，无需 CMake 或 C++ 编译器。

入口语义与原先的 C++17 快照保持一致：`parser_demo <PL/0 源文件>` 接受一个源文件
参数，解析成功时打印三元式，语法错误按「语法错误: code=… line=… column=… message=…」
的格式写到标准错误并返回非零退出码，语义错误同样返回非零退出码。参数个数不对或
文件打不开时返回退出码 2。

目录结构如下。

- `Cargo.toml`、`src/`：由 `../pl0-ir/pl0.gram` 生成的 Rust 工程与入口。
- `Makefile`：在 `build/` 内复制一份 `HareParse.exe` 再调用生成与 `cargo build`，
  并提供 `run`、`check`、`clean` 目标。
- `../pl0-ir/samples/` 与 `../pl0-ir/expected/`：正常样例与期望三元式，
  `../pl0-ir/samples-error/` 与 `../pl0-ir/expected-error/` 为错误样例与期望报错。

## 构建与运行

先在仓库根目录构建生成器，然后执行：

```sh
make -C project/build
project/build/target/debug/parser_demo.exe project/pl0-ir/samples/if_while.pl0
```

Windows 下可执行文件带 `.exe` 后缀，其他平台为 `parser_demo`。`make -C project/build check`
会复用 `project/pl0-ir/check.sh`，用全部 9 个正常样例与 13 个错误样例核对输出与报错首行。
重新生成时只需运行 `make -C project/build generate`。

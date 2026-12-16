# HareParse · 解析器生成器

<img src="image/hareparse-256.png" alt="HareParse 解析器生成器图标" width="120" align="right" />

HareParse 从一份**文法定义文件**（文法文件）生成词法器、解析器和可构建的工程，并附上分析报告。它面向语言前端、
配置格式与教学示例：**四种目标语言**、**十六种分析模式**，C++17 与 Rust 另提供增量 API。
一份文法同时是语法定义与文档——`%token`、`%identifier`、`%trivia` 这些声明就是词法规则，
产生式里点得出关键字、块与命令，而不是靠一个大正则去"提取词素"。

当前只保留四种代码生成目标：C99、C++17、Rust、Python；其他语言后端已移除。
`--lang cpp` 是 `--lang cpp17` 的简写，`--lang report` 只导出分析报告。

[生成器完整手册](doc/11-grammar-usage.md) · [文档导航](doc/README.md) · [English](README.en.md) / [English docs](doc/en/README.md)

## 快速开始

```sh
sh build.sh    # cargo build --release，产物复制到 build/bin/HareParse（Windows 下 .exe）
./build/bin/HareParse --grammar-file example/calculator/calc.gram --mode ielr --lang cpp17 --out-dir build/examples/calc-parser
make -C build/examples/calc-parser
```

Windows 上可执行文件为 `build/bin/HareParse.exe`。默认目标语言是 C++17，默认分析模式是 IELR(1)；
命令行的 `--lang`、`--mode` 可覆盖文法里的 `%lang`、`%mode`。生成目录中有源码、构建文件和
`RESULT.md` 分析报告——状态数、冲突、可解析性都在里面（默认是简化版，要末尾那份完整
报告加 `--full-report`）。文法定义文件的写法与全部命令行选项见
[使用手册](doc/11-grammar-usage.md)。

## 支持的目标语言与分析模式

| 输出 | 支持范围 |
| --- | --- |
| C99 | 13 种模式 |
| C++17（`cpp` / `cpp17`）、Rust、Python | 各 16 种模式 |
| `--lang report` | 只导出分析报告，覆盖全部 16 种模式 |

C++17 / Rust / Python 共用 `--lexer std|dfa`（也可用 `%lexer` 指定）：`dfa` 把等价
ASCII 子集编译成生成期表，产物不依赖原生正则库；C++17 另有 `vm`。

十六种模式包括 LL、LR、GLR、Earley、CYK、递归下降 DD 和仅生成词法器的 `lex`。各模式的准确支持
范围、限制和 C++17 / Rust 增量 API 以[支持矩阵](doc/14-language-mode-support.md)为准。

## 实现结构

| 位置 | 内容 |
| --- | --- |
| [`src/`](src/) | 生成器本体（Rust）：文法读取、各模式前端、代码发射、诊断与报告；`src/lsp/` 是内嵌的文法文件语言服务器 |
| [`templates/`](templates/) | 各目标语言的产物模板（构建期由 `include_str!` 内联） |
| [`example/`](example/) | 示例文法与预期产物 |
| [`vscode/`](vscode/README.md) | 文法文件的编辑器支持（高亮、补全、诊断），语言服务器走内嵌的 `HareParse lsp` |
| `library/` | 与生成器并列的 Rust 库 crate 与文法文件 LSP 示例；原 C++ 库实现已删除 |

实现细节见[架构文档](doc/03-architecture.md)，模式与后端的取舍见[支持矩阵](doc/14-language-mode-support.md)。

## 内嵌语言服务器

同一个可执行文件也是文法文件的语言服务器，VS Code 扩展直接用它：

```sh
HareParse lsp --stdio           # 编辑器用法：Content-Length 帧 + JSON-RPC
HareParse lsp --check 文法文件   # 一次性校验，输出 文件:行:列: 级别: 消息
```

诊断、悬停、补全、跳转定义、文档大纲、语义高亮、保守格式化与快速修复都在里面，
另有 `hareparse/symbolIndex` 供工作区重命名。实现在 [`src/lsp/`](src/lsp/)，
编辑器接入说明见 [`library/lsp/README.md`](library/lsp/README.md)。

## 构建

生成器本体是一个 Rust 工程（`Cargo.toml` + `src/`，`edition 2021`），不依赖任何第三方
crate：模板引擎内置在 `src/template_engine.rs`，同源的独立 crate 见 `library/template`。

```sh
sh build.sh            # cargo build --release，产物复制到 build/bin/HareParse(.exe)
sh build.sh debug      # debug 构建，一样复制到 build/bin/
cargo test             # 单元 + 集成测试（含命令行的逐字对拍用例）
sh ci/run.sh           # 门禁：build --release + test（CI 跑的是同一个脚本）
sh ci/run.sh --lint    # 再加 cargo clippy --all-targets
sh clear.sh --dry-run  # 预览要清理的 target/、build/、tmp/
sh clear.sh            # 清理构建产物与缓存
```

Windows 下用 Git Bash，Linux/macOS 用 POSIX shell。构建入口只做两件事：调 cargo、
把可执行文件复制到 `build/bin/`——VS Code 扩展与发布脚本都从那里取二进制。
模板、中英消息表、离线手册与 Unicode 数据表都已作为**受版本控制的生成文件**提交，
不装 Python 也能直接 `cargo build`；改了 `templates/`、`i18n/messages.tsv` 或
`doc/` 之后再跑对应的 `tools/embed_*.py` / `tools/gen_i18n.py` 重新生成。

新增模块不需要动构建脚本：`src/lib.rs` 里的 `pub mod` 就是全部清单。

## 门禁与打包

本地与 CI 用同一个入口：

```sh
sh ci/run.sh        # 构建生成器 + 全套测试
sh ci/run.sh --lint # 再加 clippy
```

发布产物由 `vscode/tools/embed-compiler.js` 把 `build/bin/HareParse(.exe)` 内嵌进
VS Code 扩展后再打包发布，见 [`doc/22-vscode-workflow.md`](doc/22-vscode-workflow.md)。

## 文档与许可

[仓库文档总览](doc/02-overview.md)汇总所有文档；项目故事见[01 满级文法与一次大扫除](doc/01-gram-legend.md)。
协作与生成物维护规则见 [`AGENTS.md`](AGENTS.md)；许可证见 [`LICENSE`](LICENSE)（MIT）。

## 附属 Rust 库

与生成器并列的 Rust 库——`library/big_number`（任意精度整数）、
`library/stackvm`（栈式虚拟机）、`library/transfer`（四元式后端）、
`library/json`（JSON 解析与模型投射）、`library/preprocess`（预处理器）、
`library/template`（模板引擎）等——原 C++ 实现已删除，各 crate 均可独立构建。

# 13 目标语言、产物与 API（用户手册）

本章记录当前保留的两条代码生成路线：C99 与 Rust；另有
`--lang report` 报告档，只写分析报告，不生成任何代码。其它语言后端已移除。

语言后端实现见 [`07-codegen.md`](07-codegen.md)，产物 API 见
[`08-generated-code.md`](08-generated-code.md)，模式见 [`12-modes.md`](12-modes.md)，
支持矩阵见 [`14-language-mode-support.md`](14-language-mode-support.md)。

## 目标语言与产物

目标语言由三个来源决定，优先级从高到低：

1. 命令行 `--lang {c,rust,report}`；
2. 文法里的 `%lang {c,rust,report}`；
3. 都没有时取默认值 `rust`。

| `--lang` | 产物要点 |
| --- | --- |
| `c` | C99 词法器、解析器、分析表、`Makefile` / `CMakeLists.txt`；公开符号前缀可用 `%prefix` / `--prefix` 改 |
| `rust` | Cargo 工程（`Cargo.toml` + `src/`），只用标准库；模块路径可用 `%package` / `%import` 改；词法器使用生成期 DFA |
| `report` | 只写 `report.txt`（分析报告原文）与 `RESULT.md`，不生成代码 |

报告档在所有模式分岔之前单独走：它不做代码生成、不拷贝 `%copy` 文件，也不写构建脚本。
`%destructor` 这类只约束代码生成的指令在报告档下给出提示后忽略。

## 词法引擎

| 目标 | 可用取值 | 默认 | 说明 |
| --- | --- | --- | --- |
| Rust | 仅 `dfa` | `dfa` | 词法器固定使用生成期 DFA 表，不依赖标准库正则；旧的 `std` / `vm` 已移除 |
| C99 | 内置共享 DFA / VM | — | 由正则兼容性自动选择，没有单独开关 |

唯一的词法引擎入口是 `%lexer dfa` 与命令行 `--lexer dfa`。报告档与 C99 不使用该指令。
Rust 词法中不被 DFA 支持的正则（前瞻、后顾、反向引用等）会在生成期直接报错，不再回退到标准库正则。

## 语言相关指令

| 指令 | 作用目标 | 说明 |
| --- | --- | --- |
| `%prefix` / `--prefix` | C99 | 公开符号前缀，不能以 `Parser` / `PARSER` 开头 |
| `%package` / `%import` / `%class_body` | Rust | 模块路径、`use` 声明与插进实现块的用户正文 |
| `%value_type` / `%union` / `%token <成员>` / `%destructor` | C99 | C 系列语义值模型；Rust 会按边界拒绝或忽略 |

旧的 `%namespace` / `--namespace` / `%class` / `--class` 选项仅为兼容旧脚本而接受，
对新产物不再起作用。

## 产物清单的常见名字

| 文件 | 说明 |
| --- | --- |
| `parser.h` / `parser.c` / `parser_token.*` / `parser_table.c` | C99 产物 |
| `Cargo.toml` / `src/parser.rs` / `src/token.rs` / `src/main.rs` | Rust 产物 |
| `report.txt` | `--lang report` 的分析报告原文 |
| `RESULT.md` | 生成信息、产物清单与使用方法 |
| `.hareparse-manifest` | 产物登记，`clear` 用它做精确清理 |

生成产物由生成器维护，不要手改。要改行为，回到文法文件和 `%code` / `%epilogue` / `%main`。

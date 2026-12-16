# 13 目标语言、产物与 API（用户手册）

本章记录当前保留的四条代码生成路线：C99、C++17、Rust、Python；另有
`--lang report` 报告档，只写分析报告，不生成任何代码。其他语言后端已移除。

语言后端实现见 [`07-codegen.md`](07-codegen.md)，产物 API 见
[`08-generated-code.md`](08-generated-code.md)，模式见 [`12-modes.md`](12-modes.md)，
支持矩阵见 [`14-language-mode-support.md`](14-language-mode-support.md)。

## 目标语言与产物

目标语言由三个来源决定，优先级从高到低：

1. 命令行 `--lang {c,cpp17,cpp,python,rust,report}`；
2. 文法里的 `%lang {c,cpp17,cpp,python,rust,report}`；
3. 都没有时取默认值 `cpp17`。

`cpp` 是 `cpp17` 的简写，二者产出完全相同。

| `--lang` | 产物要点 |
| --- | --- |
| `c` | C99 词法器、解析器、分析表、`Makefile` / `CMakeLists.txt`；公开符号前缀可用 `%prefix` / `--prefix` 改 |
| `cpp17` / `cpp` | C++17 工程（`parser.hpp` / `parser.cpp` / `main.cpp`），命名空间可用 `%namespace` / `--namespace` 改；缺省目标 |
| `python` | `parser.py` + `main.py`，直接运行，无需编译；类名可用 `%class` / `--class` 改 |
| `rust` | Cargo 工程（`Cargo.toml` + `src/`），模块路径可用 `%package` / `%import` 改 |
| `report` | 只写 `report.txt`（分析报告原文）与 `RESULT.md`，不生成代码 |

报告档在所有模式分岔之前单独走：它不做代码生成、不拷贝 `%copy` 文件，也不写构建脚本。
`%cpp_only` / `%class` / `%destructor` 这类只约束代码生成的指令在报告档下给出提示后忽略。

## 词法引擎

| 目标 | 可用取值 | 默认 | 说明 |
| --- | --- | --- | --- |
| C++17 | `--lexer std|dfa|vm` | `std` | `dfa` 用等价 ASCII 子集表，`vm` 走支持预算的有序运行时 |
| Rust | `--lexer std|dfa` | `std` | `dfa` 编成独立 DFA 表，不依赖 `regex` crate |
| Python | `--lexer std|dfa` | `std` | `std` 用标准库 `re`；`dfa` 编成生成期 DFA 表，产物不再依赖 `re` |
| C99 | 内置共享 DFA / VM | — | 由正则兼容性自动选择，没有单独开关 |

唯一的词法引擎入口是 `%lexer std|dfa|vm` 与命令行 `--lexer`（命令行优先）。
`vm` 对 Rust / Python 无意义，回退 `std`；报告档与 C99 不使用该指令。

Python 的 DFA 路径只接受已证明等价的 ASCII 子集；只要有一条
`%token regex` / `%identifier` / `%commit` 不在子集内，整份词法器回退到 `re`，
`--check` 的正则兼容性报告会逐条说明原因。

## 语言相关指令

| 指令 | 作用目标 | 说明 |
| --- | --- | --- |
| `%namespace` / `--namespace` | C++17 | 命名空间名与文件名前缀；C / Python / Rust 下忽略或报错 |
| `%prefix` / `--prefix` | C99 | 公开符号前缀，不能以 `Parser` / `PARSER` 开头 |
| `%class` / `--class` | Python | 解析器类名，缺省 `Parser` |
| `%package` / `%import` / `%class_body` | Rust | 模块路径、`use` 声明与插进实现块的用户正文 |
| `%value_type` / `%union` / `%token <成员>` / `%destructor` | C99 / C++17 | C 系列语义值模型；Python / Rust 会按各自边界拒绝或忽略 |

## 产物清单的常见名字

| 文件 | 说明 |
| --- | --- |
| `parser.h` / `parser.c` / `parser_token.*` / `parser_table.c` | C99 产物 |
| `parser.hpp` / `parser.cpp` / `main.cpp` | C++17 产物 |
| `parser.py` / `main.py` | Python 产物 |
| `Cargo.toml` / `src/parser.rs` / `src/token.rs` / `src/main.rs` | Rust 产物 |
| `report.txt` | `--lang report` 的分析报告原文 |
| `RESULT.md` | 生成信息、产物清单与使用方法 |
| `.hareparse-manifest` | 产物登记，`clear` 用它做精确清理 |

生成产物由生成器维护，不要手改。要改行为，回到文法文件和 `%code` / `%epilogue` / `%main`。

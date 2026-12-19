# 附录 B 模式与目标语言
> **后端状态（2026-12 更新）**：当前代码生成目标只有 C99 / Rust，`report` 只导出分析报告；Rust 词法器固定使用生成期 DFA，不依赖标准库正则 / `regex` crate。本文若仍出现 C++17、Python 或 `--lexer std|vm`，均为已移除后端的历史说明，不代表当前可用能力；以 [13 语言与产物](../13-languages-and-products.md) 和 [14 支持矩阵](../14-language-mode-support.md) 为准。


## 生成模式

| 模式 | 要点 | 适合 |
| --- | --- | --- |
| `ll0` | 不看前瞻，每个非终结符一条产生式 | 极小示例 |
| `ll1` | 1 个 Token 前瞻，需消左递归 | 结构规整的小语言 |
| `llk` | LL(k)，`--lookahead` 指定 k | 需要多看几个 Token 的 LL 文法 |
| `lr0` | 整行归约，无冲突最严格 | 教学 |
| `slr` | 简单 LR，状态表较小 | 简单表达式文法 |
| `slrk` | SLR(k) | 需要 k 前瞻的 SLR |
| `lalr` | 常用默认档，左递归友好 | 多数编程语言子集 |
| `lalrk` | LALR(k) | 需要 k 前瞻的 LALR |
| `lr1` | 规范 LR(1) | LALR 冲突但 LR(1) 能过 |
| `lrk` | LR(k) | 更强前瞻需求 |
| `ielr` | 状态拆分消解 LALR 冲突 | 生成器默认档 |
| `glr` | 保留多个解析分支 | 二义文法、多棵语法树 |
| `earley` | 图表解析，处理广泛文法 | 自然语言式片段 |
| `cyk` | 图表解析 | 与 Earley 对照 |
| `dd` | 递归下降，按声明顺序尝试 | 不建分析表的简单场景 |
| `lex` | 只生成词法器 | 切词任务 |

模式写在 `%mode`，或用 `--mode` 临时覆盖。目标语言对模式的支持范围见[语言与产物](../13-languages-and-products.md)。

## 目标语言

| `--lang` | 产物要点 |
| --- | --- |
| `c` | C99 词法器、解析器、分析表、Makefile / CMakeLists |
| `cpp17` / `cpp` | C++17 工程，默认目标 |
| `python` | `parser.py` + `main.py`，无构建步骤 |
| `rust` | `Cargo.toml` + `src/`，可设 `--lexer std|dfa` |
| `report` | 只导出分析报告与 `RESULT.md`，不生成代码 |

`--lang` 与 `--ui-lang` 独立：前者决定生成什么代码，后者决定诊断和报告用什么语言显示。

## 产物清单的常见名字

| 文件 | 说明 |
| --- | --- |
| `parser.h` / `parser.cpp` | C / C++ 解析入口 |
| `parser_table.c` | LR 分析表（C 目标） |
| `lexer.c` / `lexer.hpp` | 词法器 |
| `parser.py` | Python 词法器与解析器 |
| `src/parser.rs` | Rust 解析器 |
| `RESULT.md` | 生成信息、产物清单与使用方法 |
| `<文法名>.analysis.md` | 分析报告 |
| `.hareparse-manifest` | 产物登记，`clear` 用它做精确清理 |

生成产物由生成器维护，不要手改。要改行为，回到文法文件和 `%code` / `%epilogue` / `%main`。

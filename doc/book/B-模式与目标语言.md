# 附录 B 模式与目标语言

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
| `cpp17` | C++17 单头风格工程，默认目标 |
| `python` | `parser.py` + `main.py`，无构建步骤 |
| `csharp` | C# 项目，语义动作按 C# 翻译 |
| `rust` | `Cargo.toml` + `src/`，可设 `--rust-lexer std|dfa` |
| `go` | Go module 风格产物 |
| `java` | 窄后端：无语义动作、`%union`、`%sync`、`%commit`、`%copy` |
| `js` | 窄后端：限制同 Java |
| `lepus` | Lepus 目标，配合 Lepus 编译器 |
| `gram` | 导出档：输入文法、分析报告、`RESULT.md` |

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

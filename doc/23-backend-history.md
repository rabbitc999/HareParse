# 23 目标语言演进说明

> English edition: [23 Backend history](en/23-backend-history.md)

本文集中记录 HareParse 目标语言能力的演进，作为各章节中历史命令、历史示例的统一说明。当前可用能力一律以 [13 目标语言与产物](13-languages-and-products.md) 和 [14 支持矩阵](14-language-mode-support.md) 为准。

## 当前能力

- 代码生成目标：**C99** 与 **Rust** 两种。
- `--lang report` 只导出分析报告，不生成代码。
- Rust 词法器使用生成期 DFA，零外部依赖；`--lexer` 取 `dfa`。
- `%namespace` / `--namespace` 仍可解析，供旧脚本兼容，但不影响当前产物。
- 十六种生成模式、增量 API 的当前范围见 [14 支持矩阵](14-language-mode-support.md)。

## 演进脉络

HareParse 早期以多目标代码生成起步，先后提供过 C99、C++17、Python、C#、Rust、Go、Java、JavaScript/TypeScript 等语言后端，词法引擎也提供过标准库正则与共享 DFA 等多种选择。随着项目收敛，代码生成目标与词法引擎逐步精简到上面列出的当前能力。

这一收敛过程在各章节里留下了一些历史痕迹：

- 部分章节仍保留早期多目标时期的命令行示例与参数写法（例如 `--lang` 的历史取值、`--lexer` 的历史取值、`--class`、`%class`、`%cpp_only`）。这些写法仅用于说明当时的设计，不代表当前可用能力。
- `example/` 与 `project/` 下个别文件名带有历史时期的语言字样，其内容已随当前能力更新。
- `library/` 与 `vendor/` 下的 Rust crate 与早期实现存在逐项对照关系，相关技术报告保留了这种对照，用于说明移植口径。

## 阅读约定

- 需要判断某个指令、参数或模式当前是否可用：查 [13](13-languages-and-products.md) 与 [14](14-language-mode-support.md)，或运行 `HareParse --help`。
- 遇到历史命令示例而不确定是否仍有效：以本文「当前能力」一节为准。
- 词法引擎的当前语义与不支持的正则写法：见 [20 正则兼容性与纯校验](20-regex-compatibility.md)。

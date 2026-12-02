# 生成结果（Rust 产物）

- 文法文件：`tests/gram/lex_rust.gram`
- 生成模式：LEX（只导出词法器，产物里没有解析器）
- 目标语言：`--lang rust`
- crate 名：`parser_demo`

## 产物

- `Cargo.toml`
- `src/parser.rs`
- `src/token.rs`
- `src/main.rs`
- `RESULT.md`

## 位置信息与 %commit

| 内容 | 位置 | 说明 |
| --- | --- | --- |
| `ParserLocation` / `current_location()` | `src/parser.rs` | 当前 lookahead 的位置（行 / 列 1 起，`offset` 是 UTF-8 字节偏移） |
| `ParserCommit` / `commits()` | `src/parser.rs` | `%commit` 收集到的片段（按出现顺序；字段 `line` / `kind` / `text`） |

## 编译与运行

```sh
cargo build
printf '%s\n' '<符合文法的语言>' | cargo run --quiet    # 演示程序从标准输入读一行
```

只当解析库用时：去掉 `src/main.rs`，把 `src/parser.rs` / `src/token.rs` 加进你自己的 crate 当模块用。

## 语义值类型的要求（重要）

Rust 的语义值在分析栈上**按值拷贝**，所以语义值类型要同时满足
`Copy + Default + Debug`：

- 标量（`i64` / `f64` / `bool` / `u8` …）天然满足；
- `%union` 生成的 `ParserValue` 会自带 `#[derive(Clone, Copy, Default, Debug)]`，只要成员类型也满足这三条；
- `String` / `Vec<T>` / `Box<T>` 这类**非 `Copy`** 类型不适用（编译期会报 `the trait bound ... Copy ... is not satisfied`）；
- 用 `%value_type` 指定自己的类型时，请给它 `#[derive(Clone, Copy, Default, Debug)]`（或多个类型共同的 `impl`）。

`Copy` 之外的三个 trait 里，`Debug` 只有演示程序打印结果时才需要（`println!("{:?}", engine.result())`）。

## Token

| Token | 写法 |
| --- | --- |
| `STRING` | 由词法层外部产生（没有字面量 / 正则） |
| `NUMBER` | 由词法层外部产生（没有字面量 / 正则） |
| `VARIABLE` | 由词法层外部产生（没有字面量 / 正则） |
| `NUM` | 正则 `[0-9]+` |
| `ID` | 正则 `[A-Za-z_][A-Za-z0-9_]*` |
| `END` | 由词法层外部产生（没有字面量 / 正则） |
| `VARIABLE` | `%identifier` `[A-Za-z_][A-Za-z0-9_]*` |

## 说明

- 报错定位：Rust 没有可移植的 `#line`，所以「来自 .gram 的代码段」
  前后各插了一行注释——`// 在 <文法文件> 的第 <N> 行` 指明出处，
  `// 继续 <产物文件> 的正文` 说明后面回到产物自己的正文。
- 边界：不做嵌套 `%union`、不支持 `%destructor`、不做复杂类型跨语言映射。
- 详细的分析报告（产生式 / FIRST / FOLLOW / 冲突）加 `--full-report` 会写在本文档末尾，也可以用 `--report FILE` 单独导出一份。

## 正则兼容性与执行引擎

目标：<code>rust</code>；全部显式规则可配置共享预算：否。

仅分析显式 token/identifier/commit/trivia 正则，不替代目标编译器或原生库的语法检查。

| 规则 | 正则 | 字符模式 | 实际引擎 | 使用能力 | 兼容性 | 默认预算 | 原因 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| token/ID | <code>&#91;A-Za-z&#95;&#93;&#91;A-Za-z0-9&#95;&#93;&#42;</code> | 原生字符域 / 目标库版本 | <code>regex</code> | 字符类、重复 | 已确认/共享 | 无 | 由目标原生正则库执行；处于已确认的保守 ASCII 等价子集 |
| token/NUM | <code>&#91;0-9&#93;+</code> | 原生字符域 / 目标库版本 | <code>regex</code> | 字符类、重复 | 已确认/共享 | 无 | 由目标原生正则库执行；处于已确认的保守 ASCII 等价子集 |
| identifier/VARIABLE | <code>&#91;A-Za-z&#95;&#93;&#91;A-Za-z0-9&#95;&#93;&#42;</code> | 原生字符域 / 目标库版本 | <code>regex</code> | 字符类、重复 | 已确认/共享 | 无 | 由目标原生正则库执行；处于已确认的保守 ASCII 等价子集 |
| trivia/skip | <code>&#91; &#92;t&#92;r&#92;n&#93;+</code> | 原生字符域 / 目标库版本 | <code>regex</code> | 字符类、重复 | 原生，未完全确认 | 无 | 由目标原生正则库执行；未证明与共享字节/Unicode 17.0 规范完全等价 |

“原生，未完全确认”不表示语法错误；--strict-regex（或 --strict）会保守拒绝这类规则。

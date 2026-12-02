# 生成结果（Rust 产物）

- 文法文件：`tests/gram/parse_rust.gram`
- 生成模式：LALR(1)
- 目标语言：`--lang rust`
- crate 名：`parser_demo`
- 语义值类型：`i64`（缺省：数字 Token 给整数，其它 Token 给 0）
- 语法树（`%tree`）：未启用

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
| `%commit` | — | 本文法没有声明 `%commit`，容器恒为空 |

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

## 说明

- 报错定位：Rust 没有可移植的 `#line`，所以「来自 .gram 的代码段」
  前后各插了一行注释——`// 在 <文法文件> 的第 <N> 行` 指明出处，
  `// 继续 <产物文件> 的正文` 说明后面回到产物自己的正文。
- 边界：不做嵌套 `%union`、不支持 `%destructor`、不做复杂类型跨语言映射。
- 详细的分析报告（产生式 / FIRST / FOLLOW / 冲突）加 `--full-report` 会写在本文档末尾，也可以用 `--report FILE` 单独导出一份。

## 正则兼容性与执行引擎

目标：<code>rust</code>；全部显式规则可配置共享预算：否。

仅分析显式 token/identifier/commit/trivia 正则，不替代目标编译器或原生库的语法检查。

未声明显式正则规则。

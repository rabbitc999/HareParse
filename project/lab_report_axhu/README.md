# 安徽新华学院编译原理实验报告（实验一 / 二 / 三）

这是安徽新华学院编译原理课程的三份实验报告。三个实验都用本仓库的 **HareParse** 实现：词法与语法规则写在 `.gram` 里，
生成期做词法/语法分析，产物是可编译的 Rust 工程（本目录统一用 `--lang rust`）。

| 实验 | 内容 | 文法文件 | 报告 |
| --- | --- | --- | --- |
| 实验一 | 文法类型的判断（Chomsky 0 / 1 / 2 / 3 型 + 四元组信息） | [`lab1_grammar_type/lab1_grammar_type.gram`](lab1_grammar_type/lab1_grammar_type.gram) | [`lab1_grammar_type/README.md`](lab1_grammar_type/README.md) |
| 实验二 | PL/0 词法分析程序 | [`lab2_lexer/lab2_lexer.gram`](lab2_lexer/lab2_lexer.gram) | [`lab2_lexer/README.md`](lab2_lexer/README.md) |
| 实验三 | PL/0 语法分析程序（LALR(1) + `error` 恢复） | [`lab3_parser/lab3_parser.gram`](lab3_parser/lab3_parser.gram) | [`lab3_parser/README.md`](lab3_parser/README.md)（§六 还指到 [`project/pl0-ir/`](../pl0-ir/README.md) 看完整的三元式生成） |

## 怎么跑

三个实验的用法完全一样：**生成 → 编译 → 喂输入**。

```bash
# 0) 先在仓库根目录编译出生成器（只需一次）
make

# 1) 实验一：文法类型判断
build/bin/HareParse project/lab_report_axhu/lab1_grammar_type/lab1_grammar_type.gram \
      --lang rust --out-dir out/lab1
cargo build --manifest-path out/lab1/Cargo.toml
cargo run --quiet --manifest-path out/lab1/Cargo.toml -- < project/lab_report_axhu/lab1_grammar_type/case1.txt

# 2) 实验二：PL/0 词法分析
build/bin/HareParse project/lab_report_axhu/lab2_lexer/lab2_lexer.gram \
      --lang rust --out-dir out/lab2
cargo build --manifest-path out/lab2/Cargo.toml
cargo run --quiet --manifest-path out/lab2/Cargo.toml -- < project/lab_report_axhu/lab2_lexer/pl0_sample.pl0

# 3) 实验三：PL/0 语法分析
build/bin/HareParse project/lab_report_axhu/lab3_parser/lab3_parser.gram \
      --lang rust --out-dir out/lab3
cargo build --manifest-path out/lab3/Cargo.toml
cargo run --quiet --manifest-path out/lab3/Cargo.toml -- < project/lab_report_axhu/lab3_parser/good.pl0
cargo run --quiet --manifest-path out/lab3/Cargo.toml -- < project/lab_report_axhu/lab3_parser/bad.pl0
cargo run --quiet --manifest-path out/lab3/Cargo.toml -- < project/lab_report_axhu/lab3_parser/bad_lex.pl0
```

> Windows 下命令相同：`cargo run --manifest-path ...` 会直接运行生成的
> `target/debug/<package>.exe`，不需要 `make` 或 `mingw32-make`。

## 三个实验分别用到了 HareParse 的什么

| 实验 | 用到的能力 | 说明 |
| --- | --- | --- |
| 实验一 | `%token regex` + `%token NL "\n"` + `%tree` | 把「一行一条产生式」的文法描述语言本身写成一个 `.gram`，语法树在 `%main` 里走一遍就能做类型判定 |
| 实验二 | `%mode lex`（只导出词法器）+ `%main` | 产物里没有解析器，只有 Rust 词法器模块；关键字、双字符运算符靠生成期的「最长匹配优先」 |
| 实验三 | `%mode lalr` + `%left/%right` 优先级 + `%tree` + `error` 产生式 | 二义表达式靠优先级在生成期消解；出错靠 `error` 产生式恢复，一次解析报多个错 |

## 产物里每个文件是什么

`lab1` / `lab3` 是解析器产物：`src/parser.rs`（运行时与分析表）、
`src/token.rs`（词法 Token）、`src/main.rs`（本实验的驱动，由 `.gram` 里的 `%main`
生成），外加 `Cargo.toml`。

`lab2` 是词法产物：只有 `src/parser.rs` / `src/token.rs` / `src/main.rs`，
**没有语法分析表也没有移进归约循环**。

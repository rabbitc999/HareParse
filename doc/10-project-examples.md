# 10 完整工程示例，从文法到能跑的程序
> **后端状态（2026-12 更新）** 当前代码生成目标只有 C99 / Rust，`report` 只导出分析报告；Rust 词法器固定使用生成期 DFA，不依赖标准库正则 / `regex` crate。当前能力以 [13 语言与产物](13-languages-and-products.md) 和 [14 支持矩阵](14-language-mode-support.md) 为准。


[`project/pl0-ir/`](../project/pl0-ir/) 是一个**完整的 Rust 工程** 用 HareParse
（`--lang rust`）生成 PL/0 的 LALR(1) 解析器，再遍历具体语法树（CST）把 PL/0 程序编译成
**三元式**（triple，形如 `i: (op, arg1, arg2)`）或**四元式**（quadruple，形如
`i: (op, arg1, arg2, result)`）。它是生成器 + 用户语义处理怎么拼成真工程的最小可用样本，
生成器本身一行没改。

工程只针对 **Rust 产物**（`--lang rust`），文法头用 `%mode lalr` + `%tree`，语义处理放进
`%code ... %endcode` 的 `pub` Rust 辅助模块与 `%main` 入口，生成的是零外部依赖的 Cargo
工程（`Cargo.toml` + `src/{main,parser,token}.rs`），用 `cargo build` 编译；不承诺其他后端
也能按同样写法跑。

## 1. 工程结构

```
project/pl0-ir/
├── pl0.gram                    完整 PL/0 文法 + 三元式生成（Rust）
├── pl0_quads.gram              完整 PL/0 文法 + 四元式生成（Rust）
├── Makefile                    make（生成+编译） / run / check / quads / run-quads / clean
├── check.sh                    跑全部样例并比对期望输出
├── samples/*.pl0               9 个正常样例
├── samples-error/*.pl0         13 个出错样例
├── expected/*.triples          正常样例的期望三元式（已人工核对）
├── expected-error/*.txt        出错样例的期望报错首行
├── build/                      三元式产物的生成与 Rust 编译结果（.gitignore 忽略）
└── build-quads/                四元式产物的生成与 Rust 编译结果（.gitignore 忽略）
```

构建链路（`make -C project/pl0-ir`）

```mermaid
flowchart LR
    G["pl0.gram"] -->|"build/bin/HareParse --lang rust"| B["project/pl0-ir/build/<br/>Cargo.toml<br/>src/main.rs（%main）<br/>src/parser.rs（%code ... %endcode + 运行时）<br/>src/token.rs<br/>RESULT.md"]
    B -->|"cargo build --manifest-path project/pl0-ir/build/Cargo.toml"| R["build/target/debug/parser_demo"]
```

`Makefile` 用 `ENGINE ?= ../../build/bin/HareParse` 找生成器，先复制一份到 `build/` 再调用，
避开 Windows 沙箱下低完整性标签进程无法写入普通目录的限制；产物 `build/` 与 `build-quads/`
都被 `.gitignore` 忽略，随时可以重建。非 Windows 平台的可执行文件名不带 `.exe`。

## 2. 文法设计，完整 PL/0

覆盖 Wirth 的 PL/0 全部语法

| 部分 | 产生式形状 | 说明 |
| --- | --- | --- |
| 程序 | `program := block DOT` | `.` 收尾 |
| 块 | `block := const_part var_part proc_part stmt` | 三段声明都可空，语句也可空 |
| 常量声明 | `const_item := VARIABLE EQ NUMBER` | 只收整数字面量，登记进符号表，表达式里直接折叠 |
| 变量声明 | `var_list := VARIABLE \| var_list COMMA VARIABLE` | 登记进当前作用域 |
| 过程声明 | `proc_decl := proc_head block SEMI`、`proc_head := PROCEDURE VARIABLE SEMI` | **可嵌套**；PL/0 的过程没有参数 |
| 语句 | 赋值 / `call` / `begin…end` / `if…then` / `while…do` / `read` / `write` / **空** | 语句间用 `;` 分隔；`statement` 可以为空 |
| 条件 | `odd expr` 或 `expr relop expr` | `relop` 在 CST 遍历时产生一个算子码位置 |
| 表达式 | `expr := term \| expr ± term`、`term := factor \| term ×÷ factor` | 左递归，交给 LALR |
| 因子 | 变量 / 数字 / `( expr )` / 一元 `+` `-` | |
| 词法 | `%identifier` + `%define` | 关键字与运算符走固定字面量，最长匹配让 `:=` `<=` `<>` 赢过单字符 |

三个写起来才踩到的文法细节

1. **不能单列 `WRITE LPAREN expr RPAREN`** 它和 `factor := LPAREN expr RPAREN` 在
   `write ( expr )` 上会构成真实的归约/归约冲突（生成期直接报错）。而 `write(x)`
   本来就会按 `WRITE expr` 解析（`expr` 是 `(x)`），所以不需要那个分支。
2. **过程与循环各拆一个入口非终结符** `proc_decl := proc_head block SEMI`、
   `while_stmt := WHILE while_head cond DO stmt`（`while_head := %empty`）。CST 遍历按
   子节点从左到右进行，遇到 `proc_head` 就登记过程名 + 开作用域，遇到 `while_head`
   就压入循环起点标签；等 `proc_decl` / `while_stmt` 遍历完再收作用域、补 `endproc` 或
   发回跳。这样不需要 mid-rule action，也能精确区分「进入」与「收尾」两个时刻。
3. **`statement` 可空** 让 `begin end`、`begin ; ; x := 1 end` 都合法；LALR 下不会冲突
   （空语句只在 `;` / `end` 这些语句只能为空的展望符上归约）。

**不支持** 数组（经典 PL/0 没有）、带参数的过程（PL/0 无参数）、`else`。

## 3. 语义值，一个轻量位置，复杂状态放 `%code`

Rust 生成产物的语义值必须实现 `Copy + Default + Debug`（分析表与错误占位值会以默认值
构造、按值拷贝），所以 `String` / `Vec` / `BTreeMap` 都塞不进语义值。本工程在
`%code ... %endcode` 里声明 `pub struct Pl0Place`，它不是完整语义记录，只用来在 CST
遍历中传递一个位置，常量值、名字池下标、临时量下标、标签号或算子码。名字放到名字池里，
位置里只存下标

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pl0Place
{
    pub kind: Pl0PlaceKind,  // None / Const / Name / Temp / Label / Code
    pub value: i32,          // CONST 的值、LABEL 的标签号或 CODE 的算子码
    pub index: usize,        // NAME 的名字池下标，TEMP 的结果下标
}
```

名字池 `Vec<String>` 加 `BTreeMap<String, usize>` 索引、三元式表 `Vec<Pl0Ir>`（成员是
`String`）、符号表 `Vec<Pl0Symbol>`、作用域栈 `Vec<Pl0Scope>`、`while` 标签栈 `Vec<i32>`、
当前限定名前缀 `String`，全部作为 `pub struct Pl0Compiler` 的字段放在 `%code ... %endcode`
里。没有定长数组、没有固定上限（只有内存），也没有手写的 `char[]` 缓冲；代码中不使用裸
`unwrap()` / `expect()` / `panic!()`，所有边界都用 `Option` 与 `match` 处理。

`%code ... %endcode` 的内容进入生成的 `src/parser.rs`，`%main` 的内容进入 `src/main.rs`。
入口调用 `Parser::new().parse_tree(&text)` 得到 `ParseResult<Tree>`（即
`Result<Tree, ParserFailure>`，`failure.first()` 取首条 `ParserError`），再把 `Tree`
交给 `Pl0Compiler::compile(&tree)`，按 `node.name`、`node.text`、`node.child(i)`、
`node.children` 从左到右遍历子节点，复现了原先自底向上归约的动作顺序，因此报错文案与 IR
发出顺序都与期望输出逐字一致。不使用 CST 时，生成的 `Parser` 也提供 `run_text(&text)` 直接
跑语义动作；两种入口的错误都装在 `ParserError` 里，带 `code` / `line` / `column` / `message`
四个字段。

**作用域**用一个栈式 `Vec` + 限定名实现，没有额外的树结构

- 符号表就是一个 `Vec<Pl0Symbol>`；进过程时记下当前 `len()`，出过程时按这个 `mark` 截断
内层声明自动消失；
- 查找**从尾部往前扫**，得到的就是由内向外最近的同名符号，天然支持遮蔽；
- 同层重名才报重复声明，遮蔽外层是允许的；
- 落进三元式的名字是**限定名** 顶层 `x`；过程 p 里 `p.x`；嵌套过程 p.q 里 `p.q.x`。

两个和什么时候查表有关的坑

1. CST 的叶子按源码从左到右访问，`var x` / `procedure p` 里的 `VARIABLE` 叶子也在声明
   生效之前被看到。所以 `Pl0Compiler::walk` 在叶子上只调 `intern(raw)` 把词素文本记进名字池，
   查表推迟到真正使用它的地方（`resolve` / `resolve_target` / `assign` / `read` / `call`）。
2. 左值和右值要分开查`resolve` 负责右值（常量折叠、过程名报错），`resolve_target` 负责
   左值（常量不能赋值、过程不能当变量）。这样 `const n = 1; n := 2` 能报出不能给常量赋值
   而不是默默折叠。

## 4. 三元式生成规则

| 源码 | 生成 |
| --- | --- |
| `x := e` | `(:=, <e 的操作数>, x)` |
| `a + b` / `-` / `*` / `/` | `(+, a, b)` 等，结果是新临时量 `(k)` |
| 全是常量的算术 | 直接折叠，不生成三元式（`1 + 2 * 3` → `7`） |
| `-x` | `(neg, x, _)`；`x` 是常量时折叠成 `-值` |
| `odd e` | `(odd, e, _)` |
| `a < b` 等六种比较 | `(<, a, b)` |
| `if c then S` | 条件的比较/`odd` 之后 `(jz, (c), L1)`，`S` 之后 `(label, L1, _)` |
| `while c do S` | `(label, L0, _)` → 条件 → `(jz, (c), L1)` → `S` → `(j, _, L0)` → `(label, L1, _)` |
| `read x` / `? x` | `(read, _, x)` |
| `write e` / `! e` | `(write, e, _)` |
| `procedure p; …` | `(proc, p, _)` … `(endproc, p, _)`（嵌套时名字是 `p.q`） |
| `call p` | `(call, p, _)`（非局部过程用它的限定名） |

真假出口用**命名标签**（`L1` / `L2` …）而不是回填下标，三元式已经用下标引用结果，
再混一套跳转到未来下标会让人读不懂。`while` 的开始标签由 `Pl0Compiler::begin_while`
压入 `labels` 栈、`end_while` 弹出，嵌套循环也正确。四元式版 `pl0_quads.gram` 共享同一套
前端与作用域逻辑，只在 `Pl0Compiler` 的代码生成层把 `(k)` 换成独立临时量名 `t1`、`t2` …，
记录从三字段变成四字段 `i: (op, arg1, arg2, result)`。

## 5. 用户代码怎么分工

| 位置 | 放什么 | 内容 |
| --- | --- | --- |
| `%mode lalr` + `%tree` | 文法头 | LALR(1) 只建具体语法树，语义动作不在产生式里写 `{ ... }` |
| `%code ... %endcode`（→ `src/parser.rs`） | `pub` 类型与辅助模块 | `Pl0Place` / `Pl0PlaceKind`、`Pl0Symbol` / `Pl0Scope` / `Pl0Ir`、`Pl0Compiler`（名字池、符号表、作用域、IR 表、注释闭合检查）及 CST 遍历 `compile` / `walk` |
| `%main`（→ `src/main.rs`） | 入口 | 读 `.pl0` → `Pl0Compiler::check_comments` → `Parser::new().parse_tree(&text)` → 打印三元式 / 四元式 |

两条实战经验

- `%code ... %endcode` 和 `%main` 都是自由 Rust 代码，可直接使用标准库以及同处生成的
  `Tree` / `Parser` / `ParserError` / `status_name`。由于语义值必须 `Copy + Default + Debug`，
  字符串、容器与全部可变状态都要放在 `%code` 的 `pub` 模块里；产生式只负责语法结构，需要
  进入某个结构时做事就拆出 `proc_head` / `while_head` 这样的非终结符。
- **注释交给词法器跳过** 文法里两条 `%trivia`（`\{[^}]*\}` 与
  `\(\*([^*]|\*+[^)]+)*\*+\)`）匹配即丢，`%space` 只能配空白字符集、做不到这件事。
  好处是解析器本身（当库调 `Parser::parse_tree()`）就认识注释，不用调用方先预剥文本；
  `(* … *)` 那条特意避开 `\*+[^*)]` 这种写法（会生成永不接受的 DFA，见
  [`docs/09`](11-grammar-usage.md#commit把识别但不进语法层的文本收进容器) 与
  `pl0-ir/README.md`）。注释没闭合仍由 `%main` 里**只读**的
  `Pl0Compiler::check_comments()` 报成 `注释没有闭合（{ 少一个 }）`。

## 6. 构建、运行与自验

```sh
sh build.sh                    # 先在仓库根目录构建生成器（cargo build --release → build/bin/）
make -C project/pl0-ir            # 生成 + 编译（build/target/debug/parser_demo）
make -C project/pl0-ir run        # 用 samples/if_while.pl0 跑一遍
make -C project/pl0-ir check      # 9 个正常样例 + 13 个错误样例，另校验四元式产物
make -C project/pl0-ir quads      # 四元式：生成 + 编译（build-quads/）
```

`check.sh` 分三段，正常样例必须解析成功、三元式与 `expected/*.triples` 逐行一致（比对前
去掉行尾 `\r`，Windows 文本模式 stdout 与 Linux 共用同一份期望文件）；错误样例必须
**非 0 退出**，且 stderr 首行与 `expected-error/*.txt` 一致；若四元式产物存在，再用它跑一遍
全部样例，校验四元式，共 N 条及 N 条四字段记录，并比对全部错误样例的报错首行
（语法错误首行含 `ParserError` 的 `code` / `line` / `column` / `message`）。

测试矩阵（覆盖到的点）

| 样例 | 覆盖 |
| --- | --- |
| `expr` / `const` | 赋值、括号、常量折叠、临时量引用 |
| `if_while` / `odd` | 条件、循环、`odd`、`<>`、标签与回跳 |
| `proc` | 过程声明、`call`、过程内局部变量与循环 |
| `nested_proc` | 嵌套过程、过程内再声明过程、同名遮蔽、非局部引用（限定名） |
| `ops` | 全部算符，四则、一元正负、括号、六种比较、`#` 别名、`odd 表达式` |
| `comments` | 两种注释、空语句、`?` / `!`、`read` / `read(x)` / `write` / `write(x)` |
| `torture` | 综合一份，三层嵌套过程（`outer.mid`）+ 递归 `call` + 同名遮蔽 + 两种注释 + `?` / `!` + 空语句 |
| 13 个错误样例 | 未声明变量 / 重复声明（变量与过程）/ 常量赋值与 `read` / 过程当变量 / `call` 变量 / `call` 未声明过程 / 常量除零 / 注释未闭合 / 常量右值不是数字 / 两处语法错误（行列号指回 `.pl0`） |

## 7. 已知限制

- 数组与带参数的过程不支持，PL/0 本身没有这两项；过程之间靠外层变量通信
  （`samples/proc.pl0` 就是这么写的）。
- 没有条目上限，名字池、符号表、三元式表、`while` 标签栈与作用域栈都是 `Vec`，
  名字索引是 `BTreeMap<String, usize>`，限定名前缀与词素是 `String`；
  不再有 256 符号 / 1024 三元式 / 128 标签 / 16 层嵌套这类定长上限（细节见 §3）。
- 不生成目标代码，只产出三元式 / 四元式；也没有类型检查（PL/0 只有整数）。
- `read` / `write` 只生成中间代码，不模拟输入输出；要看运行结果得再写一个解释器。
- 只覆盖 Rust 产物；其他后端的语义值与用户代码写法没有专门适配。

## 8. 想照抄这个工程时

1. 文法头写 `%mode lalr` + `%tree`，把声明 / 规则 / 语义处理三段拆清楚，语义动作
   集中在 `%code ... %endcode` 的辅助模块里按 CST 节点名分派；
2. 语义值只放能 `Copy + Default + Debug` 的轻量位置类型，符号表、作用域与 IR 表等
   复杂状态放进 `%code` 的 `pub` 结构；
3. 需要进入某个结构时做动作，就拆一个 `proc_head` / `while_head` 这样的非终结符，
   让 CST 从左到右遍历与原先自底向上归约的顺序保持一致；
4. **别新增与既有分支二义的备选写法**（本工程的 `write ( expr )` 就是例子），生成期会
   直接报归约/归约冲突，这是好事，真到运行时才发现就晚了；
5. 词素文本在叶子上只登记，查表与报错留到真正使用它的遍历分支里；
6. 最后用 `%main` 写入口（`parse_tree` 返回 `ParserError` 时按 `code` / `line` / `column` /
   `message` 输出），并用 `check.sh` 这种正常样例 + 错误样例 + 期望输出的方式守住回归。

## 9. 其他解析器工程示例

本文件前面讲的都是 `project/pl0-ir/`。`project/` 下的示例工程大多使用统一目录约定
（`Makefile` + `check.sh` + `samples/` + `expected/` + `samples-error/` +
`expected-error/` + 各自的 `README.md`）；两个课程实验目录按自己的 README 分别生成和运行。
总入口见 [`project/README.md`](../project/README.md)。

### Rust 编译前端与虚拟机

| 工程 | 学什么 |
| --- | --- |
| [`pl0-ir/`](../project/pl0-ir/README.md) | 完整前端的写法，LALR + `%tree` CST 遍历直接产中间代码（三元式 / 四元式）、`%code` 辅助模块里的作用域与符号表、`%trivia` 注释、零外部依赖 Rust 产物 |
| [`mini-basic/`](../project/mini-basic/README.md) | 单遍编译 + 栈式虚拟机`%left` / `%right` / `%prec` 消解表达式二义、CST 遍历发字节码与跳转回填、`while_head` 记循环起点、`$line` 报错定位 |
| [`pl0-super/`](../project/pl0-super/README.md) | 同一门语言的两套前端，HareParse 生成的 LALR(1) 与手写的 LL(1)；**不建 IR**，简化代码直接出目标机汇编 |

### 文本扫描与最小工程

| 工程 | 学什么 |
| --- | --- |
| [`log-ir/`](../project/log-ir/README.md) | 零外部依赖 Rust 产物当脚本 / AI 接口`%commit` 把注释当数据交出来、位置 API 落到输出与报错、`%tree` + `%code` |
| [`todo-scan/`](../project/todo-scan/README.md) | 最小的一份`%mode lex` + `%commit`，一条产生式都不写就能扫源码出 Markdown 报告 |

### DSL 与多目标代码生成

| 工程 | 学什么 |
| --- | --- |
| [`protocol-dsl/`](../project/protocol-dsl/README.md) | 编译器前端、运行时与校验工具全部用 Rust 实现，前端由 HareParse 从 `protocol.gram` 生成；输出 Python / C++17 / 零分配 C99 / `no_std` Rust 四档编解码器与 Markdown / Mermaid 文档；另有从 `protocol_syntax.gram` 生成 CST 的原生 Rust 编译器 |

### 课程实验

| 工程 | 学什么 |
| --- | --- |
| [`lab_report_axhu/`](../project/lab_report_axhu/README.md) | 安徽新华学院编译原理课程的三个实验，文法类型判断、PL/0 词法分析、PL/0 语法分析（均用 `--lang rust`；LALR(1) + `error` 恢复） |
| [`lab_report_nju/`](../project/lab_report_nju/README.md) | 南京大学编译原理五次实验，严格 C-- 词法语法、Rust AST 与语义检查、四元式、MIPS 目标代码和优化；含五份报告、实验指导、源码及一键证据脚本 |

### 其他目录与入口

| 目录 | 当前入口与用途 |
| --- | --- |
| [`document/`](../project/document/README.md) | 零依赖 Rust 文档生成器；`cargo build --release --manifest-path project/document/Cargo.toml` 后运行 `project/document/target/release/generate`（`--check` 只检查不写文件），另有 `cargo test --manifest-path project/document/Cargo.toml` |
| [`project/build/`](../project/build/README.md) | 用 `../pl0-ir/pl0.gram` 生成的 PL/0 Rust 演示快照；`make -C project/build` 重新生成并编译，`make -C project/build check` 复用 `../pl0-ir/check.sh` |
| [`lab_report_nju/`](../project/lab_report_nju/README.md) | 仓库根运行 `sh project/lab_report_nju/run-evidence.sh`，调用 `tools/evidence` Rust 程序复现报告主要证据，生成物写在 `tmp/nju_lab/` |

上面前五个工程（`pl0-ir` / `mini-basic` / `pl0-super` / `log-ir` / `todo-scan`）
`make -C project/<名字> check` 都能直接跑；
`protocol-dsl/` 同样可直接 `make check`，并会编译、运行四档生成代码；
`lab_report_axhu/` 按它自己的 README 逐实验生成、编译和运行（`--lang rust`）；`lab_report_nju/`
在仓库根运行 `sh project/lab_report_nju/run-evidence.sh`。
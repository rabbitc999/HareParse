# `project/pl0-super`，PL/0 超集 → 目标机汇编（简化代码，不走 IR）

这份工程是四元式 / IR 路线之外的补偿方案，**不建中间表示**。文法归约或 CST 遍历攒出一棵
"简化代码"树，只做四趟能一句话说清、能量出次数的化简，然后直接发**栈式目标机汇编**，
再用自带的解释器跑出结果，每个样例都是真跑出数字的，不是只打印语法树。

换路线的理由，四元式 / IR 那条线层次多、每改一处要同时理解四五层，维护成本高而收益
没有兑现；四元式优化引擎本身仍保留在 `library/transfer`。

## 语言（PL/0 的超集）

| 分类 | 有什么 |
| --- | --- |
| 声明 | `struct`（字段表用 `( … )`，因为 `{ }`、`(* *)` 是注释）· `const` · `var 名字: int\|float\|结构体` · `array 名字[N]: 类型`（一维，元素可以是结构体）· `str` · `ref`（匿名指针，绑定一次、能读能写、**不能改绑定**）· `procedure`（可嵌套、可递归） |
| 语句 | `:=` · `if … then … [else …]` · `while … do` · `for i := a to\|downto b do` · `goto` / `label` · `call` · `write` · `begin … end` |
| 表达式 | `+ - * / %`、比较 `= <> < <= > >=`、`and or not`、括号、`int(x)` / `float(x)`、数组下标、结构体字段（`p.x`、`ps[i].a`） |
| 注释 | `{ … }`、`(* … *)`、`//` 到行尾（词法器里当 trivia 跳过） |

语义上的两个关键取舍（细节见[技术报告](技术报告.md)）

1. **结构体按字段扁平化** `var p: Point;` 在目标机里就是 `main$p$x`、`main$p$y` 两个变量，
   `p.x` 在语法期就解析成普通变量名，所以目标机完全不需要知道结构体。
2. **引用是"绑定一次的名字别名"** `ref r := p.x;` 记下目标设计式，之后每次用 `r` 都展开成
   目标（能读能写）；因为绑定只发生在声明处，所以"没有改地址的权力"是**语法**保证的。

## 目录（`project/` 约定）

```
project/pl0-super/
├── Cargo.toml          独立 Rust 工程（零外部依赖，手写 LL(1) 前端 + 共享后端）
├── src/                ast / detail / simplify / codegen / vm / cli / cst / lib / main
├── lalr1/              LALR(1) 前端：pl0-super.gram（%tree + Rust %code / %main）
│                       + README.md（算法说明与优缺点）
├── ll1/                LL(1) 前端：lexer.rs + parser.rs（递归下降预测分析）
│                       + README.md（算法说明与优缺点）
├── 语法分析对比.md     两种算法的对比：文法要求 / 表与内存 / 错误恢复 / 实测 / 选型
├── samples/            正常样例（附 `{ 期望: … }`）
├── expected/           正常样例的期望输出（当前目录不存在，check.sh 会跳过正常样例比对）
├── samples-error/      出错样例
├── expected-error/     出错样例的期望报错
├── check.sh            跑样例并比对（走 lalr1/ 生成出来的 Rust 前端）
├── Makefile            构建 + 自验（make grammar / build / lib / check / asm / stats）
└── tools/gen_diagrams/ 零依赖 Rust 工具，生成并校验技术报告里的 Mermaid 图
```

## 怎么跑

```sh
make -C project/pl0-super grammar    # 生成 LALR(1) Rust 前端（build/src/parser.rs 等）
make -C project/pl0-super            # 构建 build/target/debug/parser_demo(.exe)
make -C project/pl0-super check      # 正常样例跳过（无 expected/）+ 2 个出错样例 + 图表校验
make -C project/pl0-super run        # 跑 samples/array_sum.p0s
make -C project/pl0-super stats      # 跑样例并打印各趟简化次数
make -C project/pl0-super asm        # 打印 samples/struct_ref.p0s 的目标机汇编
make -C project/pl0-super lib        # 编译手写 LL(1) 前端的独立 Rust 工程
cargo run --manifest-path project/pl0-super/tools/gen_diagrams/Cargo.toml -- --check project/pl0-super/技术报告.md
```

命令行直接跑也行

```sh
project/pl0-super/build/target/debug/parser_demo samples/float_ops.p0s
project/pl0-super/build/target/debug/parser_demo --asm samples/struct_ref.p0s
project/pl0-super/build/target/debug/parser_demo --stats samples/simplify_demo.p0s
```

生成前端与手写前端共用 `src/` 里的简化、代码生成与虚拟机模块，两者的运行结果一致。

## 样例与实测

`make -C project/pl0-super check` 的实测输出

```
[跳过] array_sum（没有 expected/array_sum.out）
...
[通过] div_zero_const（报错）
[通过] ref_rebind（报错）
pl0-super：全部样例通过
Mermaid 图与技术报告一致
```

| 样例 | 覆盖什么 | 期望输出 | 简化（折叠/代数/死分支/窥孔） |
| --- | --- | --- | --- |
| `array_sum.p0s` | 数组 + `for to` + 浮点 | `30 16` | 2 / 0 / 0 / 0 |
| `downto_loop.p0s` | `for downto` | `6` | 0 / 0 / 0 / 0 |
| `while_if.p0s` | `while` / `if` / `goto` / `label` | `55 100` | 1 / 0 / 0 / 0 |
| `bool_logic.p0s` | `and` / `or` / `not` + 比较 | `1 2` | 0 / 0 / 0 / 0 |
| `float_ops.p0s` | 浮点算术 + `int()` | `7.5 7 1` | 0 / 0 / 0 / 0 |
| `float_div.p0s` | 浮点除法 + 截断 | `3.5 3` | 0 / 0 / 0 / 0 |
| `string_cat.p0s` | 字符串拼接 | `hello-world-42` | 0 / 0 / 0 / 0 |
| `proc_rec.p0s` | 过程 + 递归 | `120` | 0 / 0 / 0 / 0 |
| `nested_proc.p0s` | 嵌套过程读外层局部变量 | `10` | 0 / 0 / 0 / 0 |
| `struct_ref.p0s` | 结构体字段 + 引用 + 整体复制 | `7 1.5 7` | 0 / 0 / 0 / 0 |
| `struct_array.p0s` | 结构体数组 + 引用指向数组元素字段 | `6 8` | 2 / 0 / 0 / 0 |
| `simplify_demo.p0s` | **专门演示四条简化** | `46` | **6 / 2 / 3 / 2** |
| `samples-error/div_zero_const.p0s` | 常量除零要在编译期报 | 报错除数是常量 0 | — |
| `samples-error/ref_rebind.p0s` | 引用只能绑设计式（`a + 1` 不行） | 报错期望 LBRACK / SEMI / DOT 之一，实际是 PLUS | — |

## 状态，文法用 `%tree` + CST 遍历承载全部语义

**`lalr1/pl0-super.gram` 是这一版的正式前端**。文法只定义语法与词法，语义处理放在共享的
Rust 模块里`%main` 把生成的 `Tree` 转成 `cst::CstNode`，`cst::compile_tree` 按 CST
子节点从左到右遍历，完成 AST 构造、符号表与作用域、名字与类型检查、标号检查，然后依次
调用 `simplify`、`codegen` 和 `vm`。`%code` 通过 `#[path]` 引入 `src/` 与 `ll1/`，
所以两条前端路径复用同一套后端实现，不需要重复维护。

已知限制（都写进了代码注释），过程**没有参数**（靠全局变量与嵌套作用域）、数组只支持
**一维**、结构体字段不能是 `str`、字符串只能和字符串比、`ref` 的目标必须是设计式
（变量 / 字段 / 数组元素），不支持把整个结构体当值传给过程；`if` / `while` / `for` 的分支
**必须写 `begin … end`**。
# C-- 前端

本目录是南京大学编译原理实验所定义的 **C--** 前端，不是 C、C++ 或仓库中 `lepus` 的别名。
整个前端以 Rust 实现，文法由 HareParse 生成 Rust LALR(1) 解析器，AST 构造、作用域符号表、
类型检查、四元式生成和命令行入口全部写在 `cminus.gram` 的 `%code` 与 `%main` 中。

## 实现边界

- `cminus.gram`，严格实现附录 A 的 Token、产生式、优先级和悬空 `else` 规则，并用 `%tree` 遍历具体语法树构造 AST、完成语义分析与四元式生成；
- `samples/`，合法程序、语义错误程序和必须拒绝的超集语法。

文法没有 `for`、指针、`switch`、容器、接口或扩展类型。`read()` 和 `write(int)` 作为实验运行时预定义函数登记在符号表中，它们仍通过文法既有的普通函数调用产生式解析。

## 生成与运行

先在仓库根目录构建 HareParse，然后执行

```sh
cp -f build/bin/HareParse.exe tmp/nju_lab/cminus-generated/HareParse.exe
tmp/nju_lab/cminus-generated/HareParse.exe \
  --grammar-file project/lab_report_nju/source/frontend/cminus.gram \
  --out-dir tmp/nju_lab/cminus-generated --lang rust
TMP="D:/Desktop/Workspace/HareParse/tmp" TEMP="D:/Desktop/Workspace/HareParse/tmp" \
  cargo build --manifest-path tmp/nju_lab/cminus-generated/Cargo.toml
```

由于仓库根的 `HareParse.exe` 带低完整性标签，生成前要先把它复制到输出目录再调用。
生成的 `parser_demo` 接受 `[--out 前缀] [--no-ast] [--no-ir] file.cmm`；解析成功后输出
`<前缀>.ast` 和 `<前缀>.quad`，语法错误按 `Error type B` 报告，语义错误按实验约定的
错误类型编号报告。

生成产物还支持 `check --samples <样例目录> --out-dir <输出目录>` 子命令，用来验证 4 个
合法样例通过、4 个非法样例按错误类型被拒绝，并检查 `.ast` / `.quad` 输出是否存在。
完整复现流程见 `project/lab_report_nju/run-evidence.sh`。
# 附录 C 常见错误
> **后端状态（2026-12 更新）**：当前代码生成目标只有 C99 / Rust，`report` 只导出分析报告；Rust 词法器固定使用生成期 DFA，不依赖标准库正则 / `regex` crate。本文若仍出现 C++17、Python 或 `--lexer std|vm`，均为已移除后端的历史说明，不代表当前可用能力；以 [13 语言与产物](../13-languages-and-products.md) 和 [14 支持矩阵](../14-language-mode-support.md) 为准。


## 找不到文法文件

```text
无法打开文法文件: xx.hp
```

检查当前目录和文件名。`--grammar-file` 给相对路径时按当前工作目录解析；`%include` 给相对路径时按包含它的文件所在目录解析。两者不是一回事。

## 未定义的符号

右部出现的 Token 或非终结符没有登记。固定字面量要先 `%define NAME "字面量"` 或 `%token NAME "字面量"`；正则要用 `%token regex NAME "正则"`；非终结符至少要出现在某条规则的左部。

`%identifier` 默认产生 `VARIABLE`。如果规则里写 `IDENT` 却没声明，就会报未定义。

## 左递归

LL 家族不接受直接或间接左递归。把：

```hareparse
expr := expr PLUS term | term;
```

改成：

```hareparse
expr := term expr_tail;
expr_tail := PLUS term expr_tail | /* empty */;
```

或者换到 `lalr` / `ielr` 模式。生成器会在报错里给出改写建议。

## shift/reduce 冲突

同一输入既能移进又能归约。先加 `%left` / `%right` 声明优先级；一元运算符用 `%prec` 指定优先级。改完重看 `RESULT.md`，确认冲突数真的降到零。

## reduce/reduce 冲突

两条不同规则能在同一位置归约，通常是文法本身有重叠。优先级解决不了这类冲突；要合并规则，或让两个候选的右部不再互相包含。

## 正则不匹配预期

同长度时固定字面量优先；不同长度时最长匹配赢。想让 `if` 成为关键字，就声明 `%token KEYWORD_IF "if"` 和 `%identifier`，不要只靠标识符正则。

正则字符串里的反斜杠要写两次：`"[0-9]+\\.[0-9]+"` 才会被正则引擎看成 `[0-9]+\.[0-9]+`。

## Python 目标不接受 `%value_type`

Python 的语义值是任意对象，不需要类型声明。删掉 `%value_type`，或者换到其他目标语言。不同目标的语义值模型见[语言与产物](../13-languages-and-products.md)。

## 演示入口只读一行

生成的 `main.py` 等演示入口通常从标准输入读一行。要解析整个文件，调用生成器的 `run_text`，把完整文本传进去；不要误以为多行输入没被处理是文法错误。

## clear 没删掉缓存

`HareParse clear --out-dir DIR` 只删生成清单登记的产物。缓存是独立目录，要手动删 `.hareparse-cache/` 或你用 `--cache-dir` 指定的位置。

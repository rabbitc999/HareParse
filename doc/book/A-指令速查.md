# 附录 A 指令速查
> **后端状态（2026-12 更新）**：当前代码生成目标只有 C99 / Rust，`report` 只导出分析报告；Rust 词法器固定使用生成期 DFA，不依赖标准库正则 / `regex` crate。本文若仍出现 C++17、Python 或 `--lexer std|vm`，均为已移除后端的历史说明，不代表当前可用能力；以 [13 语言与产物](../13-languages-and-products.md) 和 [14 支持矩阵](../14-language-mode-support.md) 为准。


按用途列出常用指令。完整规则和边界见[文法定义文件规范](../05-grammar.md)。

## 文件与分析

| 指令 | 用途 |
| --- | --- |
| `%mode NAME` | 指定生成模式，如 `lalr`、`ll1`、`glr`、`lex` |
| `%start NAME` | 指定开始符号 |
| `%value_type TYPE` | 声明语义值类型 |
| `%union` / `%type` | 为不同符号声明语义值成员 |
| `%tree` | 构造语法树，不要求语义动作 |
| `%lookahead K` | LR(k) / LL(k) 的前瞻长度 |
| `%include "路径"` | 把另一份文法文件内联进来 |

## 词法

| 指令 | 用途 |
| --- | --- |
| `%define NAME "字面量"` | 固定字面量 Token 的短写法 |
| `%token NAME "字面量"` | 固定字面量 Token |
| `%token regex NAME "正则"` | 正则 Token |
| `%token NAME include "csv"` | 从 CSV 追加字面量别名 |
| `%token NAME alias "显示名"` | 给 Token 一个显示名 |
| `%identifier "正则"` | 声明标识符，默认 Token 名 `VARIABLE` |
| `%space "正则"` | 空白规则 |
| `%trivia "正则"` | 跳过但不产生 Token 的片段 |
| `%commit "正则"` | 词法提交点 |

## 语法与消解

| 指令 | 用途 |
| --- | --- |
| `%left NAME...` | 左结合优先级 |
| `%right NAME...` | 右结合优先级 |
| `%nonassoc NAME...` | 非结合优先级 |
| `%prec NAME` | 给当前规则指定优先级 |
| `%empty` | 显式空候选 |
| `%sync TOKEN...` | panic 模式同步 Token |
| `%error_context` / `%max_errors` | 错误上下文与数量限制 |

## 用户代码

| 指令 | 用途 |
| --- | --- |
| `%code ... %endcode` | 放进生成产物用户区的声明 |
| `%class_body ... %endbody` | 类体代码（目标语言相关） |
| `%epilogue ... %endepilogue` | 产物尾部的函数定义 |
| `%main ... %endmain` | 替换内建演示入口 |
| `%code include "路径"` | 从外部文件读代码正文 |
| `%copy file|dir 路径` | 把外部文件拷进产物目录 |

## 生成控制

| 指令 | 用途 |
| --- | --- |
| `%namespace NAME` | C++17 命名空间与文件前缀 |
| `%prefix NAME` | C99 公开符号前缀 |
| `%class NAME` | Python 解析器类名 |
| `%naming_style NAME` | C / C++ 命名风格 |
| `%lexer std|dfa|vm` | 唯一的词法引擎指令；C++17 支持三档，Rust / Python 支持 std / dfa，写 vm 时回退 std；命令行 `--lexer` 覆盖 |
| `%build_files on|off` | 是否生成构建文件 |
| `%if / %elif / %else / %endif` | 条件编译 |
| `%mermaid` | 在报告里生成状态图 |
| `%teach` | 生成教学说明 |

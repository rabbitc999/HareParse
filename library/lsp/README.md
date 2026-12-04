# 文法文件 语言服务器（`library/lsp`）

给 HareParse 的文法文件用的 **LSP（Language Server Protocol）服务器**：
编辑器打开文法文件就能得到诊断、悬停说明、补全、跳转定义、文档大纲、
语义高亮、保守格式化和快速修复。

> **实现在 `src/lsp/`，内嵌在生成器里。** v1.5.0 把生成器整体换成 Rust 时，这份
> C++ 实现被原样留成了「附属模块」；v1.5.1 起它按同一套语义移植到
> `src/lsp/{json,types,grammar,server}.rs`，重新并入 `HareParse` 可执行文件。
> 于是 `HareParse lsp` 又能用了，同一个可执行文件既是解析器生成器、又是语言服务器。
>
> 这个目录现在只留**示例与接入说明**——协议客户端（`examples/client.py`）、
> 两份示例文法、关键字 CSV。源码看 [`../../src/lsp/`](../../src/lsp/)。

两份实现曾经用同一段脚本对拍：74 份文法上 `--check` 的输出与整段 JSON-RPC
会话逐字节一致，所以下面的行为描述对两边都成立。

这一份**只服务 文法文件**：语言模型按 文法文件 文法构建，只处理 文法文件 一个后缀。
`%mode` 校验、补全和悬停已包含全部 16 种模式（含 `earley` / `cyk`）；LSP 只校验
模式名，目标语言组合仍由生成器检查。

## 能力

| 能力 | 说明 |
| --- | --- |
| 诊断 | 未知指令、禁用的旧用户代码块、未知 `%mode` / `%lang` 取值、`%start` 指向不存在的产生式、`%sync` 用未声明 Token、未声明的非终结符、未使用的 Token（规则里没用到且不是 `%prec` 来源）、未闭合的注释 / 字符串 / 段标记 / 语义动作、隐式 Token 提示 |
| 悬停 | 全部 `%指令` 的中文说明（与 [`../../doc/11-grammar-usage.md`](../../doc/11-grammar-usage.md) 的指令表一致）、Token 的字面量 / 正则 / `%union` 成员 / CSV 别名来源（`%token NAME include "表.csv"`）/ `alias` 显示名、`%token` 的两个行内关键字 `include` 与 `alias`、非终结符的候选数与起始符号标记、`$n` / `$$` / `$line` / `$token` / `$code` |
| 补全 | 行首补 `%指令`；`%mode` / `%lang` 后补取值；`%token NAME ` 后补 `include`（CSV 别名表）与 `alias`（显示名）；规则区补 Token、非终结符、`%empty`、`%prec` |
| 跳转定义 | Token / 非终结符引用 → `%token` / `%define` / 规则左部的声明处（`%prec` 的参数也能跳） |
| 文档大纲 | `%指令`、Token（带 `include "表.csv"` / `alias "显示名"` 详情）、产生式（含候选数与「起始符号」标记） |
| 语义高亮 | `%指令`、`%token` 的行内关键字 `include` / `alias`、Token 名、非终结符、字面量、注释、数字、`$n`、`<成员>`、动作代码；多行块按行拆分（语义 token 不能跨行） |
| 格式化 | 只做保守整理：去行尾空白、折叠多余空行、保证单个结尾换行；动作正文（C / Python 代码）与缩进一律原样保留 |
| 快速修复 | 未显式声明的 Token → 在指令区末尾插入 `%token X`；未声明的非终结符 → 追加 `X := %empty;` |
| 工作区索引 | 私有方法 `hareparse/symbolIndex`：吃一份文法文件全文，吐可重命名的符号位置（含 `kind` / `declaration` / `priority`）、顶层 `%include` 路径、内嵌语义代码片段与「文件是否还没写完」标记。VS Code 插件的重命名靠它 |

诊断码是稳定的短码，便于测试与抑制：`unknown-directive`、`unknown-value`、
`unknown-start`、`unknown-sync`、`undefined-symbol`、`implicit-token`、
`unused-token`、`unused-rule`、`unterminated-comment`、`unterminated-string`、
`disabled-user-code`、`unterminated-section`、`unterminated-action`。

## 构建与用法

语言服务器随生成器一起编译，没有单独的构建步骤：

```text
sh build.sh                       # cargo build --release + 复制到 build/bin/
HareParse lsp --stdio            在标准输入输出上跑 LSP（编辑器默认用法）
HareParse lsp --check FILE...    直接校验文法，输出 FILE:行:列: 级别: 消息（CI 用）
HareParse lsp --version / --help
```

`--check` 干净文法退出 0、有 error 退出 1、参数错误退出 2。Windows 上不需要把
标准输入输出切成二进制模式：Rust 的 `std::io` 本来就不做 CRLF 转换，
`Content-Length` 帧可以原样进出。

单元测试在 `cargo test` 里（`src/lsp/tests.rs`，21 项：JSON、帧、模型、完整会话、
`hareparse/symbolIndex`）；`sh ci/run.sh` 还会用 `examples/client.py` 真起一次服务器。

## 示例

| 文件 | 用途 |
| --- | --- |
| `examples/sample.gram` | 干净示例：诊断为空，演示悬停 / 补全 / 跳转 / 大纲 / 高亮 / 格式化；含一条 `%token KW_LET include "sample_keywords.csv"` 演示 CSV 字面量别名表 |
| `examples/sample_keywords.csv` | `sample.gram` 的关键字表：含表头行、「文法里没导入」与「根本不存在」的对照行、第 3 列噪音列 |
| `examples/sample_broken.gram` | 故意写错：演示六类诊断与快速修复 |
| `examples/client.py` | 最小 LSP 客户端，同时是冒烟测试（干净示例 0 error，坏例子 `--expect-errors`） |
| `examples/README.md` | 编辑器接入说明 |

```text
python library/lsp/examples/client.py build/bin/HareParse.exe \
    library/lsp/examples/sample.gram --subcommand lsp
```

## 接到编辑器

任何支持 LSP 的编辑器只要把文法文件关联到下面这条命令即可（stdio 传输，语言 id
建议 `gram`）：

```text
<仓库>/build/bin/HareParse[.exe] lsp --stdio
```

VS Code 用仓库自带的插件（`../../vscode/`）：它默认就用内嵌的这份，设置里
`hareparse.hareParsePath` 可以指向别的构建产物。要换成独立部署的服务器（例如把可执行
文件放到容器里），把 `gram.lspServerPath` 指到那个程序即可——那种情况下服务器
按 `--stdio` 直接启动，不带 `lsp` 子命令。

## 不做什么

服务器是**纯文本模型**（`GrammarDocument` 手里只有全文，没有文件路径），所以
`%token NAME include "表.csv"` 只按语法解析：它认识 `include` / `alias` 这两个
行内关键字、知道 CSV 路径属于哪个 Token，**但不会打开 CSV**。CSV 不存在、
第一列为空、别名跨 Token 冲突这类问题由生成器在生成期报（
`src/token_dict.rs`），编辑器这一侧只保证不再把 `include` 误当成 Token 名。
`%copy` 引用的文件与 `%code include "…"` 的路径同理。

唯一的例外是 `%include`：为了让被引文件里声明的 Token 不被误报成「隐式 Token」，
服务器会按文档所在目录（从 `file://` URI 推出来）递归读一遍被引的文法文件，
只收名字、不并把被引文件的诊断。

## 目录

```text
library/lsp/
├── README.md        本文件
└── examples/        示例文法（含 CSV 关键字表）+ 最小客户端 + 接入说明

src/lsp/             （实现）
├── json.rs          最小 JSON（对象保序、\uXXXX 与代理对）
├── types.rs         位置 / 区间 / 诊断 / 悬停 / 补全这些值类型
├── grammar.rs       文法文件 容错扫描 + 模型 + 各项语言特性
├── server.rs        LSP 帧、JSON-RPC 分派、能力声明、命令行入口
├── tests.rs         单元测试与一次完整会话
└── mod.rs           对外出口
```

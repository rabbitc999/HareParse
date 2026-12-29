# 结构化日志 → JSON（Rust 产物 · `%commit` 与位置 API）

`project/` 下七个完整工程示例之一（总入口见 [`../README.md`](../README.md)）。这一份用
**Rust 产物**，把生成器当编译器 / 当 AI 接口那条路走通，一份文法文件加一段
Rust 驱动，把半结构化日志变成 JSON，产物不依赖任何第三方 crate。

它专门演示两件别处没演示过的事

- **`%commit`** 注释不是丢掉，而是按 `{line, kind, text}` 收进容器交出来
  （这里当「记录的备注」用，正好是「把注释喂给 AI 看」那个场景）；
- **位置信息** 语法树叶子节点的 `location()` 给出记录行号，报错按第 N 行第 M 列，…打。

```
project/log-ir/
├── log.gram              文法 + Rust 驱动（%code ... %endcode / %main）
├── Makefile              make（生成并编译） / run / check / clean
├── check.sh              跑全部样例并比对期望输出
├── samples/*.log         3 个正常样例
├── samples-error/*.log   2 个出错样例
├── expected/*.json       正常样例的期望输出（已人工核对）
├── expected-error/*.txt  出错样例的期望报错首行
└── build/                生成产物：Cargo.toml + src/（.gitignore 忽略）
```

## 构建与运行

```sh
# 0) 先在仓库根目录构建生成器（本工程只用它，不改它）
make

# 1) 生成 Rust 工程并编译
make -C project/log-ir

# 2) 跑样例 / 全部样例
make -C project/log-ir run                       # 跑 samples/app.log
make -C project/log-ir check                     # 3 个正常 + 2 个错误
project/log-ir/build/target/debug/parser_demo.exe project/log-ir/samples/app.log
cat project/log-ir/samples/app.log | project/log-ir/build/target/debug/parser_demo.exe
```

在 Windows 上产物是 `build/target/debug/parser_demo.exe`，其他平台是
`build/target/debug/parser_demo`。编译命令为
`cargo build --manifest-path build/Cargo.toml`。

输出是一行 JSON（每份输入一行），键排过序、UTF-8 编码

```json
{"entries": [{"fields": {"action": "login", "ip": "10.0.0.1", "user": "alice"},
              "level": "INFO", "line": 2, "time": "2024-09-10T12:00:01"}, ...],
 "notes": [{"line": 1, "text": "# 一份普通日志…", "type": "note"}, ...]}
```

`entries` 是解析出来的记录，`notes` 是 `%commit` 收上来的注释，两者都有行号，
想「让模型只看注释」就只喂 `notes`，想「按注释给记录找原因」就按行号对齐。

## 文法范围

一行一条记录`时间戳 级别 若干 key=value`，行尾可以跟 `# 注释`。

| 部分 | 写法 |
| --- | --- |
| 时间戳 | `%token regex STAMP "[0-9]{4}-[0-9]{2}-[0-9]{2}[T ][0-9]{2}:[0-9]{2}:[0-9]{2}"` |
| 级别 | `%define INFO "INFO"` / `WARN` / `ERROR` / `DEBUG`（固定字面量，优先于标识符） |
| 字段 | `名字=值`，值可以是标识符、整数、IP（`%token regex IP`）或另一个时间戳 |
| 注释 | `%commit note "#[^\n]*"`，收进容器，不进语法层 |

几个刻意的取舍

- **IP 单列一条正则**。不写它的话 `10.0.0.1` 会先被 `NUMBER`（`[0-9]+`）吃掉
  `10`，然后卡在 `.` 上报认不出来的字符，最长匹配是按**已声明的正则**比的，
  没声明的写法谁也救不了。
- **用 `%tree` 遍历具体语法树**。Rust 产物的语义值必须 `Copy`，日志条目、字段表
  与 JSON 文本这类动态数据没法放进语义值；文法因此开 `%tree`，把 `String` /
  `BTreeMap` 的处理统一放到 `%code` 的 `pub` 辅助函数里，由 `%main` 调用
  `Parser::new().parse_tree(&text)` 取树，再连同 `engine.commits()` 一起渲染。
- **行号取 `STAMP` 叶子的 `location()`**。这样即使解析器已经读到下一条记录，
  行号依然准确对应本条记录的时间戳。
- **输入统一换行**。读文件时把 CRLF / CR 归一成 LF，与 Python 文本模式一致，
  `%commit` 收到的注释原文便不带行尾回车；期望文件也能跨平台共用。
- **stdout 固定成 UTF-8**。Rust 标准输出按 UTF-8 写中文，不受 Windows 控制台
  默认代码页影响。

## 样例与期望输出

`samples/`（成功 + 与 `expected/*.json` 逐行比对）

| 样例 | 覆盖 |
| --- | --- |
| `app.log` | 4 行日志（含文件头注释），INFO / WARN / ERROR、IP、数字字段、行尾注释 |
| `levels.log` | DEBUG 级别、没有注释的记录、只有一条注释的记录 |
| `one.log` | 最小输入，一条记录、零个注释 |

`samples-error/`（必须报错退出，stderr 首行与 `expected-error/*.txt` 一致）

| 样例 | 报错 |
| --- | --- |
| `bad_level.log` | 级别写了 `FATAL``期望 INFO / WARN / ERROR / DEBUG 之一，实际是 VARIABLE` |
| `bad_field.log` | 字段少了 `=``期望 ASSIGN，实际是 END` |

加样例就是往 `samples/` 放 `.log`、把跑出来的 JSON 存进 `expected/<名字>.json`
（先人工核对内容，再固化）；错误样例同理放 `samples-error/` +
`expected-error/<名字>.txt`（只比首行）。

## 这个工程用到生成器的哪些特性

| 用到的特性 | 位置 | 作用 |
| --- | --- | --- |
| `%mode lalr` | 文件头 | 一行一条记录，LALR(1) 足够，也不需要错误恢复 |
| `%tree` | 文件头 | 生成具体语法树 API，供 `%code` / `%main` 遍历 |
| `%token regex` | 词法段 | 时间戳、数字、IP 三条正则 Token |
| `%define` | 词法段 | 四个级别关键字（固定字面量，优先于标识符） |
| `%identifier` | 词法段 | 字段名与标识符取值 |
| `%commit` | 词法段 | `# …` 注释收进容器`engine.commits()` 里是 `ParserCommit { line, kind, text, ... }` |
| `location()` | `%code` | 从 `STAMP` 叶子节点取记录行号 |
| `parse_tree()` / `ParserFailure` | `%main` | 建树并取首条错误，按第 N 行第 M 列，…输出 |
| `%code ... %endcode` | 用户代码块 | `collect_entries`、`render_document` 与 JSON 字符串转义等 Rust 辅助函数 |
| `%main` | 文法末尾 | 命令行入口，读文件或 stdin → 解析 → 打印一行 JSON |
| `--lang rust` | 全流程 | 生成零外部依赖的 Cargo 工程，`Makefile` 直接编译运行 |
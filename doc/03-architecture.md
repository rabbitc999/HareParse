# 03 总体架构

语言与模式的组合限制、增量 API 范围统一见 [14 支持矩阵](14-language-mode-support.md)。当前代码生成目标只有 **C99** 与 **Rust**；`report` 只导出分析报告，不生成可运行解析器。Rust 词法器固定使用生成期 DFA，不依赖标准库正则或 `regex` crate。

## 1. 流水线

一次生成就是一条直线流水线，没有反向依赖：

```mermaid
flowchart TB
    A["argv"] --> M["src/cli.rs<br/>解析命令行、决定模式 / 输出目录 / 报告"]
    M --> P["Preprocessor<br/>%if 条件编译：按 --define 丢掉条件为假的行<br/>（逐行处理，保留到原文件的行号映射）"]
    P --> TD["TokenDict<br/>%token NAME include #quot;csv#quot;：把 CSV 第二列作为<br/>字面量别名追加到该 Token（全量唯一性判定）"]
    TD --> G["GrammarLoader<br/>文法文件文本 → GrammarConfig<br/>（词法、语法、指令、校验、字面量解码）"]
    G --> AN["Analysis<br/>按 mode 走 LL(0) / LL(1) / LL(k) / LR(0) / SLR(1) / SLR(k) /<br/>LALR(1) / LALR(k) / LR(1) / LR(k) / IELR(1)<br/>→ AnalysisResult（FIRST/FOLLOW、项集、ACTION/GOTO、冲突）<br/>（lex 不走分析层：直接跳到词法 DFA）"]
    AN --> PR["Project<br/>组装分文件工程（按 %lang / --lang 分岔）"]
    PR --> CG["CodeGenC99<br/>生成 C99 产物各段"]
    PR --> RS["CodeGenRust<br/>生成 Cargo.toml + src/parser.rs / token.rs / main.rs（Rust）"]
    PR --> AT["ActionTranslator<br/>翻译语义动作"]
    PR --> RX["RegexDfa<br/>正则 → DFA 表（C99 / Rust 共用生成期编译）"]
    CG --> OM["OrderedMap（文件名 → 内容）"]
    RS --> OM
    AT --> OM
    RX --> OM
    OM --> W["writeParserProject<br/>建目录、写文件、返回产物路径列表"]
```

关键点：

- **生成期算完一切**：FIRST/FOLLOW、项集族、ACTION/GOTO、正则 DFA 都在生成期算好，产物运行时不依赖生成器，也不依赖 `templates/`。
- **模板在构建期内联**：`tools/embed_templates.py` 把 `templates/` 下的模板生成为 `src/templates_data.rs` 里的字符串表，链接进可执行文件；详见 [`07-codegen.md`](07-codegen.md)。
- **两个代码生成后端**：缺省目标是 Rust（`src/code_gen_rust.rs` + `templates/rust_*`），`--lang c` 走 C99 后端（`src/code_gen_c99.rs` + `templates/c99_*`）；`--lang report` 只导出分析报告。两套后端不共享模板，只在「分析表 / 词法 DFA / 语义动作翻译」这几层复用生成期结果。
- **产物是自包含工程**：C99 只依赖 libc 与 libm；Rust 产物是 Cargo 工程，词法器由生成期 DFA 驱动，零外部依赖，可离线构建。`--lexer` 只接受 `dfa`。

## 2. 生成器目录

`src/` 与 `templates/` 中的入口、文法加载、分析、代码生成和产物模板组成生成器本体：

| 路径 | 职责 |
| --- | --- |
| `src/cli.rs` | CLI 入口与参数解析 |
| `src/preprocessor.rs`、`src/token_dict.rs`、`src/grammar_loader.rs` | 条件编译、词表展开和文法加载 |
| `src/analysis*.rs` | LL、LR、GLR、Earley、CYK 等模式分析 |
| `src/code_gen*.rs`、`src/project.rs` | 目标语言代码生成与工程组装 |
| `templates/` | 全部生成产物模板 |
| `src/` | 数据模型与公开接口 |

仓库中其他工程与附加库的归属见[仓库总览](02-overview.md)。

## 3. 模块职责

### 入口与基础模型

| 模块 | 主要类型 / 函数 | 职责 |
| --- | --- | --- |
| `src/cli.rs` | `CommandLine`、`printUsage`、`main` | 解析 `--grammar-file` / `--out-dir` / `--mode` / `--lang` / `--prefix` / `--teach` / `--no-teach` / `--mermaid` / `--no-mermaid` / `--report` / `--full-report` / `--dump-*`；命令行覆盖 `%mode` / `%lang` / `%teach` / `%mermaid`，目标语言缺省 `rust`；`--lexer` 只接受 `dfa`，`--namespace` 作为废弃选项保留但忽略 |
| `src/error.rs` | `Error`、`fail`、`fatalInternal` | 生成器的错误值（说明 + 原文件行号）与「内部错误」兜底；所有失败路径共用的错误槽 |
| `src/grammar_types.rs` | `OrderedMap`、`Grammar`、`Production`、`PriorityConfig`、`LexSpec`、`CopySpec`、`GrammarConfig` | 纯数据模型，不依赖其它模块 |
| `src/preprocessor.rs` | `Preprocessor`、`runConditions` | `%if` / `%elif` / `%else` / `%endif` 条件编译：在**解析文法之前**逐行处理，条件为假的整行丢掉（连解析都不做），保留「处理后行号 → 原文件行号」的映射供报错定位；条件表达式只认 `\|\|` / `&&` / `!` / 括号 / 变量名，取值来自 `--define` |
| `src/token_dict.rs` | `TokenDict`、`TokenDictExpandResult` | `%token NAME include "csv"` 展开：在 `Preprocessor` **之后**、`GrammarLoader` **之前**跑一次纯文本变换——读 CSV（只取第一列等于该 Token 名的行），把第二列作为**字面量**追加到该 Token 的别名列表，并合并成一条 `%token NAME "a\|b\|c"` 声明；别名唯一性在这里做**一次全量扫描**（同 Token 去重 / 跨 Token 重复报错 / 撞上已声明 Token 名报错）。不做正则、不新建 Token |

### 分析与动作翻译

| 模块 | 主要类型 / 函数 | 职责 |
| --- | --- | --- |
| `src/analysis*.rs` | `Analysis`、`AnalysisResult`、`LrItem` / `Lr1Item` / `LrAction` / `LrConflict` / `LrResolution` | 十一种分析（LL(0) / LL(1) / LL(k) / LR(0) / SLR(1) / SLR(k) / LALR(1) / LALR(k) / LR(1) / LR(k) / IELR(1)）、冲突消解、报告渲染（LR(0) 与 SLR 共用 LR(0) 项集构造；LR(1) 与 LALR / IELR 共用规范 LR(1) 构造；`src/analysis/modes/lrk.rs` 把「一个展望符」推广成 k 元组，LALR(k) / SLR(k) / LL(k) 各自接到经典路线上；`lr0` / `lr1` / `lrk` 恒放行未消解冲突、不用任何开关，`slr` / `lalr` / `ielr` / `lalrk` 只在 `%teach` / `--teach` 下放行）；见 [`06-analysis.md`](06-analysis.md) |
| `src/regex_dfa.rs` | `RegexNode`、`DfaProgram`、`CompiledRegex` | 正则字面量 → NFA → 子集构造 → 最小化 DFA、DFA 表生成 |

### 代码生成后端

| 模块 | 主要类型 / 函数 | 职责 |
| --- | --- | --- |
| `src/code_gen_c99.rs` | `CodeGenC99` | C99 产物每个片段的文本生成；`%tree` / 语义值类型（`%value_type` / `%union`）的分支都在这里拼 |
| `src/code_gen.rs` | `CodeGen` | 两个后端共用的那一小撮：`actionCases()`、`destructorSymbolGroups()`（仅 C99）、分段标记 `sectionMarker()` / `extractSection()`、`resolveLineDirectives()` 与两个 `#line` 占位符 |
| `src/code_gen_rust.rs` | `CodeGenRust` | Rust 产物生成：Cargo 工程（`Cargo.toml` + `src/parser.rs` / `token.rs` / `main.rs`），只用标准库；语义值按值拷贝（要 `Copy + Default + Debug`）、`%union` 落成带 `derive` 的 `ParserValue`；**词法正则固定生成期 DFA**，产物不依赖 `regex` crate；`%package`（crate 名）/ `%import` / `%class_body` 生效，`%destructor` 不支持（靠所有权回收） |
| `src/action_translator.rs` | `translate_action` | 语义动作 Pratt 翻译，按 C# / Rust / Go 三种风格参数输出目标语言表达式 |

### 工程组装、指令表与图示

| 模块 | 主要类型 / 函数 | 职责 |
| --- | --- | --- |
| `src/project.rs` | `ProjectRequest`、`generate_project` | 按目标语言组装产物文件与 `RESULT.md`，分派到 C99 / Rust / report |
| `src/mermaid.rs` | `Mermaid`、`MermaidDiagram` | 状态机图：把 LR 自动机（LR 项集 + GOTO + ACTION）与词法 DFA 画成 Mermaid `flowchart`，拼成自带 CSS、走 CDN 的自包含 HTML 页面；由 `%mermaid` / `--mermaid` 独立开关控制，与教学模式无关；见 [`06-analysis.md`](06-analysis.md) §5.4 |
| `src/utils.rs` | `Utils` | `loadTemplate`（内联表 + `SCRIPT_ENGINE_TEMPLATES` 覆盖）、`varCString`、`collapseBlankLines` |

## 4. 代码约定

- 命名空间统一 `HareParse`；内部实现放匿名命名空间或 `src/` 内部头。
- 命名：类型 `PascalCase`；函数/变量 `snake_case`；常量 `UPPER_SNAKE_CASE`。
- 字符串拼接统一走 `OrderedMap` 替换与 `String` 追加，避免生成期反复构造临时对象；`OrderedMap` 用 `BTreeMap` 之外的顺序容器保证插入序（产物顺序稳定）。
- 生成器用 `Result<_, Error>` 作为失败通道：会失败的下层函数返回 `Result`，用户输入错误由 `src/cli.rs` 统一打印并以退出码 1 结束；只有内联模板缺失、分段标记对不上这类生成器自身的问题才走 `fatal_internal()`。

## 5. 线程与状态

生成器是单线程、无全局可变状态的：`GrammarLoader` / `Analysis` / `Project` 都是静态方法或栈上对象，唯一的全局是内联模板表（只读）与模板缓存（`SCRIPT_ENGINE_TEMPLATES` 场景下按名缓存）。因此可以在一次进程里连续生成多份文法，CLI 目前只生成一份。

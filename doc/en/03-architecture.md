# 03 Overall Architecture

> This is the English edition. The Chinese edition is the default and is the one maintained first — see [中文文档](../README.md)。

The combination constraints of languages and modes, and the unified scope of the incremental API, are described in [14 Support Matrix](../14-language-mode-support.md).

## 1. Pipeline

A single generation run is a straight-line pipeline with no reverse dependencies:

```mermaid
flowchart TB
    A["argv"] --> M["main.cpp<br/>解析命令行、决定模式 / 输出目录 / 报告"]
    M --> P["Preprocessor<br/>%if 条件编译：按 --define 丢掉条件为假的行<br/>（逐行处理，保留到原文件的行号映射）"]
    P --> TD["TokenDict<br/>%token NAME include #quot;csv#quot;：把 CSV 第二列作为<br/>字面量别名追加到该 Token（全量唯一性判定）"]
    TD --> G["GrammarLoader<br/>文法文件文本 → GrammarConfig<br/>（词法、语法、指令、校验、字面量解码）"]
    G --> AN["Analysis<br/>按 mode 走 LL(0) / LL(1) / LL(k) / LR(0) / SLR(1) / SLR(k) /<br/>LALR(1) / LALR(k) / LR(1) / LR(k) / IELR(1)<br/>→ AnalysisResult（FIRST/FOLLOW、项集、ACTION/GOTO、冲突）<br/>（lex 不走分析层：直接跳到词法 DFA）"]
    AN --> PR["Project<br/>组装分文件工程（按 %lang / --lang 分岔）"]
    PR --> CG["CodeGenC99<br/>生成 C99 产物各段"]
    PR --> CP["CodeGenCpp17<br/>生成 parser.hpp / parser.cpp / main.cpp（C++17）"]
    PR --> PY["CodeGenPython<br/>生成 parser.py / main.py（Python，免编译）"]
    PR --> RS["CodeGenRust<br/>生成 Cargo.toml + src/parser.rs / token.rs / main.rs（Rust）"]
    PR --> AT["ActionTranslator<br/>翻译语义动作"]
    PR --> RX["RegexDfa<br/>正则 → DFA 表（C99 用）"]
    CG --> OM["OrderedMap（文件名 → 内容）"]
    CP --> OM
    PY --> OM
    RS --> OM
    AT --> OM
    RX --> OM
    OM --> W["writeParserProject<br/>建目录、写文件、返回产物路径列表"]
```

Key points:

- **Everything is computed at generation time**: FIRST/FOLLOW sets, item sets, ACTION/GOTO tables and regex DFAs are all computed ahead of time; generated artifacts depend neither on the generator nor on `templates/` at runtime.
- **Templates are inlined at build time**: `tools/embed_templates.py` turns the templates under `templates/` into a string table in `src/templates_data.rs`, linked into the executable; see [`07-codegen.md`](../07-codegen.md).
- **Four language backends**: the default target is C++17; `--lang c`, `--lang python` and `--lang rust` select the other three. They share no templates, only the generation-time results (analysis tables, lexical DFA, semantic-action translation).
- **The output artifacts are self-contained projects**: C99 depends only on libc and libm; C++17 only on the standard library and libm; Python outputs are just `parser.py` / `main.py`; Rust outputs a Cargo project that uses the official `regex` crate by default (`%lexer dfa` removes that dependency).

## 2. Generator Directory

The entry point, grammar loading, analysis, and code generation under `src/`, plus the output templates under `templates/`, make up the generator proper:

| Path | Responsibility |
| --- | --- |
| `src/cli.rs` | CLI entry point and argument parsing |
| `src/preprocessor.rs`, `src/token_dict.rs`, `src/grammar_loader.rs` | Conditional compilation, token dictionary expansion, and grammar loading |
| `src/analysis*.rs` | Mode analysis for LL, LR, GLR, Earley, CYK, etc. |
| `src/code_gen*.rs`, `src/project.rs` | Target-language code generation and project assembly |
| `templates/` | All output artifact templates |
| `src/` | Data models and public interfaces |
| `` | Topic-specific documentation for the generator |

For the ownership of the other projects and add-on libraries in the repository, see [Repository Overview](../02-overview.md).

## 3. Module Responsibilities

### Entry Point and Core Data Models

| Module | Main types / functions | Responsibility |
| --- | --- | --- |
| `src/cli.rs` | `CommandLine`, `printUsage`, `main` | Parses `--grammar-file` / `--out-dir` / `--mode` / `--lang` / `--class` / `--teach` / `--no-teach` / `--mermaid` / `--no-mermaid` / `--report` / `--full-report` / `--dump-*`; the command line overrides `%mode` / `%lang` / `%class` / `%teach` / `%mermaid`, and the target language defaults to `cpp17`; `--class` applies only to Python artifacts and `%namespace` only to C++17 artifacts, and a mismatch is reported before generation begins |
| `src/error.rs` | `Error`, `fail`, `fatalInternal` | The generator's error value (message + original file line number) and the "internal error" fallback; the error slot shared by all failure paths |
| `src/grammar_types.rs` | `OrderedMap`, `Grammar`, `Production`, `PriorityConfig`, `LexSpec`, `CopySpec`, `GrammarConfig` | Pure data model, independent of other modules |
| `src/preprocessor.rs` | `Preprocessor`, `runConditions` | `%if` / `%elif` / `%else` / `%endif` conditional compilation: processed line by line **before the grammar is parsed**, dropping whole lines whose condition is false (without even parsing them), and keeping a "processed line number → original file line number" mapping for error localization; conditional expressions recognize only `\|\|` / `&&` / `!` / parentheses / variable names, with values coming from `--define` |
| `src/token_dict.rs` | `TokenDict`, `TokenDictExpandResult` | `%token NAME include "csv"` expansion: a single plain-text transformation run **after** `Preprocessor` and **before** `GrammarLoader` — it reads the CSV (taking only rows whose first column equals that token name), appends the second column as a **literal** to that token's alias list, and merges them into one `%token NAME "a\|b\|c"` declaration; alias uniqueness is enforced here by a **single full scan** (dedup within a token / error on duplicates across tokens / error on collision with an already-declared token name). It does no regex and creates no new tokens |

### Analysis and Action Translation

| Module | Main types / functions | Responsibility |
| --- | --- | --- |
| `src/analysis*.rs` | `Analysis`, `AnalysisResult`, `LrItem` / `Lr1Item` / `LrAction` / `LrConflict` / `LrResolution` | Eleven analyses (LL(0) / LL(1) / LL(k) / LR(0) / SLR(1) / SLR(k) / LALR(1) / LALR(k) / LR(1) / LR(k) / IELR(1)), conflict resolution, and report rendering (LR(0) and SLR share the LR(0) item set construction; LR(1) and LALR / IELR share the canonical LR(1) construction; `src/analysis/modes/lrk.rs` generalizes "one lookahead" into a k-tuple, with LALR(k) / SLR(k) / LL(k) each hooked onto the classic routes; `lr0` / `lr1` / `lrk` always permit unresolved conflicts with no switch needed, while `slr` / `lalr` / `ielr` / `lalrk` permit them only under `%teach` / `--teach`); see [`06-analysis.md`](../06-analysis.md) |
| `src/regex_dfa.rs` | `RegexNode`, `DfaProgram`, `CompiledRegex` | Regex literal → NFA → subset construction → minimized DFA, and DFA table generation |

### Code Generation Backends

| Module | Main types / functions | Responsibility |
| --- | --- | --- |
| `src/code_gen_c99.rs` | `CodeGenC99` | Text generation for each fragment of the C99 artifacts; the branches for `%tree` / the semantic value type (`%value_type` / `%union`) are all assembled here |
| `src/code_gen.rs` | `CodeGen` | The small shared portion across backends: `actionCases()` (C99 / C++17 / Python), `destructorSymbolGroups()` (C99 / C++17), the section markers `sectionMarker()` / `extractSection()`, `resolveLineDirectives()`, and the two `#line` placeholders |
| `src/code_gen_cpp17.rs` | `CodeGenCpp17` | C++17 artifact generation: namespace `Parser` (changeable via `%namespace`), `class Engine` + d-pointer, `std::string_view` / `std::vector` / `std::unique_ptr`, and the analysis table re-laid-out as `inline constexpr`; **custom allocators are not supported** |
| `src/code_gen_python.rs` | `CodeGenPython` | Python artifact generation: module-level constants / `Token` / `Tree` / `ParserError` plus one ordinary class (`%class` / `--class` changes the class name, defaulting to `Parser`), with `run_text` / `run` / `parse_tree` + `_apply_action`; it supports `%code ... %endcode` user code and rejects C-only constructs like `%value_type` / `%union` / `%namespace` at generation time |
| `src/code_gen_rust.rs` | `CodeGenRust` | Rust artifact generation: a Cargo project (`Cargo.toml` + `src/parser.rs` / `token.rs` / `main.rs`), where computation uses only the standard library; semantic values are copied by value (requiring `Copy + Default + Debug`), and `%union` becomes a `ParserValue` with `derive`; **lexical regex uses the official `regex` crate** (there is no DFA table in the artifacts — the patterns are handed to it as-is, each compiled once inside a `OnceLock`); `%package` (crate name) / `%import` / `%class_body` take effect, while **`%destructor` is not supported** (relying on ownership reclamation) |

### Project Assembly, Directive Table, and Diagrams

| Module | Main types / functions | Responsibility |
| --- | --- | --- |
| `src/mermaid.rs` | `Mermaid`, `MermaidDiagram` | State machine diagrams: draws the LR automaton (LR item sets + GOTO + ACTION) and the lexical DFA as a Mermaid `flowchart`, assembling a self-contained HTML page with its own CSS served over a CDN; controlled by the independent `%mermaid` / `--mermaid` switch, unrelated to teaching mode; see [`06-analysis.md`](../06-analysis.md) §5.4 |
| `src/utils.rs` | `Utils` | `loadTemplate` (the inline table + `SCRIPT_ENGINE_TEMPLATES` override), `varCString`, `collapseBlankLines` |

## 4. Code Conventions

- The namespace is uniformly `HareParse`; internal implementations go in an anonymous namespace or an internal header under `src/`.
- Naming: classes use `PascalCase`; functions/variables use `camelCase`; class members use the `m_`
  prefix; constants use the `k_` prefix; statics/globals use the `s_` prefix.
- Comments use Doxygen (`@brief` / `@param` / `@retval`), consistent with the `Qt`-style naming.
- String concatenation uniformly goes through `OrderedMap` substitution and `std::string` appending, to avoid
  repeatedly constructing temporaries at generation time; `OrderedMap` uses a `vector` + linear search to guarantee insertion order (keeping artifact order stable).
- The generator **does not use exceptions** (buildable with `-fno-exceptions`): lower-level functions that can fail uniformly
  use "a `bool` return + a trailing `Error &` out-parameter", writing a Chinese message and line number into `Error`
  (`src/error.rs`) on error and returning immediately, with the caller propagating it upward as-is;
  `main` checks only once at each call site, uniformly printing `错误：...` and exiting with a non-zero code.
- Only one "internal error" exit is kept: `fatalInternal()` (for situations that cannot happen by design, such as a missing
  inline template, mismatched section markers, or `OrderedMap::at` failing to find a key) prints and then terminates immediately,
  strictly separated from user input errors.

## 5. Threads and State

The generator is single-threaded and has no mutable global state: `GrammarLoader` / `Analysis` / `Project`
are all static methods or stack objects, and the only globals are the inline template table (read-only) and the template cache
(cached by name in the `SCRIPT_ENGINE_TEMPLATES` scenario). It can therefore generate multiple grammars consecutively within
a single process, although the CLI currently generates only one.

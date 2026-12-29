# 03 Overall Architecture

> This is the English edition. The Chinese edition is the default and is the one maintained first — see [中文文档](../README.md)。

Language/mode combinations and the incremental-API scope are described in [14 Support Matrix](../14-language-mode-support.md). The only code-generation targets now are **C99** and **Rust**; `report` exports analysis only and produces no runnable parser. The Rust lexer always uses a generation-time DFA — no standard-library regex fallback and no `regex` crate.

## 1. Pipeline

A single generation run is a straight-line pipeline with no reverse dependencies:

```mermaid
flowchart TB
    A["argv"] --> M["src/cli.rs<br/>parse CLI, decide mode / output dir / report"]
    M --> P["Preprocessor<br/>%if: drop lines whose condition is false via --define<br/>keep a mapping to original line numbers"]
    P --> TD["TokenDict<br/>%token NAME include #quot;csv#quot;: append the CSV's<br/>second column as literal aliases"]
    TD --> G["GrammarLoader<br/>grammar text -> GrammarConfig<br/>(lexer, grammar, directives, validation, literals)"]
    G --> AN["Analysis<br/>LL(0)/LL(1)/LL(k)/LR(0)/SLR(1)/SLR(k)/<br/>LALR(1)/LALR(k)/LR(1)/LR(k)/IELR(1)<br/>-> AnalysisResult (FIRST/FOLLOW, item sets, ACTION/GOTO, conflicts)<br/>(lex skips analysis and goes straight to the lexical DFA)"]
    AN --> PR["Project<br/>assemble the file project (branches on %lang / --lang)"]
    PR --> CG["CodeGenC99<br/>generate C99 fragments"]
    PR --> RS["CodeGenRust<br/>Cargo.toml + src/parser.rs / token.rs / main.rs"]
    PR --> AT["ActionTranslator<br/>translate semantic actions"]
    PR --> RX["RegexDfa<br/>regex -> DFA tables (shared by C99 / Rust)"]
    CG --> OM["OrderedMap (file name -> content)"]
    RS --> OM
    AT --> OM
    RX --> OM
    OM --> W["writeParserProject<br/>create dirs, write files, return artifact paths"]
```

Key points:

- **Everything is computed at generation time**: FIRST/FOLLOW sets, item sets, ACTION/GOTO tables and regex DFAs are all computed ahead of time; generated artifacts depend neither on the generator nor on `templates/` at runtime.
- **Templates are inlined at build time**: `tools/embed_templates.py` turns templates under `templates/` into a string table in `src/templates_data.rs`, linked into the executable; see [`07-codegen.md`](../07-codegen.md).
- **Two code-generation backends**: the default target is Rust (`src/code_gen_rust.rs` + `templates/rust_*`), while `--lang c` selects C99 (`src/code_gen_c99.rs` + `templates/c99_*`). `--lang report` exports analysis only. The two backends share no templates, only generation-time results (analysis tables, lexical DFA, semantic-action translation).
- **Self-contained projects**: C99 depends only on libc and libm; Rust outputs a Cargo project whose lexer is driven by generation-time DFA tables, with zero external dependencies and offline builds. `--lexer` accepts only `dfa`.

## 2. Generator Directory

| Path | Responsibility |
| --- | --- |
| `src/cli.rs` | CLI entry point and argument parsing |
| `src/preprocessor.rs`, `src/token_dict.rs`, `src/grammar_loader.rs` | Conditional compilation, token dictionary expansion, grammar loading |
| `src/analysis*.rs` | Mode analysis for LL, LR, GLR, Earley, CYK, etc. |
| `src/code_gen*.rs`, `src/project.rs` | Target-language code generation and project assembly |
| `templates/` | All output artifact templates |
| `src/` | Data models and public interfaces |

For the ownership of the other projects and add-on libraries in the repository, see [Repository Overview](../02-overview.md).

## 3. Module Responsibilities

### Entry Point and Core Data Models

| Module | Main types / functions | Responsibility |
| --- | --- | --- |
| `src/cli.rs` | `CommandLine`, `printUsage`, `main` | Parses `--grammar-file` / `--out-dir` / `--mode` / `--lang` / `--prefix` / `--teach` / `--no-teach` / `--mermaid` / `--no-mermaid` / `--report` / `--full-report` / `--dump-*`; the command line overrides `%mode` / `%lang` / `%teach` / `%mermaid`, and the target language defaults to `rust`. `--lexer` accepts only `dfa`; `--namespace` is kept as a deprecated, ignored option |
| `src/error.rs` | `Error`, `fail`, `fatalInternal` | The generator's error value (message + original line number) and the "internal error" fallback |
| `src/grammar_types.rs` | `OrderedMap`, `Grammar`, `Production`, `PriorityConfig`, `LexSpec`, `CopySpec`, `GrammarConfig` | Pure data model, independent of other modules |
| `src/preprocessor.rs` | `Preprocessor`, `runConditions` | `%if` / `%elif` / `%else` / `%endif` conditional compilation, processed line by line **before** the grammar is parsed, keeping a mapping back to original line numbers |
| `src/token_dict.rs` | `TokenDict`, `TokenDictExpandResult` | `%token NAME include "csv"` expansion: a plain-text transformation run after `Preprocessor` and before `GrammarLoader`; alias uniqueness is checked in one full scan |

### Analysis and Action Translation

| Module | Main types / functions | Responsibility |
| --- | --- | --- |
| `src/analysis*.rs` | `Analysis`, `AnalysisResult`, `LrItem` / `Lr1Item` / `LrAction` / `LrConflict` / `LrResolution` | Eleven analyses, conflict resolution, and report rendering; see [`06-analysis.md`](../06-analysis.md) |
| `src/regex_dfa.rs` | `RegexNode`, `DfaProgram`, `CompiledRegex` | Regex literal -> NFA -> subset construction -> minimized DFA, and DFA table generation |

### Code Generation Backends

| Module | Main types / functions | Responsibility |
| --- | --- | --- |
| `src/code_gen_c99.rs` | `CodeGenC99` | Text generation for each C99 artifact fragment; `%tree` and semantic value type branches (`%value_type` / `%union`) are assembled here |
| `src/code_gen.rs` | `CodeGen` | The small shared portion: `actionCases()`, `destructorSymbolGroups()` (C99 only), section markers, `resolveLineDirectives()` and the two `#line` placeholders |
| `src/code_gen_rust.rs` | `CodeGenRust` | Rust artifact generation: a Cargo project using only the standard library; semantic values are copied by value (requiring `Copy + Default + Debug`), `%union` becomes a derived `ParserValue`; **lexical regex is always a generation-time DFA** with no `regex` crate dependency; `%package` / `%import` / `%class_body` take effect, `%destructor` is unsupported |
| `src/action_translator.rs` | `translate_action` | Pratt semantic-action translator with C# / Rust / Go style parameters |

### Project Assembly, Directive Table, and Diagrams

| Module | Main types / functions | Responsibility |
| --- | --- | --- |
| `src/project.rs` | `ProjectRequest`, `generate_project` | Assembles artifact files and `RESULT.md`, dispatching to C99 / Rust / report |
| `src/mermaid.rs` | `Mermaid`, `MermaidDiagram` | Draws LR automata and lexical DFAs as Mermaid `flowchart`s; controlled by `%mermaid` / `--mermaid` |
| `src/utils.rs` | `Utils` | `loadTemplate` (inline table + `SCRIPT_ENGINE_TEMPLATES` override), `varCString`, `collapseBlankLines` |

## 4. Code Conventions

- Types use `PascalCase`; functions and variables use `snake_case`; constants use `UPPER_SNAKE_CASE`.
- String concatenation goes through `OrderedMap` substitution plus `String` appends to keep artifact order stable.
- The generator uses `Result<_, Error>` as its failure channel; user errors are printed uniformly by `src/cli.rs` and exit with code 1. Only generator-internal failures (missing inline template, mismatched section markers, etc.) go through `fatal_internal()`.

## 5. Threads and State

The generator is single-threaded and has no mutable global state: `GrammarLoader` / `Analysis` / `Project` are static methods or stack objects, and the only globals are the read-only inline template table and the template cache in the `SCRIPT_ENGINE_TEMPLATES` scenario. Multiple grammars can therefore be generated consecutively in one process, although the CLI currently generates only one.

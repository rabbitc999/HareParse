# 13 Target Languages, Products and APIs (User Manual)

This chapter records the four remaining code-generation targets: C99, C++17, Rust and
Python. `--lang report` writes only the analysis report and generates no code.
Other language backends have been removed.

Backend implementation: [07-codegen.md](07-codegen.md). Product APIs:
[08-generated-code.md](08-generated-code.md). Modes: [12-modes.md](12-modes.md).
Support matrix: [14-language-mode-support.md](14-language-mode-support.md).

## Target languages and products

The target language comes from, in priority order:

1. `--lang {c,cpp17,cpp,python,rust,report}` on the command line;
2. `%lang {c,cpp17,cpp,python,rust,report}` in the grammar;
3. the default `cpp17`.

`cpp` is an alias for `cpp17` and produces identical output.

| `--lang` | Product |
| --- | --- |
| `c` | C99 lexer, parser, tables, `Makefile` / `CMakeLists.txt`; `%prefix` / `--prefix` changes the public symbol prefix |
| `cpp17` / `cpp` | C++17 project (`parser.hpp` / `parser.cpp` / `main.cpp`); `%namespace` / `--namespace` changes namespace and filename prefix; default target |
| `python` | `parser.py` + `main.py`, run directly; `%class` / `--class` changes the parser class |
| `rust` | Cargo project (`Cargo.toml` + `src/`); `%package` / `%import` sets the module path and imports |
| `report` | Only `report.txt` (raw analysis report) and `RESULT.md`; no code |

The report target is dispatched before every mode/codegen branch: it generates no
code, copies no `%copy` files and writes no build files. Codegen-only directives such
as `%cpp_only`, `%class` and `%destructor` are reported as ignored.

## Lexer engines

| Target | Values | Default | Notes |
| --- | --- | --- | --- |
| C++17 | `--lexer std|dfa|vm` | `std` | `dfa` uses proven ASCII subset tables; `vm` is the budgeted ordered runtime |
| Rust | `--lexer std|dfa` | `std` | `dfa` emits standalone tables with no `regex` dependency |
| Python | `--lexer std|dfa` | `std` | `std` uses `re`; `dfa` emits generation-time tables with no `re` dependency |
| C99 | Built-in shared DFA / VM | — | Chosen automatically from regex compatibility |

`%lexer std|dfa|vm` and the command-line `--lexer` are the only entry points (the
command line wins). `vm` falls back to `std` for Rust and Python; report mode and
C99 do not use this directive.

Python's DFA path accepts only the proven ASCII subset. If any `%token regex`,
`%identifier` or `%commit` rule falls outside it, the whole lexer falls back to `re`;
`--check` explains each rule.

## Language-specific directives

| Directive | Target | Purpose |
| --- | --- | --- |
| `%namespace` / `--namespace` | C++17 | Namespace and filename prefix |
| `%prefix` / `--prefix` | C99 | Public symbol prefix |
| `%class` / `--class` | Python | Parser class name |
| `%package` / `%import` / `%class_body` | Rust | Module path, `use` lines, user body in the impl block |
| `%value_type` / `%union` / `%token <member>` / `%destructor` | C99 / C++17 | C-style semantic value model |

## Common product files

| File | Purpose |
| --- | --- |
| `parser.h` / `parser.c` / `parser_token.*` / `parser_table.c` | C99 |
| `parser.hpp` / `parser.cpp` / `main.cpp` | C++17 |
| `parser.py` / `main.py` | Python |
| `Cargo.toml` / `src/parser.rs` / `src/token.rs` / `src/main.rs` | Rust |
| `report.txt` | Raw analysis report for `--lang report` |
| `RESULT.md` | Generation summary, product list and usage |
| `.hareparse-manifest` | Manifest used by `clear` |

Generated products are maintained by the generator; edit the grammar and
`%code` / `%epilogue` / `%main` instead.

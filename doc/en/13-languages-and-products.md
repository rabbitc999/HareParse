# 13 Target Languages, Products and APIs (User Manual)

This chapter records the two remaining code-generation targets: C99 and Rust.
`--lang report` writes only the analysis report and generates no code.
Other language backends have been removed.

Backend implementation: [07-codegen.md](07-codegen.md). Product APIs:
[08-generated-code.md](08-generated-code.md). Modes: [12-modes.md](12-modes.md).
Support matrix: [14-language-mode-support.md](14-language-mode-support.md).

## Target languages and products

The target language comes from, in priority order:

1. `--lang {c,rust,report}` on the command line;
2. `%lang {c,rust,report}` in the grammar;
3. the default `rust`.

| `--lang` | Product |
| --- | --- |
| `c` | C99 lexer, parser, tables, `Makefile` / `CMakeLists.txt`; `%prefix` / `--prefix` changes the public symbol prefix |
| `rust` | Cargo project (`Cargo.toml` + `src/`), standard library only; `%package` / `%import` sets the module path and imports; lexer uses generation-time DFA |
| `report` | Only `report.txt` (raw analysis report) and `RESULT.md`; no code |

The report target is dispatched before every mode/codegen branch: it generates no
code, copies no `%copy` files and writes no build files. Codegen-only directives such
as `%destructor` are reported as ignored.

## Lexer engines

| Target | Values | Default | Notes |
| --- | --- | --- | --- |
| Rust | `dfa` only | `dfa` | The lexer always uses generation-time DFA tables; no standard-library regex; the old `std` / `vm` values are removed |
| C99 | Built-in shared DFA / VM | — | Chosen automatically from regex compatibility |

`%lexer dfa` and `--lexer dfa` are the only entry points. Report mode and C99 do not
use this directive. Rust regexes that a DFA cannot express (lookahead, lookbehind,
backreferences) are rejected at generation time; there is no fallback to a regex library.

## Language-specific directives

| Directive | Target | Purpose |
| --- | --- | --- |
| `%prefix` / `--prefix` | C99 | Public symbol prefix |
| `%package` / `%import` / `%class_body` | Rust | Module path, `use` lines, user body in the impl block |
| `%value_type` / `%union` / `%token <member>` / `%destructor` | C99 | C-style semantic value model |

The old `%namespace` / `--namespace` / `%class` / `--class` options are still accepted
for legacy scripts but no longer affect generated products.

## Common product files

| File | Purpose |
| --- | --- |
| `parser.h` / `parser.c` / `parser_token.*` / `parser_table.c` | C99 |
| `Cargo.toml` / `src/parser.rs` / `src/token.rs` / `src/main.rs` | Rust |
| `report.txt` | Raw analysis report for `--lang report` |
| `RESULT.md` | Generation summary, product list and usage |
| `.hareparse-manifest` | Manifest used by `clear` |

Generated products are maintained by the generator; edit the grammar and
`%code` / `%epilogue` / `%main` instead.

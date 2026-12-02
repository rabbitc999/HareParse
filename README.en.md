# HareParse · Parser Generator

<img src="image/gram-editor-256.png" alt="HareParse parser generator icon" width="120" align="right" />

HareParse generates a lexer, a parser and a buildable project from a single **grammar definition file** (`.gram`), together
with an analysis report. It targets language front ends, configuration formats and teaching examples:
**nine target languages** and **sixteen analysis modes**, with incremental APIs for C++17 and Rust.
One grammar is both the syntax definition and the documentation — declarations such as `%token`,
`%identifier` and `%trivia` *are* the lexical rules, and productions name keywords, blocks and
commands instead of "extracting lexemes" with one large regular expression.

![HareParse parser generator overview](tools/overview/HareParse-overview.png)

[Open the scalable overview](tools/overview/HareParse-overview.svg) · [Full generator manual](doc/11-grammar-usage.md) · [Documentation index](doc/en/README.md)

> This is the English edition. The Chinese edition is the default and is the one maintained first —
> see [中文 README](README.md). Where the two disagree, the Chinese one wins.

## Quick start

```sh
sh build.sh    # cargo build --release, then copy the binary to build/bin/HareParse(.exe)
./build/bin/HareParse --grammar-file example/calculator/calc.gram --mode ielr --lang cpp17 --out-dir build/examples/calc-parser
make -C build/examples/calc-parser
```

On Windows the executable is `build/bin/HareParse.exe`. The default target language is C++17 and the
default analysis mode is IELR(1); `--lang` and `--mode` on the command line override `%lang` and
`%mode` in the grammar. The generated directory holds the sources, the build files and a `RESULT.md`
report — state counts, conflicts and parseability are all in there (it is the brief form by default;
add `--full-report` for the full analysis report at the end). For grammar definition file syntax and every
command-line option see the [usage manual](doc/11-grammar-usage.md).

## Supported target languages and analysis modes

| Output | Coverage |
| --- | --- |
| C99 | 13 modes |
| C++17, Python, C#, Rust, Go | 16 modes each |
| Java, JavaScript/TypeScript | DD, Earley, CYK |
| Lepus | All 16 modes |
| `--lang gram` | Export the original grammar and the analysis report; covers all 16 modes |

The sixteen modes include LL, LR, GLR, Earley, CYK, recursive-descent DD and `lex`, which emits the
lexer only. The exact coverage, limits and the C++17 / Rust incremental APIs are governed by the
[support matrix](doc/14-language-mode-support.md).

## Generate Lepus code

Use `--lang lepus` (or `%lang lepus` in the grammar) to generate a self-contained
`parser.lep` and `RESULT.md` directly from a grammar definition file. Run or compile it with Lepus:

```sh
./build/bin/HareParse example/lepus/lepus_lr1.gram --lang lepus --mode ielr --out-dir build/examples/lepus-parser
lepus run build/examples/lepus-parser/parser.lep
# Enter 1+(2*3) to get 7
lepus build build/examples/lepus-parser/parser.lep --out build/examples/lepus-parser/parser
```

Use `--mode "LL(2)"` or `--mode "LR(2)"` to set the lookahead width, and `--mode glr` to retain multiple successful derivations.
The generated parser provides `Parser::runText`, `Parser::runTokens`, and syntax-tree results.
Semantic actions and `%code` / `%main` / `%epilogue` sections must contain Lepus code.
The default entry point reads one line from standard input; the default semantic value is `float64`.
See the [Lepus backend reference](doc/23-lepus-backend.md) for APIs, directive limitations and
regression commands, and [`lepus_ll1.gram`](example/lepus/lepus_ll1.gram) for an LL(1) example.

## Implementation structure

| Location | Contents |
| --- | --- |
| [`src/`](src/) | The generator itself (Rust): grammar loading, per-mode front ends, code emission, diagnostics and reports; `src/lsp/` is the embedded language server for grammar files |
| [`templates/`](templates/) | Output templates per target language (inlined at build time via `include_str!`) |
| [`example/`](example/) | Example grammars and expected output |
| [`vscode/`](vscode/README.md) | Editor support for grammar files (highlighting, completion, diagnostics); the language server is the embedded `HareParse lsp` |
| `library/` | General libraries alongside the generator (each with its own README); `library/transfer` lowers quadruples to target-machine code |

For implementation details see the [architecture document](doc/03-architecture.md); for the trade-offs
between modes and backends see the [support matrix](doc/14-language-mode-support.md).

## Embedded language server

The same executable is also the language server for grammar files; the VS Code extension uses it directly:

```sh
HareParse lsp --stdio           # editor use: Content-Length framing + JSON-RPC
HareParse lsp --check FILE      # one-shot validation, prints FILE:line:col: level: message
```

Diagnostics, hover, completion, go-to-definition, document symbols, semantic highlighting, conservative
formatting and quick fixes all live there, plus `gram/symbolIndex` for workspace rename. The implementation
is in [`src/lsp/`](src/lsp/); editor wiring is described in [`library/lsp/README.md`](library/lsp/README.md).

## Build

The generator is a Rust project (`Cargo.toml` + `src/`, edition 2021) with no third-party
crates: the template engine is built in at `src/template_engine.rs`, and the standalone crate
with the same code lives in `library/template-rust`.

```sh
sh build.sh            # cargo build --release, then copy the binary to build/bin/HareParse(.exe)
sh build.sh debug      # debug build, copied to build/bin/ as well
cargo test             # unit + integration tests (including byte-exact CLI comparisons)
sh ci/run.sh           # gate: build --release + test (CI runs this same script)
sh ci/run.sh --lint    # plus cargo clippy --all-targets
sh clear.sh --dry-run  # preview what target/, build/ and tmp/ would lose
sh clear.sh            # clean build artifacts and caches
```

Git Bash on Windows, POSIX shell on Linux/macOS. The build entry point only does two things:
run cargo and copy the executable to `build/bin/` — the VS Code extension and the release
script both take the binary from there. Templates, the bilingual message table, the offline
manual and the Unicode data tables are all committed as version-controlled generated files,
so `cargo build` works without Python; after editing `templates/`, `i18n/messages.tsv` or
`doc/`, rerun the matching `tools/embed_*.py` / `tools/gen_i18n.py`.

Adding a module needs no build-script change: the `pub mod` list in `src/lib.rs` is the
whole manifest.

## Gates and packaging

Local runs and CI share one entry point and need no root:

```sh
sh ci/run.sh        # build the generator + the full test suite
sh ci/run.sh --lint # plus clippy
```

Release artifacts are produced by `vscode/tools/embed-compiler.js`, which embeds
`build/bin/HareParse(.exe)` into the VS Code extension before packaging; see
[`doc/22-vscode-workflow.md`](doc/22-vscode-workflow.md).

## Documentation and license

The [repository documentation index](doc/02-overview.md) gathers all documents; the project story is
[01 Max-Level Grammar and a Big Cleanup](doc/01-gram-legend.md). Collaboration and artifact-maintenance rules
are in [`AGENTS.md`](AGENTS.md); the license is in [`LICENSE`](LICENSE) (MIT).

English pages live in [`doc/en/`](doc/en/README.md); the low-level specifications without an English
edition are linked to the Chinese originals from that index.

## Neighbouring projects (split out)

The sections above cover this repository's main body, HareParse; the projects below sit alongside it
and evolve independently — the front ends of several of them **are generated by HareParse** (they are
both users and the best test cases). Overview diagrams for each project are in
[`tools/overview/`](tools/overview/), maintained by the projects themselves.

| Project | What it is | Entry point |
| --- | --- | --- |
| **Lepus** | A statically typed language with value semantics, explicit borrowing and moves, and lifetime checks. HareParse generates its C++17 front end from `example/lepus/lepus_lr1.gram`; the checked AST is compiled through LLVM. Its compiler also builds the new Lepus output target of HareParse | <https://github.com/rabbitc999/Lepus> |
| **MetroLang** | Toolchain for a metro-network data language: compiler, templated decompiler, self-contained HTML/SVG maps, Dijkstra route queries and an interactive viewer; the front end is generated from `metrolang.gram` (169 keywords, one production each, 842 states · 0 conflicts) — **split into a standalone repository** | <https://github.com/rabbitc999/metro-lang> |
| **RustView** | **Borrow-semantics visualisation** for a minimalist Rust pseudo-language (teaching): moves, borrows, conflicts and dangling references drawn as dependency-free SVG + HTML; the front end is generated from `rust_subset.gram`, with the 1.0 feature set frozen — **split into a standalone repository** | <https://github.com/rabbitc999/rust-view> |

General libraries alongside the generator — [`library/allocator`](library/allocator/README.md) (C99
pools and container adapters for the `Memory` namespace), [`library/transfer`](library/transfer/README.md)
(quadruples → basic blocks / CFG / target machine), [`library/preprocess`](library/preprocess/README.md),
[`library/template`](library/template/README.md), [`library/json`](library/json/README.md),
[`library/toml`](library/toml/README.md) and others — each have their own README.

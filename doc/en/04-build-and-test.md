# 04 Build, Templates, and Smoke Tests

Language/mode combinations are described in [14 Support Matrix](../14-language-mode-support.md). The only code-generation targets now are **C99** and **Rust**; `report` exports analysis only. The Rust lexer always uses a generation-time DFA, so generated Rust projects have zero external dependencies. Incremental Cargo builds and the generated parser's incremental parsing API are different concepts.

> Since v1.5.0 the generator itself is a **Rust** project (`Cargo.toml` + `src/`); the former C++ implementation (`source/`, Makefile, CMakeLists.txt) has been removed. All build commands below use cargo. The artifact-testing half (generate -> compile -> feed input) is language-agnostic.

## Unified regression entry point

```sh
sh ci/run.sh            # cargo build --release + cargo test
sh ci/run.sh --lint     # plus cargo clippy --all-targets
```

CI (`.github/workflows/hareparse-ci.yml`) runs the same script on pushes to master, PRs, and `v*` tags. Tests come in two groups:

- **Unit tests** (`#[cfg(test)]` under `src/**`): grammar loading, preprocessing, token dictionary expansion, analysis modes, action translation, regex DFA, template engine, and generation cache.
- **Integration tests** (`tests/*.rs`): `code_gen_c99.rs`, `code_gen_rust.rs`, `project.rs`, `mermaid.rs`, `package.rs`, `manual.rs`, and `tests/cli.rs`, which compares stdout / stderr / exit codes byte-for-byte against `tests/support/cli_cases.rs`.

## 1. Dependencies

| Purpose | Dependency |
| --- | --- |
| Build the generator | Rust toolchain (stable, `edition 2021`) |
| Build command | `cargo` at the repository root; no third-party crates |
| Inline templates / manual / i18n | Python 3 (only needed after editing `templates/`, `doc/`, or `i18n/messages.tsv`) |
| Compile generated artifacts | C99: a C99 compiler plus `libm`; Rust: `cargo` with the standard library only (offline builds work) |

The generator uses only the standard library plus a repository-local template engine (`src/template_engine.rs`), with no third-party crates (Windows additionally uses `windows-sys` for console APIs). Templates are inlined at build time, so runtime never reads `templates/`.

## 2. Build

```sh
sh build.sh                      # copies the binary to build/bin/HareParse(.exe)
cargo build --release            # binary stays in target/release/
```

`sh build.sh debug` builds the debug profile; extra arguments are passed through as `sh build.sh release -- <cargo args>`.

There is no manifest file for source modules: the `pub mod` declarations in `src/lib.rs` are the module list. New analysis modes are registered in `src/analysis/modes/mod.rs`.

The generator uses `Result<_, Error>` as its failure channel. User errors are printed uniformly by `src/cli.rs` and exit with code 1; only generator-internal failures (missing inline template, mismatched section markers, etc.) go through `fatal_internal()`.

## 3. Inlined assets

Templates are under `templates/*.tmpl` and inlined by `tools/embed_templates.py` into `src/templates_data.rs`. The embedded manual is generated from `doc/` by `tools/embed_manual.py` into `src/manual_data.rs`. The bilingual message table is generated from `i18n/messages.tsv` by `tools/gen_i18n.py` into `src/i18n_messages.rs`:

```sh
python3 tools/embed_templates.py
python3 tools/embed_manual.py
python3 tools/gen_i18n.py
```

After changing any template, doc page, or message entry, rerun the corresponding script and then `cargo build`; otherwise the binary still contains the old content. `.gitattributes` forces LF line endings for `doc/` and `templates/` so inlined content stays stable.

For development, templates can be read from disk instead of the inline table:

```sh
SCRIPT_ENGINE_TEMPLATES=templates ./build/bin/HareParse --grammar-file example/calculator/calc.gram --out-dir /tmp/calc_out
```

`Utils::load_template` checks the inline table first; setting the environment variable makes it prefer the disk directory (cached by name). Do not rely on this in released binaries.

## 4. Smoke tests

The generator itself is covered by `cargo test` (see the unified entry point above). The artifact half — generate, compile, feed input, compare expected output — is still run manually on a few affected examples:

[`example/manifest.tsv`](../example/manifest.tsv) lists which grammar, which language subset, and which input to feed. The `langs` column now contains only subsets of `c` / `rust`.

> On Windows, if `cargo test` reports "failed to write file / access denied", check `TEMP` and `TMP`: tests create temporary directories under `std::env::temp_dir()`. Git Bash may set `/tmp` to a drive-root `\tmp` that is not writable in a restricted environment. Point it at a workspace directory such as `%CD%\tmp\testdata`.

A manual run looks like this:

```sh
# Default target is a Rust Cargo project; add --lang c for C99 artifacts
./build/bin/HareParse example/pl0/pl0.gram --out-dir /tmp/pl0_rust
cargo run --quiet --manifest-path /tmp/pl0_rust/Cargo.toml

./build/bin/HareParse example/pl0/pl0.gram --out-dir /tmp/pl0_c --lang c
make -C /tmp/pl0_c
printf 'x := 1 + 2 * 3 .' | /tmp/pl0_c/parser_demo
```

`example/directives/python_demo.gram` keeps its historical filename but now demonstrates Rust semantic actions:

```sh
./build/bin/HareParse --grammar-file example/directives/python_demo.gram \
    --out-dir /tmp/rust_demo --lang rust
printf '1+2*3' | cargo run --quiet --manifest-path /tmp/rust_demo/Cargo.toml
```

Semantics should align between C99 and Rust for the same grammar (`$$` / `$n` expansion). Generate and run affected examples from `example/manifest.tsv` in both language subsets, including error inputs such as `printf '1+*2'`.

For C99 artifacts, use `gcc -Wall -Wextra -O2` for manual checks; integration tests use `-O1` without warnings for speed. Rust artifacts need only `cargo run --quiet` and have no external dependencies.

### Mode-specific checks

Use `example/modes/lrk_demo.gram`, `llk_demo.gram`, and `ll0_demo.gram` with `--mode lrk` / `lalrk` / `slrk` / `llk` / `ll0`: generate reports, count conflicts, then feed valid and invalid inputs. Values of k above 3 only produce a warning, but `FIRST_k` / `FOLLOW_k` and column counts grow exponentially, so do not try very large k.

Conditional compilation is checked with `example/directives/if_demo.gram`:

```sh
./build/bin/HareParse --grammar-file example/directives/if_demo.gram \
    --out-dir out-debug --define LOG --define TRACE
./build/bin/HareParse --grammar-file example/directives/if_demo.gram \
    --preprocess-only --define LOG
```

`--define NAME` is equivalent to `NAME=1`; `=0` / `=false` / `=no` / `=off` (case-insensitive) and empty values are false. Options may be repeated; later values override earlier ones.

`--lang report` exports analysis only: it writes `<original>.gram`, `<grammar>.analysis.md`, and `RESULT.md`, with no code. The exported grammar must be byte-for-byte identical to the input.

## 5. Debugging generation

By default generation prints only `解析完成，解析详情参考 <out-dir>/RESULT.md`; the full report is not dumped to the terminal.

| Tool | Purpose |
| --- | --- |
| `--report FILE` | Write the analysis report to a file |
| `--full-report` | Include the full report in `RESULT.md` |
| `--dump-lr-automaton` | Print LR(0)/SLR/LALR/LR(1)/IELR item sets and transitions |
| `--dump-slr-tables` | Print ACTION / GOTO tables |
| `RESULT.md` | Generation info, conflict resolution, and unresolved conflicts |
| `SCRIPT_ENGINE_TEMPLATES=templates` | Use disk templates without rerunning the inline script |

When changing an analysis algorithm, inspect item sets and tables with `--report` / `--dump-*` first, then run the manual smoke tests above on affected examples.

## 6. Where to start reading

- CLI entry: `src/cli.rs`
- Grammar parsing: `src/grammar_loader.rs` + `src/grammar_types.rs`
- Analysis modes: `src/analysis.rs` and `src/analysis/modes/` (see [`06-analysis.md`](06-analysis.md))
- Artifact assembly: `src/project.rs` + `src/code_gen_c99.rs` (C99) / `src/code_gen_rust.rs` (Rust) + `templates/` (see [`07-codegen.md`](../07-codegen.md))
- Action translation: `src/action_translator.rs`
- Regex compilation: `src/regex_dfa.rs`

## 7. Files that must not be committed

`.gitignore` covers generated and build artifacts: `out/`, `*_out/`, `target/`, `build/`, `tmp/`, `parser.c` / `parser.h` / `parser_user.h`, and editor/system temporary files. `src/templates_data.rs`, `src/i18n_messages.rs`, `src/manual_data.rs`, `src/cli_usage.rs`, and `src/regex_unicode_data.rs` are generated but **must be committed** so `cargo build` works without Python.

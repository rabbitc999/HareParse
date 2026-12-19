> This is the English edition. The Chinese edition is the default and is the one maintained first — see [中文文档](../README.md)。

# 15 Display Language, Embedded Assets and Release
> **Backend status (updated 2026-12)**: the only code-generation targets are C99 and Rust; `report` exports analysis only. The Rust lexer always uses a generation-time DFA and has no standard-library regex or `regex` crate dependency. Any mentions of C++17, Python, or `--lexer std|vm` below are historical descriptions of removed backends and do not describe current capabilities. See [13 Languages and Products](../13-languages-and-products.md) and [14 Support Matrix](../14-language-mode-support.md) as the source of truth.


The HareParse command line supports Chinese and English. The code generation target is still controlled by options such as `--lang rust`; the display language uses the separate `--ui-lang`.

```sh
HareParse --help --ui-lang zh
HareParse --help --ui-lang en
HareParse --help --ui-lang ja
HareParse example/calculator/calc.gram --lang rust --out-dir build/calc --ui-lang ja
```

Display language precedence is an explicit `--ui-lang`, then `HAREPARSE_LANG`, `LC_ALL`, `LC_MESSAGES`, `LANG`, and finally the Windows user UI language. A Chinese locale selects Chinese and any other locale selects English; `auto` ignores any fixed choice in the tool environment and re-detects the locale. Locale strings such as `zh_CN.UTF-8` are supported; `C` / `POSIX` selects English.

Help, command-line argument checking, generation-complete and cleanup messages, packaging results and registered common diagnostics use the trilingual tables. Analysis-specific diagnostics that have no translation entry keep their full original text; analysis reports, generated source comments and templates keep their original text. Display options do not modify the grammar, identifiers, source snippets or generated code.

The authoritative message table is `i18n/messages.tsv`; run `python tools/gen_i18n.py` to generate the static table `src/i18n_messages.rs`. Messages are embedded in the executable at compile time, and no language resource file is read at runtime. The generated file is checked in, so `cargo build` works without Python; after changing the table you must regenerate it in an environment that has Python and commit the result.

## Embedded Manual (`HareParse man`)

The command line carries an **embedded manual**: the bodies of `doc/` and `doc/en/` are compressed at
build time by `tools/embed_manual.py` into `src/manual.rs`, and **no repository file is read
at runtime** — the executable can be copied anywhere on its own and still be queried.

```sh
HareParse man                     # index: 18 doc pages + directive / mode / language / example lists
HareParse man 11-grammar-usage    # show one page (`man 11`, `man %token` work too)
HareParse man directives          # every %directive, each with a one-line summary
HareParse man modes               # the 16 generation modes: usage + one-line purpose
HareParse man languages           # target languages and how many modes each supports
HareParse man examples            # the example grammars in example/
HareParse man --search lookahead   # full-text search (page bodies / directives / modes / languages)
HareParse man --json              # machine-readable (for editors and scripts)
HareParse man --lang en 12        # body language: zh / en / ja / auto (auto-detected by default)
```

| Point | Detail |
| --- | --- |
| Data source | `doc/*.md` + `doc/en/*.md` + `example/manifest.tsv`; `04-build-and-test.md` is **excluded** (it is this repository's own build and test log and should not ship with a compiler installed elsewhere) |
| Re-embedding | after editing `doc/`, run `python tools/embed_manual.py` and rebuild |
| Size | about 1.3 MB of Markdown embedded verbatim via `include_str!`; no compression, so there is no decompression path or compression toolchain |
| Bilingual pages | pages that have an English edition are marked `[en]` in the index, and the footer shows `来源：doc/<name>` / `英文版：doc/en/<name>`; the English body is used with `--lang en` or when the display language resolves to English |
| Paging and colour | bodies longer than one screen page through `less -R` when `less` is available; no ANSI colour when output is redirected or `NO_COLOR` is set |
| Exit codes | 0 = hit; 1 = target not found / search found nothing; 2 = bad arguments (same convention as `lsp --check`) |

## Embedded Language Server and the Bundled Compiler

The 文法文件 language server (`json` / `types` / `grammar` / `server` under `src/lsp/`) is **compiled into
the generator**, so one executable is both the parser generator and the language server:

```sh
HareParse lsp --stdio              # start the LSP (Content-Length framing + JSON-RPC)
HareParse lsp --check FILE...      # validate once, print diagnostics to stdout
HareParse lsp --version            # HareParse-lsp 1.0.0
```

`lsp --check` exits 0 for a clean grammar, 1 when there are errors and 2 on bad arguments.
**The VS Code extension uses this embedded copy by default** and ships the compiler inside the `.vsix`:

| Step | How |
| --- | --- |
| Starting the server | `HareParse lsp --stdio` (setting `gram.lspServerPath` to a standalone `lsp-server` switches back to plain `--stdio`) |
| Validating a grammar | `HareParse lsp --check FILE`; `error` / `warning` / `info` map to the three severities of the problems panel |
| Opening the manual | `HareParse: 打开文法指令手册` prefers `doc/11-grammar-usage.md` in the repository; when the repository is not next to the extension it falls back to `HareParse man 11-grammar-usage` and shows the same text inside the editor |

The extension's own layout, commands and packaging details are in [`vscode/README.md`](../../vscode/README.md).

## Windows Encoding

The Rust build handles Windows encoding in `src/console.rs`: UTF-8 argv is obtained from wide-character arguments through `windows-sys`, console output uses the wide-character API, and the UTF-8 code page is active only while the process runs. Output is flushed before exit and the original code pages are restored, so the user's window is not permanently switched to 65001. Files and pipes always emit UTF-8, no BOM is added, and the JSON protocol is unchanged.

Windows PowerShell 5.1 may interpret the pipeline of an external program using its own legacy encoding; the tool cannot choose a decoder on behalf of the parent process. When using its pipeline you can set the following first:

```powershell
[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false)
$OutputEncoding = [Console]::OutputEncoding
```

Reading redirected UTF-8 text should explicitly use `Get-Content -Encoding UTF8 文件`. The terminal font must still contain CJK glyphs.

## Python ZIP Release Script

ZIP is a release operation implemented by a Python 3.11+ script using the standard library only (the
generator itself contains no ZIP algorithm). That script is embedded in the executable as
`templates/package_compiler.py.tmpl`; `HareParse zip` releases it and runs it:

```sh
HareParse zip                                   # package build/bin/HareParse(.exe)
HareParse zip dist/HareParse-windows-x64.zip    # explicit output name
```

HareParse additionally provides a thin entry point that extracts the same embedded Python script and passes argv through directly, without going through a shell:

```sh
HareParse zip
HareParse zip out dist/HareParse.zip --ui-lang ja
```

## Verification

```sh
python tests/hareparse_i18n.py
```

The Windows-specific tests read UTF-16 characters from a real console buffer in code pages 936 / 932, checking C++ streams, C stdio, the actual tool messages and code page restoration; pipes are strictly decoded as UTF-8 separately. They also test paths containing spaces and CJK, the trilingual option precedence, identical generated source, ZIP CRC, byte-for-byte identity, refusal to overwrite, failure cleanup and running outside the repository. Other platforms skip the Windows console checks.

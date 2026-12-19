# 23 Backend history

> 中文版：[23 目标语言演进说明](../23-backend-history.md)

This page collects the evolution of HareParse's target languages and serves as the single explanation for historical commands and examples scattered across the chapters. Current capabilities are always defined by [13 Languages and products](13-languages-and-products.md) and [14 Support matrix](14-language-mode-support.md).

## Current capabilities

- Code-generation targets: **C99** and **Rust**.
- `--lang report` exports the analysis report only and generates no code.
- The Rust lexer uses a generation-time DFA with zero external dependencies; `--lexer` takes `dfa`.
- `%namespace` / `--namespace` are still parsed for compatibility with older scripts, but do not affect current products.
- The current scope of the sixteen generation modes and the incremental API is listed in [14 Support matrix](14-language-mode-support.md).

## Evolution

HareParse started as a multi-target generator, offering at various times C99, C++17, Python, C#, Rust, Go, Java, JavaScript/TypeScript and other language backends, with several lexer options including standard-library regex and shared DFA. As the project converged, the code-generation targets and the lexer engine were narrowed to the current capabilities listed above.

This convergence left a few traces in individual chapters:

- Some chapters still carry command-line examples from the earlier multi-target era, such as historical values of `--lang` and `--lexer`, and options like `--class`, `%class` and `%cpp_only`. These illustrate past design and do not describe current capabilities.
- A few filenames under `example/` and `project/` retain historical language wording; their contents have been updated to the current capabilities.
- The Rust crates under `library/` and `vendor/` are documented against their earlier counterparts in the technical reports, preserving that comparison as a record of the porting baseline.

## How to read

- To decide whether an instruction, option or mode is currently available, check [13](13-languages-and-products.md) and [14](14-language-mode-support.md), or run `HareParse --help`.
- If a historical command example is unclear, defer to the "Current capabilities" section above.
- For the current lexer semantics and unsupported regex constructs, see [20 Regex compatibility](20-regex-compatibility.md).

# Repository Documentation

LL(1), SLR(1), LALR(1), LR(1), IELR(1), APIs and current limitations.

> This is the English edition. The Chinese edition is the default and is the one maintained first — see [中文文档](../../doc/README.md)。

HareParse's [tri-language display, embedded assets and release notes](../15-i18n-and-packaging.md) cover `--ui-lang`, the `man` and `lsp` subcommands, the console and pipes, and the standalone packaging scripts for the two tools.

Start from [02 repository documentation overview](../02-overview.md). This directory is the **sole entry point for all repository documentation**: repository-wide navigation and the manual and implementation documents of the HareParse parser generator all live here.

| Document | Content |
| --- | --- |
| [02 Repository Documentation Overview](../02-overview.md) | Entry point to all documents |
| [03 Architecture](../03-architecture.md) | Modules, data flow and code conventions of the generator |
| [04 Build and Test](../04-build-and-test.md) | Generator build, template rebuild and regression |
| [05 Grammar](../05-grammar.md) | The grammar definition file (文法文件) specification and generation-time validation |
| [06 Analysis](../06-analysis.md) | Algorithms such as LL, LR and IELR |
| [07 Code Generation](../07-codegen.md) | Template system and language backends |
| [08 Generated Code](../08-generated-code.md) | Inventory of output artifacts and APIs |
| [09 Example Grammars](../09-examples.md) | A guided tour of `example/` |
| [10 Project Examples](../10-project-examples.md) | A guided tour of `project/` |
| [11 Grammar Usage Manual](../11-grammar-usage.md) | Directives, semantic actions and error recovery |
| [12 Generation Modes](../12-modes.md) | Sixteen generation modes and the runtimes |
| [13 Target Languages and Output Artifacts](../13-languages-and-products.md) | Backend selection and artifact forms |
| [14 Support Matrix](../14-language-mode-support.md) | Current scope of languages, modes and incremental APIs |
| [15 Tri-language, Embedded Assets and Release](../15-i18n-and-packaging.md) | Display options, embedded manual and language server, Unicode console, standalone Python packaging scripts |
| [16 Extended Regular Expressions](../16-regex-extensions.md) | Lookahead, word boundaries, case-insensitive matching, backreferences and the C99 ordered-match runtime |
| [17 Unicode Regex Modes](../17-regex-unicode.md) | UTF-8 code points, Unicode 17.0 properties, word boundaries and simple case folding |
| [18 Custom Error Messages](../18-custom-error-messages.md) | Error-message callbacks, context and default-message restoration across all eight languages |
| [19 Regex Runtime Budgets](../19-regex-runtime-budgets.md) | Steps, working memory, backtracking, lookahead, cancellation and structured failure states |
| [20 Regex Compatibility and Check-Only Validation](../20-regex-compatibility.md) | Per-rule engines, semantic guarantees, strict mode and validation that writes no output |
| [21 Incremental Binary Generation](../21-incremental-generation.md) | Analysis caches, semantic refresh, invalidation, corrupt-cache recovery and the C++11 subset regression |
| [22 VS Code Workflow](../22-vscode-workflow.md) | Large-grammar sync, cancellation, incremental generation settings, workspace references and safe rename |
| [23 Backend history](23-backend-history.md) | Current target-language capabilities and their evolution |
| [Documentation Maintenance Guidelines](../../project/document/README.md) | Unified conventions, technical document templates, documentation generator and sync checks |

## mc Connecting to External Databases

`std::sql`, host glue `glue/std_sql.hpp`,

## mc Connecting to External Networks

`std::net` and host glue `glue/std_net.hpp`
provide `TcpSocket` / `TcpListener` (connection timeouts, line reading) and `HttpClient` (GET / POST,
`parseUrl` / `buildRequest` / `parseResponse`); the deterministic sample is

## mc Collection Literals and Key Protocols

The generics and collections document describes Set `{a,b,c}`, Map `{key:value,...}`, empty-collection context inference, custom-key `Equal<bool,T>` and the optional `Hash<T>`.

## mc Value Semantics and Ownership

03 Value semantics and chained calls: strings / containers / big numbers and structs are all value types (`String a = b;` copies rather than aliases); the compiler manages intermediate values of chained calls such as `f().g()` through internal temporaries, automatically destructing them, releasing resources and clearing internal slots once the full expression ends, keeping the final value and the borrowed sources it needs, and documenting the related fixes and regressions; for iteration chains see
05 standard iterators.

## Unified Build Directory

<!-- docgen:build-summary:start -->

```sh
sh build.sh                  # 全量构建
sh build.sh --list           # 检测环境并显示清单，不执行构建
sh build.sh -q               # 安静模式，完整输出仍写入日志
sh clear.sh --dry-run        # 预览清理范围
sh clear.sh                 # 清理构建产物
```

Cleanup is limited to Git-ignored artifacts inside the root `build/`, keeping version-controlled files, untracked-but-not-ignored files and nested Git repositories. Cleanup is refused when `tmp/build.lock` is detected; artifacts left behind by old versions in other directories are out of scope.

The paths above apply to the repository's unified build entry point. When running a subproject's Makefile, generation scripts or test tools directly, follow the paths in that project's documentation.

When maintaining this section, edit the [unified configuration](../../project/document/documentation.json) or the [build summary template](../../project/document/templates/build-summary.md.tmpl), then run the documentation generator. For template usage, see the [Documentation Maintenance Guidelines](../../project/document/README.md).
<!-- docgen:build-summary:end -->


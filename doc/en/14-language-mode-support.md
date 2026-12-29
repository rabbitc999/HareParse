# 14 Mode Support by Language and Incremental APIs

This chapter records current support. The two code-generation targets are C99 and
Rust; `report` exports the analysis report only. The default target is `rust`, the
default mode `ielr`. Command-line `--lang` / `--mode` override `%lang` / `%mode`
in the grammar.

See [12-modes.md](12-modes.md) for algorithms and [13-languages-and-products.md](13-languages-and-products.md)
for products.

## Support matrix

"Supported" means the backend accepts the mode; the grammar must still satisfy
conflict, left-recursion, semantic-action and directive constraints. The `report`
column means only the analysis report is exported.

| Mode | Algorithm | C99 `c` | Rust `rust` | `report` |
| --- | --- | --- | --- | --- |
| `ll0` | LL(0) | Yes | Yes | Export |
| `ll1` | LL(1) | Yes | Yes | Export |
| `llk` | LL(k) | Yes | Yes | Export |
| `lr0` | Canonical LR(0) | Yes | Yes | Export |
| `slr` | SLR(1) | Yes | Yes | Export |
| `slrk` | SLR(k) | Yes | Yes | Export |
| `lalr` | LALR(1) | Yes | Yes | Export |
| `lalrk` | LALR(k) | Yes | Yes | Export |
| `lr1` | Canonical LR(1) | Yes | Yes | Export |
| `lrk` | Canonical LR(k) | Yes | Yes | Export |
| `ielr` | IELR(1), default | Yes | Yes | Export |
| `glr` | GSS multi-path parsing | No | Yes | Export |
| `earley` | Earley chart parsing | No | Yes | Export |
| `cyk` | CNF + CYK recognition | No | Yes | Export |
| `dd` | Backtracking recursive descent | Yes | Yes | Export |
| `lex` | Lexer only | Yes | Yes | Export |
| Total | 16 modes | 13 | 16 | 16 |

C99 has no GLR, Earley or CYK runtime. Rust's Earley / CYK recognise the input with
a chart algorithm, then rebuild result trees and execute semantic actions with the
GSS runtime.

## Incremental APIs

Rust products provide additional incremental parsing interfaces; C99 does not.
The report target has no API.

## Lexer engines

Rust supports `dfa` only: the lexer uses generation-time DFA tables and never a
standard-library regex; unsupported regexes are rejected at generation time. C99
selects a shared DFA or ordered VM at generation time. Use `--check` for per-rule
compatibility details.

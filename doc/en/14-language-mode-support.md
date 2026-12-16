# 14 Mode Support by Language and Incremental APIs

This chapter records current support. The four code-generation targets are C99,
C++17, Rust and Python; `report` exports the analysis report only. The default
target is `cpp17`, the default mode `ielr`. Command-line `--lang` / `--mode`
override `%lang` / `%mode` in the grammar.

See [12-modes.md](12-modes.md) for algorithms and [13-languages-and-products.md](13-languages-and-products.md)
for products.

## Support matrix

"Supported" means the backend accepts the mode; the grammar must still satisfy
conflict, left-recursion, semantic-action and directive constraints. The `report`
column means only the analysis report is exported.

| Mode | Algorithm | C99 `c` | C++17 `cpp17` | Rust `rust` | Python `python` | `report` |
| --- | --- | --- | --- | --- | --- | --- |
| `ll0` | LL(0) | Yes | Yes | Yes | Yes | Export |
| `ll1` | LL(1) | Yes | Yes | Yes | Yes | Export |
| `llk` | LL(k) | Yes | Yes | Yes | Yes | Export |
| `lr0` | Canonical LR(0) | Yes | Yes | Yes | Yes | Export |
| `slr` | SLR(1) | Yes | Yes | Yes | Yes | Export |
| `slrk` | SLR(k) | Yes | Yes | Yes | Yes | Export |
| `lalr` | LALR(1) | Yes | Yes | Yes | Yes | Export |
| `lalrk` | LALR(k) | Yes | Yes | Yes | Yes | Export |
| `lr1` | Canonical LR(1) | Yes | Yes | Yes | Yes | Export |
| `lrk` | Canonical LR(k) | Yes | Yes | Yes | Yes | Export |
| `ielr` | IELR(1), default | Yes | Yes | Yes | Yes | Export |
| `glr` | GSS multi-path parsing | No | Yes | Yes | Yes | Export |
| `earley` | Earley chart parsing | No | Yes | Yes | Yes | Export |
| `cyk` | CNF + CYK recognition | No | Yes | Yes | Yes | Export |
| `dd` | Backtracking recursive descent | Yes | Yes | Yes | Yes | Export |
| `lex` | Lexer only | Yes | Yes | Yes | Yes | Export |
| Total | 16 modes | 13 | 16 | 16 | 16 | 16 |

C99 has no GLR, Earley or CYK runtime. For the other three targets, Earley / CYK
recognise the input with a chart algorithm, then rebuild result trees and execute
semantic actions with the GSS runtime.

## Incremental APIs

C++17 and Rust products provide additional incremental parsing interfaces;
C99 and Python do not. The report target has no API.

## Lexer engines

C++17 supports `std` / `dfa` / `vm`; Rust and Python support `std` / `dfa`;
C99 selects a shared DFA or ordered VM at generation time. Rust and Python DFA
modes optimise only the proven ASCII subset and fall back to the language's
standard regex engine as a whole otherwise. Use `--check` for per-rule details.

> This is the English edition. The Chinese edition is the default and is the one maintained first — see [中文文档](../README.md).

# 10 Complete Project Example: From Grammar to a Runnable Program
> **Backend status (updated 2026-12)**: the only code-generation targets are C99 and Rust; `report` exports analysis only. The Rust lexer always uses a generation-time DFA and has no standard-library regex or `regex` crate dependency. Current capabilities are defined by [13 Languages and Products](../13-languages-and-products.md) and [14 Support Matrix](../14-language-mode-support.md) as the source of truth.


[`project/pl0-ir/`](../../project/pl0-ir/) is a **complete Rust project**: it uses HareParse
(`--lang rust`) to generate a PL/0 LALR(1) parser, then walks the concrete syntax tree (CST) to
compile PL/0 programs into **triples** (shape `i: (op, arg1, arg2)`) or **quadruples** (shape
`i: (op, arg1, arg2, result)`). It is a minimal working sample of how "a generator + user semantic handling" combine into a real project —
the generator itself was not changed at all.

The project targets only the **Rust output artifacts** (`--lang rust`): the grammar header uses
`%mode lalr` + `%tree`, semantic processing lives in a `pub` Rust helper module inside
`%code ... %endcode` plus the `%main` entry point, and the output is a zero-dependency Cargo
project (`Cargo.toml` + `src/{main,parser,token}.rs`) built with `cargo build`. It does not promise
that other backends work with the same conventions.

## 1. Project Structure

```
project/pl0-ir/
├── pl0.gram                    完整 PL/0 文法 + 三元式生成（Rust）
├── pl0_quads.gram              完整 PL/0 文法 + 四元式生成（Rust）
├── Makefile                    make（生成+编译） / run / check / quads / run-quads / clean
├── check.sh                    跑全部样例并比对期望输出
├── samples/*.pl0               9 个正常样例
├── samples-error/*.pl0         13 个出错样例
├── expected/*.triples          正常样例的期望三元式（已人工核对）
├── expected-error/*.txt        出错样例的期望报错首行
├── build/                      三元式产物的生成与 Rust 编译结果（.gitignore 忽略）
└── build-quads/                四元式产物的生成与 Rust 编译结果（.gitignore 忽略）
```

Build chain (`make -C project/pl0-ir`):

```mermaid
flowchart LR
    G["pl0.gram"] -->|"build/bin/HareParse --lang rust"| B["project/pl0-ir/build/<br/>Cargo.toml<br/>src/main.rs（%main）<br/>src/parser.rs（%code ... %endcode + 运行时）<br/>src/token.rs<br/>RESULT.md"]
    B -->|"cargo build --manifest-path project/pl0-ir/build/Cargo.toml"| R["build/target/debug/parser_demo"]
```

The `Makefile` locates the generator with `ENGINE ?= ../../build/bin/HareParse`, copies it into
`build/` before invoking it (to avoid the Windows sandbox restriction where a low-integrity
process cannot write into ordinary directories), and ignores both `build/` and `build-quads/`
through `.gitignore`, so they can be rebuilt at any time. On non-Windows platforms the executable
name has no `.exe` suffix.

## 2. Grammar Design: Complete PL/0

Covers the full Wirth PL/0 syntax:

| Part | Production shape | Description |
| --- | --- | --- |
| Program | `program := block DOT` | Terminated by `.` |
| Block | `block := const_part var_part proc_part stmt` | All three declaration sections may be empty, and the statement may be empty too |
| Constant declaration | `const_item := VARIABLE EQ NUMBER` | Accepts only integer literals, registers them in the symbol table and folds them directly in expressions |
| Variable declaration | `var_list := VARIABLE \| var_list COMMA VARIABLE` | Registered in the current scope |
| Procedure declaration | `proc_decl := proc_head block SEMI`, `proc_head := PROCEDURE VARIABLE SEMI` | **Nestable**; PL/0 procedures have no parameters |
| Statement | assignment / `call` / `begin…end` / `if…then` / `while…do` / `read` / `write` / **empty** | Statements are separated by `;`; `statement` may be empty |
| Condition | `odd expr` or `expr relop expr` | `relop` produces an "operator code" place during the CST walk |
| Expression | `expr := term \| expr ± term`, `term := factor \| term ×÷ factor` | Left-recursive, left to LALR |
| Factor | variable / number / `( expr )` / unary `+` `-` | |
| Lexical | `%identifier` + `%define` | Keywords and operators use fixed literals; longest match lets `:=` `<=` `<>` win over single characters |

Three grammar details you only hit once you actually write it:

1. **You cannot list `WRITE LPAREN expr RPAREN` separately**: on `write ( expr )` it forms a genuine
   reduce/reduce conflict with `factor := LPAREN expr RPAREN` (an error is reported directly at generation time). And `write(x)`
   is already parsed as `WRITE expr` (`expr` being `(x)`), so that branch is not needed.
2. **Procedures and loops each get an "entry" nonterminal**: `proc_decl := proc_head block SEMI` and
   `while_stmt := WHILE while_head cond DO stmt` (with `while_head := %empty`). The CST walk visits
   children left to right: at `proc_head` it "registers the procedure name + opens a scope", and at
   `while_head` it pushes the loop's start label; when `proc_decl` / `while_stmt` finishes it closes
   the scope, emits `endproc`, or emits the jump back. This separates "entering" from "finishing"
   without needing mid-rule actions.
3. **`statement` may be empty**, which makes `begin end` and `begin ; ; x := 1 end` both legal; under LALR there is no conflict
   (the empty statement reduces only on lookahead symbols such as `;` / `end` where the statement can only be empty).

**Not supported**: arrays (classic PL/0 has none), procedures with parameters (PL/0 has none) and `else`.

## 3. Semantic Value: a Lightweight "Place", Complex State in `%code`

Generated Rust semantic values must implement `Copy + Default + Debug` (the parser constructs
default values for tables and `error` placeholders and copies them by value), so `String` /
`Vec` / `BTreeMap` cannot be stored in them. This project declares `pub struct Pl0Place` inside
`%code ... %endcode`; it is not a full semantic record, just a "place" passed around during the
CST walk: a constant value, a name-pool index, a temporary index, a label number or an operator
code. Names go into a name pool and the place stores only the index:

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pl0Place
{
    pub kind: Pl0PlaceKind,  // None / Const / Name / Temp / Label / Code
    pub value: i32,          // CONST value, LABEL number or CODE operator
    pub index: usize,        // NAME pool index or TEMP result index
}
```

The name pool `Vec<String>` with a `BTreeMap<String, usize>` index, the triple table
`Vec<Pl0Ir>` (whose members are `String`), the symbol table `Vec<Pl0Symbol>`, the scope stack
`Vec<Pl0Scope>`, the `while` label stack `Vec<i32>` and the current qualified-name prefix
`String` are all fields of `pub struct Pl0Compiler` declared in `%code ... %endcode`. There are no
fixed-size arrays, no fixed limits (only memory), and no hand-written `char[]` buffers; the code
uses no bare `unwrap()` / `expect()` / `panic!()` and handles every boundary with `Option` and
`match`.

Everything inside `%code ... %endcode` goes into the generated `src/parser.rs`, and `%main` goes
into `src/main.rs`. The entry point calls `Parser::new().parse_tree(&text)` to obtain a
`ParseResult<Tree>` (that is, `Result<Tree, ParserFailure>`, whose `first()` returns the first
`ParserError`) and passes `Tree` to `Pl0Compiler::compile(&tree)`: walking
`node.name`, `node.text`, `node.child(i)` and `node.children` from left to right reproduces the
order of the former bottom-up reductions, so error messages and IR emission order match the
expected outputs byte for byte. When a CST is not needed, the generated `Parser` also offers
`run_text(&text)` to run semantic actions directly; errors from both entry points come back as
`ParserError` values with `code` / `line` / `column` / `message` fields.

**Scopes** are implemented with a "stack-like `Vec` + qualified names" and no extra tree structure:

- The symbol table is just a `Vec<Pl0Symbol>`; on entering a procedure the current `len()` is
  recorded as `mark`, and on leaving it the table is truncated back to `mark` — inner declarations
  disappear automatically;
- Lookup **scans from the tail backwards**, yielding the "nearest same-named symbol from inside out", which naturally supports shadowing;
- Only a duplicate name in the same scope reports a "duplicate declaration"; shadowing an outer one is allowed;
- The name that goes into a triple is the **qualified name**: `x` at the top level; `p.x` inside procedure p; `p.q.x` inside nested procedure p.q.

Two pitfalls related to "when to look up the table":

1. CST leaves are visited in source order, so the `VARIABLE` leaf in `var x` / `procedure p` is
   seen before the declaration takes effect. `Pl0Compiler::walk` therefore only calls
   `intern(raw)` on such a leaf to record the lexeme in the name pool, deferring lookup to the
   branches that actually use the name (`resolve` / `resolve_target` / `assign` / `read` / `call`).
2. Lvalues and rvalues must be looked up separately: `resolve` handles rvalues (constant folding,
   erroring on a procedure name), and `resolve_target` handles lvalues (a constant cannot be
   assigned, a procedure cannot be used as a variable). This way `const n = 1; n := 2` reports
   "cannot assign to a constant" instead of silently folding.

## 4. Triple Generation Rules

| Source | Generated |
| --- | --- |
| `x := e` | `(:=, <e 的操作数>, x)` |
| `a + b` / `-` / `*` / `/` | `(+, a, b)` etc., the result is a new temporary `(k)` |
| Arithmetic that is all constants | folded directly, no triple generated (`1 + 2 * 3` → `7`) |
| `-x` | `(neg, x, _)`; when `x` is a constant it folds to `-值` |
| `odd e` | `(odd, e, _)` |
| The six comparisons such as `a < b` | `(<, a, b)` |
| `if c then S` | after the condition's comparison/`odd`, `(jz, (c), L1)`, and after `S`, `(label, L1, _)` |
| `while c do S` | `(label, L0, _)` → condition → `(jz, (c), L1)` → `S` → `(j, _, L0)` → `(label, L1, _)` |
| `read x` / `? x` | `(read, _, x)` |
| `write e` / `! e` | `(write, e, _)` |
| `procedure p; …` | `(proc, p, _)` … `(endproc, p, _)` (when nested the name is `p.q`) |
| `call p` | `(call, p, _)` (a non-local procedure uses its qualified name) |

True/false exits use **named labels** (`L1` / `L2` …) rather than back-patched indices: triples already reference results
by "index", and mixing in a "jump to a future index" scheme would make them hard to read. The `while` start label is pushed onto
`Pl0Compiler`'s `labels` stack by `begin_while` and popped by `end_while`, so nested loops also work correctly. The quadruple grammar `pl0_quads.gram`
shares the same front end and scope logic and only differs in `Pl0Compiler`'s code generation: `(k)` becomes an independent
temporary name `t1`, `t2` … and each record gains a fourth field `i: (op, arg1, arg2, result)`.

## 5. How the User-Code Sections Divide the Work

| Location | What goes there | Content |
| --- | --- | --- |
| `%mode lalr` + `%tree` | Grammar header | LALR builds only a concrete syntax tree; semantic actions are not written as `{ ... }` inside productions |
| `%code ... %endcode` (→ `src/parser.rs`) | `pub` types and helper module | `Pl0Place` / `Pl0PlaceKind`, `Pl0Symbol` / `Pl0Scope` / `Pl0Ir`, `Pl0Compiler` (name pool, symbol table, scopes, IR table, comment check) and the CST walk `compile` / `walk` |
| `%main` (→ `src/main.rs`) | Entry point | read `.pl0` → `Pl0Compiler::check_comments` → `Parser::new().parse_tree(&text)` → print triples / quadruples |

Two practical lessons:

- `%code ... %endcode` and `%main` are free Rust code with access to the standard library and the
  generated `Tree` / `Parser` / `ParserError` / `status_name`. Because semantic values must be
  `Copy + Default + Debug`, strings, containers and all mutable state belong in the `pub` module
  in `%code`; productions only describe syntax, and a separate nonterminal such as `proc_head` or
  `while_head` marks the moment to "enter" a construct.
- **Comments are left for the lexer to skip**: two `%trivia` rules in the grammar (`\{[^}]*\}` and
  `\(\*([^*]|\*+[^)]+)*\*+\)`) are dropped on match; `%space` can only be configured with a whitespace character set and cannot do this.
  The benefit is that the parser itself (when called as a library via `Parser::parse_tree()`) understands comments, so the caller does not have to pre-strip
  the text; the `(* … *)` rule deliberately avoids a form like `\*+[^*)]` (which would generate a DFA that never accepts, see
  [`docs/09`](../11-grammar-usage.md#commit把识别但不进语法层的文本收进容器) and
  `pl0-ir/README.md`). An unterminated comment is still reported by the **read-only**
  `Pl0Compiler::check_comments()` in `%main` as `注释没有闭合（{ 少一个 }）`.

## 6. Build, Run and Self-Check

```sh
sh build.sh                    # 先在仓库根目录构建生成器（cargo build --release → build/bin/）
make -C project/pl0-ir            # 生成 + 编译（build/target/debug/parser_demo）
make -C project/pl0-ir run        # 用 samples/if_while.pl0 跑一遍
make -C project/pl0-ir check      # 9 个正常样例 + 13 个错误样例，另校验四元式产物
make -C project/pl0-ir quads      # 四元式：生成 + 编译（build-quads/）
```

`check.sh` has three parts: normal samples must parse successfully, and their triples must match `expected/*.triples` line by line
(trailing `\r` is stripped before comparison, and Windows text-mode stdout shares the same expected files as Linux);
error samples must **exit non-zero**, and the first line of stderr must match `expected-error/*.txt`; when the quadruple
artifact exists, all samples are run through it as well, checking the `四元式：共 N 条` header plus N four-field records
and comparing the first line of every error sample (syntax error lines include `ParserError`'s `code` / `line` / `column` / `message`).

Test matrix (the points covered):

| Sample | Coverage |
| --- | --- |
| `expr` / `const` | assignment, parentheses, constant folding, temporary references |
| `if_while` / `odd` | conditions, loops, `odd`, `<>`, labels and jumps back |
| `proc` | procedure declaration, `call`, local variables and loops inside a procedure |
| `nested_proc` | nested procedures, declaring a procedure inside a procedure, same-name shadowing, non-local references (qualified names) |
| `ops` | all operators: the four arithmetic operations, unary plus/minus, parentheses, the six comparisons, the `#` alias, `odd 表达式` |
| `comments` | the two comment styles, empty statements, `?` / `!`, `read` / `read(x)` / `write` / `write(x)` |
| `torture` | an all-in-one: three levels of nested procedures (`outer.mid`) + recursive `call` + same-name shadowing + both comment styles + `?` / `!` + empty statements |
| 13 error samples | undeclared variable / duplicate declaration (variables and procedures) / assignment to a constant and `read` of a constant / procedure used as a variable / `call` of a variable / `call` of an undeclared procedure / constant division by zero / unterminated comment / constant rvalue that is not a number / two syntax errors (line and column reported back to `.pl0`) |

## 7. Known Limitations

- Arrays and procedures with parameters are not supported — PL/0 itself has neither; procedures communicate through outer variables
  (which is how `samples/proc.pl0` is written).
- There is no entry limit: the name pool, symbol table, triple table, `while` label stack and scope stack are all `Vec`,
  the name index is `BTreeMap<String, usize>`, and the qualified-name prefix and lexemes are `String`;
  the fixed limits such as 256 symbols / 1024 triples / 128 labels / 16 nesting levels are gone (details in §3).
- It does not generate target code, only produces triples / quadruples; there is also no type checking (PL/0 has only integers).
- `read` / `write` only generate intermediate code and do not simulate input/output; to see the running result you have to write an interpreter.
- It only covers the Rust output artifacts; the conventions for other backends (semantic values and user-code layout) are not specifically adapted.

## 8. If You Want to Copy This Project

1. Start the grammar with `%mode lalr` + `%tree` and separate "declarations / rules / semantic handling", dispatching semantic
   actions by CST node name in the helper module inside `%code ... %endcode`;
2. Choose a lightweight semantic value type such as a "place" that implements `Copy + Default + Debug`, and keep the symbol
   table, scopes and IR tables in a `pub` struct in `%code`;
3. To "enter" a construct while walking the CST, split out a nonterminal such as `proc_head` or `while_head` so the
   left-to-right walk keeps the same order as the former bottom-up reductions;
4. **Do not add an alternative form that is ambiguous with an existing branch** (this project's `write ( expr )` is an example): an error is
   reported directly at generation time as a reduce/reduce conflict, which is a good thing — it would be too late if you only found out at runtime;
5. Record lexeme text on leaves and defer lookup and error reporting to the branches that actually use the name;
6. Finally write the entry point with `%main` (printing `code` / `line` / `column` / `message` from `ParserError` when
   `parse_tree` fails) and guard regressions with a `check.sh`-style approach of "normal samples + error samples + expected output".

## 9. Other Parser Project Examples

Everything earlier in this file is about `project/pl0-ir/`. Most example projects under `project/` use a unified
directory convention (`Makefile` + `check.sh` + `samples/` + `expected/` +
`samples-error/` + `expected-error/` + their own `README.md`); the two course-lab directories generate and
run separately according to their own READMEs. The main entry point is [`project/README.md`](../../project/README.md).

### Rust Front Ends and Virtual Machines

| Project | What you learn |
| --- | --- |
| [`pl0-ir/`](../../project/pl0-ir/README.md) | How to write a complete front end: LALR + `%tree` CST walk producing intermediate code directly (triples / quadruples), scopes and symbol tables in a `%code` helper module, `%trivia` comments, zero-dependency Rust artifacts |
| [`mini-basic/`](../../project/mini-basic/README.md) | single-pass compilation + a stack VM: resolving expression ambiguity with `%left` / `%right` / `%prec`, CST-driven bytecode emission and jump patching, `while_head` loop start, `$line` error location |
| [`pl0-super/`](../../project/pl0-super/README.md) | two front ends for the same language: a HareParse-generated LALR(1) and a hand-written LL(1); **no IR is built**, and simplified code emits target-machine assembly directly |

### Text Scanning and Minimal Projects

| Project | What you learn |
| --- | --- |
| [`log-ir/`](../../project/log-ir/README.md) | zero-dependency Rust artifacts as a script / AI interface: `%commit` hands comments out as data, and the position API feeds both output and errors, with `%tree` + `%code` |
| [`todo-scan/`](../../project/todo-scan/README.md) | the smallest one: `%mode lex` + `%commit`, scanning source into a Markdown report without writing a single production |

### DSLs and Multi-Target Code Generation

| Project | What you learn |
| --- | --- |
| [`protocol-dsl/`](../../project/protocol-dsl/README.md) | The compiler front end, runtime and checks are all written in Rust, with the front end generated by HareParse from `protocol.gram`; emits Python / C++17 / allocation-free C99 / `no_std` Rust codecs plus Markdown / Mermaid docs, and includes a native Rust compiler whose CST comes from `protocol_syntax.gram` |

### Course Labs

| Project | What you learn |
| --- | --- |
| [`lab_report_axhu/`](../../project/lab_report_axhu/README.md) | Three labs from the Compiler Principles course at Anhui Xinhua University: grammar type classification, PL/0 lexical analysis, PL/0 syntax analysis (all using `--lang rust`; LALR(1) + `error` recovery) |
| [`lab_report_nju/`](../../project/lab_report_nju/README.md) | Five labs of Compiler Principles at Nanjing University: strict C-- lexing and parsing, Rust AST and semantic checks, quadruples, MIPS target code and optimization; includes five reports, lab guides, source and a one-click evidence script |

### Other Directories and Entry Points

| Directory | Current entry point and purpose |
| --- | --- |
| [`document/`](../../project/document/README.md) | Zero-dependency Rust documentation generator; build with `cargo build --release --manifest-path project/document/Cargo.toml` and run `project/document/target/release/generate` (`--check` checks without writing), plus `cargo test --manifest-path project/document/Cargo.toml` |
| [`project/build/`](../../project/build/README.md) | A PL/0 Rust demo snapshot generated from `../pl0-ir/pl0.gram`; `make -C project/build` regenerates and compiles it, and `make -C project/build check` reuses `../pl0-ir/check.sh` |
| [`lab_report_nju/`](../../project/lab_report_nju/README.md) | From the repository root run `sh project/lab_report_nju/run-evidence.sh`, which invokes the Rust `tools/evidence` program to reproduce the main report evidence under `tmp/nju_lab/` |

The first five projects above (`pl0-ir` / `mini-basic` / `pl0-super` / `log-ir` / `todo-scan`)
can all run `make -C project/<名字> check` directly;
`protocol-dsl/` can likewise run `make check` directly and compiles and runs all four generated codec variants;
`lab_report_axhu/` generates, compiles and runs lab by lab according to its own README (`--lang rust`); `lab_report_nju/`
is run from the repository root with `sh project/lab_report_nju/run-evidence.sh`.

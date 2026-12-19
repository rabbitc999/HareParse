# 04 构建、模板与小测

生成目标与模式范围见 [14 支持矩阵](14-language-mode-support.md)。当前代码生成目标只有 C99 与 Rust；`report` 只导出分析报告。Rust 词法器固定生成期 DFA，产物零外部依赖。这里的增量构建（Cargo）与生成解析器的增量解析 API 是不同概念。

> v1.5.0 起生成器本体是 **Rust** 工程（`Cargo.toml` + `src/`），原来的 C++ 实现（`source/`、Makefile、CMakeLists.txt）已从仓库删除。本页的构建命令都换成 cargo；产物测试那一半（生成 → 编译 → 喂输入）与语言后端无关，保持原样。

## 统一回归入口

```sh
sh ci/run.sh            # cargo build --release + cargo test
sh ci/run.sh --lint     # 再加 cargo clippy --all-targets
```

CI（`.github/workflows/hareparse-ci.yml`）跑的是同一个脚本，push 到 master、PR 和 `v*` 标签都会触发。测试分两类：

- **单元测试**（`src/**` 里的 `#[cfg(test)]`）：文法加载、预处理、词表展开、各分析模式、动作翻译、正则 DFA、模板引擎、生成缓存等；
- **集成测试**（`tests/*.rs`）：`code_gen_c99.rs`、`code_gen_rust.rs`、`project.rs`、`mermaid.rs`、`package.rs`、`manual.rs`，以及 `tests/cli.rs` ——它按 `tests/support/cli_cases.rs` 里的用例逐字比对 stdout / stderr / 退出码。

## 1. 依赖

| 用途 | 依赖 |
| --- | --- |
| 构建生成器 | Rust 工具链（`rustup` 装的稳定版；`edition 2021`） |
| 构建方式 | `cargo`（仓库根的 `Cargo.toml`，不带第三方 crate） |
| 模板 / 手册 / i18n 内联 | Python 3（只在改 `templates/`、`doc/`、`i18n/messages.tsv` 后需要重跑） |
| 编译生成产物 | C99 产物：C99 编译器 + `libm`；Rust 产物：`cargo`（标准库即可，离线可用） |

生成器只用标准库加一个仓库自带的模板引擎（`src/template_engine.rs`），没有第三方 crate（Windows 上额外用 `windows-sys` 调控制台 API）。模板在构建期被内联进可执行文件，运行时不读 `templates/`。

## 2. 构建

```sh
# 方式一：仓库根的构建入口，产物复制到 build/bin/HareParse（Windows 下是 .exe）
sh build.sh

# 方式二：直接用 cargo，产物在 target/release/
cargo build --release
```

`sh build.sh debug` 可构建 debug 版，额外参数按 `sh build.sh release -- <cargo 参数>` 透传。

release 就是 `cargo build --release`：`Cargo.toml` 里 `[profile.release]` 开了 `strip = true`，产物在 `target/release/`，中间文件在 `target/`。`sh clear.sh` 只清 `target/`、`build/`、`tmp/` 里被 `.gitignore` 忽略的内容。

源码没有清单文件：`src/lib.rs` 里的 `pub mod` 就是全部模块清单，新加一个模块（例如再加一种分析模式）只要在 `src/analysis/modes/mod.rs` 里登记，不用改构建脚本。

生成器自身不用 panic 做控制流：所有会失败的下层函数都返回 `Result<_, Error>`（见 `src/error.rs`），用户输入错误由 `src/cli.rs` 统一打印并以退出码 1 结束；只有内联模板缺失、分段标记对不上这类生成器自身的问题才走 `fatal_internal()`。

## 3. 内联资产

产物模板在 `templates/*.tmpl`，构建期由 `tools/embed_templates.py` 生成为 `src/templates_data.rs`。内嵌手册由 `tools/embed_manual.py` 从 `doc/` 生成 `src/manual_data.rs`，中英消息表由 `tools/gen_i18n.py` 从 `i18n/messages.tsv` 生成 `src/i18n_messages.rs`：

```sh
python3 tools/embed_templates.py
python3 tools/embed_manual.py
python3 tools/gen_i18n.py
```

改了任何模板、文档页或消息表都必须重跑对应脚本再 `cargo build`，否则二进制里还是旧内容。`.gitattributes` 强制 `doc/` 与 `templates/` 落盘为 LF，保证内联内容稳定。

开发期想直接读磁盘模板（跳过内联）：

```sh
SCRIPT_ENGINE_TEMPLATES=templates ./build/bin/HareParse --grammar-file example/calculator/calc.gram --out-dir /tmp/calc_out
```

`Utils::load_template` 先查内联表，命中就不读磁盘；设置环境变量后会优先用磁盘目录（并按名字缓存）。发行时不要依赖它。

## 4. 小测

生成器自己由 `cargo test` 覆盖（见开头「统一回归入口」）。**产物**那一半——「生成 → 目标工具链编译 → 喂输入 → 比对期望输出」——仍按下面链路手工走，挑几份受影响的示例就够：

[`example/manifest.tsv`](../example/manifest.tsv) 是「哪份文法、哪几档语言、喂什么输入」的清单，每行 `name<TAB>langs<TAB>input`：`langs` 现在只有 `c` / `rust` 子集。

> Windows 上跑 `cargo test` 如果报一堆「写文件失败 / 拒绝访问」，先看 `TEMP`、`TMP` 指向哪里：测试会往 `std::env::temp_dir()` 下建临时目录，Git Bash 把 `/tmp` 设成环境变量时 Rust 会把它当成当前盘符下的 `\tmp`，在受限环境里不可写。指到工作区里的目录即可（如 `TEMP=%CD%\tmp\testdata`）。

需要人工看一份产物时，链路如下：

```sh
# 默认生成 Rust 工程；加 --lang c 换成 C99 产物
./build/bin/HareParse example/pl0/pl0.gram --out-dir /tmp/pl0_rust
cargo run --quiet --manifest-path /tmp/pl0_rust/Cargo.toml

./build/bin/HareParse example/pl0/pl0.gram --out-dir /tmp/pl0_c --lang c
make -C /tmp/pl0_c
printf 'x := 1 + 2 * 3 .' | /tmp/pl0_c/parser_demo
```

`%tree` 文法打印语法树，带语义动作的文法打印解析结果；产物自带 `Makefile` / `CMakeLists.txt`（C99）或 `Cargo.toml`（Rust）。

`example/directives/python_demo.gram` 虽保留历史文件名，内容已改写为 Rust 语义动作示例，可这样验证：

```sh
./build/bin/HareParse --grammar-file example/directives/python_demo.gram \
    --out-dir /tmp/rust_demo --lang rust
printf '1+2*3' | cargo run --quiet --manifest-path /tmp/rust_demo/Cargo.toml
```

同一份文法在 C99 与 Rust 两档生成的产物语义应当对齐（`$$` / `$n` 的展开方式相同）。建议把受影响示例按 `example/manifest.tsv` 的 `langs` 列逐档生成、编译并喂同一批输入；错误输入（如 `printf '1+*2'`）也一并对比。

手工验收 C99 产物的编译参数建议 `gcc -Wall -Wextra -O2`；生成器的集成测试为了跑得快用 `-O1`（不带告警），要看告警 / 做内存检查时按这里手工加一组 `-fsanitize=address,undefined` 再编一遍。Rust 产物用 `cargo run --quiet` 即可，零外部依赖。

### 模式相关小测

`--mode lrk` / `lalrk` / `slrk` / `llk` / `ll0` 的 k 值可以用 `example/modes/lrk_demo.gram`、`llk_demo.gram`、`ll0_demo.gram` 验证：生成报告并数冲突、生成产物再喂几组合法/非法输入。k 超过 3 只提醒不拦，但 `FIRST_k` / `FOLLOW_k` 与列数随 k 指数膨胀，别真去试大 k。

`--define` 的条件编译用 `example/directives/if_demo.gram`：

```sh
./build/bin/HareParse --grammar-file example/directives/if_demo.gram \
    --out-dir out-debug --define LOG --define TRACE
./build/bin/HareParse --grammar-file example/directives/if_demo.gram \
    --preprocess-only --define LOG
```

`--define NAME` 等价 `NAME=1`；`=0` / `=false` / `=no` / `=off`（大小写不敏感）与空值为假，其余非空值为真；可重复，同名后传覆盖先传。

`--lang report` 只导出分析报告，不生成代码（产物只有 `<原文件名>.gram` / `<文法名>.analysis.md` / `RESULT.md`），且导出的文法文件应与输入逐字节相同。

## 5. 调试生成过程

默认行为：生成完成后控制台只打印一行 `解析完成，解析详情参考 <out-dir>/RESULT.md`，报告全文不往终端倒。

| 手段 | 作用 |
| --- | --- |
| `--report FILE` | 把分析报告写到文件（内容与 `--full-report` 贴进 `RESULT.md` 的那段逐字一致） |
| `--full-report` | `RESULT.md` 里带上整份分析报告；默认是简化版，写到「未消解冲突」就收尾 |
| `--dump-lr-automaton` | 打印 LR(0)/SLR/LALR/LR(1)/IELR 状态、项集与转移 |
| `--dump-slr-tables` | 打印 ACTION / GOTO 表 |
| `RESULT.md` | 生成信息 + 冲突消解 + 未消解冲突，产物目录里直接看 |
| `SCRIPT_ENGINE_TEMPLATES=templates` | 改模板即时生效，不用重跑内联脚本 |

改分析算法时的建议：先 `--report` / `--dump-*` 看项集与表，再按 §4 的手工小测把受影响的示例生成 + 编译一遍；如果只是重构（不改变行为），可以用同一份文法分别生成到两个目录、喂同一批输入对比输出。

## 6. 代码从哪里读起

- 想看命令行怎么进：`src/cli.rs`
- 想看文法怎么解析：`src/grammar_loader.rs` + `src/grammar_types.rs`
- 想看十一种分析：`src/analysis.rs` 与 `src/analysis/modes/`（见 [`06-analysis.md`](06-analysis.md)）
- 想看产物怎么拼：`src/project.rs` + `src/code_gen_c99.rs`（C99）/ `src/code_gen_rust.rs`（Rust）+ `templates/`（见 [`07-codegen.md`](07-codegen.md) §12）
- 想看动作怎么翻译：`src/action_translator.rs`
- 想看正则怎么编译：`src/regex_dfa.rs`

## 7. 仓库里不该提交的东西

`.gitignore` 已经忽略生成物与构建物：`out/`、`*_out/`、`target/`、`build/`、`tmp/`、`parser.c` / `parser.h` / `parser_user.h` 等产物文件名，以及编辑器/系统临时文件。`src/templates_data.rs`、`src/i18n_messages.rs`、`src/manual_data.rs`、`src/cli_usage.rs`、`src/regex_unicode_data.rs` 虽然由脚本生成，但**要提交**——这样不装 Python 也能直接 `cargo build`。

# 04 构建、模板与小测

生成目标与模式范围见 [14 支持矩阵](14-language-mode-support.md)。这里的增量构建
（Cargo）与生成解析器的增量解析 API 是不同概念。

> v1.5.0 起生成器本体是 **Rust** 工程（`Cargo.toml` + `src/`），原来的 C++ 实现
> （`source/`、Makefile、CMakeLists.txt）已从仓库删除。本页的构建命令都换成了
> cargo；产物测试那一半（生成 → 编译 → 喂输入）与语言后端无关，保持原样。

## 统一回归入口

```sh
sh ci/run.sh            # cargo build --release + cargo test
sh ci/run.sh --lint     # 再加 cargo clippy --all-targets
```

CI（`.github/workflows/hareparse-ci.yml`）跑的是同一个脚本，push 到 master、PR
和 `v*` 标签都会触发。测试分两类：

- **单元测试**（`src/**` 里的 `#[cfg(test)]`）：文法加载、预处理、词表展开、
  各分析模式、动作翻译、正则 DFA、模板引擎、生成缓存等；
- **集成测试**（`tests/*.rs`）：每个后端一份（`code_gen_c99.rs` / `code_gen_cpp17.rs`
  / …）、`project.rs`、`mermaid.rs`、`package.rs`、`manual.rs`，以及 `tests/cli.rs`
  ——它按 `tests/support/cli_cases.rs` 里的用例逐字比对 stdout / stderr / 退出码。

## 1. 依赖

| 用途 | 依赖 |
| --- | --- |
| 构建生成器 | Rust 工具链（`rustup` 装的稳定版；`edition 2021`） |
| 构建方式 | `cargo`（仓库根的 `Cargo.toml`，不带第三方 crate） |
| 模板内联 | Python 3（只在改 `templates/` 后需要重跑） |
| 编译生成产物 | C99 产物：C99 编译器 + `libm`；C++17 产物：C++17 编译器 + `libm`（Linux/macOS 直接可用，MinGW 也可） |
| 运行 Python 产物 | Python 3（只用标准库，不需要编译） |

生成器只用标准库加一个仓库自带的模板引擎（`src/template_engine.rs`），没有第三方 crate
（Windows 上额外用 `windows-sys` 调控制台 API）。模板在构建期被内联进可执行文件，
运行时不读 `templates/`。

## 2. 构建

```sh
# 方式一：仓库根的构建入口，产物复制到 build/bin/HareParse（Windows 下是 .exe）
sh build.sh

# 方式二：直接用 cargo，产物在 target/release/
cargo build --release
```

`build.sh` 只做两件事：`cargo build`、把可执行文件复制到 `build/bin/`——VS Code
扩展（`vscode/tools/embed-compiler.js`）和发布脚本都从那里取二进制。debug 构建用
`sh build.sh debug`，额外参数按 `sh build.sh release -- <cargo 参数>` 透传。

### 发布模式

release 就是 `cargo build --release`：`Cargo.toml` 里 `[profile.release]` 开了
`strip = true`，产物在 `target/release/`，中间文件在 `target/`。`sh clear.sh` 只清
`target/`、`build/`、`tmp/` 里被 `.gitignore` 忽略的内容，`rm -rf target` 随时可重来。

源码没有清单文件：`src/lib.rs` 里的 `pub mod` 就是全部模块清单，新加一个模块
（例如再加一种分析模式）只要在 `src/analysis/modes/mod.rs` 里登记，不用改构建脚本。

生成器自身不用 panic 做控制流：所有会失败的下层函数都返回 `Result<_, Error>`
（见 `src/error.rs`），用户输入错误由 `src/cli.rs` 统一打印 `错误：...`（带行号时是
`错误：第 N 行：...`）并以退出码 1 结束；只有内联模板缺失、分段标记对不上这类
生成器自身的问题才走 `fatal_internal()`（打印后立即终止），`expect_internal()` 是
唯一被允许的兜底。

## 3. 模板内联

产物模板在 `templates/*.tmpl`（当前 412 份，C / C++17 / Python / C# / Rust / Go
六套以及构建脚本、报告片段），构建期由 `tools/embed_templates.py` 生成为
`src/templates_data.rs`：

```sh
python3 tools/embed_templates.py
```

脚本按文件名排序，每个模板以 `include_str!("../templates/<名字>")` 内联，由
`embedded_template(name)` 按「不带后缀的名字」查表——编译期直接嵌进可执行文件，
产物与运行时都不依赖外部文件。Rust 版不再做 lztext 压缩，`.gitattributes` 强制
`doc/` 与 `templates/` 落盘为 LF，保证 `include_str!` 内联的内容与 C++ 版逐字节
一致。改了任何 `.tmpl` 都必须重跑脚本再 `cargo build`，否则二进制里还是旧内容。
`.template` 仍然支持（同名时 `.tmpl` 优先），仓库自带模板已经全部是 `.tmpl`。

开发期想直接读磁盘模板（跳过内联）：

```sh
SCRIPT_ENGINE_TEMPLATES=templates ./build/bin/HareParse --grammar-file example/calculator/calc.gram --out-dir /tmp/calc_out
```

`Utils::load_template` 先查内联表，命中就不读磁盘；设置环境变量后会优先用磁盘
目录（并按名字缓存）。发行时不要依赖它。

## 4. 小测

生成器自己由 `cargo test` 覆盖（见开头「统一回归入口」）。**产物**那一半——「生成 →
目标工具链编译 → 喂输入 → 比对期望输出」——仍按下面这条链路手工走，挑几份受影响的
示例就够：

[`example/manifest.tsv`](../example/manifest.tsv) 是这张「哪份文法、哪几档语言、喂什么
输入」的清单，每行 `name<TAB>langs<TAB>input`：`langs` 是这份文法**实测支持**的语言档
（`c` / `cpp17` / `python` / `csharp` / `rust` / `go`，逗号分隔），`input` 是喂给演示
程序的固定输入（单行，`printf '%b'` 解 `\n` 之类的转义；留空表示只做「生成 + 编译」）。
比对基线是 `example/<主题>/<名字>.expected`（需要按语言分开时用
`<名字>.<lang>.expected`），两侧都做 CRLF → LF 归一化（C# 在 Windows 上是平台行尾）。
`example/` 下每个 `.gram` 都必须在清单里有行。

> Windows 上跑 `cargo test` 如果报一堆「写文件失败 / 拒绝访问」，先看 `TEMP`、`TMP`
> 指向哪里：测试会往 `std::env::temp_dir()` 下建临时目录，Git Bash 把 `/tmp` 设成
> 环境变量时 Rust 会把它当成当前盘符下的 `\tmp`，在受限环境里不可写。指到工作区
> 里的目录即可（如 `TEMP=%CD%\tmp\cargo`）。

需要人工看一份产物时，链路就是下面这条：

```sh
# 生成 + 编译（不写 --lang 时是 C++17；加 --lang c 换成 C99 产物）
# 文法文件也可以直接写在命令行上（等价于 --grammar-file 文件）
./build/bin/HareParse example/pl0/pl0.gram --out-dir /tmp/pl0_out --lang cpp17
make -C /tmp/pl0_out

`%tree` 文法打印语法树（C++17 是 `tree->print()`），带语义动作的文法打印解析
结果（走用户代码里的 `PARSER_USER_DEMO_PRINT_VALUE`）。产物自带的
`CMakeLists.txt` 同样能用：

```sh
cmake -S /tmp/pl0_out -B /tmp/pl0_out/build && cmake --build /tmp/pl0_out/build
printf 'x := 1 + 2 * 3 .' | /tmp/pl0_out/build/parser_demo
```

改了模型 / 模板后建议按同样的方式手工过一遍受影响的示例：`example/` 下 48 份
文法在清单里分别覆盖 C 37、C++17 45、Python 20、C# 18、Rust 17、Go 16、Java 2、JS 2 份
（GLR / Earley / CYK 支持 C++17 / Python / C# / Rust / Go；其他限制见
`example/manifest.tsv` 表头），六个完整后端加 Java / JS 窄后端一共 **157** 个（文法, 语言）组合，
覆盖 LL(0) / LL(1) / LL(k) / LR(0) / SLR / LALR / LR(1) /
IELR / LR(k) / GLR / Earley / CYK / `dd`、`%value_type` / `%union` / `%destructor` / `%tree` /
`%copy` / 正则 Token / 条件编译 / `%epilogue` / `%main` / `%space`（空白当 Token）/ `%mode lex`（只出词法器）/ `%commit` / `%trivia`，
按 `example/manifest.tsv` 的 `langs` 列逐档生成和编译；GLR 示例只走五个支持档。
另外三份特殊的是
`example/directives/namespace_demo.gram` 只出 C++17（`%namespace` 是 C++17 专用）、
`example/directives/prefix_demo.gram` 只出 C99（`%prefix` 只对 C99 产物有意义）、
`example/directives/python_demo.gram`（`%class` + Python 动作）只出 `--lang python` 产物，
用下面这条链路验收（Go 档同理：`--lang go` 之后 `go build` + `go run .`）：

```sh
./build/bin/HareParse --grammar-file example/directives/python_demo.gram \
    --out-dir /tmp/pydemo_out --lang python        # 不需要 make
printf '1+2*3' | python3 /tmp/pydemo_out/main.py   # 解析成功 / 解析结果: 7
python3 -m py_compile /tmp/pydemo_out/parser.py /tmp/pydemo_out/main.py
```

把 `--lang c` / `--lang cpp17` 的产物一起跑同一份输入，三方输出（含错误消息与
退出码）应当逐字一致；`%tree` 模式也一样（`printf '1+*2'` 这类错误输入
建议一起喂）。

这套「生成 + 喂输入」也是给 AI / 脚本用的验收姿势：让 AI 跑 `python3 main.py`
（或 `python3 -c "import parser; ..."`）拿两三行输出判断文法对不对，比让它把产物、
日志读进上下文省得多，也不要求它先配好 C 工具链。

手工验收的编译参数建议 `gcc / g++ -Wall -Wextra -O2`；生成器的集成测试为了跑得
快用 `-O1`（不带告警），要看告警 / 做内存检查时按这里手工加一组
`-fsanitize=address,undefined` 再编一遍。C 产物里几处「按文法不同可能用不到」的静态函数
/ 参数（`Parser_LRDiscardTop`、`Parser_LRDiscardStack`、`%tree` 下
`Parser_LRRecover` 的 `treeMode`）分别用 `PARSER_UNUSED` 与 `(void)treeMode;`
显式标掉；`Parser_SetError` 按消息字段容量截断（`%.*s`），所以带「期望 Token」
列表的长错误也不会触发 `-Wformat-truncation`。

已知的少量告警（与 `%destructor` 无关，改这些代码时不用当回归）：不用 `$token`
的文法里 C 产物会报一条 `Parser_CurrentTokenText defined but not used`；C++17 产物
的公开层 `switch (status)` 会报几条 `-Wswitch`（枚举里那几个细分错误码不需要单独
分支）。
同一份文法在 C / C++17 / Python 三档生成的产物**语义**一致（同一输入下的输出与
错误消息逐字相同），C# / Rust / Go 三档与 Python 的语义对齐（`$$` / `$n` 的
展开方式相同），可以这样回归：

```sh
for lang in c cpp17; do
    ./build/bin/HareParse --grammar-file example/calculator/calc.gram \
        --out-dir /tmp/calc_$lang --lang $lang && make -C /tmp/calc_$lang
    printf '1+2*3' | /tmp/calc_$lang/parser_demo
done        # 两边都应当是「解析成功 / 解析结果: 7」

# Python 产物同一份输入也要一样（示例文法没写 C 专属语义值时）
./build/bin/HareParse --grammar-file example/directives/python_demo.gram \
    --out-dir /tmp/calc_py --lang python
printf '1+2*3' | python3 /tmp/calc_py/main.py

# C# 产物（用只有 %tree 的示例文法）
./build/bin/HareParse --grammar-file example/pl0/pl0.gram \
    --out-dir /tmp/pl0_cs --lang csharp && (cd /tmp/pl0_cs && dotnet build)
printf 'x := 1 + 2 * 3 .' | (cd /tmp/pl0_cs && dotnet run --no-build)
```

只做重构（不改变行为）时把同一份文法生成两次（同一个 `--lang`），产物与
输出逐字一致），也可以手工用同一份文法 + 同一个 `--lang` 生成到两个目录、
喂同一批输入对比输出。另外建议对 C++17 产物跑一遍
`g++ -std=c++17 -fsanitize=address,undefined` 再喂几组输入（含报错输入），
`unique_ptr` / 容器可以保证没有泄漏，这一步主要挡越界访问。

### LR(k) / LALR(k) 的小测

用 `example/modes/lrk_demo.gram`（`S -> A X C | A Y D | B Y C | B X D; X -> E; Y -> E`，
输入是 `a e c` / `a e d` / `b e c` / `b e d` 四个串）核对几件事：

```sh
# 1) 冲突数随模式/ k 的变化：lr0 = 9、slr / lalr = 2、lr1 / ielr / lrk = 0、
#    lalrk 对任何 k 都是 2（LALR(k) 严格弱于 LR(k)）
./build/bin/HareParse --grammar-file example/modes/lrk_demo.gram --mode lrk \
    --lookahead 2 --teach --report /tmp/lrk2.txt --out-dir /tmp/lrk2
grep -c "冲突（状态" /tmp/lrk2.txt          # 0
./build/bin/HareParse --grammar-file example/modes/lrk_demo.gram --mode lalrk \
    --lookahead 2 --teach --report /tmp/lalrk2.txt --out-dir /tmp/lalrk2
grep -c "冲突（状态" /tmp/lalrk2.txt        # 2

# 2) 产物能编译、能跑，且 k = 1 / 2 / 3 接受的语言一致
for k in 1 2 3; do
    ./build/bin/HareParse --grammar-file example/modes/lrk_demo.gram --mode lrk \
        --lookahead $k --out-dir /tmp/lrk_$k && make -C /tmp/lrk_$k
    for s in "a e c" "b e d" "a e"; do
        printf '%s' "$s" | /tmp/lrk_$k/parser_demo >/dev/null 2>&1 \
            && echo "$k [$s] 接受" || echo "$k [$s] 拒绝"
    done
done    # 四个合法串接受、a e / b c e 拒绝

# 3) --dump-slr-tables 能看到第二层的「归约列」（列 = k 元组展望符）
./build/bin/HareParse --grammar-file example/modes/lrk_demo.gram --mode lrk \
    --lookahead 2 --dump-slr-tables --out-dir /tmp/lrk2 | head -30
```

错误恢复（`error` 产生式 / `%sync`）在 k > 1 下也要一起试：把
`example/recovery/error_recovery.gram` 与 `example/recovery/sync_recovery.gram` 用
`--mode lrk --lookahead 2` 生成，喂文法注释里那几组输入，结果应与 `%mode lalr`
（k = 1）一致。

### SLR(k) / LL(k) / LL(0) 的小测

```sh
# 1) SLR(k) 与 SLR(1) 的表一样（只差虚拟起始符号名），加长 k 也解不掉
#    lrk_demo 上的冲突（因为 FOLLOW_k(X) 与 FOLLOW_k(Y) 相等）
for k in 1 2 3; do
    ./build/bin/HareParse --grammar-file example/modes/lrk_demo.gram --mode slrk \
        --lookahead $k --teach --report /tmp/slrk$k.txt --out-dir /tmp/slrk$k
    echo "SLR($k) 冲突数: $(grep -c '冲突（状态' /tmp/slrk$k.txt)"    # 都是 2
done

# 2) LL(k)：LL(2) 文法在 LL(1) 下报错、LL(2)/LL(3) 通过
./build/bin/HareParse --grammar-file example/modes/llk_demo.gram --mode 'LL(1)' \
    --out-dir /tmp/ll1 --report /tmp/ll1.txt || true      # 文法不是 LL(1)
./build/bin/HareParse --grammar-file example/modes/llk_demo.gram --mode 'LL(2)' \
    --out-dir /tmp/ll2 && make -C /tmp/ll2
for s in "a b c" "a c" "a b"; do
    printf '%s' "$s" | /tmp/ll2/parser_demo >/dev/null 2>&1 \
        && echo "LL(2) [$s] 接受" || echo "LL(2) [$s] 拒绝"
done        # a b c / a c 接受；a b 拒绝（还差一个 Token）

# 3) LL(0)：三种写法等价，都接受 `a b`、拒绝 `a`
for mode in "LL(0)" "ll0"; do
    ./build/bin/HareParse --grammar-file example/modes/ll0_demo.gram --mode "$mode" \
        --out-dir "/tmp/ll0_$mode" && make -C "/tmp/ll0_$mode" >/dev/null
    printf 'a b' | "/tmp/ll0_$mode/parser_demo" && echo "  $mode 接受 a b"
done
./build/bin/HareParse --grammar-file example/modes/ll0_demo.gram --mode llk \
    --lookahead 0 --out-dir /tmp/ll0_k0     # 与上面等价
```

六档后端（`--lang c` / `cpp17` / `python` / `csharp` / `rust` / `go`）都要各跑一遍上面
第 2、3 步：LL(k) 的列是 k 元组，各档后端的查表方式不同（C 用 `#if` 分档、其余
几档用运行时常量），
只测一种后端容易漏。

另外用 `--lang gram`（[文法导出档](13-languages-and-products.md#文法导出--lang-gram)）
把同一批文法的原文件 + 分析报告导一遍：它不该生成任何代码（产物只有
`<原文件名>.gram` / `<文法名>.analysis.md` / `RESULT.md`），且导出的 `.gram`
应当与输入**逐字节相同**（`cmp 原文件 产物目录/<原文件名>.gram`）、
`<文法名>.analysis.md` 里的分析报告与 `--report` 写出来的一致。

**k 没有上限，但别真去试大 k。** `%lookahead` / `--lookahead` 收 0..INT_MAX，
超过 3 只提醒一句、不拦。想确认这条链路还在，用一个小文法跑 k = 4 / 5 就够
（`FIRST_k` / `FOLLOW_k` 与列数随 k 指数级膨胀，再大不是跑不动就是编码放不下）：

```sh
# k = 5：提醒一句，但照常生成
./build/bin/HareParse --grammar-file example/modes/llk_demo.gram --mode 'LL(5)' \
    --out-dir /tmp/ll5
# 输出里会有一行「提示：k = 5 偏大——…」

# 编码放不下：报错并给出这个文法的上限（不是策略上限，是 64 位列编码放不下）
./build/bin/HareParse --grammar-file example/calculator/calc.gram --mode lrk \
    --lookahead 1000000000 --out-dir /tmp/lrk_big
# 错误：k = 1000000000 太大——16 个 Token 的 k 元组列编码放不进 64 位（这个文法最多 k = 15）
```

### `--define` 的用法

```sh
# 条件为真的场景：调试版多几个 Token 与日志
./build/bin/HareParse --grammar-file example/directives/if_demo.gram \
    --out-dir out-debug --define LOG --define TRACE

# 条件为假的场景：同上，但压掉 trace（TRACE && !QUIET 为假）
./build/bin/HareParse --grammar-file example/directives/if_demo.gram \
    --out-dir out-quiet --define TRACE --define QUIET=1

# 只想看预处理结果（打印处理后的文本 + 行号映射，不生成产物）
./build/bin/HareParse --grammar-file example/directives/if_demo.gram \
    --preprocess-only --define LOG
```

`--define NAME` 等价 `NAME=1`；`=0` / `=false` / `=no` / `=off`（大小写不敏感）与
空值为假，其余非空值为真；可重复，同名后传覆盖先传。


## 5. 调试生成过程

默认行为：生成完成后控制台只打印一行
`解析完成，解析详情参考 <out-dir>/RESULT.md`，报告全文不往终端倒。

| 手段 | 作用 |
| --- | --- |
| `--report FILE` | 把分析报告写到文件（内容与 `--full-report` 贴进 `RESULT.md` 的那段逐字一致） |
| `--full-report` | `RESULT.md` 里带上整份分析报告；默认是简化版，写到「未消解冲突」就收尾 |
| `--dump-lr-automaton` | 打印 LR(0)/SLR/LALR/LR(1)/IELR 状态、项集与转移 |
| `--dump-slr-tables` | 打印 ACTION / GOTO 表 |
| `RESULT.md` | 生成信息 + 冲突消解 + 未消解冲突（加 `--full-report` 再带报告全文），产物目录里直接看 |
| `SCRIPT_ENGINE_TEMPLATES=templates` | 改模板即时生效，不用重跑内联脚本 |

改分析算法时的建议：先 `--report` / `--dump-*` 看项集与表，再按 §4 的手工小测
把受影响的示例生成 + 编译一遍；如果只是重构（不改变行为），可以用同一份文法分别
生成到两个目录、喂同一批输入对比输出。

## 6. 代码从哪里读起

- 想看命令行怎么进：`src/cli.rs`
- 想看文法怎么解析：`src/grammar_loader.rs` + `src/grammar_types.rs`
- 想看十一种分析：`src/analysis.rs` 与
  `src/analysis/modes/`（`ll.rs` / `lr0.rs` / `slr.rs` / `lalr.rs` / `lr1.rs` / `lrk.rs` / `ielr.rs` …）
  （见 [`06-analysis.md`](06-analysis.md)）
- 想看产物怎么拼：`src/project.rs` + `src/code_gen_c99.rs`（C99）/
  `src/code_gen_cpp17.rs`（C++17）/ `src/code_gen_python.rs`（Python）/
  `src/code_gen_csharp.rs`（C#）、`src/code_gen_rust.rs`（Rust）、
  `src/code_gen_go.rs`（Go）
  + `templates/`（见 [`07-codegen.md`](07-codegen.md) §12）
- 想看动作怎么翻译：`src/action_translator.rs`
- 想看正则怎么编译：`src/regex_dfa.rs`

## 7. 仓库里不该提交的东西

`.gitignore` 已经忽略生成物与构建物：`out/`、`*_out/`、`target/`、`build/`、
`tmp/`、`parser.c` / `parser.h` / `parser_user.h` 等产物文件名，以及编辑器/系统临时
文件。`src/templates_data.rs`、`src/i18n_messages.rs`、`src/manual_data.rs`、
`src/cli_usage.rs`、`src/regex_unicode_data.rs` 虽然由脚本生成，但**要提交**——这样
不装 Python 也能直接 `cargo build`。

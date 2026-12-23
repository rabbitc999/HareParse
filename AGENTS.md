# HareParse —— 代码编写要求与提交要求

本文件只写**通用的代码编写要求与提交要求**；具体功能的设计与实现进度以代码、文档和
回归测试为准。从本仓库拆出的工程各自维护本文件的副本；父仓库只保留通用要求。

硬性要求（本仓库所有"用解析器生成器做库/工具"的通用要求）：
1. **必须写完整的文法文件**：`.gram` 是这门语言的**权威语法定义**，产生式要覆盖
  完整语法结构（文档 / 块 / 语句 / 参数 / 列表 / 嵌套），关键字用
   `%token NAME "字面量"` **逐个登记**，标点/字符串/数字/标识符各走
   `%token` / `%token regex` / `%identifier`，注释走 `%trivia`，空白走 `%space`；
   语义动作（`$$` / `$n`）只调用 `%code` 里的语义层。
2. **`.gram` 不能当"词法的提取器"**：禁止用一个大 `KW` / 一个万能 Token / 一条
   "任意 token 流"的产生式把整门语言糊过去，也禁止把每个关键字只当成待提取的词素
   堆进正则——那种写法等于没有文法，评审一律退回。关键字、块、命令都要能在产生式
   里被点名与组合。
3. **解析流程放进解析器生成器**：块栈、逐行折叠、驱动 `Parser::Engine::runText`
   的流程用 `%code` / `%epilogue include` 内嵌进生成产物，`src/` 里不再手写解析驱动。
4. **引用到的库各自拷一份进工程**：工程要能单独
   克隆、单独构建，不依赖 `library/`；改副本时想清楚要不要一起改外面的原件（反之亦然）。
5. **固化模板代码**：模板在构建期由 `include_str!` **内联进可执行文件**
   （`tools/embed_templates.py` 生成 `src/templates_data.rs`），运行时不读磁盘模板，
   保证单文件可用。
6. **完整文档注释**：`src/` 里的公开类型/函数都要中文 doc comment（`///`，必要时
   带 `# Errors` / `# Panics` 段），沿用仓库风格。
7. **不 panic**：`src/` 里禁止 `unwrap()` / `expect()` / `panic!()`；出错一律返回
   `Result<_, Error>`（`src/error.rs`），只有「生成器自身组装错了」才允许用
   `expect_internal()` / `fatal_internal()` 兜底。
8. 根 `doc/README.md` 挂索引；最后 `git add -A` → commit → `git push origin master`。

## 构建与验证（本地与 CI 同一套）

```sh
sh build.sh          # cargo build --release，产物复制到 build/bin/HareParse(.exe)
sh ci/run.sh         # 门禁：cargo build --release + cargo test
sh ci/run.sh --lint  # 再加 cargo clippy --all-targets
```

文法文件的语言服务器在 `src/lsp/`（`json` / `types` / `grammar` / `server`），与生成器编进
同一个可执行文件（`HareParse lsp --stdio` / `--check`）。改它之后 `sh ci/run.sh` 会顺带
用 `library/lsp/examples/client.py` 起一次真服务器做冒烟。

改了 `templates/` / `i18n/messages.tsv` / `doc/` 之后要重跑对应的生成脚本
（`tools/embed_templates.py` / `tools/gen_i18n.py` / `tools/embed_manual.py`），
并把产物一起提交——它们在仓库里是**受版本控制的生成文件**。

## Git 提交信息（全仓库强制约束）

Git 提交身份按以下条件强制规范，适用于新建、补写、amend 及历史重写提交：

- 分别检查作者（author）与提交者（committer）的身份名称。名称同时包含“小兔”和“糖糖”时，该身份的名称必须统一为 **`小兔糖糖OvO`**，邮箱必须同时统一为 **`rabbitc999@outlook.com`**。
- 不满足上述条件的身份保留其真实名称和邮箱，不得批量覆盖其他贡献者或平台提交者的身份。这里的“名称”指 Git 作者／提交者名称；提交标题仍遵守下方的中文要求。
- 当前工作身份满足上述条件，仓库本地配置使用 `git config --local user.name "小兔糖糖OvO"` 和 `git config --local user.email "rabbitc999@outlook.com"`。提交前用 `git var GIT_AUTHOR_IDENT`、`git var GIT_COMMITTER_IDENT` 核对实际身份，避免环境变量或其他配置导致名称、邮箱不符合要求。

本仓库所有 Git 提交的标题及正文（如有）**必须使用中文**，禁止使用纯英文提交说明。文件名、命令、API 标识符和必要的技术术语可以保留原文，但改动说明必须用中文表达。此约束适用于本仓库的所有修改，不限于使用解析器生成器的库或工具。


## 文档与提交规范

- **文档描述**：README 与文档的段落、介绍类文字不要用「标签：说明」式写法（`LABEL：XXX`），直接写成自然完整的句子；项目符号条目（`- **功能**：说明`）不在此限。
- **提交信息**：用简短的中文直接说清改了什么，例如 `更新README.md`、`补充 AGENTS.md 文档规范`；不加 emoji，不写无意义的前缀（如 `feat:` / `chore:`）。

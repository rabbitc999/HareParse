# tools/legacy —— C++ → Rust 迁移期的工具

v1.5.0 把生成器实现整体换成了 Rust，仓库里的 C++ 实现（原来的 `source/`）已经删除。
这个目录留着三个**只服务于那次移植**的脚本，它们都需要一份 **v1.4.x 及更早的
HareParse 检出**才能跑，用环境变量 `HAREPARSE_CPP_ROOT` 指过去：

```sh
git worktree add /tmp/hp-147 v1.4.7
export HAREPARSE_CPP_ROOT=/tmp/hp-147
```

| 脚本 | 作用 | 现在还需要吗 |
| --- | --- | --- |
| `embed_usage.py` | 从 C++ `main.cpp` 的 `printUsage` 抽出中文用法正文 → `src/cli_usage.rs` | 改帮助文本时不再需要（直接改 `src/cli_usage.rs`）；只有想复核「和 C++ 版逐字一致」时才跑 `--check` |
| `sync_i18n.py` | 把 C++ 内嵌消息表 `i18n_messages.hpp` 还原成 `i18n/messages.tsv` | 不需要。`i18n/messages.tsv` 现在是唯一来源，改文案直接改它再跑 `tools/gen_i18n.py` |
| `gen_unicode_data.py` | 从 C++ 模板 + `regex_dfa.cpp` 转出 `src/regex_unicode_data.rs` | 不需要。数据冻结在 Unicode 17.0.0；换新版 Unicode 数据时才用 |

正常构建、测试、发布**都不经过这个目录**。留在仓库里是为了两件事：

1. 内嵌数据的来源可追溯（`src/cli_usage.rs`、`src/i18n_messages.rs`、
   `src/regex_unicode_data.rs` 的头部注释都指向这里）；
2. 真要复核「Rust 版和 C++ 版哪个字不一样」时，不用去翻历史提交找脚本。

日常用的脚本在 `tools/` 上一级：`gen_i18n.py`、`embed_manual.py`、
`embed_templates.py`、`gen_cli_fixtures.py`。

# 仓库文档

各目标语言的 `%postlex` 写法见[词法后处理与占位 Token](05-grammar.md#词法后处理与占位-token)，注释的读取方式见[保留注释及源位置](05-grammar.md#保留注释及源位置)。

> **中文（默认）** · [English](en/README.md) —— 英文版与中文版内容对应；中文版优先维护，
> 两处说法有出入时以中文版为准。尚无独立英文译文的页面由英文索引链到中文原文。

> 同名文档。

HareParse 的[中英双语显示、内嵌手册与语言服务器、发布说明](15-i18n-and-packaging.md)覆盖 `--ui-lang`、`man` 与 `lsp` 子命令、控制台与管道、两个工具的独立打包脚本。

从 [02 仓库文档总览](02-overview.md) 进入。此目录是**仓库全部文档的唯一入口**：仓库导航以及 HareParse 解析器生成器的手册与实现文档都放在这里。

| 文档 | 内容 |
| --- | --- |
| [02 仓库文档总览](02-overview.md) | 全部文档的入口 |
| [HareParse 书稿](book/README.md) | 从第一份文法到 PL/0 项目的中文教程书稿 |
| [03 架构](03-architecture.md) | 生成器的模块、数据流与代码约定 |
| [04 构建和测试](04-build-and-test.md) | 生成器构建、模板重建与回归 |
| [05 文法](05-grammar.md) | HareParse 文法文件规范与生成期校验 |
| [06 分析](06-analysis.md) | LL、LR、IELR 等算法 |
| [07 代码生成](07-codegen.md) | 模板系统、语言后端与 C/C++ 命名风格、C++ DFA 与标准库一致性回归 |
| [08 生成代码](08-generated-code.md) | 产物清单与 API |
| [09 示例文法](09-examples.md) | `example/` 导读 |
| [10 工程示例](10-project-examples.md) | `project/` 导读 |
| [11 文法使用手册](11-grammar-usage.md) | 指令、语义动作与错误恢复 |
| [12 生成模式](12-modes.md) | 十六种生成模式与运行时 |
| [13 目标语言与产物](13-languages-and-products.md) | 后端选择与产物形态 |
| [14 支持矩阵](14-language-mode-support.md) | 语言、模式与增量 API 的当前范围 |
| [15 双语、内嵌资产与发布](15-i18n-and-packaging.md) | 显示选项、内嵌手册与语言服务器、Unicode 控制台、独立 Python 打包脚本 |
| [16 扩展正则表达式](16-regex-extensions.md) | 前瞻、词边界、忽略大小写、反向引用与 C99 有序匹配运行时 |
| [17 Unicode 正则模式](17-regex-unicode.md) | UTF-8 码点、Unicode 17.0 属性、词边界和简单大小写折叠 |
| [18 自定义错误提示](18-custom-error-messages.md) | 全部八种语言的错误提示回调、上下文与默认提示恢复 |
| [19 正则运行时资源预算](19-regex-runtime-budgets.md) | 步数、工作内存、回溯、前瞻、取消及结构化失败状态 |
| [20 正则兼容性与纯校验](20-regex-compatibility.md) | 逐规则引擎、语义保证、严格模式及不写盘校验 |
| [21 二进制增量生成](21-incremental-generation.md) | 分析缓存、语义刷新、失效与损坏恢复、C++11 子集回归 |
| [22 VS Code 工作流](22-vscode-workflow.md) | 大文法同步、取消、增量生成配置、工作区引用与安全重命名 |
| [23 目标语言演进说明](23-backend-history.md) | 目标语言的当前能力与历史演进，历史命令的统一说明 |
| [文档维护规范](../project/document/README.md) | 统一口径、技术文档模板、文档生成器与同步检查 |

## mc 连外部数据库

`std::sql`、宿主胶水 `glue/std_sql.hpp`，

## mc 连外部网络

`std::net` 与宿主胶水 `glue/std_net.hpp`，
提供 `TcpSocket` / `TcpListener`（连接超时、行读取）与 `HttpClient`（GET / POST、
`parseUrl` / `buildRequest` / `parseResponse`）；确定性样例是

## mc 集合字面量与键协议

泛型与集合文档说明 Set `{a,b,c}`、Map `{key:value,...}`、空集合上下文推导、自定义键的 `Equal<bool,T>` 和可选 `Hash<T>`。

## mc 值语义与所有权

03 值语义与链式调用：字符串 / 容器 / 大数与结构体
一样是值类型（`String a = b;` 是复制不是别名），编译器通过内部临时变量管理 `f().g()`
等链式调用的中间值，完整表达式结束后自动析构、释放资源并清空内部槽，保留最终值和所需的借用来源，并说明相关修复及回归；迭代链见
05 标准迭代器。

## 统一构建目录

<!-- docgen:build-summary:start -->

```sh
sh build.sh                  # 全量构建
sh build.sh --list           # 检测环境并显示清单，不执行构建
sh build.sh -q               # 安静模式，完整输出仍写入日志
sh clear.sh --dry-run        # 预览清理范围
sh clear.sh                 # 清理构建产物
```

清理仅限根目录 `build/` 内被 Git 忽略的产物，保留受版本控制文件、未被忽略的未跟踪文件和嵌套 Git 仓库。检测到 `tmp/build.lock` 时拒绝清理；旧版本留在其他目录的产物不在清理范围内。

上述路径适用于仓库统一构建入口。直接运行子工程的 Makefile、生成脚本或测试工具时，以该工程文档中的路径为准。

维护这段说明时修改 [统一配置](../project/document/documentation.json) 或 [构建说明模板](../project/document/templates/build-summary.md.tmpl)，再运行文档生成器。模板使用方法见 [文档维护规范](../project/document/README.md)。
<!-- docgen:build-summary:end -->


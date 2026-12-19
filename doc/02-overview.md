# 02 仓库文档总览
> **后端状态（2026-12 更新）**：当前代码生成目标只有 C99 / Rust，`report` 只导出分析报告；Rust 词法器固定使用生成期 DFA，不依赖标准库正则 / `regex` crate。本文若仍出现 C++17、Python 或 `--lexer std|vm`，均为已移除后端的历史说明，不代表当前可用能力；以 [13 语言与产物](13-languages-and-products.md) 和 [14 支持矩阵](14-language-mode-support.md) 为准。


## 解析器生成器文档

生成器的实现与手册与仓库其他文档同放本目录，编号见下表。

| 编号 | 文档 | 内容 |
| --- | --- | --- |
| 03 | [架构](03-architecture.md) | 生成器的模块与数据流 |
| 04 | [构建和测试](04-build-and-test.md) | 生成器构建、模板重建与回归 |
| 05 | [文法](05-grammar.md) | 文法定义文件规范与校验 |
| 06 | [分析](06-analysis.md) | LL、LR、IELR 等算法 |
| 07 | [代码生成](07-codegen.md) | 模板与语言后端 |
| 08 | [生成代码](08-generated-code.md) | 产物结构与 API |
| 09 | [示例文法](09-examples.md) | `example/` 文法导读 |
| 10 | [工程示例](10-project-examples.md) | `project/` 项目导读 |
| 11 | [文法使用手册](11-grammar-usage.md) | 指令与语义动作 |
| 12 | [生成模式](12-modes.md) | 十六种分析和生成模式 |
| 13 | [目标语言与产物](13-languages-and-products.md) | 后端选择与产物形态 |
| 14 | [支持矩阵](14-language-mode-support.md) | 语言、模式和增量 API 的当前范围 |
| 15 | [双语、内嵌资产与发布](15-i18n-and-packaging.md) | 显示选项、内嵌手册与语言服务器、Unicode 控制台、独立 Python 打包脚本 |
| 16 | [扩展正则表达式](16-regex-extensions.md) | 前瞻、词边界、忽略大小写与反向引用 |
| 17 | [Unicode 正则模式](17-regex-unicode.md) | UTF-8 码点、Unicode 属性与简单大小写折叠 |
| 18 | [自定义错误提示](18-custom-error-messages.md) | 各目标语言的错误提示回调与上下文 |
| 19 | [正则运行时资源预算](19-regex-runtime-budgets.md) | 步数、工作内存、取消与结构化失败状态 |
| 20 | [正则兼容性与纯校验](20-regex-compatibility.md) | 逐规则引擎与不写盘校验 |
| 21 | [二进制增量生成](21-incremental-generation.md) | 分析缓存、失效与损坏恢复 |
| 22 | [VS Code 工作流](22-vscode-workflow.md) | 大文法同步、增量生成与安全重命名 |

## 其他项目与工具

| 类别 | 文档 |
| --- | --- |
| 示例工程 | [project 总入口](../project/README.md) · [课程实验](../project/lab_report_nju/README.md) |
| 独立库 | [library 目录](../library/)；各库的 `README.md` 和技术报告随库维护 |
| 编辑器 | [VS Code 插件](../vscode/README.md) |
| 文档维护 | [统一口径、模板与文档生成器](../project/document/README.md) |
| 仓库协作 | [交接单](../AGENTS.md) · [文法 AI 插件](../plugins/hareparse-grammar/README.md) |
| 项目故事 | [01 满级文法](01-gram-legend.md) |

改动某个工程时，以该工程的源码、测试和本地文档为准；解析器的语言与模式范围统一见[支持矩阵](14-language-mode-support.md)。


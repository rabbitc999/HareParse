# directives —— 生成指令演示

演示各种 `%` 指令如何影响生成产物：语义动作容器、拷贝文件、命名空间、
入口改写等。`lib/` 是 `custom_tree.gram` 通过 `%copy` 拷贝的库头文件。

## 文件

| 文件 | 说明 |
| --- | --- |
| `code_demo.gram` | `%code ... %endcode` 语义动作容器 |
| `epilogue_demo.gram` | `%epilogue` 段（产物末尾附加代码） |
| `include_demo.gram` | `%code include` / `%epilogue include` / `%main include` |
| `include_demo_user.h` | `include_demo.gram` 的配套头文件 |
| `include_demo_epilogue.cpp` | `include_demo.gram` 的配套 epilogue |
| `include_demo_main.cpp` | `include_demo.gram` 的配套 main |
| `main_demo.gram` | `%main` 演示程序改写 |
| `namespace_demo.gram` | `%namespace`（仅 cpp17） |
| `python_demo.gram` | `%class`（仅 python 档） |
| `prefix_demo.gram` | `%prefix` 标识符前缀 |
| `union_demo.gram` | `%union` 语义值联合体 |
| `destructor_demo.gram` | `%destructor` 语义值析构 |
| `if_demo.gram` | 条件动作（`%if` 类指令）示例 |
| `line_demo.gram` | `%line` 位置信息 |
| `custom_tree.gram` | `%tree` + `%copy`：自定义语法树节点 |
| `lib/parser_value.h` | `custom_tree.gram` 用 `%copy file` 拷进产物目录的库头文件 |

## 运行

```sh
./build/bin/HareParse example/directives/code_demo.gram --lang c --out-dir build/examples/code-demo
```

每份 `.gram` 都有同名 `.expected` 期望输出，供冒烟测试比对。

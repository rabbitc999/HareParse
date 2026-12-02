# 生成结果

## 生成信息

| 项目 | 值 |
| --- | --- |
| 生成器 | HareParse |
| 源文法 | tests/gram/parse_cpp17_full.gram |
| 生成模式 | IELR(1) |
| 目标语言 | C++17 |
| %tree | 未启用 |
| %teach | 未启用 |
| %mermaid | 未启用 |
| 优先级指令 | 未使用 |
| %expect | 未使用 |
| %token regex | 未使用 |
| %identifier | 未使用 |

> 目标是 C++17：公开接口是一个 Qt 风格的类 `Engine`（解析入口是
> `Engine::run_text` / `Engine::run`，错误读 `Engine::errors`），
> 语义值是 `ParserValue_T`，语法树是 `Tree`（`std::unique_ptr`
> 持有）；产物只有 `demo_parser.hpp` / `demo_parser.cpp` / `demo_main.cpp`
> 三个文件（写了 `%code … %endcode` 时多一个 `demo_parser_user.h`）。
> `%main` / `%epilogue` 里照 C 产物写的 `parser_run_text` /
> `PARSER_OK` 也能用：命名空间里带了一层薄薄的兼容入口。
> 内存全部由标准库管理，**不支持自定义分配器**。

## 用户代码段（%epilogue / %main）

| 段 | 状态 | 落点 |
| --- | --- | --- |
| `%epilogue` | 已启用 | 追加到 demo_parser.cpp 末尾（在 `namespace demo` 外面，前面有一行 `using namespace demo;`） |
| `%main` | 1 段 | 替换 demo_main.cpp 的正文（正文前面补 `using namespace demo;`） |

## IELR(1) 状态拆分

| 项目 | 值 |
| --- | --- |
| LALR 状态数（拆分前） | 6 |
| IELR 状态数（拆分后） | 6 |
| 规范 LR(1) 状态数 | 6 |
| ACTION 表项数 | 9 |
| GOTO 转移数 | 5 |

未发生拆分：该文法的 LALR 表已无未消解冲突，IELR 表与 LALR 等价。

## 产物文件

- `demo_parser.hpp`
- `demo_parser.cpp`
- `demo_main.cpp`
- `demo_parser_user.h`
- `Makefile`
- `CMakeLists.txt`
- `RESULT.md`

## 位置信息与 %commit

| 内容 | 位置 | 说明 |
| --- | --- | --- |
| `Engine::current_location()` | `demo_parser.hpp` | 当前 lookahead 的 `{line, column, offset}`（行 / 列 1 起，offset 是 UTF-8 字节偏移） |
| `%commit` | — | 本文法没有声明 `%commit`，容器恒为空 |


## 编译运行

```sh
# 方式一：make（生成目录自带 Makefile）：编译出 libparser.a 与演示程序
make
printf '%s\n' '<符合文法的语言>' | ./parser_demo    # 演示程序从标准输入读一行（读到换行或 EOF）
./parser_demo < 输入.txt

# 方式二：CMake（生成目录自带 CMakeLists.txt）：与 make 等价，产物在 build/
cmake -S . -B build
cmake --build build
printf '%s\n' '<符合文法的语言>' | ./build/parser_demo
```

也可以直接调用编译器整体编译（demo_main.cpp 是演示程序，不需要时删掉即可）：

```sh
g++ -std=c++17 -Wall -Wextra -O2 demo_parser.cpp demo_main.cpp -lm -o parser_demo
```

只当解析库用时去掉 `demo_main.cpp`；解析器的运行时就是 `demo_parser.cpp` 一个文件（接口是 `demo_parser.hpp`），链进你的程序即可，不需要额外链接选项。


## 运行时与内存

- 语义值：`ParserValue_T` 由文法给出（`%value_type` / `%union` /
  `%code … %endcode`）；都没有时生成器补 `typedef int ParserValue_T;`。按值拷贝。
- 内存：**全部由标准库管理**（`std::string` / `std::string_view` /
  `std::vector` / `std::unique_ptr` / `std::function`），C++17 产物
  **不支持自定义分配器**，也没有 `PARSER_USER_*` 释放钩子——析构函数
  就是释放。
- 语法树（`%tree`）：节点是 `Tree`，父节点用 `std::unique_ptr` 持有子
  节点，`std::unique_ptr<Tree>` 出作用域自动释放整棵树。

## 冲突消解

（无）

## 未消解冲突

（无）

## 正则兼容性与执行引擎

目标：<code>cpp17</code>；请求引擎：<code>std</code>；全部显式规则可配置共享预算：否。

仅分析显式 token/identifier/commit/trivia 正则，不替代目标编译器或原生库的语法检查。

未声明显式正则规则。

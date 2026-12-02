# 生成结果

## 生成信息

| 项目 | 值 |
| --- | --- |
| 生成器 | HareParse |
| 源文法 | tests/gram/parse_cpp17.gram |
| 生成模式 | IELR(1) |
| 目标语言 | C++17 |
| %tree | 未启用 |
| %teach | 未启用 |
| %mermaid | 启用（LR 状态机 + 词法 DFA） |
| 优先级指令 | 未使用 |
| %expect | 未使用 |
| %token regex | NAME: [A-Za-z_][A-Za-z0-9_]* |
| %identifier | [A-Za-z_][A-Za-z0-9_]* |

> 目标是 C++17：公开接口是一个 Qt 风格的类 `Engine`（解析入口是
> `Engine::runText` / `Engine::run`，错误读 `Engine::errors`），
> 语义值是 `ParserValue_T`，语法树是 `Tree`（`std::unique_ptr`
> 持有）；产物只有 `app_parser.hpp` / `app_parser.cpp` / `app_main.cpp`
> 三个文件（写了 `%code … %endcode` 时多一个 `app_parser_user.h`）。
> `%main` / `%epilogue` 里照 C 产物写的 `Parser_RunText` /
> `PARSER_OK` 也能用：命名空间里带了一层薄薄的兼容入口。
> 内存全部由标准库管理，**不支持自定义分配器**。

## 同步 Token（%sync）

运行时遇到语法错误时，按「弹栈到能移进某个同步 Token 的状态、再丢输入到那个 Token」的固定策略恢复，一次解析可以报多个错（上限 `Parser::kMaxErrors`）。声明顺序如下：

- `NUM`

LR 家族下这是第二层恢复：只有当前状态没有可用的 error 列动作时才用它兜底（写了 error 产生式时以 error 为准）。

## IELR(1) 状态拆分

| 项目 | 值 |
| --- | --- |
| LALR 状态数（拆分前） | 5 |
| IELR 状态数（拆分后） | 5 |
| 规范 LR(1) 状态数 | 5 |
| ACTION 表项数 | 8 |
| GOTO 转移数 | 4 |

未发生拆分：该文法的 LALR 表已无未消解冲突，IELR 表与 LALR 等价。

## 状态机图示（Mermaid）

`%mermaid` / `--mermaid` 会把生成期算出来的状态机画成图：用浏览器打开 `mermaid/index.html` 就能看图（页面从 CDN 加载 Mermaid，首次打开需要联网）；没有网络时页面里的「Mermaid 源码」小节与 `.mmd` 文件仍然可读可复制，贴到 Markdown 或 mermaid.live 一样能渲染。

- `mermaid/grammar.html`
- `mermaid/grammar.mmd`
- `mermaid/lexer.html`
- `mermaid/lexer.mmd`
- `mermaid/index.html`

## 产物文件

- `app_parser.hpp`
- `app_parser.cpp`
- `app_main.cpp`
- `Makefile`
- `CMakeLists.txt`
- `RESULT.md`
- `mermaid/grammar.html`
- `mermaid/grammar.mmd`
- `mermaid/lexer.html`
- `mermaid/lexer.mmd`
- `mermaid/index.html`

## 位置信息与 %commit

| 内容 | 位置 | 说明 |
| --- | --- | --- |
| `Engine::currentLocation()` | `app_parser.hpp` | 当前 lookahead 的 `{line, column, offset}`（行 / 列 1 起，offset 是 UTF-8 字节偏移） |
| `ParserCommit / Engine::commits()` | `app_parser.hpp` | `%commit` 收集到的片段（按出现顺序；元素 `{line, type, text}`） |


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

也可以直接调用编译器整体编译（app_main.cpp 是演示程序，不需要时删掉即可）：

```sh
g++ -std=c++17 -Wall -Wextra -O2 app_parser.cpp app_main.cpp -lm -o parser_demo
```

只当解析库用时去掉 `app_main.cpp`；解析器的运行时就是 `app_parser.cpp` 一个文件（接口是 `app_parser.hpp`），链进你的程序即可，不需要额外链接选项。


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

| 规则 | 正则 | 字符模式 | 实际引擎 | 使用能力 | 兼容性 | 默认预算 | 原因 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| token/NAME | <code>&#91;A-Za-z&#95;&#93;&#91;A-Za-z0-9&#95;&#93;&#42;</code> | 字节 / ASCII 字符类 | <code>std::regex</code> | 字符类、重复 | 已确认/共享 | 无 | 由目标原生正则库执行；处于已确认的保守 ASCII 等价子集 |
| identifier/VARIABLE | <code>&#91;A-Za-z&#95;&#93;&#91;A-Za-z0-9&#95;&#93;&#42;</code> | 字节 / ASCII 字符类 | <code>std::regex</code> | 字符类、重复 | 已确认/共享 | 无 | 由目标原生正则库执行；处于已确认的保守 ASCII 等价子集 |
| trivia/skip | <code>//&#91;^&#92;n&#93;&#42;</code> | 字节 / ASCII 字符类 | <code>std::regex</code> | 字符类、重复 | 原生，未完全确认 | 无 | 由目标原生正则库执行；未证明与共享字节/Unicode 17.0 规范完全等价 |

“原生，未完全确认”不表示语法错误；--strict-regex（或 --strict）会保守拒绝这类规则。

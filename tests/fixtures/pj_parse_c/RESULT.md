# 生成结果

## 生成信息

| 项目 | 值 |
| --- | --- |
| 生成器 | HareParse |
| 源文法 | tests/gram/parse_c.gram |
| 生成模式 | SLR(1) |
| 目标语言 | C99 |
| %tree | 未启用 |
| %teach | 未启用 |
| %mermaid | 未启用 |
| 优先级指令 | 未使用 |
| %expect | 未使用 |
| %token regex | 未使用 |
| %identifier | 未使用 |

## 用户代码段（%epilogue / %main）

| 段 | 状态 | 落点 |
| --- | --- | --- |
| `%epilogue` | 已启用 | 追加到 parser.c 末尾 |
| `%main` | 1 段 | 替换 main.c 的正文 |

## 产物文件

- `parser.h`
- `parser.c`
- `parser_token.h`
- `parser_token.c`
- `parser_user.h`
- `parser_table.c`
- `main.c`
- `Makefile`
- `CMakeLists.txt`
- `RESULT.md`

## 位置信息与 %commit

| 内容 | 位置 | 说明 |
| --- | --- | --- |
| `my_CurrentLocation()` | `parser.h` | 当前 lookahead 的 `{line, column, offset}`（行 / 列 1 起，offset 是 UTF-8 字节偏移） |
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

也可以直接调用编译器整体编译（main.c 是演示程序，不需要时删掉即可）：

```sh
gcc -std=c99 -Wall -Wextra -O2 *.c -lm -o parser_demo
```

只当解析库用时去掉 `main.c`；链接时 parser 需要与
`parser_token.c` / `parser_table.c` 一起编译。

## 自定义运行时

语义值类型 `myValue_T`、栈操作与内存管理全部由 `parser_user.h`
（即 `%code … %endcode`）提供。生成器只把语义动作按普通 C 表达式翻译。

- 语义值：`myValue_T` 由你定义；没写 `%code … %endcode` 时生成器补
  `typedef int myValue_T;`。按值拷贝，运行时不管释放。
- 语法树（`%tree`）：节点是 `myTree_T`，树的分配走 `malloc` /
  `realloc` / `free`，用 `my_TreeFree()` 释放整棵树。
- 语义值内存：由你的 `%code … %endcode` 负责（例如在动作里 malloc 的缓冲区）。
- 清零 / 拷贝：生成代码里的每一处都走 `PARSER_MEMSET` / `PARSER_MEMCPY`
  两个宏，缺省兜底成 `<string.h>` 的 `memset` / `memcpy`；在 `%code … %endcode`
  里先 `#define` 同名宏（或编译期 `-D`）就能换成自己的实现。

建议在 `%code … %endcode` 中提供（都是可选的，按需选用）：

```c
typedef int myValue_T;                     /* 语义值类型（缺省 int） */

/* 可选：把 Token 转成语义值，缺省返回零值 */
#define PARSER_USER_TOKEN_VALUE(pToken) ((myValue_T)((pToken)->value))

/* 可选：换掉生成代码里的 memset / memcpy */
#define PARSER_MEMSET(pDst, value, size) My_Memset((pDst), (value), (size))
#define PARSER_MEMCPY(pDst, pSrc, size)  My_Memcpy((pDst), (pSrc), (size))
```

数值 Token 的解析结果在 `pToken->value`，文本在 `pToken->name` /
`pToken->pName`。

## 冲突消解

（无）

## 未消解冲突

（无）

## 正则兼容性与执行引擎

目标：<code>c</code>；全部显式规则可配置共享预算：否。

仅分析显式 token/identifier/commit/trivia 正则，不替代目标编译器或原生库的语法检查。

未声明显式正则规则。

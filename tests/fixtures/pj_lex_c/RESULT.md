# 词法模式（%mode lex）生成结果

这份产物**只有词法器**：没有分析栈、分析表，也没有解析入口；
`lexer_demo` 把标准输入读成 Token 流，逐个打印 Token 的类型与词素。

## 产物

- `lexer.h`
- `lexer.c`
- `parser_token.h`
- `parser_token.c`
- `main.c`
- `Makefile`
- `CMakeLists.txt`
- `RESULT.md`

## Token

| Token | 写法 |
| --- | --- |
| `STRING` | 由词法层外部产生（没有字面量 / 正则） |
| `NUMBER` | 由词法层外部产生（没有字面量 / 正则） |
| `VARIABLE` | 由词法层外部产生（没有字面量 / 正则） |
| `NUM` | 正则 `[0-9]+` |
| `ID` | 正则 `[A-Za-z_][A-Za-z0-9_]*` |
| `END` | 由词法层外部产生（没有字面量 / 正则） |
| `VARIABLE` | `%identifier` `[A-Za-z_][A-Za-z0-9_]*` |

## 编译与运行

```sh
make
printf '%s\n' '<符合文法的语言>' | ./lexer_demo
```

输出一行一个 Token：`<类型>  "<词素>"  <行>:<列>`，最后一行是总数；
认不出来的字符 / 字符串没有闭合会打印一行错误说明并以退出码 1 结束。

## 当库用

```c
#include "lexer.h"

ParserLexer_T lexer;
ParserToken_T token;
Parser_LexInit(&lexer, "<符合文法的语言>");
while (Parser_NextToken(&lexer, &token) == PARSER_OK) {
    if (token.type == TOKEN_END) { break; }
    printf("%s\n", Parser_TokenName(token.type));
}
```

## 正则兼容性与执行引擎

目标：<code>c</code>；全部显式规则可配置共享预算：是。

仅分析显式 token/identifier/commit/trivia 正则，不替代目标编译器或原生库的语法检查。

| 规则 | 正则 | 字符模式 | 实际引擎 | 使用能力 | 兼容性 | 默认预算 | 原因 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| token/ID | <code>&#91;A-Za-z&#95;&#93;&#91;A-Za-z0-9&#95;&#93;&#42;</code> | 字节 / ASCII 字符类 | <code>c-dfa</code> | 字符类、重复 | 已确认/共享 | 有 | 使用生成期 DFA；该路径保留共享规则的前缀匹配语义 |
| token/NUM | <code>&#91;0-9&#93;+</code> | 字节 / ASCII 字符类 | <code>c-dfa</code> | 字符类、重复 | 已确认/共享 | 有 | 使用生成期 DFA；该路径保留共享规则的前缀匹配语义 |
| identifier/VARIABLE | <code>&#91;A-Za-z&#95;&#93;&#91;A-Za-z0-9&#95;&#93;&#42;</code> | 字节 / ASCII 字符类 | <code>c-dfa</code> | 字符类、重复 | 已确认/共享 | 有 | 使用生成期 DFA；该路径保留共享规则的前缀匹配语义 |
| trivia/skip | <code>&#91; &#92;t&#92;r&#92;n&#93;+</code> | 字节 / ASCII 字符类 | <code>c-dfa</code> | 字符类、重复 | 已确认/共享 | 有 | 使用生成期 DFA；该路径保留共享规则的前缀匹配语义 |

“原生，未完全确认”不表示语法错误；--strict-regex（或 --strict）会保守拒绝这类规则。

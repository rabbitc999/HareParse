# lexer —— 词法模式

`%mode lex` 与词法层指令的示例：注释收容器、token 别名、字典、空白处理。

## 文件

| 文件 | 说明 |
| --- | --- |
| `lex_demo.gram` | 词法模式基础：关键字、数字、标识符 |
| `lexer_only.gram` | 纯词法器生成（只切词不建树） |
| `alias_demo.gram` | `%token` 字面量别名 |
| `space_demo.gram` | 空白与 `%space` / `%trivia` 的处理 |
| `commit_demo.gram` | `%commit`：块/行注释、缺省类型、`skip` 五种写法 |
| `token_dict_demo.gram` | CSV 维护的字面量别名表（`%token NAME include "csv"`） |
| `token_dict_kw.csv` | `token_dict_demo.gram` 的关键字字典 |
| `token_dict_num.csv` | `token_dict_demo.gram` 的数字字典 |

## 运行

```sh
./build/bin/HareParse example/lexer/lex_demo.gram --lang c --out-dir build/examples/lex-demo
```

除 `alias_demo.gram` 外均有 `.expected` 期望输出，供冒烟测试比对。

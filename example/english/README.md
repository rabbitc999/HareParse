# english —— 英语句子结构分析

用上下文无关文法分析英语句子的成分结构，演示文法的非编程语言用法。

## 文件

| 文件 | 说明 |
| --- | --- |
| `english-syntax.gram` | 主谓宾、双宾、系表等基本句型 |
| `english-clauses.gram` | 介词短语挂靠等歧义结构（配合 GLR 使用更佳） |

## 运行

```sh
./build/bin/HareParse example/english/english-syntax.gram --lang cpp17 --out-dir build/examples/english
```

每份 `.gram` 都有同名 `.expected` 期望输出，供冒烟测试比对。

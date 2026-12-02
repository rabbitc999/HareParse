# chart —— Chart 解析模式

`--mode chart` 的示例：裸 CFG + 任意上下文相关的解析流程。

## 文件

| 文件 | 说明 |
| --- | --- |
| `chart_nullable.gram` | 含 ε 产生式的文法（Chart 模式处理空串匹配） |
| `chart_value_csharp.gram` | Chart 模式 + C# 语义值 |

## 运行

```sh
./build/bin/HareParse example/chart/chart_nullable.gram --lang cpp17 --out-dir build/examples/chart
```

每份 `.gram` 都有同名 `.expected` 期望输出，供冒烟测试比对。

# glr —— GLR 解析模式

`--mode glr` / `%mode glr` 的示例：处理歧义文法与 GLR 错误恢复。

## 文件

| 文件 | 说明 |
| --- | --- |
| `glr_expr.gram` | GLR 表达式：歧义产生式合并出多棵语法树 |
| `glr_dangling_else.gram` | 悬挂 else 歧义的 GLR 解法 |
| `glr_recovery.gram` | GLR 模式下的错误恢复 |

## 运行

```sh
./build/bin/HareParse example/glr/glr_expr.gram --lang cpp17 --out-dir build/examples/glr-expr
```

每份 `.gram` 都有同名 `.expected` 期望输出，供冒烟测试比对。

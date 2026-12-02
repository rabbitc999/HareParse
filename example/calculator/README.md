# calculator —— 算术与布尔表达式

演示优先级、结合性、一元运算符与分支文法的写法。

## 文件

| 文件 | 说明 |
| --- | --- |
| `calc.gram` | 经典四则运算计算器（`%left` / `%right` 优先级声明） |
| `calc_branch.gram` | 一元负号与幂运算的分支（`-2^2`） |
| `calc_prec.gram` | 优先级与结合性的最小示例 |
| `logic.gram` | 布尔表达式：`&&` / `||` / `!` 与短路求值 |
| `or_branch.gram` | `or` 关键字形式的分支文法 |

## 运行

```sh
./build/bin/HareParse example/calculator/calc.gram --lang c --out-dir build/examples/calc
```

每份 `.gram` 都有同名 `.expected` 期望输出，供冒烟测试比对。

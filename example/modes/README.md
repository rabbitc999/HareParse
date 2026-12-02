# modes —— 解析模式演示

各解析算法开关的最小示例：LR(0) / LALR / LR(k) / LL(0) / LL(k) / IELR 与
`%dprec` / `%merge` 一类的消歧指令。

## 文件

| 文件 | 说明 |
| --- | --- |
| `lr0.gram` | LR(0) 模式 |
| `lrk_demo.gram` | LR(k) 模式（k > 1 的 lookahead） |
| `ll0_demo.gram` | LL(0) 模式 |
| `llk_demo.gram` | LL(k) 模式 |
| `ielr_demo.gram` | IELR 模式（消除 LALR 过度合并） |
| `ielr_split.gram` | IELR 状态拆分的最小对照 |
| `dd_expr.gram` | `%dprec` 消歧的表达式文法 |

## 运行

```sh
./build/bin/HareParse example/modes/lr0.gram --lang c --out-dir build/examples/lr0
```

每份 `.gram` 都有同名 `.expected` 期望输出，供冒烟测试比对。

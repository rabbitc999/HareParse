# pl0 —— PL/0 经典教学文法

PL/0 是编译原理教材的经典示例语言。

## 文件

| 文件 | 说明 |
| --- | --- |
| `pl0.gram` | PL/0 完整文法（赋值、过程、表达式） |
| `pl0_ll1.gram` | 同一语言的 LL(1) 改写版 |

## 运行

```sh
./build/bin/HareParse example/pl0/pl0.gram --lang c --out-dir build/examples/pl0
```

每份 `.gram` 都有同名 `.expected` 期望输出，供冒烟测试比对。

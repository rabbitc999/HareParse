# mini-lang —— 小型命令式语言

`let` 赋值 + `print` 输出的迷你语言，演示多语句程序的完整文法组织。

## 文件

| 文件 | 说明 |
| --- | --- |
| `mini_lang.gram` | 语句序列、赋值、表达式 |

## 运行

```sh
./build/bin/HareParse example/mini-lang/mini_lang.gram --lang c --out-dir build/examples/mini-lang
```

`.expected` 期望输出供冒烟测试比对。

# lepus —— Lepus 后端示例

`--lang lepus` 目标的示例文法，语义动作中的代码须为 Lepus 语法。
详见 `doc/23-lepus-backend.md`。

## 文件

| 文件 | 说明 |
| --- | --- |
| `lepus_ll1.gram` | LL(1)：数字列表求和，显式尾部与空产生式 |
| `lepus_lr1.gram` | LR(1) 系列（IELR 模式）：左递归表达式、优先级与嵌套括号 |

## 运行

```sh
./build/bin/HareParse example/lepus/lepus_lr1.gram --lang lepus --mode ielr --out-dir build/examples/lepus-parser
```

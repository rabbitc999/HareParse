# recovery —— 错误恢复

LR / LL 各模式下的错误恢复策略示例。

## 文件

| 文件 | 说明 |
| --- | --- |
| `error_recovery.gram` | `%error` 恢复规则的基本用法 |
| `sync_recovery.gram` | 同步词集合（分号处丢弃恢复） |
| `ll_follow_recovery.gram` | LL 模式按 FOLLOW 集恢复 |

## 运行

```sh
./build/bin/HareParse example/recovery/error_recovery.gram --lang c --out-dir build/examples/recovery
```

每份 `.gram` 都有同名 `.expected` 期望输出，供冒烟测试比对。

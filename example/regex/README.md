# regex —— 正则词法能力

词法正则的进阶能力示例（配合 `tests/regex_extended.py`、
`tests/regex_unicode.py` 回归使用）。

## 文件

| 文件 | 说明 |
| --- | --- |
| `regex_budget.gram` | 正则 DFA 预算（状态/边数上限） |
| `regex_extended.gram` | 扩展正则：前瞻、边界、全局大小写标志、捕获反向引用 |
| `regex_unicode.gram` | 显式 Unicode 模式：按码点识别 |

## 运行

```sh
./build/bin/HareParse example/regex/regex_extended.gram --lang c --mode lex --out-dir build/examples/regex
```

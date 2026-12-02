# data-formats —— 数据格式

用文法描述常见数据交换格式，演示「语言中立」文法（六档语言都能生成）。

## 文件

| 文件 | 说明 |
| --- | --- |
| `json.gram` | JSON 子集：对象、数组、字符串、数字 |
| `ini.gram` | INI 配置文件：节、键值对 |

## 运行

```sh
./build/bin/HareParse example/data-formats/json.gram --lang cpp17 --out-dir build/examples/json
```

每份 `.gram` 都有同名 `.expected` 期望输出，供冒烟测试比对。

# language-subsets —— 语言子集

把真实编程语言的子集写成 HareParse 文法，验证生成解析器的规模承载能力。

## 文件

| 文件 | 说明 |
| --- | --- |
| `c89_subset.gram` | C89 子集：声明、语句、表达式 |
| `cpp11_subset.gram` | C++11 子集（供增量生成缓存回归使用） |
| `cpp11_subset.cpp` | `cpp11_subset.gram` 对应的源码样例，回归中编译生成解析器并解析它 |

## 运行

```sh
./build/bin/HareParse example/language-subsets/c89_subset.gram --lang c --out-dir build/examples/c89
```

每份 `.gram` 都有同名 `.expected` 期望输出，供冒烟测试比对。

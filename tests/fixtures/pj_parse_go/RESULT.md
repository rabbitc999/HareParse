# 生成结果（Go 产物）

- 文法文件：`tests/gram/parse_go.gram`
- 生成模式：LALR(1)
- 目标语言：`--lang go`
- module path：`main`（来自 `%package main`，`::` 归一成 `/`）
- 语义值类型：`int64`（缺省：数字 Token 给整数，其它 Token 给零值）
- 语法树（`%tree`）：未启用

## 产物

- `go.mod`
- `parser.go`
- `token.go`
- `main.go`
- `RESULT.md`

## 位置信息与 %commit

| 内容 | 位置 | 说明 |
| --- | --- | --- |
| `ParserLocation` / `CurrentLocation()` | `parser.go` | 当前 lookahead 的位置（行 / 列 1 起，`Offset` 是 UTF-8 字节偏移） |
| `%commit` | — | 本文法没有声明 `%commit`，容器恒为空 |

## 编译与运行

```sh
go build
printf '%s\n' '<符合文法的语言>' | go run .    # 演示程序从标准输入读一行
```

只当解析库用时：删掉 `main.go`，把 `parser.go` / `token.go` 加进你自己的包里
（它们都是 `package main`，改成你的包名即可）。

## 语义值类型的要求

Go 的语义值在分析栈上**按值拷贝**（`int64` 这类标量、`%union` 生成的
`ParserValue` 结构体都是值）：

- 标量（`int64` / `float64` / `bool` / `string` …）直接可用；
- `%union` 生成的 `ParserValue` 是普通结构体，成员声明照 C 的写法（`int32 ival;`）
  拼成 Go 的字段写法（`ival int32`），类型要能零值初始化；
- 切片 / map 这类引用类型也能用（拷贝的是引用），但语义动作里要注意
  多个槽位共享同一份底层数据的情况；
- 用 `%value_type` 指定自己的类型时，它要是可比较 / 可赋值的普通 Go 类型。

## 说明

- 报错定位：Go 没有可移植的 `#line`，所以「来自 .gram 的代码段」
  前后各插了一行注释——`// 在 <文法文件> 的第 <N> 行` 指明出处，
  `// 继续 <产物文件> 的正文` 说明后面回到产物自己的正文。
- 词法正则用标准库的 `regexp`（RE2）：`%token regex` / `%identifier` /
  `%commit` 的模式原样交给它，产物里没有生成期算好的 DFA 表（`%commit`
  相关的表只在文法里写了 `%commit` 时才出现）。
- 边界：不做嵌套 `%union`、不支持 `%destructor`、不做复杂类型跨语言映射。
- 详细的分析报告（产生式 / FIRST / FOLLOW / 冲突）加 `--full-report` 会写在本文档末尾，也可以用 `--report FILE` 单独导出一份。

## 正则兼容性与执行引擎

目标：<code>go</code>；全部显式规则可配置共享预算：否。

仅分析显式 token/identifier/commit/trivia 正则，不替代目标编译器或原生库的语法检查。

未声明显式正则规则。

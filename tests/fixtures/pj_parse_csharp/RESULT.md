# 生成结果（C# 产物）

- 文法文件：`tests/gram/parse_csharp.gram`
- 生成模式：IELR(1)
- 目标语言：`--lang csharp`
- 语义值类型：`object`（缺省：词法器给出 `int` / `double` / `string`）
- 语法树（`%tree`）：未启用
- `%package`：`Demo`（生成 namespace）
- `%import`：`using System.Text`

## 产物

- `Parser.cs`
- `Token.cs`
- `Program.cs`
- `parser.csproj`
- `RESULT.md`

## 位置信息与 %commit

| 内容 | 位置 | 说明 |
| --- | --- | --- |
| `Parser.CurrentLocation` | `Parser.cs` | 当前 lookahead 的位置（行 / 列 1 起，`Offset` 是 UTF-8 字节偏移） |
| `%commit` | — | 本文法没有声明 `%commit`，容器恒为空 |

## 编译与运行

```sh
dotnet build
printf '%s\n' '<符合文法的语言>' | dotnet run    # 演示程序从标准输入读一行
```

只当解析库用时把 `Main.cs` 的 `OutputType=Exe` 改成 `Library`，或者直接引用 `Parser.cs` / `Token.cs`（同一个 namespace 或同一个工程）。

## 说明

- 报错定位：C# 没有可移植的 `#line`，所以「来自 .gram 的代码段」
  前后各插了一行注释——`// 在 <文法文件> 的第 <N> 行` 指明出处，
  `// 继续 <产物文件> 的正文` 说明后面回到产物自己的正文。
- 边界：不做嵌套 `%union`、不支持 `%destructor`、不做复杂类型跨语言映射。
- 详细的分析报告（产生式 / FIRST / FOLLOW / 冲突）加 `--full-report` 会写在本文档末尾，也可以用 `--report FILE` 单独导出一份。

## 正则兼容性与执行引擎

目标：<code>csharp</code>；全部显式规则可配置共享预算：否。

仅分析显式 token/identifier/commit/trivia 正则，不替代目标编译器或原生库的语法检查。

未声明显式正则规则。

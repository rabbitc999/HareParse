# 生成结果（文法导出）

这一档（`--lang gram`）**不生成解析器 / 词法器代码**：产物目录里
只有文法原文件与分析报告，用来把「这份文法 + 它的分析结果」一起
归档 / 提交 / 交接给别的工具。

## 生成信息

| 项目 | 值 |
| --- | --- |
| 生成器 | HareParse |
| 源文法 | `tests/gram/export_gram.gram` |
| 导出文件 | `export_gram.gram`（输入文件原样，逐字节） |
| 分析报告 | `export_gram.analysis.md`（冲突 + 分析报告全文） |
| 生成模式 | SLR(1) |
| 目标 | `--lang gram`（只要文法与分析报告，不要代码） |
| %tree | 未启用 |

## 产物

- `export_gram.gram`
- `export_gram.analysis.md`
- `RESULT.md`

## 怎么用

把这两份文件一起收着就行（`export_gram.gram` 是文法本身，
`export_gram.analysis.md` 是它的分析报告）；想要某种语言的解析器时，
拿这份 `.gram` 换一个 `--lang` 重新生成：

```sh
HareParse export_gram.gram --out-dir out --lang c
HareParse export_gram.gram --out-dir out --lang python
```

分析报告随生成模式变化：换 `--mode` 再导一次就是另一套分析
（`export_gram.analysis.md` 会跟着重写）。

## 说明

- 这一档**不生成解析器 / 词法器**，也没有构建脚本：产物目录里
  只有文法原文件、分析报告与本文件。
- 报错定位：分析报告里的行号就是 `.gram` 的行号（这一档不生成代码，所以
  没有 `#line` / 行标记那一层）。
- 边界：不做嵌套 `%union`、不支持 `%destructor`、不做复杂类型跨语言映射——
  这些边界是给代码生成档的，文法导出档不涉及。

## 正则兼容性与执行引擎

目标：<code>gram</code>；全部显式规则可配置共享预算：否。

仅分析显式 token/identifier/commit/trivia 正则，不替代目标编译器或原生库的语法检查。

未声明显式正则规则。

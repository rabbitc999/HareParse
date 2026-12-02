# 文法分析报告（SLR(1)）

- 源文法：`tests/gram/export_gram.gram`
- 导出文件：`export_gram.gram`（输入文件原样，逐字节）
- 目标：`--lang gram`（只要文法与分析报告，不要代码）

## 冲突消解

（无）

## 未消解冲突

（无）

## 文法分析报告

```text
[生成模式] SLR(1)：LR(0) 项集 + FOLLOW 集合

[最终产生式]
P0: __slr_start -> s
P1: s -> NUM

[FIRST]
FIRST(__slr_start) = { NUM }
FIRST(s) = { NUM }

[FOLLOW]
FOLLOW(__slr_start) = { END }
FOLLOW(s) = { END }

[LR(0) 自动机]
状态数 = 3，GOTO 转移数 = 2

[ACTION 表]
ACTION[0, NUM] = 移进 2
ACTION[1, END] = 接受
ACTION[2, END] = 归约 P1

[GOTO 表]
GOTO[0, s] = 1

[冲突消解]
（无）

[未消解冲突]
（无）
```

## 说明

- 这一份就是 `--report FILE` 写出来的那份分析（逐字），换 `--mode`
  再导一次就是另一套分析（产生式 / FIRST / FOLLOW / 状态机 / 冲突）。
- 这一档**不生成解析器 / 词法器**，也没有构建脚本：产物目录里
  只有文法原文件、本文件与 `RESULT.md`。
- 报错定位：报告里的行号就是 `.gram` 的行号（这一档不生成代码，所以没有
  `#line` / 行标记那一层）。
- 边界：不做嵌套 `%union`、不支持 `%destructor`、不做复杂类型跨语言映射——
  这些边界是给代码生成档的，文法导出档不涉及。

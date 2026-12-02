# 生成结果（Java）

- 文法文件：`tests/gram/parse_java.gram`
- 生成模式：DD（递归下降）
- 目标语言：`--lang java`
- 语法树：启用

## 产物

- `Parser.java`：词法器、解析器、语法树与命令行入口
- `RESULT.md`：本说明

## 编译与运行

```sh
javac -encoding UTF-8 Parser.java
printf '%s\n' '<符合文法的语言>' | java Parser
```

Java 档当前支持 DD、Earley 与 CYK。DD 按产生式声明顺序回溯；Earley 实现预测、扫描与完成；CYK 用 CNF 跨度表判定，再按原文法重建第一棵派生树。窄后端不支持语义动作、错误恢复、`%union` 或用户代码段。

## 正则兼容性与执行引擎

目标：<code>java</code>；全部显式规则可配置共享预算：否。

仅分析显式 token/identifier/commit/trivia 正则，不替代目标编译器或原生库的语法检查。

未声明显式正则规则。

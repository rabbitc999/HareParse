# 实验源代码

这里保存五次实验实际使用的 C-- 编译器源码，全部由 Rust 实现。前端的可接受语言由
`frontend/cminus.gram` 唯一定义，不再借用 C-- 超集。

```text
source/
├── frontend/   严格 C-- 文法、AST、语义检查、四元式生成和边界样例
└── backend/    IR、数据流、SSA、寄存器分配、优化器、MIPS 后端及测试
```

## 前端

| 文件 | 内容 |
|---|---|
| `frontend/cminus.gram` | 附录 A 对应的 Token、产生式、优先级，以及 `%code` / `%main` 中的 Rust AST、语义分析与四元式生成 |
| `frontend/samples/` | 合法程序、语义错误与超集语法拒绝测试样例 |

HareParse 对 `frontend/cminus.gram` 执行 `--lang rust` 生成 Rust LALR(1) 解析器，
解析后再由 `%main` 遍历具体语法树完成全部语义处理。语法中不存在 `for`、指针、
`switch`、容器或接口；相应输入会在语法分析阶段被拒绝。

## 后端

`backend/` 是 Rust crate `t1t`，提供统一三地址 IR、CFG、数据流分析、SSA、寄存器分配、
优化、MIPS 生成和模拟器。前端生成的 `.quad` 可直接送入该流水线。

## 一键验证

在仓库根目录运行

```sh
sh project/lab_report_nju/run-evidence.sh
```

`run-evidence.sh` 调用 `tools/evidence` 这个 Rust 程序，重新生成并编译 C-- 前端，
验证 4 个合法程序和 4 个拒绝程序（语义错误与超集语法），再运行 Rust 后端单测与
端到端自检，并把前端生成的四元式送入优化与 MIPS 模拟流程。所有生成物位于
`tmp/nju_lab/`。
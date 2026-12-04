# 单线程后端工具链（Rust 版）

本目录是南京大学编译原理实验后端的 Rust 实现。原来的 C++ 实现（`.cpp` / `.hpp`、
`Makefile`、`CMakeLists.txt`）已删除；示例数据（`.quad` / `.df` / `.ssa` / `.ra` / `.ini`
与数据区文件）保留，供 Rust 版回归测试使用。

## 构建与自检

```bash
cargo test --manifest-path project/lab_report_nju/source/backend/Cargo.toml
cargo run --quiet --manifest-path project/lab_report_nju/source/backend/Cargo.toml -- check
cargo run --quiet --manifest-path project/lab_report_nju/source/backend/Cargo.toml -- pipeline examples/03_loop.quad
cargo run --quiet --manifest-path project/lab_report_nju/source/backend/Cargo.toml -- transfer examples/03_loop.quad --asm
```

`cargo test` 跑模块单测与 IR / SSA / regalloc 集成测试；`check` 跑端到端示例，要求
transfer 模拟输出、三地址解释输出和文件里的 `# 期望:` 三者一致。

## 模块

| 路径 | 内容 |
| --- | --- |
| `core-rust/` | 从 `library/transfer-rust` 拷入的四元式 core：优化、MIPS / 8086 / ARM 生成、模拟 |
| `src/ir.rs` | 全模块共用的带类型三地址 IR（TT3）与四元式降级 |
| `src/dataflow.rs` | 活跃变量 / 到达定值 / 可用表达式 / 常量传播，双求解器对照 |
| `src/ssa.rs` | 支配树 / φ 插入 / SCCP / GVN / φ 消除 / 解释执行 |
| `src/regalloc.rs` | 图着色 / 线性扫描 + 溢出重写 |
| `src/irbridge.rs` | 三元式 ↔ 四元式互转 |
| `src/irbuild.rs` | 四元式 / 三元式构建器 |
| `src/pipeline.rs` | 端到端流水线与自检 |

命令行只保留实验报告需要的三个子命令：`pipeline`、`transfer`、`check`。

## 实测

模块单测 25 个全部通过；`check` 的 3 个端到端示例结果：

| 示例 | 输出 | 说明 |
| --- | --- | --- |
| `01_arith.quad` | `7 6` | 直线算术 |
| `02_branch.quad` | `10` | 分支汇合 |
| `03_loop.quad` | `15 5` | 循环回边 φ、寄存器分配 |

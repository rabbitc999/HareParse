//! 用代码生成 `技术报告.md` 里的两张 Mermaid 图，并支持逐字校验。
//!
//! 图的内容直接对应实现：
//! 图 1「流水线」给出源码到结果的各步骤及所处文件；
//! 图 2「帧与查找」给出目标机的帧模型——变量名是 `过程$变量$字段`，
//! 查找从最内层帧往外找第一个有这个名字的帧（等价于静态链，指令里不带链指针）。

/// 图 1：源码到结果的五步，标注每一步落在哪个文件。
fn pipeline_diagram() -> String {
    let steps: [(&str, &str); 7] = [
        ("源码 .p0s", "samples/"),
        ("文法等（pl0-super.gram）", "语法检查 + 行列报错"),
        ("lexer.cpp", "词法：标识符/数字/字符串/注释"),
        ("parser.cpp", "语法 + 名字与类型检查 → 简化代码树"),
        ("simplify.cpp", "常量折叠 / 代数化简 / 死分支"),
        ("codegen.cpp", "后缀式发射 + 窥孔 → 目标机汇编"),
        ("vm.cpp", "栈式目标机执行 → 输出"),
    ];
    let mut lines = vec!["flowchart TD".to_string()];
    for (index, (title, note)) in steps.iter().enumerate() {
        lines.push(format!("    S{}[\"{}<br/><small>{}</small>\"]", index, title, note));
    }
    for index in 0..steps.len().saturating_sub(1) {
        lines.push(format!("    S{} --> S{}", index, index + 1));
    }
    lines.push("    S6 --> OUT[\"stdout（每个值一行）\"]".to_string());
    lines.push("    S6 -.->|--asm| ASM[\"目标机汇编文本\"]".to_string());
    lines.push("    S4 -.->|--stats| STAT[\"各趟简化计数\"]".to_string());
    lines.join("\n")
}

/// 图 2：帧模型与变量查找（静态链的名字版）。
fn frame_diagram() -> String {
    [
        "flowchart LR",
        "    subgraph F[\"调用栈（每层一个帧）\"]",
        "        M[\"main 帧<br/>main$i, main$total\"]",
        "        O[\"outer 帧<br/>outer$local\"]",
        "        I[\"inner 帧<br/>（没有自己的变量）\"]",
        "        M --> O --> I",
        "    end",
        "    Q[\"inner 里读 outer$local\"] --> L{\"从最内层帧往外找<br/>第一个有这个名的帧\"}",
        "    L --> I2[\"inner 帧没有 → 跳过\"]",
        "    L --> O2[\"outer 帧有 → 命中（就是静态链那一层）\"]",
        "    R[\"递归时\"] --> R2[\"每一层调用各有一个 outer 帧<br/>取到的是本次调用的副本\"]",
    ]
    .join("\n")
}

/// 技术报告里应当出现的两个 Mermaid 代码块（逐块比对，不看中间的正文）。
fn report_block_list() -> Vec<String> {
    vec![
        format!("```mermaid\n{}\n```", pipeline_diagram()),
        format!("```mermaid\n{}\n```", frame_diagram()),
    ]
}

/// 技术报告里直接贴的两段（带围栏）。
fn report_blocks() -> String {
    let mut text = String::new();
    for block in report_block_list() {
        text.push_str(&block);
        text.push_str("\n\n");
    }
    text
}

/// 从报告文本中提取所有 Mermaid 围栏代码块。
fn extract_blocks(report: &str) -> Vec<String> {
    let mut blocks = Vec::new();
    let mut current: Option<Vec<&str>> = None;
    for line in report.lines() {
        let trimmed = line.trim();
        match &current {
            None => {
                if trimmed == "```mermaid" {
                    current = Some(vec![line]);
                }
            }
            Some(block) => {
                if trimmed == "```" {
                    let mut finished = block.clone();
                    finished.push(line);
                    blocks.push(finished.join("\n"));
                    current = None;
                } else {
                    let mut finished = block.clone();
                    finished.push(line);
                    current = Some(finished);
                }
            }
        }
    }
    blocks
}

/// 命令行入口：无参数打印两张图；`--check [报告路径]` 与技术报告逐字比对。
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut check_path: Option<String> = None;
    let mut index = 1usize;
    while index < args.len() {
        match args.get(index).map(|s| s.as_str()) {
            Some("--check") => {
                check_path = Some(
                    args.get(index + 1)
                        .cloned()
                        .unwrap_or_else(default_report_path),
                );
                index += 2;
            }
            _ => {
                index += 1;
            }
        }
    }
    if let Some(path) = check_path {
        let report = match std::fs::read_to_string(&path) {
            Ok(content) => content,
            Err(_) => {
                eprintln!("打不开报告：{}", path);
                std::process::exit(2);
            }
        };
        if extract_blocks(&report) != report_block_list() {
            eprintln!("技术报告里的 Mermaid 图与生成结果不一致，请重新生成");
            std::process::exit(1);
        }
        println!("Mermaid 图与技术报告一致");
    } else {
        print!("{}", report_blocks());
    }
}

/// 默认报告路径：本工程目录下的 `技术报告.md`。
fn default_report_path() -> String {
    format!("{}/../../技术报告.md", env!("CARGO_MANIFEST_DIR"))
}

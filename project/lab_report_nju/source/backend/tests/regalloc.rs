//! 寄存器分配的回归测试，逐条对齐原来的 C++ 单元测试。

use t1t::regalloc::{self, Machine, Options};

const PRESSURE: &str = "
label entry
  mov t1, 1
  mov t2, 2
  mov t3, 3
  add t4, t1, t2
  add t5, t4, t3
  store [r], t5
";

const MOVES: &str = "
label entry
  mov a, 1
  mov b, a
  mov c, b
  add d, c, 1
  store [r], d
";

const LOOP: &str = "
label L1
  add i, i, 1
  add s, s, i
  jz i, L2
  jmp L1
label L2
  store [r], s
";

fn parse_or_die(text: &str) -> regalloc::Program {
    match regalloc::parse(text) {
        Ok(program) => program,
        Err(errors) => {
            for error in errors {
                eprintln!("解析错误: {}", error);
            }
            regalloc::Program::default()
        }
    }
}

#[test]
fn test_parse_and_liveness() {
    let program = parse_or_die(PRESSURE);
    assert_eq!(program.blocks.len(), 1);
    assert_eq!(program.blocks[0].code.len(), 6);
    let names = regalloc::virtual_registers(&program);
    assert_eq!(names.len(), 5);
    let again = parse_or_die(&regalloc::print(&program));
    assert_eq!(again.blocks.len(), program.blocks.len());

    let live = regalloc::liveness(&program);
    assert_eq!(live.live_in.len(), 1);
    assert!(live.peak_live >= 3);
    let graph = regalloc::build_interference(&program, &live);
    assert!(graph.degree("t1") >= 1);
    assert!(graph.degree("t2") >= 1);
    assert!(graph.edge_count() >= 2);
}

#[test]
fn test_colors() {
    let program = parse_or_die(PRESSURE);
    let four = regalloc::allocate(&program, &Machine::teaching(4), "chaitin", &Options::default());
    assert!(four.allocation.spilled.is_empty());
    assert!(four.stats.colors_used >= 3);
    assert_eq!(four.stats.instructions_after, four.stats.instructions_before);

    let two = regalloc::allocate(&program, &Machine::teaching(2), "chaitin", &Options::default());
    assert!(two.stats.spilled_registers > 0);
    assert!(two.stats.spill_loads + two.stats.spill_stores > 0);
    assert!(two.stats.instructions_after > two.stats.instructions_before);
    assert!(two.stats.memory_ops_after > two.stats.memory_ops_before);
}

#[test]
fn test_coalescing() {
    let program = parse_or_die(MOVES);
    let with_coalesce = regalloc::allocate(&program, &Machine::teaching(2), "chaitin", &Options::default());
    let options = Options {
        coalesce: false,
        ..Options::default()
    };
    let without = regalloc::allocate(&program, &Machine::teaching(2), "chaitin", &options);
    assert!(with_coalesce.stats.coalesced_moves >= 1);
    assert_eq!(without.stats.coalesced_moves, 0);
    assert!(with_coalesce.allocation.spilled.len() <= without.allocation.spilled.len());
    let text = regalloc::print(&with_coalesce.rewritten.program);
    assert!(!text.contains("mov A, A"));
    assert!(!text.contains("mov B, B"));
    assert!(with_coalesce.stats.eliminated_moves >= 1);
    assert!(with_coalesce.stats.instructions_after < with_coalesce.stats.instructions_before);
}

#[test]
fn test_linear_scan() {
    let program = parse_or_die(LOOP);
    let chaitin = regalloc::allocate(&program, &Machine::teaching(3), "chaitin", &Options::default());
    let linear = regalloc::allocate(&program, &Machine::teaching(3), "linear", &Options::default());
    assert_eq!(chaitin.stats.algorithm, "chaitin");
    assert_eq!(linear.stats.algorithm, "linear");
    assert!(linear.stats.instructions_after >= linear.stats.instructions_before);
    assert!(!regalloc::print(&chaitin.rewritten.program).is_empty());
}

#[test]
fn test_rewrite() {
    let program = parse_or_die(PRESSURE);
    let result = regalloc::allocate(&program, &Machine::teaching(2), "chaitin", &Options::default());
    let text = regalloc::print(&result.rewritten.program);
    for name in &result.allocation.spilled {
        assert!(!text.contains(&format!("add {}", name)));
    }
    assert!(text.contains("load SCRATCH") || text.contains("store [spill."));
    let table = regalloc::report(&result, &Machine::teaching(2));
    assert!(table.contains("溢出寄存器："));
    assert!(table.contains("访存次数："));
}

#[test]
fn test_parse_errors() {
    assert!(regalloc::parse("label\n").is_err());
    assert!(regalloc::parse("add t1, t2\n").is_err());
    assert!(regalloc::parse("frob t1\n").is_err());
}

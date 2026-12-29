//! SSA 流水线的回归测试，逐条对齐原来的 C++ 单元测试。

use t1t::ssa::{self, Cfg, Dominators};

const DIAMOND: &str = "
label entry
  mov x, 1
  jz x, L1
  mov y, 2
  jmp L2
label L1
  mov y, 3
label L2
  print y
  halt
";

const CONST_BRANCH: &str = "
label entry
  mov x, 1
  jz x, dead
  mov y, 2
  jmp out
label dead
  mov y, 3
label out
  print y
  halt
";

const SWAP: &str = "
label entry
  mov flag, 5
  mov a, 1
  mov b, 2
  mov n, 0
  jz flag, done
label loop
  mov t, a
  mov a, b
  mov b, t
  add n, n, 1
  mov k, n
  sub k, k, 3
  jnz k, loop
label done
  print a
  print b
  print n
  halt
";

const DIAMOND_LOAD: &str = "
label entry
  load x, [slot]
  jz x, L1
  mov y, 2
  jmp L2
label L1
  mov y, 3
label L2
  print y
  halt
";

const REDUNDANT: &str = "
label entry
  mov a, 7
  mov b, 5
  add s, a, b
  load x, [slot]
  jz x, L1
  mov t, s
  jmp L2
label L1
  mov t, s
label L2
  add r, t, s
  add q, s, s
  print r
  print q
  halt
";

fn parse_or_die(text: &str) -> ssa::Program {
    match ssa::parse(text) {
        Ok(program) => program,
        Err(errors) => {
            for error in errors {
                eprintln!("解析错误: {}", error);
            }
            ssa::Program::default()
        }
    }
}

#[test]
fn test_parse_cfg_dominators() {
    let program = parse_or_die(DIAMOND);
    assert_eq!(program.blocks.len(), 4);
    assert_eq!(program.blocks[0].successors.len(), 2);
    assert_eq!(program.blocks[3].predecessors.len(), 2);
    let again = parse_or_die(&ssa::print(&program));
    assert_eq!(again.blocks.len(), program.blocks.len());

    let cfg: Cfg = ssa::build_cfg(&program);
    assert_eq!(cfg.rpo.len(), program.blocks.len());
    assert_eq!(cfg.unreachable_blocks, 0);
    assert_eq!(cfg.edge_count, 4);

    let dom: Dominators = ssa::analyze_dominators(&program, &cfg);
    assert_eq!(dom.idom[0], 0);
    assert!(dom.dominates(0, 3));
    assert!(dom.dominates(3, 3));
    assert!(!dom.dominates(1, 2));
    assert!(dom.frontier[0].is_empty());
    assert_eq!(dom.children[0].len(), 3);
    assert!(dom.tree_text(&program).starts_with("flowchart TD"));
}

#[test]
fn test_ssa_construction() {
    let program = parse_or_die(DIAMOND);
    let cfg = ssa::build_cfg(&program);
    let dom = ssa::analyze_dominators(&program, &cfg);
    let info = ssa::build_ssa(&program, &cfg, &dom);
    assert_eq!(info.phi_count, 1);
    assert!(info.program.blocks[3].code[0].is_phi());
    assert_eq!(info.program.blocks[3].code[0].phi_args.len(), 2);
    let text = ssa::print(&info.program);
    assert!(text.contains("phi y_"));
    assert_eq!(info.renamed_variables, 2);
    assert!(info.renamed_definitions >= 3);
}

#[test]
fn test_sccp() {
    let program = parse_or_die(CONST_BRANCH);
    let result = ssa::optimize(&program);
    assert_eq!(result.stats.phis, 1);
    assert_eq!(result.stats.sccp_folded_branches, 1);
    assert_eq!(result.stats.sccp_removed_blocks, 1);
    assert_eq!(result.stats.gvn_redundant_phis, 1);
    assert_eq!(result.sccp.constants.get("x_1"), Some(&1));
    assert!(!ssa::print(&result.sccp.program).contains("label dead"));
    assert!(result.equivalent);
}

#[test]
fn test_gvn() {
    let program = parse_or_die(REDUNDANT);
    let cfg = ssa::build_cfg(&program);
    let dom = ssa::analyze_dominators(&program, &cfg);
    let info = ssa::build_ssa(&program, &cfg, &dom);
    let simplified = ssa::gvn(&info.program, &cfg, &dom);
    assert_eq!(simplified.redundant_phis, 1);
    assert_eq!(simplified.redundant_copies, 2);
    assert_eq!(simplified.redundant_expressions, 1);
    assert!(simplified.replaced_uses >= 1);
    assert!(ssa::optimize(&program).equivalent);
}

#[test]
fn test_fallthrough_phi() {
    let result = ssa::optimize(&parse_or_die(DIAMOND_LOAD));
    assert_eq!(result.stats.phis, 1);
    assert_eq!(result.sccp.executable_blocks.len(), 4);
    assert_eq!(result.sccp.executable_edges.len(), 4);
    assert!(!result.sccp.constants.contains_key("y_3"));
    assert!(result.sccp.overdefined.contains("y_3"));
    assert!(result.equivalent);
    assert_eq!(result.after.output.len(), 1);
    assert_eq!(result.after.output[0], 3);
}

#[test]
fn test_loop_edge_reprocess() {
    let loop_program = "
  mov i, 0
  mov s, 0
label loop
  add i, i, 1
  add s, s, i
  sub t, 5, i
  jz t, done
  jmp loop
label done
  print s
  print i
  halt
";
    let result = ssa::optimize(&parse_or_die(loop_program));
    assert_eq!(result.stats.phis, 2);
    assert!(result.equivalent);
    assert!(result.after.error.is_empty());
    assert_eq!(result.after.output, vec![15, 5]);
}

#[test]
fn test_destroy() {
    let result = ssa::optimize(&parse_or_die(SWAP));
    assert!(result.stats.phis >= 2);
    assert!(result.stats.destroyed_parallel_copies >= 2);
    assert!(result.stats.destroyed_split_edges >= 1);
    assert!(result.stats.destroyed_temporaries >= 1);
    assert!(!ssa::print(&result.destruction.program).contains("phi "));
    assert!(result.equivalent);
    assert_eq!(result.after.output, vec![2, 1, 3]);
}

#[test]
fn test_semantics() {
    for text in [DIAMOND, CONST_BRANCH, SWAP, REDUNDANT, DIAMOND_LOAD] {
        let result = ssa::optimize(&parse_or_die(text));
        assert!(result.before.error.is_empty());
        assert!(result.after.error.is_empty());
        assert!(result.equivalent);
    }
}

#[test]
fn test_parse_errors() {
    assert!(ssa::parse("label\n").is_err());
    assert!(ssa::parse("add t1, t2\n").is_err());
    assert!(ssa::parse("frob t1\n").is_err());
    assert!(ssa::parse("\n").is_err());
}

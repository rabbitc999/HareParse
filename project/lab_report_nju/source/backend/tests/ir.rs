//! IR 桥接与构建器的回归测试。

use quad_transfer::{default_config, display_value, generate, optimize, read_quads, simulate, Target};
use t1t::{ir, irbridge, irbuild};

const TRIPLES: &str = "三元式：共 15 条
  0: (:=, 1, i)
  1: (:=, 0, sum)
  2: (label, L1, _)
  3: (<=, i, 10)
  4: (jz, (3), L2)
  5: (+, sum, i)
  6: (:=, (5), sum)
  7: (+, i, 1)
  8: (:=, (7), i)
  9: (j, _, L1)
 10: (label, L2, _)
 11: (>, sum, 50)
 12: (jz, (11), L3)
 13: (write, sum, _)
 14: (label, L3, _)
";

const QUADS: &str = "四元式：共 15 条
  0: (:=, 1, _, i)
  1: (:=, 0, _, sum)
  2: (label, _, _, L1)
  3: (<=, i, 10, t3)
  4: (jz, t3, _, L2)
  5: (+, sum, i, t5)
  6: (:=, t5, _, sum)
  7: (+, i, 1, t7)
  8: (:=, t7, _, i)
  9: (j, _, _, L1)
 10: (label, _, _, L2)
 11: (>, sum, 50, t11)
 12: (jz, t11, _, L3)
 13: (write, sum, _, _)
 14: (label, _, _, L3)
";

fn run(quad_text: &str) -> Vec<String> {
    let program = read_quads(quad_text).expect("四元式应能读入");
    let optimized = optimize(&program).expect("优化应成功");
    let assembly = generate(&optimized, &default_config(Target::Mips)).expect("生成应成功");
    let execution = simulate(&assembly, &[], 1000000).expect("模拟应成功");
    execution.output.iter().map(display_value).collect()
}

#[test]
fn test_irbridge_parse_and_roundtrip() {
    let triples = irbridge::read_triples(TRIPLES).expect("三元式应能读入");
    assert_eq!(triples.len(), 15);
    assert_eq!(triples[4].op, "jz");
    assert_eq!(triples[4].a, "(3)");
    assert_eq!(triples[4].b, "L2");
    assert_eq!(triples[2].op, "label");
    assert_eq!(triples[2].a, "L1");

    let quads = irbridge::read_quads(QUADS).expect("四元式应能读入");
    assert_eq!(quads.len(), 15);
    assert_eq!(quads[3].result, "t3");
    assert_eq!(quads[13].op, "write");
    assert_eq!(quads[13].result, "_");

    assert_eq!(irbridge::parse_ref("(12)"), Some(12));
    assert_eq!(irbridge::parse_ref("t3"), None);
    assert!(irbridge::is_temporary("t12"));
    assert!(irbridge::is_temporary("__tr_3"));
    assert!(!irbridge::is_temporary("sum"));

    let converted = irbridge::triples_to_quads(&triples).expect("转换应成功");
    assert_eq!(irbridge::write_quads(&converted), QUADS);
    let back = irbridge::quads_to_triples(&quads).expect("回转应成功");
    assert_eq!(irbridge::write_triples(&back), TRIPLES);
}

#[test]
fn test_irbridge_transfer_export() {
    let quads = irbridge::read_quads(QUADS).expect("四元式应能读入");
    let text = irbridge::to_transfer(&quads, true);
    assert!(text.contains("(decl, i16, global, i)"));
    assert!(text.contains("(decl, i16, global, sum)"));
    assert!(text.contains("(jz, t3, _, L2)"));
    assert!(!text.contains("(decl, i16, global, t3)"));
}

#[test]
fn test_irbridge_errors() {
    assert!(irbridge::read_triples("0: (:=, (7), x)\n").is_ok());
    let triples = irbridge::read_triples("0: (:=, (7), x)\n").expect("读入应成功");
    assert!(irbridge::triples_to_quads(&triples).is_err());
}

fn quad_builder() -> irbuild::QuadBuilder {
    let mut builder = irbuild::QuadBuilder::new();
    builder
        .declare("i", "i16")
        .declare("s", "i16")
        .declare("t", "i16");
    builder.assign("0", "i").assign("0", "s");
    builder.label("loop");
    builder.add("i", "1", "i", "").add("s", "i", "s", "").sub("5", "i", "t", "");
    builder.jump_if_zero("t", "done");
    builder.jump("loop");
    builder.label("done");
    builder.write("s").write("i").halt();
    builder
}

fn triple_builder() -> irbuild::TripleBuilder {
    let mut builder = irbuild::TripleBuilder::new();
    builder.assign("0", "i");
    builder.assign("0", "s");
    builder.label("loop");
    let inc = builder.arithmetic("+", "i", "1");
    builder.assign(&irbuild::TripleBuilder::reference(inc), "i");
    let sum = builder.arithmetic("+", "s", &irbuild::TripleBuilder::reference(inc));
    builder.assign(&irbuild::TripleBuilder::reference(sum), "s");
    let cmp = builder.arithmetic("-", "5", "i");
    builder.jump_if_zero(&irbuild::TripleBuilder::reference(cmp), "done");
    builder.jump("loop");
    builder.label("done");
    builder.write("s");
    builder.write("i");
    builder.halt();
    builder
}

#[test]
fn test_quad_builder() {
    let builder = quad_builder();
    assert_eq!(builder.size(), 15);
    let text = builder.text();
    assert!(text.contains("(label, _, _, loop)"));
    assert!(text.contains("(jz, t, _, done)"));
    assert_eq!(read_quads(&text).map(|program| quad_transfer::write_quads(&program)), Ok(text.clone()));
    assert_eq!(run(&text), vec!["15", "5"]);
    let typed = builder.lower();
    let lower = ir::print(&typed);
    assert!(lower.contains("decl i, i16"));
    assert!(lower.contains("add:i16 i, i, 1"));
    assert_eq!(ir::width_histogram(&typed).len(), 1);
}

#[test]
fn test_triple_builder() {
    let builder = triple_builder();
    assert_eq!(builder.size(), 14);
    let text = builder.text();
    assert!(text.contains("(:=, 0, i)"));
    assert!(text.contains("(jz, (7), done)"));
    assert!(text.contains("(label, loop, _)"));
    let quads = builder.to_quads().expect("转换应成功");
    let transfer_text = irbridge::to_transfer(&quads, true);
    let output = run(&transfer_text);
    assert_eq!(output, vec!["15", "5"]);
    let typed = builder.to_tt3().expect("降级应成功");
    let lower = ir::print(&typed);
    assert!(lower.contains("jz:i16 t"));
    assert!(lower.contains("jmp:i16 loop"));
    assert!(ir::count_instructions(&ir::to_plain_text(&typed)) >= 10);
    assert!(ir::count_instructions(&quad_builder().lower_text()) >= 10);
}

#[test]
fn test_triple_builder_errors() {
    let mut builder = irbuild::TripleBuilder::new();
    builder.jump_if_zero("(99)", "L1");
    assert!(builder.to_quads().is_err());
}

//! LR 系模式（LR(0) / SLR / LALR / LR(1)）的回归测试。
//!
//! 期望文本全部来自 C++ 版（`source/src/analysis_*.cpp`）对同一份文法的
//! 实际输出（tests/fixtures/ 下的 cpp_*.txt），逐字对拍，防止移植走样。

use hareparse::analysis::{self, AnalysisResult};
use hareparse::grammar_loader::GrammarLoader;

/// 加载文法 → analyze，返回分析结果。
fn analyze_text(text: &str) -> AnalysisResult {
    let config = GrammarLoader::load_grammar_text(text).expect("文法加载失败");
    analysis::analyze(
        &config.grammar,
        &config.tokens,
        &config.mode,
        Some(&config.priority),
        config.teach,
        config.lookahead,
    )
    .expect("分析失败")
}

/// 加载文法 → analyze，用给定的模式与 k 覆盖文法声明。
fn analyze_text_with_mode(text: &str, mode: &str, lookahead: i32) -> AnalysisResult {
    let config = GrammarLoader::load_grammar_text(text).expect("文法加载失败");
    analysis::analyze(
        &config.grammar,
        &config.tokens,
        mode,
        Some(&config.priority),
        config.teach,
        lookahead,
    )
    .expect("分析失败")
}

/// 加载文法 → analyze，返回错误（用于报错文本对拍）。
fn analyze_text_err(text: &str, mode: &str, lookahead: i32) -> hareparse::error::Error {
    let config = GrammarLoader::load_grammar_text(text).expect("文法加载失败");
    analysis::analyze(
        &config.grammar,
        &config.tokens,
        mode,
        Some(&config.priority),
        config.teach,
        lookahead,
    )
    .expect_err("分析应当报错")
}

/// 读取并返回测试夹具文本内容。
fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{}", env!("CARGO_MANIFEST_DIR"), name);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("读取 fixture {} 失败：{}", name, error))
}

/// 把文法分析结果渲染为可比较的报告文本。
///
/// # 参数
/// - `result`：&AnalysisResult 类型的输入。
///
/// # 返回
/// 返回 `String` 类型的结果。
fn report_of(result: &AnalysisResult) -> String {
    match result.mode.as_str() {
        "slr" => analysis::format_slr_report(result),
        "lr0" => analysis::format_lr0_report(result),
        "lalr" => analysis::format_lalr_report(result),
        "lr1" => analysis::format_lr1_report(result),
        "ielr" => analysis::format_ielr_report(result),
        "lrk" => analysis::format_lrk_report(result),
        "lalrk" => analysis::format_lalrk_report(result),
        "slrk" => analysis::format_slrk_report(result),
        other => panic!("未知模式 {}", other),
    }
}

const G_SLR: &str = "\
%mode slr
%token NUM \"123\"
%start s
s := a { $$ = $1; } ;
a := a NUM { $$ = $1; }
  | NUM { $$ = $1; } ;
";

const G_LR0: &str = "\
%mode lr0
%token NUM \"123\"
%start s
s := a { $$ = $1; } ;
a := a NUM { $$ = $1; }
  | NUM { $$ = $1; } ;
";

const G_LALR: &str = "\
%mode lalr
%token PLUS \"+\" NUM \"123\"
%left PLUS
%start e
e := e PLUS e { $$ = $1; }
  | NUM { $$ = $1; } ;
";

const G_LR1: &str = "\
%mode lr1
%token PLUS \"+\" NUM \"123\"
%left PLUS
%start e
e := e PLUS e { $$ = $1; }
  | NUM { $$ = $1; } ;
";

const G_CONFLICT: &str = "\
%mode lalr
%token PLUS \"+\" STAR \"*\" NUM \"123\"
%left PLUS
%left STAR
%start e
e := e PLUS e { $$ = $1; }
  | e STAR e { $$ = $1; }
  | NUM { $$ = $1; } ;
";

const G_TEACH: &str = "\
%mode lr0
%teach
%token NUM \"123\"
%start s
s := a { $$ = $1; } ;
a := a NUM { $$ = $1; }
  | NUM { $$ = $1; } ;
";

const G_SLR_CONFLICT: &str = "\
%mode slr
%token PLUS \"+\" NUM \"123\"
%start e
e := e PLUS e { $$ = $1; }
  | NUM { $$ = $1; } ;
";

const G_EXPECT: &str = "\
%mode lalr
%expect 1
%token PLUS \"+\" NUM \"123\"
%start e
e := e PLUS e { $$ = $1; }
  | NUM { $$ = $1; } ;
";

const G_IELR_SPLIT: &str = "\
%mode ielr
%token A_TOK \"a\"
%token B_TOK \"b\"
%token C_TOK \"c\"
%token D_TOK \"d\"
%token E_TOK \"e\"
%token F_TOK \"f\"
%token G_TOK \"g\"
%token H_TOK \"h\"
%token I_TOK \"i\"
%token J_TOK \"j\"
%start s
s := A_TOK x D_TOK { $$ = $2 * 10 + 1; }
   | B_TOK y D_TOK { $$ = $2 * 10 + 1; }
   | A_TOK y E_TOK { $$ = $2 * 10 + 2; }
   | B_TOK x E_TOK { $$ = $2 * 10 + 2; }
   | F_TOK p H_TOK { $$ = $2 * 10 + 3; }
   | G_TOK q H_TOK { $$ = $2 * 10 + 3; }
   | F_TOK q I_TOK { $$ = $2 * 10 + 4; }
   | G_TOK p I_TOK { $$ = $2 * 10 + 4; };

x := C_TOK { $$ = 1; };
y := C_TOK { $$ = 2; };
p := J_TOK { $$ = 3; };
q := J_TOK { $$ = 4; };
";

/// 测试 slr 报告自动机表格与 cpp 一致 的场景。
#[test]
fn slr_报告自动机表格与_cpp_一致() {
    let result = analyze_text(G_SLR);
    assert_eq!(report_of(&result), fixture("cpp_slr_report.txt"));
    assert_eq!(
        analysis::format_slr_automaton(&result),
        fixture("cpp_slr_automaton.txt")
    );
    assert_eq!(
        analysis::format_slr_tables(&result),
        fixture("cpp_slr_tables.txt")
    );
}

/// 测试 lr0 报告与 cpp 一致 的场景。
#[test]
fn lr0_报告与_cpp_一致() {
    let result = analyze_text(G_LR0);
    assert_eq!(report_of(&result), fixture("cpp_lr0_report.txt"));
    // LR(0) 的项集族与 SLR 同一自动机（只有虚拟起始符名不同）
    assert_eq!(
        analysis::format_lr0_automaton(&result),
        fixture("cpp_slr_automaton.txt").replace("__slr_start", "__lr0_start")
    );
}

/// 测试 lalr 报告与 cpp 一致 的场景。
#[test]
fn lalr_报告与_cpp_一致() {
    let result = analyze_text(G_LALR);
    assert_eq!(report_of(&result), fixture("cpp_lalr_report.txt"));
}

/// 测试 lr1 报告表格与 cpp 一致 的场景。
#[test]
fn lr1_报告表格与_cpp_一致() {
    let result = analyze_text(G_LR1);
    assert_eq!(report_of(&result), fixture("cpp_lr1_report.txt"));
    assert_eq!(
        analysis::format_lr1_tables(&result),
        fixture("cpp_lr1_tables.txt")
    );
    // 规范 LR(1) 每项一个展望符一行
    let automaton = analysis::format_lr1_automaton(&result);
    assert!(automaton.contains("[e -> e . PLUS e, PLUS]"), "{}", automaton);
}

/// 测试 优先级消解 报告与 cpp 一致 的场景。
#[test]
fn 优先级消解_报告与_cpp_一致() {
    let result = analyze_text(G_CONFLICT);
    assert_eq!(report_of(&result), fixture("cpp_conf_report.txt"));
    assert_eq!(
        analysis::format_slr_tables(&result),
        fixture("cpp_conf_tables.txt")
    );
    // 冲突按优先级消解，没有未消解冲突
    assert!(result.unresolved.is_empty());
    assert_eq!(result.resolutions.len(), 4);
}

/// 测试 教学模式 报告与 cpp 一致 的场景。
#[test]
fn 教学模式_报告与_cpp_一致() {
    let result = analyze_text(G_TEACH);
    assert_eq!(report_of(&result), fixture("cpp_teach_report.txt"));
    // 教学模式不改变冲突语义：LR(0) 冲突只报不中止
    assert!(!result.unresolved.is_empty());
}

/// 测试 未消解冲突 报错文本与 cpp 一致 的场景。
#[test]
fn 未消解冲突_报错文本与_cpp_一致() {
    let config = GrammarLoader::load_grammar_text(G_SLR_CONFLICT).expect("文法加载失败");
    let error = analysis::analyze(
        &config.grammar,
        &config.tokens,
        &config.mode,
        Some(&config.priority),
        config.teach,
        config.lookahead,
    )
    .expect_err("未消解冲突应当报错");
    assert_eq!(
        error.message,
        fixture("slr_conflict_error.txt").trim_end_matches('\n')
    );
}

/// 测试 expect 放行 报告与 cpp 一致 的场景。
#[test]
fn expect_放行_报告与_cpp_一致() {
    let result = analyze_text(G_EXPECT);
    assert_eq!(report_of(&result), fixture("cpp_expect_report.txt"));
    // 1 处冲突按 %expect 放行
    assert_eq!(result.unresolved.len(), 1);
    assert_eq!(result.priority.expect_conflicts, Some(1));
}

/// 测试 ielr 状态拆分 报告与 cpp 一致 的场景。
#[test]
fn ielr_状态拆分_报告与_cpp_一致() {
    let result = analyze_text(G_IELR_SPLIT);
    assert_eq!(report_of(&result), fixture("cpp_ielr_report.txt"));
    assert_eq!(
        analysis::format_ielr_automaton(&result),
        fixture("cpp_ielr_automaton.txt")
    );
    assert_eq!(
        analysis::format_ielr_tables(&result),
        fixture("cpp_ielr_tables.txt")
    );
    // 两处 LALR 归约/归约冲突都被状态拆分消解
    assert!(result.unresolved.is_empty());
    assert_eq!(result.ielr_splits.len(), 2);
    assert_eq!(result.ielr_splits[0].lalr_state, 6);
    assert_eq!(result.ielr_splits[0].parts, vec![6, 24]);
    assert_eq!(result.ielr_splits[1].lalr_state, 11);
    assert_eq!(result.ielr_splits[1].parts, vec![11, 25]);
    // 规范 LR(1) 状态数在拆分流程里被重新计算
    assert_eq!(result.lr1_state_count, 26);
    assert_eq!(result.ielr_lalr_state_count, 24);
}

/// 测试 状态数与产生式编号 的场景。
#[test]
fn 状态数与产生式编号() {
    let result = analyze_text(G_SLR);
    assert_eq!(result.mode, "slr");
    assert_eq!(result.slr_states.len(), 5);
    assert_eq!(result.productions.len(), 4);
    assert_eq!(result.productions[3].lhs, "s");
    // SLR 有 FOLLOW；LALR / LR(1) / LR(0) 没有
    assert!(result.has_follow);
    let lalr = analyze_text(G_LALR);
    assert!(!lalr.has_follow);
    assert_eq!(lalr.lr1_state_count, lalr.lalr_states.len() as i32);
    let lr0 = analyze_text(G_LR0);
    assert!(!lr0.has_follow);
    let lr1 = analyze_text(G_LR1);
    assert!(!lr1.has_follow);
    // 同心合并后的状态数不超过规范 LR(1) 状态数
    assert!(lr1.lr1_merged_state_count > 0);
    assert!(lr1.lr1_merged_state_count <= lr1.lr1_state_count);
}

// ============================================================
// LR(k) 家族（lrk / lalrk / slrk）
//
// 文法就是教科书里那道经典题（Aho/Ullman）：
//   S -> A X C | A Y D | B Y C | B X D;  X -> E;  Y -> E
// LR(2) 无冲突；LALR(2) 按核心合并后有 2 处归约/归约冲突；
// SLR(2) 的展望符来自 FOLLOW_2，合并得更狠（X、Y 展望符相同）。
// ============================================================

const G_LRK: &str = "\
%mode lrk
%tree
%lookahead 2
%define A \"a\"
%define B \"b\"
%define C \"c\"
%define D \"d\"
%define E \"e\"

S := A X C
   | A Y D
   | B Y C
   | B X D
   ;

X := E ;
Y := E ;
";

const G_LALRK: &str = "\
%mode lalrk
%tree
%lookahead 2
%define A \"a\"
%define B \"b\"
%define C \"c\"
%define D \"d\"
%define E \"e\"

S := A X C
   | A Y D
   | B Y C
   | B X D
   ;

X := E ;
Y := E ;
";

const G_SLRK: &str = "\
%mode slrk
%tree
%lookahead 2
%define A \"a\"
%define B \"b\"
%define C \"c\"
%define D \"d\"
%define E \"e\"

S := A X C
   | A Y D
   | B Y C
   | B X D
   ;

X := E ;
Y := E ;
";

const G_LRK_K1: &str = "\
%mode lrk
%tree
%lookahead 1
%define A \"a\"
%define B \"b\"
%define C \"c\"
%define D \"d\"
%define E \"e\"

S := A X C
   | A Y D
   | B Y C
   | B X D
   ;

X := E ;
Y := E ;
";

const G_SLRK_K3: &str = "\
%mode slrk
%tree
%lookahead 3
%define A \"a\"
%define B \"b\"
%define C \"c\"
%define D \"d\"
%define E \"e\"

S := A X C
   | A Y D
   | B Y C
   | B X D
   ;

X := E ;
Y := E ;
";

/// 测试 lrk 报告 自动机 表格与 cpp 一致 的场景。
#[test]
fn lrk_报告_自动机_表格与_cpp_一致() {
    let result = analyze_text(G_LRK);
    assert_eq!(result.mode, "lrk");
    assert_eq!(result.lookahead_k, 2);
    assert_eq!(report_of(&result), fixture("cpp_lrk_report.txt"));
    assert_eq!(
        analysis::format_lrk_family_automaton(&result),
        fixture("cpp_lrk_automaton.txt")
    );
    assert_eq!(
        analysis::format_lrk_tables(&result),
        fixture("cpp_lrk_tables.txt")
    );
    // LR(2) 在这份文法上无冲突
    assert!(result.unresolved.is_empty());
    assert!(!result.has_follow);
    // 两层 ACTION 表：单 Token 列 + 2 元组展望符列
    // （(C END) / (D END) / (END END) 三种归约展望）
    assert_eq!(result.lookahead_columns.len(), 3);
}

/// 测试 lalrk 报告 自动机 表格 警告与 cpp 一致 的场景。
#[test]
fn lalrk_报告_自动机_表格_警告与_cpp_一致() {
    let result = analyze_text(G_LALRK);
    assert_eq!(result.mode, "lalrk");
    assert_eq!(report_of(&result), fixture("cpp_lalrk_report.txt"));
    assert_eq!(
        analysis::format_lrk_family_automaton(&result),
        fixture("cpp_lalrk_automaton.txt")
    );
    assert_eq!(
        analysis::format_lrk_tables(&result),
        fixture("cpp_lalrk_tables.txt")
    );
    // 同心合并把 X -> E 与 Y -> E 的展望符混在一起：2 处归约/归约冲突
    // 按 yacc 惯例（取更早的产生式）就地消解，进 warnings 不进 unresolved
    assert!(result.unresolved.is_empty());
    assert_eq!(result.warnings.len(), 1);
    assert_eq!(
        result.warnings[0],
        fixture("cpp_lalrk_warning.txt").trim_end_matches('\n')
    );
}

/// 测试 slrk 报告 自动机 表格与 cpp 一致 的场景。
#[test]
fn slrk_报告_自动机_表格与_cpp_一致() {
    let result = analyze_text(G_SLRK);
    assert_eq!(result.mode, "slrk");
    assert_eq!(report_of(&result), fixture("cpp_slrk_report.txt"));
    assert_eq!(
        analysis::format_lrk_family_automaton(&result),
        fixture("cpp_slrk_automaton.txt")
    );
    assert_eq!(
        analysis::format_lrk_tables(&result),
        fixture("cpp_slrk_tables.txt")
    );
    // SLR(k) 的展望符来自 FOLLOW_k，跟 SLR(1) 一样保留 FOLLOW
    assert!(result.has_follow);
    assert!(result.unresolved.is_empty());
}

/// 测试 lrk k1 表格与 cpp 一致 的场景。
#[test]
fn lrk_k1_表格与_cpp_一致() {
    // k = 1 时走 LALR(1) 同一条建表路径
    let result = analyze_text(G_LRK_K1);
    assert_eq!(result.lookahead_k, 1);
    assert_eq!(
        analysis::format_lrk_tables(&result),
        fixture("cpp_lrk_k1_tables.txt")
    );
}

/// 测试 slrk k3 表格与 cpp 一致 的场景。
#[test]
fn slrk_k3_表格与_cpp_一致() {
    let result = analyze_text(G_SLRK_K3);
    assert_eq!(result.lookahead_k, 3);
    assert_eq!(
        analysis::format_lrk_tables(&result),
        fixture("cpp_slrk_k3_tables.txt")
    );
}

// ============================================================
// LL(1) / LL(k) / LL(0) / DD / GLR / 图表文法
// ============================================================

const G_LLK_DEMO: &str = "\
%tree
%define A \"a\"
%define B \"b\"
%define C \"c\"
%define D \"d\"

S := A X
   | A C
   ;

X := B C
   | B D
   ;
";

const G_LL0_DEMO: &str = "\
%tree
%define A \"a\"
%define B \"b\"

S := A B ;
";

const G_DD_EXPR: &str = "\
%tree
%start expr
%define LPAREN \"(\"
%define RPAREN \")\"
%define PLUS   \"+\"
expr := LPAREN expr RPAREN
      | NUMBER PLUS expr
      | NUMBER;
";

/// 左递归的表达式文法（LL / DD 各自给出不同的错误信息）。
const G_LEFT_RECURSIVE: &str = "\
%token PLUS \"+\" NUM \"123\"
%start e
e := e PLUS e { $$ = $1; }
  | NUM { $$ = $1; } ;
";

/// 测试 ll1 报告与 cpp 一致 的场景。
#[test]
fn ll1_报告与_cpp_一致() {
    let result = analyze_text_with_mode(G_LL0_DEMO, "ll1", 0);
    assert_eq!(result.mode, "ll1");
    assert_eq!(
        analysis::format_grammar_report(&result),
        fixture("cpp_ll1_report.txt")
    );
    assert!(result.has_follow);
}

/// 测试 ll1 冲突报错文本与 cpp 一致 的场景。
#[test]
fn ll1_冲突报错文本与_cpp_一致() {
    let error = analyze_text_err(G_LLK_DEMO, "ll1", 0);
    assert_eq!(error.message, fixture("cpp_ll1_error.txt").trim_end_matches('\n'));
}

/// 测试 llk 报告与 cpp 一致 的场景。
#[test]
fn llk_报告与_cpp_一致() {
    let result = analyze_text_with_mode(G_LLK_DEMO, "llk", 2);
    assert_eq!(result.mode, "llk");
    assert_eq!(result.lookahead_k, 2);
    assert_eq!(
        analysis::format_llk_report(&result),
        fixture("cpp_llk_report.txt")
    );
}

/// 测试 ll0 报告与 cpp 一致 的场景。
#[test]
fn ll0_报告与_cpp_一致() {
    let result = analyze_text_with_mode(G_LL0_DEMO, "ll0", 0);
    assert_eq!(result.mode, "ll0");
    assert_eq!(
        analysis::format_llk_report(&result),
        fixture("cpp_ll0_report.txt")
    );
}

/// 测试 ll 直接左递归被消除 间接左递归被拒绝 的场景。
#[test]
fn ll_直接左递归被消除_间接左递归被拒绝() {
    // 直接左递归：改写成 tail 规则后 LL(1) 可以分析（与 C++ 行为一致）
    let simple = "\
%token X \"x\" Y \"y\"
%start s
a := a X { $$ = 0; }
  | Y { $$ = 0; } ;
s := a { $$ = 0; } ;
";
    let result = analyze_text_with_mode(simple, "llk", 1);
    assert!(result
        .productions
        .iter()
        .any(|production| production.transform == "left_empty"));
    assert!(result
        .productions
        .iter()
        .any(|production| production.transform == "left_base"));
    // 间接左递归：给出完整环路
    let indirect = "\
%token X \"x\"
%tree
%start s
s := t { $$ = 0; } ;
t := s X { $$ = 0; } ;
";
    let error = analyze_text_err(indirect, "ll1", 0);
    assert!(error.message.starts_with("文法包含间接左递归：s -> t -> s"), "{}", error.message);
}

/// 测试 dd 报告与 cpp 一致 的场景。
#[test]
fn dd_报告与_cpp_一致() {
    let result = analyze_text_with_mode(G_DD_EXPR, "dd", 0);
    assert_eq!(result.mode, "dd");
    // DD 不增广：起始符号保持用户写的 %start
    assert_eq!(result.grammar.start, "expr");
    assert!(result.has_follow);
    assert!(result.dd_left_recursion_cycle.is_empty());
    assert_eq!(
        analysis::format_dd_report(&result),
        fixture("cpp_dd_report.txt")
    );
}

/// 测试 dd 左递归环路文本 的场景。
#[test]
fn dd_左递归环路文本() {
    let error = analyze_text_err(G_LEFT_RECURSIVE, "dd", 0);
    assert!(error.message.contains("这是直接左递归（e -> e …）"),
        "{}", error.message);
    assert!(error.message.contains("检测到的环路（跳过可空前缀后）：e ⇒ e"));
}

/// 测试 glr 无冲突文法 表与 lalr 一致 的场景。
#[test]
fn glr_无冲突文法_表与_lalr_一致() {
    // C++ 注释：无冲突文法的 GLR ACTION/GOTO 表与 LALR 逐项一致
    let glr = analyze_text_with_mode(G_LALR, "glr", 0);
    let lalr = analyze_text(G_LALR);
    assert_eq!(glr.mode, "glr");
    assert_eq!(glr.action, lalr.action);
    assert_eq!(glr.goto_table, lalr.goto_table);
    assert_eq!(glr.transitions, lalr.transitions);
    // 自动机状态数一致（项集里的虚拟起始符号名不同：__glr_start vs
    // __lalr_start，项集本身不逐项比较）
    assert_eq!(glr.lalr_states.len(), lalr.lalr_states.len());
    // 优先级消解照样生效：无保留冲突
    assert!(glr.glr_alternatives.is_empty());
    assert!(glr.unresolved.is_empty());
    assert!(!glr.resolutions.is_empty());
}

/// 测试 glr 冲突保留到 gss 运行时 的场景。
#[test]
fn glr_冲突保留到_gss_运行时() {
    let glr = analyze_text_with_mode(G_SLR_CONFLICT, "glr", 0);
    // 移进/归约冲突不再消解：同一单元挂两个候选（移进 + 归约）
    assert_eq!(glr.glr_alternatives.len(), 1);
    let (_, alternatives) = glr.glr_alternatives.iter().next().unwrap();
    assert_eq!(alternatives.len(), 2);
    assert_eq!(alternatives[0].kind, hareparse::analysis::LrActionKind::Shift);
    assert_eq!(alternatives[1].kind, hareparse::analysis::LrActionKind::Reduce);
    // 主动作取排序列首（移进优先）
    let (state, token) = glr.glr_alternatives.keys().next().unwrap().clone();
    let main = glr.action.get(&(state, token.clone())).unwrap();
    assert_eq!(main.kind, hareparse::analysis::LrActionKind::Shift);
    assert_eq!(glr.unresolved.len(), 1);
    assert!(
        glr.unresolved[0]
            .text
            .starts_with("GLR 冲突（状态 4，Token PLUS）：移进/归约冲突"),
        "{}",
        glr.unresolved[0].text
    );
    // 候选动作文本列出移进与归约两条
    assert!(glr.unresolved[0].text.contains("候选动作 [移进到状态"));
    assert!(glr.unresolved[0].text.contains("按产生式 1（e -> e PLUS e）归约"));
}

/// 测试 图表文法 计数与 cpp 报告一致 的场景。
#[test]
fn 图表文法_计数与_cpp_报告一致() {
    // C++ 在 earley / cyk 报告里给出图表文法计数（cpp_earley_report.txt /
    // cpp_cyk_report.txt）：llk_demo 文法 5 条原始产生式；CYK 变换后
    // 终结符规则 4 条、二元规则 6 条、空串不可接受
    let earley = analyze_text_with_mode(G_LLK_DEMO, "earley", 0);
    assert_eq!(earley.mode, "earley");
    let chart = analysis::build_chart_grammar(&earley);
    assert_eq!(chart.lhs.len(), 5);
    // 虚拟起始符号 __glr_start 在排序后的 nonterms（S / X / __glr_start）里
    // 排最后
    assert_eq!(chart.start_nonterm, 2);
    assert_eq!(chart.nonterm_count, 3);
    let cyk = analyze_text_with_mode(G_LLK_DEMO, "cyk", 0);
    assert_eq!(cyk.mode, "cyk");
    let chart = analysis::build_chart_grammar(&cyk);
    assert_eq!(chart.terminal_rules.len(), 4);
    assert_eq!(chart.binary_rules.len(), 6);
    assert!(!chart.accepts_empty);
}

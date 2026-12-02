//! 语义动作翻译器的回归测试。
//!
//! 期望文本全部按 C++ `action_translator.cpp` 的语义逐行推导（该模块没有
//! 可从命令行触发的入口，对拍以源码语义为准），覆盖：LR / LL 的 $n 展开、
//! 各目标语言风格（C / C++17 / Python / C# / Rust / Go）、%union 成员后缀、
//! 赋值校验、$n 越界、yyerrok / yyclearin、$line 伪变量、类型构造、
//! 三元 / 优先级、字符串字面量实参与 %destructor 展开。

use hareparse::action_translator::{
    translate_action, translate_destructor_body, UnionValueSpec,
};
use std::collections::BTreeMap;

fn translate(
    action: &str,
    mode: &str,
    rhs_length: i32,
) -> String {
    translate_action(action, mode, rhs_length, None, false, false, false, false, false)
        .expect("翻译失败")
}

#[test]
fn lr_赋值与二元运算() {
    assert_eq!(
        translate("$$ = $1 + $2;", "lalr", 2),
        "result.value = stack->values[stack->top - 2u + 0u] + stack->values[stack->top - 2u + 1u];"
    );
}

#[test]
fn ll_一起下标() {
    assert_eq!(translate("$$ = $1;", "ll1", 1), "result.value = values[1];");
}

#[test]
fn 多条语句用缩进换行拼接() {
    assert_eq!(
        translate("$$ = 1; $$ = $$ + 1;", "lalr", 0),
        "result.value = 1;\n        result.value = result.value + 1;"
    );
}

#[test]
fn 三元与优先级() {
    let a = "stack->values[stack->top - 2u + 0u]";
    let b = "stack->values[stack->top - 2u + 1u]";
    // C++ makeTernary 对复合节点（Cbin/Cun/Ctern）统一加括号：条件是 Cbin
    assert_eq!(
        translate("$$ = $1 > $2 ? $1 : $2;", "lalr", 2),
        format!("result.value = ({}) ? {} : {};", format!("{} > {}", a, b), a, b)
    );
}

#[test]
fn 字符串字面量实参原样保留() {
    assert_eq!(
        translate("M_BinOp(\"+\", $1, $3);", "lalr", 3),
        "M_BinOp(\"+\", stack->values[stack->top - 3u + 0u], stack->values[stack->top - 3u + 2u]);"
    );
}

#[test]
fn cpp17_风格() {
    let result = translate_action("$$ = double($1);", "lalr", 1, None, true, false, false, false, false)
        .expect("翻译失败");
    assert_eq!(result, "result.value = (double)stack->values[stack->top - 1u + 0u];");
}

#[test]
fn python_风格() {
    let result = translate_action(
        "$$ = $1 + $2; yyerrok;",
        "lalr",
        2,
        None,
        false,
        true,
        false,
        false,
        false,
    )
    .expect("翻译失败");
    assert_eq!(result, "result.value = values[0] + values[1]\n        self._yy_err_ok()");
    // Python 一元 not 与 and / or 优先级（C++ makeUnary 的 op 后不加空格，
    // 生成 "notvalues[1]"——逐字移植保持一致）
    let result = translate_action(
        "$$ = $1 and not $2 or $3;",
        "lalr",
        3,
        None,
        false,
        true,
        false,
        false,
        false,
    )
    .expect("翻译失败");
    assert_eq!(
        result,
        "result.value = (values[0] and (notvalues[1])) or values[2]"
    );
}

#[test]
fn csharp_风格() {
    let result = translate_action(
        "$$ = int32($1); $line;",
        "lalr",
        1,
        None,
        false,
        false,
        true,
        false,
        false,
    )
    .expect("翻译失败");
    assert_eq!(result, "result.value = (int)values[0];\n        currentLine();");
}

#[test]
fn rust_风格() {
    let result = translate_action(
        "$$ = int32($1) + $2;",
        "lalr",
        2,
        None,
        false,
        false,
        false,
        true,
        false,
    )
    .expect("翻译失败");
    assert_eq!(
        result,
        "result.value = ((values[0]) as i32) + values[1];"
    );
}

#[test]
fn go_风格() {
    let result = translate_action(
        "$$ = int64($1);",
        "lalr",
        1,
        None,
        false,
        false,
        false,
        false,
        true,
    )
    .expect("翻译失败");
    assert_eq!(result, "result.value = int64((values[0]));");
}

#[test]
fn union_成员后缀() {
    let mut symbol_member = BTreeMap::new();
    symbol_member.insert("e".to_string(), "ival".to_string());
    symbol_member.insert("PLUS".to_string(), "op".to_string());
    let spec = UnionValueSpec {
        symbol_member: Some(&symbol_member),
        lhs_symbol: "e".to_string(),
        slot_symbols: vec!["e".to_string(), "PLUS".to_string(), "e".to_string()],
        production_id: 3,
    };
    let result = translate_action(
        "$$ = $1 + $3;",
        "lalr",
        3,
        Some(&spec),
        false,
        false,
        false,
        false,
        false,
    )
    .expect("翻译失败");
    assert_eq!(
        result,
        "result.value.ival = stack->values[stack->top - 3u + 0u].ival + stack->values[stack->top - 3u + 2u].ival;"
    );
}

#[test]
fn n_不能出现在赋值左边() {
    let error = translate_action("$1 = 2;", "lalr", 1, None, false, false, false, false, false)
        .expect_err("$n 赋值应当报错");
    assert_eq!(
        error.message,
        "动作 '$1 = 2;'：$n 不能出现在赋值左边（动作里第 1 个字符）；请写 $$ = 表达式"
    );
}

#[test]
fn n_越界与零号() {
    let error = translate_action("$3;", "lalr", 2, None, false, false, false, false, false)
        .expect_err("$3 越界应当报错");
    assert_eq!(
        error.message,
        "动作 '$3;'：的 $3 越界：这条产生式右部只有 2 个符号"
    );
    let error = translate_action("$0;", "lalr", 2, None, false, false, false, false, false)
        .expect_err("$0 应当报错");
    assert_eq!(
        error.message,
        "动作 '$0;'：的 $0 越界：这条产生式右部只有 2 个符号（$n 从 $1 起）"
    );
}

#[test]
fn yyerrok_按目标语言展开() {
    assert_eq!(translate("yyerrok;", "lalr", 0), "Parser_LrYyErrOk(pCtx);");
    assert_eq!(translate("yyclearin;", "slr", 0), "Parser_LrYyClearIn(pCtx);");
    let error = translate_action("yyerrok;", "ll1", 0, None, false, false, false, false, false)
        .expect_err("LL 家族不支持 yyerrok");
    assert!(error.message.contains("LL 家族的错误恢复用 %sync 声明同步 Token"));
    let error = translate_action("yyerrok;", "dd", 0, None, false, false, false, false, false)
        .expect_err("DD 不支持 yyerrok");
    assert!(error.message.contains("DD（递归下降）没有分析栈"));
    // 表达式里写 yyerrok 报错
    let error = translate_action("$$ = yyerrok;", "lalr", 0, None, false, false, false, false, false)
        .expect_err("表达式里的 yyerrok 应当报错");
    assert!(error.message.contains("只能单独成句"));
}

#[test]
fn 伪变量按目标语言展开() {
    assert_eq!(
        translate("printf($line, $column);", "lalr", 0),
        "printf(pCtx->current.line, pCtx->current.column);"
    );
    assert_eq!(translate("$token;", "lalr", 0), "Parser_CurrentTokenText(pCtx);");
    assert_eq!(translate("$code;", "lalr", 0), "Parser_GetLastError()->code;");
    let error = translate_action("$foo;", "lalr", 0, None, false, false, false, false, false)
        .expect_err("未知伪变量应当报错");
    assert!(error.message.contains("不认识的 $foo"));
}

#[test]
fn destructor_展开() {
    assert_eq!(
        translate_destructor_body("free($$);", "ival", "pValue->ival").expect("展开失败"),
        "free(pValue->ival);"
    );
    // 字符串字面量里的 $$ 原样保留
    assert_eq!(
        translate_destructor_body("log(\"$$\"); free($$);", "ival", "v").expect("展开失败"),
        "log(\"$$\"); free(v);"
    );
    let error =
        translate_destructor_body("free($1);", "ival", "v").expect_err("$1 应当报错");
    assert_eq!(
        error.message,
        "%destructor <ival> 里只能写 $$（正在被丢弃的那个值），不能写 '$1'：清理片段没有右部符号可指"
    );
}

#[test]
fn 括号与一元运算() {
    assert_eq!(
        translate("$$ = -($1 + $2);", "lalr", 2),
        "result.value = -(stack->values[stack->top - 2u + 0u] + stack->values[stack->top - 2u + 1u]);"
    );
    assert_eq!(
        translate("$$ = !$1;", "lalr", 1),
        "result.value = !stack->values[stack->top - 1u + 0u];"
    );
}

#[test]
fn builtin_遗留写法报错() {
    let error = translate_action("delete[$1];", "lalr", 1, None, false, false, false, false, false)
        .expect_err("delete[...] 应当报错");
    assert!(error.message.contains("delete[...] 是内置运行时特有的写法"));
    let error = translate_action("def[$x] = 1;", "lalr", 1, None, false, false, false, false, false)
        .expect_err("def[...] 应当报错");
    assert!(error.message.contains("def[...] 是内置运行时特有的写法"));
    let error = translate_action("$1.int32;", "lalr", 1, None, false, false, false, false, false)
        .expect_err("$n.int32 类型字段应当报错");
    assert!(error.message.contains("类型字段访问是内置运行时特有的写法"));
}

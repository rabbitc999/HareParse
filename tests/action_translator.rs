//! 语义动作翻译器的回归测试。
//!
//! 期望文本全部按 C++ `action_translator.cpp` 的语义逐行推导（该模块没有
//! 可从命令行触发的入口，对拍以源码语义为准），覆盖：LR / LL 的 $n 展开、
//! 各目标语言风格（C / C# / Rust / Go）、%union 成员后缀、
//! 赋值校验、$n 越界、yyerrok / yyclearin、$line 伪变量、类型构造、
//! 三元 / 优先级、字符串字面量实参与 %destructor 展开。

use hareparse::action_translator::{
    translate_action, translate_destructor_body, UnionValueSpec,
};
use std::collections::BTreeMap;

/// 把语义动作文本翻译为指定目标语言代码。
fn translate(
    action: &str,
    mode: &str,
    rhs_length: i32,
) -> String {
    translate_action(action, mode, rhs_length, None, false, false, false)
        .expect("翻译失败")
}

/// 测试 lr 赋值与二元运算 的场景。
#[test]
fn lr_赋值与二元运算() {
    assert_eq!(
        translate("$$ = $1 + $2;", "lalr", 2),
        "result.value = stack->values[stack->top - 2u + 0u] + stack->values[stack->top - 2u + 1u];"
    );
}

/// 测试 ll 一起下标 的场景。
#[test]
fn ll_一起下标() {
    assert_eq!(translate("$$ = $1;", "ll1", 1), "result.value = values[1];");
}

/// 测试 多条语句用缩进换行拼接 的场景。
#[test]
fn 多条语句用缩进换行拼接() {
    assert_eq!(
        translate("$$ = 1; $$ = $$ + 1;", "lalr", 0),
        "result.value = 1;\n        result.value = result.value + 1;"
    );
}

/// 测试 三元与优先级 的场景。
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

/// 测试 字符串字面量实参原样保留 的场景。
#[test]
fn 字符串字面量实参原样保留() {
    assert_eq!(
        translate("M_BinOp(\"+\", $1, $3);", "lalr", 3),
        "M_BinOp(\"+\", stack->values[stack->top - 3u + 0u], stack->values[stack->top - 3u + 2u]);"
    );
}

/// 测试 csharp 风格 的场景。
#[test]
fn csharp_风格() {
    let result = translate_action("$$ = int32($1); $line;", "lalr", 1, None, true, false, false)
    .expect("翻译失败");
    assert_eq!(result, "result.value = (int)values[0];\n        currentLine();");
}

/// 测试 rust 风格 的场景。
#[test]
fn rust_风格() {
    let result = translate_action("$$ = int32($1) + $2;", "lalr", 2, None, false, true, false)
    .expect("翻译失败");
    assert_eq!(
        result,
        "result.value = ((values.get(0).copied().unwrap_or_default()) as i32) + values.get(1).copied().unwrap_or_default();"
    );
}

/// 测试 go 风格 的场景。
#[test]
fn go_风格() {
    let result = translate_action("$$ = int64($1);", "lalr", 1, None, false, false, true)
    .expect("翻译失败");
    assert_eq!(result, "result.value = int64((values[0]));");
}

/// 测试 union 成员后缀 的场景。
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
    let result = translate_action("$$ = $1 + $3;", "lalr", 3, Some(&spec), false, false, false)
    .expect("翻译失败");
    assert_eq!(
        result,
        "result.value.ival = stack->values[stack->top - 3u + 0u].ival + stack->values[stack->top - 3u + 2u].ival;"
    );
}

/// 测试 n 不能出现在赋值左边 的场景。
#[test]
fn n_不能出现在赋值左边() {
    let error = translate_action("$1 = 2;", "lalr", 1, None, false, false, false)
        .expect_err("$n 赋值应当报错");
    assert_eq!(
        error.message,
        "动作 '$1 = 2;'：$n 不能出现在赋值左边（动作里第 1 个字符）；请写 $$ = 表达式"
    );
}

/// 测试 n 越界与零号 的场景。
#[test]
fn n_越界与零号() {
    let error = translate_action("$3;", "lalr", 2, None, false, false, false)
        .expect_err("$3 越界应当报错");
    assert_eq!(
        error.message,
        "动作 '$3;'：的 $3 越界：这条产生式右部只有 2 个符号"
    );
    let error = translate_action("$0;", "lalr", 2, None, false, false, false)
        .expect_err("$0 应当报错");
    assert_eq!(
        error.message,
        "动作 '$0;'：的 $0 越界：这条产生式右部只有 2 个符号（$n 从 $1 起）"
    );
}

/// 测试 yyerrok 按目标语言展开 的场景。
#[test]
fn yyerrok_按目标语言展开() {
    assert_eq!(translate("yyerrok;", "lalr", 0), "Parser_LrYyErrOk(pCtx);");
    assert_eq!(translate("yyclearin;", "slr", 0), "Parser_LrYyClearIn(pCtx);");
    let error = translate_action("yyerrok;", "ll1", 0, None, false, false, false)
        .expect_err("LL 家族不支持 yyerrok");
    assert!(error.message.contains("LL 家族的错误恢复用 %sync 声明同步 Token"));
    let error = translate_action("yyerrok;", "dd", 0, None, false, false, false)
        .expect_err("DD 不支持 yyerrok");
    assert!(error.message.contains("DD（递归下降）没有分析栈"));
    // 表达式里写 yyerrok 报错
    let error = translate_action("$$ = yyerrok;", "lalr", 0, None, false, false, false)
        .expect_err("表达式里的 yyerrok 应当报错");
    assert!(error.message.contains("只能单独成句"));
}

/// 测试 伪变量按目标语言展开 的场景。
#[test]
fn 伪变量按目标语言展开() {
    assert_eq!(
        translate("printf($line, $column);", "lalr", 0),
        "printf(pCtx->current.line, pCtx->current.column);"
    );
    assert_eq!(translate("$token;", "lalr", 0), "Parser_CurrentTokenText(pCtx);");
    assert_eq!(translate("$code;", "lalr", 0), "Parser_GetLastError()->code;");
    let error = translate_action("$foo;", "lalr", 0, None, false, false, false)
        .expect_err("未知伪变量应当报错");
    assert!(error.message.contains("不认识的 $foo"));
}

/// 测试 destructor 展开 的场景。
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

/// 测试 括号与一元运算 的场景。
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

/// 测试 builtin 遗留写法报错 的场景。
#[test]
fn builtin_遗留写法报错() {
    let error = translate_action("delete[$1];", "lalr", 1, None, false, false, false)
        .expect_err("delete[...] 应当报错");
    assert!(error.message.contains("delete[...] 是内置运行时特有的写法"));
    let error = translate_action("def[$x] = 1;", "lalr", 1, None, false, false, false)
        .expect_err("def[...] 应当报错");
    assert!(error.message.contains("def[...] 是内置运行时特有的写法"));
    let error = translate_action("$1.int32;", "lalr", 1, None, false, false, false)
        .expect_err("$n.int32 类型字段应当报错");
    assert!(error.message.contains("类型字段访问是内置运行时特有的写法"));
}

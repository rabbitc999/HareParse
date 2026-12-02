//! Java DD / Earley / CYK 代码生成后端。
//!
//! 对应 C++ `code_gen_java.cpp`：全部数据来自 [`build_narrow_backend_data`]，
//! 产物 = `Parser.java` + `RESULT.md`（由 java_parser.java / java_result.md
//! 两个模板包装）。

use crate::analysis::AnalysisResult;
use crate::code_gen::render_template_internal;
use crate::code_gen_narrow::{build_narrow_backend_data, NarrowBackendData};
use crate::project::ProjectRequest;
use crate::template_engine::Value;
use std::collections::BTreeMap;

/// 生成 Java 工程：文件名 -> 内容。
pub fn generate_java_project(
    request: &ProjectRequest<'_>,
    analysis: &AnalysisResult,
) -> crate::error::Result<BTreeMap<String, String>> {
    let data = build_narrow_backend_data(request, analysis, "java")?;
    let mut out = BTreeMap::new();
    out.insert(
        "Parser.java".to_string(),
        render_template_internal("java_parser.java", java_values(request, &data)),
    );
    out.insert(
        "RESULT.md".to_string(),
        render_template_internal(
            "java_result.md",
            vec![
                ("source_name".to_string(), Value::str(&data.source_name)),
                ("mode_label".to_string(), Value::str(&data.mode_label)),
                ("example_shell".to_string(), Value::str(&data.example_shell)),
                ("tree".to_string(), Value::bool(data.tree)),
            ],
        ),
    );
    Ok(out)
}

/// java_parser.java 模板的全部值（与 js_parser.ts 同构）。
fn java_values(request: &ProjectRequest<'_>, data: &NarrowBackendData) -> Vec<(String, Value)> {
    common_values(request, data)
}

/// Java / JS 共用的模板值表。
fn common_values(request: &ProjectRequest<'_>, data: &NarrowBackendData) -> Vec<(String, Value)> {
    let post_lex = request.lex_spec.map(|lex| lex.post_lex.as_str()).unwrap_or("");
    let post_tokens = request.lex_spec.map(|lex| lex.post_tokens.as_str()).unwrap_or("");
    vec![
        ("post_tokens".to_string(), Value::str(post_tokens)),
        ("mode".to_string(), Value::str(&data.mode)),
        ("mode_label".to_string(), Value::str(&data.mode_label)),
        ("source_name".to_string(), Value::str(&data.source_name)),
        ("post_lex".to_string(), Value::str(post_lex)),
        ("tree".to_string(), Value::bool(data.tree)),
        ("chart".to_string(), Value::bool(data.chart)),
        ("cyk".to_string(), Value::bool(data.cyk)),
        ("terminal_count".to_string(), Value::int(data.terminal_count)),
        ("start_nonterm".to_string(), Value::int(data.start_nonterm)),
        ("end_token".to_string(), Value::int(data.end_token)),
        ("number_token".to_string(), Value::int(data.number_token)),
        ("string_token".to_string(), Value::int(data.string_token)),
        ("variable_token".to_string(), Value::int(data.variable_token)),
        ("max_depth".to_string(), Value::int(data.max_depth)),
        ("token_names".to_string(), Value::str(&data.token_names)),
        ("nonterm_names".to_string(), Value::str(&data.nonterm_names)),
        ("production_lhs".to_string(), Value::str(&data.production_lhs)),
        ("production_rhs_start".to_string(), Value::str(&data.production_rhs_start)),
        ("production_rhs_length".to_string(), Value::str(&data.production_rhs_length)),
        ("production_rhs_symbols".to_string(), Value::str(&data.production_rhs_symbols)),
        ("dd_production_start".to_string(), Value::str(&data.dd_production_start)),
        ("dd_production_count".to_string(), Value::str(&data.dd_production_count)),
        ("cyk_nonterm_count".to_string(), Value::int(data.cyk_nonterm_count)),
        ("cyk_accepts_empty".to_string(), Value::bool(data.cyk_accepts_empty)),
        ("cyk_terminal_lhs".to_string(), Value::str(&data.cyk_terminal_lhs)),
        ("cyk_terminal_token".to_string(), Value::str(&data.cyk_terminal_token)),
        ("cyk_binary_lhs".to_string(), Value::str(&data.cyk_binary_lhs)),
        ("cyk_binary_left".to_string(), Value::str(&data.cyk_binary_left)),
        ("cyk_binary_right".to_string(), Value::str(&data.cyk_binary_right)),
        ("literal_texts".to_string(), Value::str(&data.literal_texts)),
        ("literal_types".to_string(), Value::str(&data.literal_types)),
        ("literal_orders".to_string(), Value::str(&data.literal_orders)),
        ("regex_texts".to_string(), Value::str(&data.regex_texts)),
        ("regex_types".to_string(), Value::str(&data.regex_types)),
        ("regex_orders".to_string(), Value::str(&data.regex_orders)),
        ("identifier_pattern".to_string(), Value::str(&data.identifier_pattern)),
        ("skip_chars".to_string(), Value::str(&data.skip_chars)),
    ]
}

/// js_parser.ts 模板的全部值（复用公共表）。
pub(crate) fn js_values(request: &ProjectRequest<'_>, data: &NarrowBackendData) -> Vec<(String, Value)> {
    common_values(request, data)
}

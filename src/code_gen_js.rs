//! Node.js TypeScript DD / Earley / CYK 代码生成后端。
//!
//! 对应 C++ `code_gen_js.cpp`：产物 = `parser.ts` + `package.json`（原样模板）
//! + `RESULT.md`（模板包装）。

use crate::analysis::AnalysisResult;
use crate::code_gen::render_template_internal;
use crate::code_gen_java::js_values;
use crate::code_gen_narrow::build_narrow_backend_data;
use crate::project::ProjectRequest;
use crate::template_engine::Value;
use std::collections::BTreeMap;

/// 生成 TypeScript 工程：文件名 -> 内容。
pub fn generate_js_project(
    request: &ProjectRequest<'_>,
    analysis: &AnalysisResult,
) -> crate::error::Result<BTreeMap<String, String>> {
    let data = build_narrow_backend_data(request, analysis, "js")?;
    let mut out = BTreeMap::new();
    out.insert(
        "parser.ts".to_string(),
        render_template_internal("js_parser.ts", js_values(request, &data)),
    );
    out.insert(
        "package.json".to_string(),
        crate::utils::load_template("js_package.json").as_str().to_string(),
    );
    out.insert(
        "RESULT.md".to_string(),
        render_template_internal(
            "js_result.md",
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

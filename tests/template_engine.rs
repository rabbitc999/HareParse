//! library/template 的 Rust 移植自检：变量、条件、循环、注释、空白规则、报错。
//!
//! 用例逐条对照 C++ 的 `library/template/test_template.cpp`；模型一律编码成
//! `Value` 对象树，经 `ValueModel` 渲染（Rust 版不再需要 `TEMPLATE_MODEL`
//! 编译期绑定，字段语义与 C++ 的 `encode(root)` 完全一致）。

use hareparse::error::ExpectInternal;
use hareparse::template_engine::{
    render, render_values, render_values_with_snippets, render_with_snippets, resolve, to_camel_case,
    to_snake_case, SnippetTable, Value, ValueModel,
};

// ---------------------------------------------------------------------------
//  测试用的模型（对应 C++ 的 Root / Branch / Leaf 结构编码）
// ---------------------------------------------------------------------------

fn leaf(name: &str, size: i64) -> Value {
    Value::Object(vec![("name".to_string(), Value::str(name)), ("size".to_string(), Value::int(size))])
}

fn root() -> Value {
    Value::Object(vec![
        ("name".to_string(), Value::str("root")),
        ("yes".to_string(), Value::bool(true)),
        ("no".to_string(), Value::bool(false)),
        ("count".to_string(), Value::int(42)),
        ("empty_text".to_string(), Value::str("")),
        ("probe".to_string(), leaf("leafy", 7)),
        ("leaves".to_string(), Value::Array(vec![leaf("a", 1), leaf("b", 2)])),
        ("empty_leaves".to_string(), Value::Array(Vec::new())),
        ("branches".to_string(), Value::Array(vec![
            Value::Object(vec![
                ("title".to_string(), Value::str("B1")),
                ("leaves".to_string(), Value::Array(vec![leaf("a", 1), leaf("b", 2)])),
            ]),
            Value::Object(vec![
                ("title".to_string(), Value::str("B2")),
                ("leaves".to_string(), Value::Array(vec![leaf("c", 3)])),
            ]),
        ])),
    ])
}

fn snippets() -> SnippetTable {
    let mut table = SnippetTable::new();
    table.insert("head".to_string(), "// {{ name }} 的头部\n".to_string());
    table.insert("inner".to_string(), "<{{ name }}>".to_string());
    table.insert("outer".to_string(), "[{% include \"inner\" %}]\n".to_string());
    table.insert("item".to_string(), "- {{ leaf.name }} #{{ loop_index }}\n".to_string());
    table.insert(
        "block".to_string(),
        "{% if yes %}Y{% else %}N{% endif %}".to_string(),
    );
    table.insert("with space".to_string(), "SP".to_string());
    table
}

/** 按根 `Value` 渲染（经 ValueModel）。 */
fn render_root(source: &str) -> String {
    let model = root();
    render(source, &ValueModel::new(&model)).unwrap()
}

/** 按根 `Value` 渲染（带片段表）。 */
fn render_root_snippets(source: &str) -> String {
    let model = root();
    let table = snippets();
    render_with_snippets(source, &ValueModel::new(&model), &table).unwrap()
}

// ---------------------------------------------------------------------------
//  变量替换
// ---------------------------------------------------------------------------

#[test]
fn variable_basic() {
    assert_eq!(render_root("A{{ name }}B"), "ArootB");
}

#[test]
fn variable_trim_around_path() {
    assert_eq!(render_root("A{{  name  }}B"), "ArootB");
}

#[test]
fn variable_missing_is_empty() {
    assert_eq!(render_root("A{{ nope }}B"), "AB");
}

#[test]
fn variable_multi_level_path() {
    assert_eq!(render_root("{{ probe.name }}/{{ probe.size }}"), "leafy/7");
}

#[test]
fn variable_path_breaks_on_non_object() {
    assert_eq!(render_root("A{{ name.nope }}B"), "AB");
}

#[test]
fn variable_empty_path() {
    assert_eq!(render_root("A{{ }}B"), "AB");
}

#[test]
fn variable_bool_text() {
    assert_eq!(render_root("{{ yes }}/{{ no }}"), "true/false");
}

#[test]
fn variable_int_decimal() {
    assert_eq!(render_root("{{ count }}"), "42");
}

#[test]
fn variable_array_object_to_empty() {
    assert_eq!(render_root("A{{ leaves }}B"), "AB");
}

// ---------------------------------------------------------------------------
//  条件
// ---------------------------------------------------------------------------

#[test]
fn if_true() {
    assert_eq!(render_root("{% if yes %}Y{% endif %}"), "Y");
}

#[test]
fn if_false() {
    assert_eq!(render_root("{% if no %}Y{% endif %}"), "");
}

#[test]
fn if_false_goes_else() {
    assert_eq!(render_root("{% if no %}Y{% else %}N{% endif %}"), "N");
}

#[test]
fn if_true_skips_else() {
    assert_eq!(render_root("{% if yes %}Y{% else %}N{% endif %}"), "Y");
}

#[test]
fn if_empty_string_is_false() {
    assert_eq!(render_root("{% if empty_text %}Y{% else %}N{% endif %}"), "N");
}

#[test]
fn if_nonempty_array_is_true() {
    assert_eq!(render_root("{% if leaves %}Y{% else %}N{% endif %}"), "Y");
}

#[test]
fn if_int_zero_is_false_count_is_true() {
    assert_eq!(render_root("{% if count %}Y{% endif %}"), "Y");
}

#[test]
fn if_nested_with_inner_else() {
    assert_eq!(
        render_root("{% if yes %}1{% if no %}a{% else %}b{% endif %}2{% else %}Z{% endif %}"),
        "1b2"
    );
}

#[test]
fn if_nested_outer_false_skips_block() {
    assert_eq!(
        render_root("{% if no %}1{% if yes %}a{% else %}b{% endif %}2{% else %}Z{% endif %}"),
        "Z"
    );
}

#[test]
fn if_tight_and_whitespace_variants() {
    assert_eq!(render_root("{%if yes%}Y{%else%}N{%endif%}"), "Y");
    assert_eq!(render_root("{%  if yes  %}Y{%  endif  %}"), "Y");
}

// ---------------------------------------------------------------------------
//  独占一行的标签：整行删除
// ---------------------------------------------------------------------------

#[test]
fn standalone_if_true() {
    assert_eq!(
        render_root("before\n{% if yes %}\nkeep\n{% endif %}\nafter\n"),
        "before\nkeep\nafter\n"
    );
}

#[test]
fn standalone_if_false() {
    assert_eq!(
        render_root("before\n{% if no %}\nkeep\n{% endif %}\nafter\n"),
        "before\nafter\n"
    );
}

#[test]
fn same_line_other_content_only_tag_removed_true() {
    assert_eq!(render_root("x {% if yes %}Y{% endif %} z"), "x Y z");
}

#[test]
fn same_line_other_content_only_tag_removed_false() {
    assert_eq!(render_root("{% if no %}Y{% endif %}z"), "z");
}

// ---------------------------------------------------------------------------
//  循环
// ---------------------------------------------------------------------------

#[test]
fn for_basic() {
    assert_eq!(
        render_root("{% for leaf in leaves %}[{{ leaf.name }}]{% endfor %}"),
        "[a][b]"
    );
}

#[test]
fn for_standalone() {
    assert_eq!(
        render_root("list:\n{% for leaf in leaves %}\n- {{ leaf.name }}\n{% endfor %}\ndone\n"),
        "list:\n- a\n- b\ndone\n"
    );
}

#[test]
fn for_missing_list_skips_block() {
    assert_eq!(
        render_root("A{% for leaf in nope %}{{ leaf.name }}{% endfor %}B"),
        "AB"
    );
}

#[test]
fn for_broken_spec_skips_block() {
    assert_eq!(render_root("{% for leaf %}{{ name }}{% endfor %}C"), "C");
}

#[test]
fn for_empty_list_skips_block() {
    assert_eq!(
        render_root("A{% for leaf in empty_leaves %}{{ leaf.name }}{% endfor %}B"),
        "AB"
    );
}

// ---------------------------------------------------------------------------
//  循环 + 作用域链
// ---------------------------------------------------------------------------

#[test]
fn nested_for_outer_variables_visible() {
    assert_eq!(
        render_root(concat!(
            "{% for b in branches %}{{ b.title }}",
            "{% for leaf in b.leaves %}({{ name }}/{{ b.title }}:{{ leaf.name }}){% endfor %};",
            "{% endfor %}"
        )),
        "B1(root/B1:a)(root/B1:b);B2(root/B2:c);"
    );
}

#[test]
fn nested_for_outer_loop_variable_visible() {
    assert_eq!(
        render_root(
            "{% for b in branches %}{% for leaf in leaves %}{{ b.title }}{{ leaf.name }}{% endfor %}{% endfor %}"
        ),
        "B1aB1bB2aB2b"
    );
}

// ---------------------------------------------------------------------------
//  注释
// ---------------------------------------------------------------------------

#[test]
fn comment_dropped() {
    assert_eq!(render_root("A{# hidden #}B"), "AB");
}

#[test]
fn comment_tag_text_not_a_tag() {
    assert_eq!(render_root("A{# {% endif %} {% if x %} #}B"), "AB");
}

#[test]
fn comment_standalone_line_removed() {
    assert_eq!(render_root("A\n{# c #}\nB\n"), "A\nB\n");
}

// ---------------------------------------------------------------------------
//  原样段：{% raw %} … {% endraw %}
// ---------------------------------------------------------------------------

#[test]
fn raw_variables_not_tags() {
    assert_eq!(render_root("A{% raw %}{{ name }}{% endraw %}B"), "A{{ name }}B");
}

#[test]
fn raw_target_code_text() {
    assert_eq!(render_root("`{% raw %}{{ target_code }}{% endraw %}`"), "`{{ target_code }}`");
}

#[test]
fn raw_standalone_keeps_content() {
    assert_eq!(render_root("{% raw %}\n{% if x %}\n{% endraw %}\n"), "{% if x %}\n");
}

#[test]
fn raw_inside_loop() {
    assert_eq!(
        render_root("{% for leaf in leaves %}{% raw %}{{ x }}{% endraw %}{% endfor %}"),
        "{{ x }}{{ x }}"
    );
}

#[test]
fn raw_unclosed_errors() {
    let model = root();
    assert!(render("{% raw %}{{ x }}", &ValueModel::new(&model)).is_err());
}

// ---------------------------------------------------------------------------
//  片段：{% include "名字" %}
// ---------------------------------------------------------------------------

#[test]
fn include_basic() {
    assert_eq!(render_root_snippets("A{% include \"inner\" %}B"), "A<root>B");
}

#[test]
fn include_single_quotes() {
    assert_eq!(render_root_snippets("A{% include 'inner' %}B"), "A<root>B");
}

#[test]
fn include_unquoted_name() {
    assert_eq!(render_root_snippets("A{% include inner %}B"), "A<root>B");
}

#[test]
fn include_standalone_line_replaced() {
    assert_eq!(
        render_root_snippets("before\n{% include \"head\" %}\nafter\n"),
        "before\n// root 的头部\nafter\n"
    );
}

#[test]
fn include_same_line_other_content() {
    assert_eq!(render_root_snippets("x {% include \"inner\" %} z"), "x <root> z");
}

#[test]
fn include_uses_outer_variables() {
    assert_eq!(render_root_snippets("{% include \"head\" %}"), "// root 的头部\n");
}

#[test]
fn include_inside_loop_sees_loop_variable() {
    assert_eq!(
        render_root_snippets("{% for leaf in leaves %}{% include \"item\" %}{% endfor %}"),
        "- a #0\n- b #1\n"
    );
}

#[test]
fn include_nested_snippet() {
    assert_eq!(render_root_snippets("{% include \"outer\" %}"), "[<root>]\n");
}

#[test]
fn include_snippet_parses_if_for() {
    assert_eq!(render_root_snippets("{% include \"block\" %}"), "Y");
}

#[test]
fn include_name_with_space() {
    assert_eq!(render_root_snippets("{% include \"with space\" %}"), "SP");
}

#[test]
fn include_missing_name_empty() {
    assert_eq!(render_root_snippets("A{% include \"nope\" %}B"), "AB");
}

#[test]
fn include_without_table_empty() {
    assert_eq!(render_root("A{% include \"head\" %}B"), "AB");
}

#[test]
fn include_tag_without_name_empty() {
    assert_eq!(render_root_snippets("A{% include %}B"), "AB");
}

#[test]
fn include_unterminated_quote_empty() {
    assert_eq!(render_root_snippets("A{% include \"head %}B"), "AB");
}

#[test]
fn include_empty_snippet_standalone_line_gone() {
    assert_eq!(
        render_root_snippets("before\n{% include \"nope\" %}\nafter\n"),
        "before\nafter\n"
    );
}

#[test]
fn include_inside_if_branch() {
    assert_eq!(
        render_root_snippets("{% if yes %}{% include \"inner\" %}{% endif %}"),
        "<root>"
    );
}

#[test]
fn include_snippet_own_unclosed_tag_errors() {
    let model = root();
    let mut table = SnippetTable::new();
    table.insert("bad".to_string(), "{% if yes %}x".to_string());
    assert!(render_with_snippets("{% include \"bad\" %}", &ValueModel::new(&model), &table).is_err());
}

#[test]
fn include_mutual_recursion_errors_not_stack_overflow() {
    let model = root();
    let mut table = SnippetTable::new();
    table.insert("a".to_string(), "{% include \"b\" %}".to_string());
    table.insert("b".to_string(), "{% include \"a\" %}".to_string());
    assert!(render_with_snippets("{% include \"a\" %}", &ValueModel::new(&model), &table).is_err());
}

#[test]
fn render_values_include_works() {
    let table = [("v".to_string(), "{{ x }}!".to_string())].into_iter().collect();
    let out = render_values_with_snippets(
        "{% include \"v\" %}",
        vec![("x".to_string(), Value::int(1))],
        &table,
    )
    .unwrap();
    assert_eq!(out, "1!");
}

#[test]
fn include_same_template_different_tables() {
    let model = root();
    let mut a = SnippetTable::new();
    a.insert("inner".to_string(), "A".to_string());
    let mut b = SnippetTable::new();
    b.insert("inner".to_string(), "B".to_string());
    let source = "{% include \"inner\" %}";
    let mut result = render_with_snippets(source, &ValueModel::new(&model), &a).unwrap();
    result.push_str(&render_with_snippets(source, &ValueModel::new(&model), &b).unwrap());
    assert_eq!(result, "AB");
}

// ---------------------------------------------------------------------------
//  循环元信息：loop_index / loop_first / loop_last / loop_count
// ---------------------------------------------------------------------------

#[test]
fn loop_index_from_zero() {
    assert_eq!(
        render_root("{% for leaf in leaves %}{{ loop_index }}{% endfor %}"),
        "01"
    );
}

#[test]
fn loop_count_elements() {
    assert_eq!(
        render_root("{% for leaf in leaves %}{{ loop_count }}{% endfor %}"),
        "22"
    );
}

#[test]
fn loop_first_last_flags() {
    assert_eq!(
        render_root(concat!(
            "{% for leaf in leaves %}{% if loop_first %}F{% endif %}",
            "{% if loop_last %}L{% endif %}{% endfor %}"
        )),
        "FL"
    );
}

#[test]
fn separator_only_after_first_element() {
    assert_eq!(
        render_root(concat!(
            "{% for leaf in leaves %}{% if loop_first %}{% else %}, {% endif %}",
            "{{ leaf.name }}{% endfor %}"
        )),
        "a, b"
    );
}

#[test]
fn nested_loop_first_is_innermost() {
    assert_eq!(
        render_root(concat!(
            "{% for b in branches %}{{ b.title }}:",
            "{% for leaf in b.leaves %}{% if loop_first %}{% else %}/{% endif %}",
            "{{ leaf.name }}{% endfor %};",
            "{% endfor %}"
        )),
        "B1:a/b;B2:c;"
    );
}

// ---------------------------------------------------------------------------
//  健壮性
// ---------------------------------------------------------------------------

#[test]
fn stray_endif_skipped() {
    assert_eq!(render_root("A{% endif %}B"), "AB");
}

#[test]
fn stray_endfor_skipped() {
    assert_eq!(render_root("A{% endfor %}B"), "AB");
}

#[test]
fn unknown_command_skipped() {
    assert_eq!(render_root("A{% nonsense %}B"), "AB");
}

#[test]
fn unclosed_if_errors() {
    let model = root();
    assert!(render("{% if yes %}X", &ValueModel::new(&model)).is_err());
}

#[test]
fn unclosed_variable_tag_errors() {
    let model = root();
    assert!(render("{{ name", &ValueModel::new(&model)).is_err());
}

#[test]
fn unclosed_comment_errors() {
    let model = root();
    assert!(render("{# c", &ValueModel::new(&model)).is_err());
}

#[test]
fn unclosed_block_tag_errors() {
    let model = root();
    assert!(render("A {% if x %} B {% nonsense", &ValueModel::new(&model)).is_err());
}

// ---------------------------------------------------------------------------
//  无状态：同一份模板渲染多次结果一致
// ---------------------------------------------------------------------------

#[test]
fn repeated_render_is_stable() {
    let model = root();
    let source = "{% for leaf in leaves %}{{ leaf.name }}{% endfor %}";
    let mut result = render(source, &ValueModel::new(&model)).unwrap();
    result.push_str(&render(source, &ValueModel::new(&model)).unwrap());
    assert_eq!(result, "abab");
}

// ---------------------------------------------------------------------------
//  Value 本体
// ---------------------------------------------------------------------------

#[test]
fn value_kinds() {
    assert!(Value::int(3).is_int());
    assert_eq!(Value::int(-5).to_text(), "-5");
    assert!(Value::Null.is_null());
    assert_eq!(Value::bool(true).to_text(), "true");
    assert_eq!(Value::str("hi").as_str(), Some("hi"));
    assert!(!Value::str("").truthy());
    assert!(Value::str("x").truthy());
    assert!(!Value::int(0).truthy());
    assert!(Value::int(2).truthy());
    assert!(Value::bool(false).to_text() == "false");
}

#[test]
fn value_object_order_preserved() {
    let binding = root();
    let encoded = binding.as_object().expect_internal("测试根对象编码丢失");
    assert_eq!(encoded.len(), 9);
    assert_eq!(encoded[0].0, "name");
    assert_eq!(encoded[1].0, "yes");
    assert_eq!(encoded[5].0, "probe");
}

// ---------------------------------------------------------------------------
//  resolve：路径求值
// ---------------------------------------------------------------------------

#[test]
fn resolve_paths() {
    let model = root();
    let m = ValueModel::new(&model);
    assert_eq!(resolve(&m, "probe.size").to_text(), "7");
    assert!(resolve(&m, "leaves").is_array());
    assert!(resolve(&m, "").is_null());
    assert!(resolve(&m, "leaves.0.name").is_null()); // 数组不能按字段下钻
    assert!(resolve(&m, "nope").is_null());
    assert!(resolve(&m, "probe.nope.deeper").is_null());
}

// ---------------------------------------------------------------------------
//  MapModel / renderValues
// ---------------------------------------------------------------------------

#[test]
fn render_values_by_name() {
    let out = render_values(
        "A{{ x }}B{{ y }}C",
        vec![("x".to_string(), Value::str("1")), ("y".to_string(), Value::int(2))],
    )
    .unwrap();
    assert_eq!(out, "A1B2C");
}

#[test]
fn render_values_missing_key_empty() {
    let out = render_values("A{{ nope }}B", vec![("x".to_string(), Value::int(1))]).unwrap();
    assert_eq!(out, "AB");
}

#[test]
fn render_values_loop_works() {
    let xs = Value::Array(vec![Value::int(3), Value::int(4)]);
    let out = render_values(
        "{% for v in xs %}{% if loop_first %}{% else %}, {% endif %}{{ v }}{% endfor %}",
        vec![("xs".to_string(), xs)],
    )
    .unwrap();
    assert_eq!(out, "3, 4");
}

// ---------------------------------------------------------------------------
//  命名转换（文件名 / 宏名派生用）
// ---------------------------------------------------------------------------

#[test]
fn snake_case_cases() {
    assert_eq!(to_snake_case("MyParser"), "my_parser");
    assert_eq!(to_snake_case("HTTPParser"), "http_parser");
    assert_eq!(to_snake_case("Parser2Value"), "parser2_value");
    assert_eq!(to_snake_case("my-parser.Parser"), "my_parser_parser");
}

#[test]
fn camel_case_case() {
    assert_eq!(to_camel_case("my_parser"), "MyParser");
}

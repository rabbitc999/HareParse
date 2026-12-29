//! 复现 Python test_generate.py 的同步、片段保留与错误处理测试，并覆盖命令行与 JSON 解析。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use document::generator;
use document::json;

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// 在 target/document-tests 下创建独立临时仓库，析构时自动清理。
struct Scratch {
    root: PathBuf,
}

impl Scratch {
    fn new() -> Self {
        let base = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("document-tests");
        fs::create_dir_all(&base).expect("创建临时目录失败");
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("获取时间失败")
            .as_nanos();
        let root = base.join(format!("case-{}-{}-{}", std::process::id(), nanos, id));
        fs::create_dir(&root).expect("创建用例目录失败");
        fs::write(
            root.join("template.tmpl"),
            "# {{title}}\n\n{{repo}}README.md\n",
        )
        .expect("写入模板失败");
        Self { root }
    }

    fn configure(&self, documents: &str, values: &str) {
        let config = format!("{{\"values\": {},\"documents\": [{}]}}", values, documents);
        fs::write(self.root.join("config.json"), config).expect("写入配置失败");
    }

    fn generate(&self, check: bool) -> Result<i32, generator::Error> {
        generator::generate(&self.root, &self.root.join("config.json"), check)
    }

    fn read(&self, relative: &str) -> String {
        fs::read_to_string(self.root.join(relative)).expect("读取文件失败")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn task(output: &str, extras: &str) -> String {
    let mut text = format!(
        "{{\"template\": \"template.tmpl\", \"output\": \"{}\"",
        output
    );
    if !extras.is_empty() {
        text.push_str(", ");
        text.push_str(extras);
    }
    text.push('}');
    text
}

fn fail(result: Result<i32, generator::Error>) {
    assert!(result.is_err(), "期望配置或片段错误，实际返回 {:?}", result);
}

#[test]
fn generation_is_idempotent_and_links_are_relative() {
    let scratch = Scratch::new();
    scratch.configure(&task("doc/guide.md", ""), r#"{"title": "统一说明"}"#);
    assert_eq!(scratch.generate(false).unwrap(), 0);
    let output = scratch.root.join("doc/guide.md");
    assert!(scratch.read("doc/guide.md").contains("../README.md"));
    let stamp = fs::metadata(&output).unwrap().modified().unwrap();
    assert_eq!(scratch.generate(false).unwrap(), 0);
    assert_eq!(fs::metadata(&output).unwrap().modified().unwrap(), stamp);
    assert_eq!(scratch.generate(true).unwrap(), 0);
}

#[test]
fn check_detects_missing_and_stale_without_writing() {
    let scratch = Scratch::new();
    scratch.configure(&task("doc/guide.md", ""), r#"{"title": "统一说明"}"#);
    assert_eq!(scratch.generate(true).unwrap(), 1);
    assert!(!scratch.root.join("doc/guide.md").exists());
    assert_eq!(scratch.generate(false).unwrap(), 0);
    fs::write(scratch.root.join("doc/guide.md"), "手工修改\n").unwrap();
    let before = fs::read(scratch.root.join("doc/guide.md")).unwrap();
    assert_eq!(scratch.generate(true).unwrap(), 1);
    assert_eq!(fs::read(scratch.root.join("doc/guide.md")).unwrap(), before);
}

#[test]
fn two_blocks_preserve_manual_text() {
    let scratch = Scratch::new();
    fs::write(
        scratch.root.join("README.md"),
        "手写开头\n<!-- docgen:first:start -->\n旧内容\n<!-- docgen:first:end -->\n".to_string()
            + "手写中间\n<!-- docgen:second:start -->\n旧内容\n<!-- docgen:second:end -->\n手写结尾\n",
    )
    .unwrap();
    scratch.configure(
        &format!(
            "{}, {}",
            task("README.md", r#""block": "first""#),
            task("README.md", r#""block": "second""#)
        ),
        r#"{"title": "统一说明"}"#,
    );
    assert_eq!(scratch.generate(false).unwrap(), 0);
    let content = scratch.read("README.md");
    for marker in ["手写开头", "手写中间", "手写结尾"] {
        assert!(content.contains(marker), "缺少手写内容 {}", marker);
    }
    assert_eq!(content.matches("# 统一说明").count(), 2);
    assert_eq!(scratch.generate(true).unwrap(), 0);
}

#[test]
fn invalid_markers_do_not_write_partial_output() {
    for content in [
        "无标记",
        "<!-- docgen:part:end --><!-- docgen:part:start -->",
        "<!-- docgen:part:start --><!-- docgen:part:start --><!-- docgen:part:end -->",
    ] {
        let scratch = Scratch::new();
        let output = scratch.root.join("README.md");
        fs::write(&output, content).unwrap();
        scratch.configure(
            &format!("{}, {}", task("doc/guide.md", ""), task("README.md", r#""block": "part""#)),
            r#"{"title": "统一说明"}"#,
        );
        fail(scratch.generate(false));
        assert!(!scratch.root.join("doc/guide.md").exists());
        assert_eq!(fs::read_to_string(&output).unwrap(), content);
    }
}

#[test]
fn missing_field_and_nonstring_values_are_rejected() {
    for values in [r#"{"other": "缺少标题"}"#, r#"{"title": 3}"#] {
        let scratch = Scratch::new();
        scratch.configure(&task("doc/guide.md", ""), values);
        fail(scratch.generate(false));
        assert!(!scratch.root.join("doc/guide.md").exists());
    }
}

#[test]
fn output_conflicts_are_rejected() {
    for tasks in [
        format!("{}, {}", task("doc/guide.md", ""), task("doc/guide.md", "")),
        format!("{}, {}", task("doc/guide.md", ""), task("doc/guide.md", r#""block": "part""#)),
        format!("{}, {}", task("doc/guide.md", r#""block": "part""#), task("doc/guide.md", "")),
    ] {
        let scratch = Scratch::new();
        scratch.configure(&tasks, r#"{"title": "统一说明"}"#);
        fail(scratch.generate(false));
        assert!(!scratch.root.join("doc/guide.md").exists());
    }
}

#[test]
fn paths_outside_repository_are_rejected() {
    for entry in [
        task("../escape.md", ""),
        r#"{"template": "../escape.tmpl", "output": "doc/guide.md"}"#.to_string(),
    ] {
        let scratch = Scratch::new();
        scratch.configure(&entry, r#"{"title": "统一说明"}"#);
        fail(scratch.generate(false));
    }
}

#[test]
fn values_are_not_expanded_twice() {
    let mut values = std::collections::BTreeMap::new();
    values.insert("title".to_string(), "示例 {{unknown}}".to_string());
    assert_eq!(
        generator::render("{{title}}", &values).unwrap(),
        "示例 {{unknown}}\n"
    );
}

#[test]
fn bom_crlf_and_placeholder_whitespace_are_handled() {
    let scratch = Scratch::new();
    fs::write(
        scratch.root.join("crlf.tmpl"),
        "\u{feff}# {{\t title \t}}\r\n\r\n{{repo}}README.md\r\n\r\n",
    )
    .unwrap();
    scratch.configure(
        r#"{"template": "crlf.tmpl", "output": "doc/guide.md"}"#,
        r#"{"title": "统一说明"}"#,
    );
    assert_eq!(scratch.generate(false).unwrap(), 0);
    assert_eq!(
        fs::read_to_string(scratch.root.join("doc/guide.md")).unwrap(),
        format!("{}# 统一说明\n\n../README.md\n", generator::GENERATED_STAMP)
    );
    assert_eq!(scratch.generate(true).unwrap(), 0);
}

#[test]
fn json_parser_handles_escapes_and_rejects_malformed_input() {
    let value = json::parse(r#"{"a": "中文\n\"\\A", "b": "\uD83D\uDE00"}"#).unwrap();
    let map = value.as_object().unwrap();
    assert_eq!(map.get("a").unwrap().as_str().unwrap(), "中文\n\"\\A");
    assert_eq!(map.get("b").unwrap().as_str().unwrap(), "😀");
    assert!(json::parse("{\"a\": 1,}").is_err());
    assert!(json::parse("{\"a\": 1} trailing").is_err());
}

#[test]
fn cli_exit_codes_and_example_config() {
    let binary = env!("CARGO_BIN_EXE_generate");
    let help = Command::new(binary).arg("--help").output().unwrap();
    assert_eq!(help.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&help.stdout).contains("用法：generate"));

    let bad = Command::new(binary).arg("--unknown").output().unwrap();
    assert_eq!(bad.status.code(), Some(2));

    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap();
    let scratch = Scratch::new();
    let rel = scratch
        .root
        .strip_prefix(repo_root)
        .unwrap()
        .to_string_lossy()
        .replace('\\', "/");
    let config = format!(
        r#"{{"values": {{"title": "统一说明"}}, "documents": [{{"template": "{rel}/template.tmpl", "output": "{rel}/doc/guide.md"}}]}}"#
    );
    fs::write(scratch.root.join("config.json"), config).unwrap();
    let config_arg = format!("{}/config.json", rel);
    let check = Command::new(binary)
        .args(["--config", &config_arg, "--check"])
        .current_dir(repo_root)
        .output()
        .unwrap();
    assert_eq!(check.status.code(), Some(1));
    assert!(!scratch.root.join("doc/guide.md").exists());

    let sync = Command::new(binary)
        .arg(format!("--config={}", config_arg))
        .current_dir(repo_root)
        .output()
        .unwrap();
    assert_eq!(sync.status.code(), Some(0));
    assert!(scratch.read("doc/guide.md").contains("# 统一说明"));

    let check_again = Command::new(binary)
        .args(["--check", "--config", &config_arg])
        .current_dir(repo_root)
        .output()
        .unwrap();
    assert_eq!(check_again.status.code(), Some(0));

    let absolute = Command::new(binary)
        .args([
            "--config",
            &scratch.root.join("config.json").to_string_lossy(),
            "--check",
        ])
        .current_dir(repo_root)
        .output()
        .unwrap();
    assert_eq!(absolute.status.code(), Some(0));

    let example = Command::new(binary)
        .args(["--config", "project/document/example.json", "--check"])
        .current_dir(repo_root)
        .output()
        .unwrap();
    assert_eq!(example.status.code(), Some(1));
}

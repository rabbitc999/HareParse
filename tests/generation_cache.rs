//! 分析缓存（`GenerationCache`）的回归测试。
//!
//! 覆盖：写盘 → 读回的结构一致性、文件头/键/校验和/文法结构四类未命中原因，
//! 以及「非 LL 模式下键忽略语义动作」的规范化行为。

use std::fs;
use std::path::PathBuf;

use hareparse::analysis::{self, AnalysisResult};
use hareparse::generation_cache::GenerationCache;
use hareparse::grammar_loader::GrammarLoader;
use hareparse::grammar_types::GrammarConfig;
use hareparse::grammar_types::Grammar;

/// 简单表达式文法（LALR 无冲突）。
const GRAMMAR: &str = "\
%mode lalr
%token NUM \"123\"
%token PLUS \"+\"
%token MINUS \"-\"
%token STAR \"*\"
%token SLASH \"/\"
%token LPAREN \"(\"
%token RPAREN \")\"
%start e
e := e PLUS t { $$ = $1; }
  | e MINUS t { $$ = $1; }
  | t { $$ = $1; } ;
t := t STAR f { $$ = $1; }
  | t SLASH f { $$ = $1; }
  | f { $$ = $1; } ;
f := NUM { $$ = $1; }
  | LPAREN e RPAREN { $$ = $2; } ;
";

/// 加载文法。
fn load(text: &str) -> GrammarConfig {
    GrammarLoader::load_grammar_text(text).expect("文法加载失败")
}

/// 分析给定文法。
fn analyze(grammar: &Grammar, tokens: &[String], mode: &str) -> AnalysisResult {
    analysis::analyze(grammar, tokens, mode, None, false, 1).expect("分析失败")
}

/// 生成一个不会被其他测试复用的临时目录。
fn temp_dir(tag: &str) -> PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.as_nanos())
        .unwrap_or(0);
    let path = std::env::temp_dir().join(format!(
        "hareparse-cache-{tag}-{}-{stamp}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&path);
    path
}

/// 写盘再读回，比较关键结构。
#[test]
fn roundtrip_restores_analysis() {
    let config = load(GRAMMAR);
    let result = analyze(&config.grammar, &config.tokens, "lalr");
    let key = GenerationCache::key(
        &config.grammar,
        &config.tokens,
        &config.priority,
        "lalr",
        1,
        false,
        "default",
        "build",
    );
    let directory = temp_dir("roundtrip");
    let text = directory.to_string_lossy().to_string();
    let report = "状态 7 个\n冲突 0 个\n";
    GenerationCache::save(&text, &key, &result, report).expect("写缓存失败");
    let (restored, restored_report) =
        GenerationCache::load(&text, &key, &config.grammar).expect("读缓存失败");
    assert_eq!(restored_report, report);
    assert_eq!(restored.mode, result.mode);
    assert_eq!(restored.terminals, result.terminals);
    assert_eq!(restored.nonterms, result.nonterms);
    assert_eq!(restored.productions.len(), result.productions.len());
    assert_eq!(restored.lalr_states.len(), result.lalr_states.len());
    assert_eq!(restored.action, result.action);
    assert_eq!(restored.transitions, result.transitions);
    assert_eq!(restored.first, result.first);
    assert_eq!(restored.follow, result.follow);
    assert_eq!(restored.lookahead_k, result.lookahead_k);
    assert_eq!(restored.unresolved, result.unresolved);
    assert_eq!(restored.resolutions, result.resolutions);
    assert_eq!(restored.grammar.start, result.grammar.start);
    assert_eq!(restored.grammar.rules.len(), result.grammar.rules.len());
    assert_eq!(restored.priority.expect_conflicts, result.priority.expect_conflicts);
    let _ = fs::remove_dir_all(&directory);
}

/// 文件头损坏时要给出「文件头无效」。
#[test]
fn rejects_broken_magic() {
    let directory = temp_dir("magic");
    fs::create_dir_all(&directory).expect("建目录失败");
    fs::write(directory.join("analysis-deadbeef.bin"), b"NOTCACHE").expect("写文件失败");
    let reason = GenerationCache::load(&directory.to_string_lossy(), "deadbeef", &Grammar::default())
        .expect_err("坏文件头必须失败");
    assert_eq!(reason, "文件头无效");
    let _ = fs::remove_dir_all(&directory);
}

/// 键不匹配要拒绝。
#[test]
fn rejects_key_mismatch() {
    let config = load(GRAMMAR);
    let result = analyze(&config.grammar, &config.tokens, "lalr");
    let key = GenerationCache::key(
        &config.grammar,
        &config.tokens,
        &config.priority,
        "lalr",
        1,
        false,
        "default",
        "build",
    );
    let directory = temp_dir("key");
    let text = directory.to_string_lossy().to_string();
    GenerationCache::save(&text, &key, &result, "").expect("写缓存失败");
    // 文件名随键变化：改文件名后用新键读取，校验的是档案里存的键
    let other = "0000000000000000000000000000000000000000000000000000000000000000";
    fs::rename(
        directory.join(format!("analysis-{key}.bin")),
        directory.join(format!("analysis-{other}.bin")),
    )
    .expect("改名失败");
    let reason =
        GenerationCache::load(&text, other, &config.grammar).expect_err("键不匹配必须失败");
    assert_eq!(reason, "版本、键或校验和不匹配");
    let _ = fs::remove_dir_all(&directory);
}

/// 文法结构变化后缓存必须失效。
#[test]
fn rejects_grammar_change() {
    let config = load(GRAMMAR);
    let result = analyze(&config.grammar, &config.tokens, "lalr");
    let key = GenerationCache::key(
        &config.grammar,
        &config.tokens,
        &config.priority,
        "lalr",
        1,
        false,
        "default",
        "build",
    );
    let directory = temp_dir("grammar");
    let text = directory.to_string_lossy().to_string();
    GenerationCache::save(&text, &key, &result, "").expect("写缓存失败");
    let mut changed = config.grammar.clone();
    if let Some(productions) = changed.rules.get_mut("f") {
        if let Some(first) = productions.first_mut() {
            first.rhs.push("NUM".to_string());
        }
    }
    let reason = GenerationCache::load(&text, &key, &changed).expect_err("结构变化必须失败");
    assert_eq!(reason, "内容不完整或文法结构不匹配");
    let _ = fs::remove_dir_all(&directory);
}

/// 非 LL 模式的键不看语义动作，LL 模式看。
#[test]
fn key_ignores_actions_outside_ll() {
    let config = load(GRAMMAR);
    let mut changed = config.grammar.clone();
    for productions in changed.rules.values_mut() {
        for production in productions.iter_mut() {
            production.action = "$$ = 42;".to_string();
        }
    }
    let base_lalr = GenerationCache::key(
        &config.grammar,
        &config.tokens,
        &config.priority,
        "lalr",
        1,
        false,
        "default",
        "build",
    );
    let changed_lalr = GenerationCache::key(
        &changed,
        &config.tokens,
        &config.priority,
        "lalr",
        1,
        false,
        "default",
        "build",
    );
    assert_eq!(base_lalr, changed_lalr);
    let base_ll = GenerationCache::key(
        &config.grammar,
        &config.tokens,
        &config.priority,
        "ll1",
        1,
        false,
        "default",
        "build",
    );
    let changed_ll = GenerationCache::key(
        &changed,
        &config.tokens,
        &config.priority,
        "ll1",
        1,
        false,
        "default",
        "build",
    );
    assert_ne!(base_ll, changed_ll);
}

/// 摘要必须与标准 SHA-256 一致（空串与 "abc" 的公开向量）。
#[test]
fn digest_matches_known_vectors() {
    assert_eq!(
        GenerationCache::digest(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        GenerationCache::digest(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

//! .gram 文法的公开加载 API（对应 C++ `grammar_loader.cpp` 尾部的
//! `GrammarLoader` 静态方法与文件级 %include 展开）。

use std::fs;
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::grammar_parser::GramParser;
use crate::grammar_types::{DefineMap, GrammarConfig};
use crate::preprocessor::Preprocessor;
use crate::token_dict::TokenDict;

/// C++ `std::filesystem::path::lexically_normal` 的简化版：按字典序消解
/// `.` 与 `..`（不做文件系统访问，与本工具的使用场景一致）。
fn lexically_normal(path: &Path) -> PathBuf {
    let text = path.to_string_lossy().replace('\\', "/");
    // 抽出 Windows 盘符前缀（如 `C:`）
    let bytes = text.as_bytes();
    let (prefix, rest) = if bytes.len() >= 2 && bytes[1] == b':' {
        (&text[..2], &text[2..])
    } else {
        ("", text.as_str())
    };
    let absolute = rest.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for comp in rest.split('/') {
        match comp {
            "" | "." => {}
            ".." => {
                if let Some(last) = parts.last() {
                    if *last != ".." {
                        parts.pop();
                        continue;
                    }
                }
                if !absolute {
                    parts.push("..");
                }
            }
            other => parts.push(other),
        }
    }
    let mut result = String::from(prefix);
    if absolute {
        result.push('/');
    }
    result.push_str(&parts.join("/"));
    if result.is_empty() {
        result.push('.');
    }
    PathBuf::from(result)
}

/// 剥掉 Windows canonicalize 输出的 `\\?\` / `\\?\UNC\` 前缀，贴近 C++
/// `std::filesystem::canonical` 的路径形态。
fn strip_verbatim(path: PathBuf) -> PathBuf {
    let text = path.as_os_str().to_string_lossy().into_owned();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{}", rest))
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path
    }
}

/// 解析一行顶层 `%include "路径"`（也接受 `%include='路径'` 与单引号）。
///
/// 返回 `Some(路径)` 表示这一行是顶层 include 指令；行尾只能有空白。
fn parse_top_level_include(raw_line: &str) -> Option<String> {
    let bytes = raw_line.as_bytes();
    let n = bytes.len();
    let mut i = 0usize;
    while i < n && (bytes[i] == b' ' || bytes[i] == b'\t') {
        i += 1;
    }
    if i + 8 > n {
        return None;
    }
    if &bytes[i..i + 8] != b"%include" {
        return None;
    }
    let mut j = i + 8;
    while j < n && (bytes[j] == b' ' || bytes[j] == b'\t') {
        j += 1;
    }
    if j < n && bytes[j] == b'=' {
        j += 1;
        while j < n && (bytes[j] == b' ' || bytes[j] == b'\t') {
            j += 1;
        }
    }
    if j >= n || (bytes[j] != b'"' && bytes[j] != b'\'') {
        return None;
    }
    let quote = bytes[j];
    j += 1;
    let end = raw_line[j..].find(quote as char).map(|rel| j + rel)?;
    let value = &raw_line[j..end];
    // 行尾只能有空白
    if raw_line[end + 1..]
        .bytes()
        .any(|ch| ch != b' ' && ch != b'\t')
    {
        return None;
    }
    if value.is_empty() {
        return None;
    }
    Some(value.to_string())
}

/// 文件级 include 展开所处的代码块种类（处于其中时不展开 %include）。
#[derive(Clone, Copy, PartialEq, Eq)]
enum IncludeBlock {
    None,
    Code,
    PostLex,
    PostTokens,
    ClassBody,
    Epilogue,
}

/// 递归展开 `text` 里的文件级 `%include "路径"`。
///
/// 仅展开「顶层」的 `%include`（处于 %code / %postlex / %class_body /
/// %epilogue / %main 的多行体内时不展开，避免误伤代码块里的文本）。
/// 支持递归包含并做循环包含检测（`stack` 是当前包含链，最底是入口文件）；
/// 相对路径按「包含它的文件」所在目录解析。内联后报错行号指向拼接后的
/// 文本（含被引文件内容）。
///
/// # Errors
/// 循环包含、被引文件打不开或读取失败时返回 `Error`。
fn expand_includes_recursive(
    text: &str,
    base_dir: &str,
    stack: &mut Vec<PathBuf>,
    out: &mut String,
) -> Result<()> {
    // 按行扫描并维护「当前所在代码块」状态：只有块外且形如顶层 %include
    // 的行才会被替换成被包含文件的展开结果，其余行原样追加到 out。
    let mut block = IncludeBlock::None;
    let bytes = text.as_bytes();
    let mut pos = 0usize;
    let n = text.len();
    while pos < n {
        let nl = bytes[pos..]
            .iter()
            .position(|&b| b == b'\n')
            .map(|rel| pos + rel);
        let (line, next_pos) = match nl {
            Some(found) => (&text[pos..found], found + 1),
            None => (&text[pos..], n),
        };
        let has_nl = nl.is_some();
        // 首尾空白裁剪（尾部含 \r）
        let mut s = 0usize;
        let line_bytes = line.as_bytes();
        while s < line_bytes.len() && (line_bytes[s] == b' ' || line_bytes[s] == b'\t') {
            s += 1;
        }
        let mut e = line.len();
        while e > s
            && (line_bytes[e - 1] == b' '
                || line_bytes[e - 1] == b'\t'
                || line_bytes[e - 1] == b'\r')
        {
            e -= 1;
        }
        // 段标记状态机：%epilogue / %main 遇到下一个「行首是 %」的行才结束，
        // 其余成对标记（%code / %endcode 等）靠各自的结束行收尾。
        let trimmed = &line[s..e];
        if block == IncludeBlock::Epilogue
            && !trimmed.is_empty()
            && trimmed.as_bytes()[0] == b'%'
        {
            block = IncludeBlock::None;
        }
        if block == IncludeBlock::None {
            if trimmed == "%code" {
                block = IncludeBlock::Code;
            } else if trimmed == "%postlex" {
                block = IncludeBlock::PostLex;
            } else if trimmed == "%posttokens" {
                block = IncludeBlock::PostTokens;
            } else if trimmed == "%class_body" {
                block = IncludeBlock::ClassBody;
            } else if trimmed == "%epilogue" || trimmed == "%main" {
                block = IncludeBlock::Epilogue;
            }
        } else if (block == IncludeBlock::Code && trimmed == "%endcode")
            || (block == IncludeBlock::PostLex && trimmed == "%endpostlex")
            || (block == IncludeBlock::ClassBody && trimmed == "%endbody")
            || (block == IncludeBlock::PostTokens && trimmed == "%endposttokens")
        {
            block = IncludeBlock::None;
        }
        if block == IncludeBlock::None {
            if let Some(inc_path) = parse_top_level_include(line) {
                // 相对路径按包含它的文件所在目录解析；规范化后做防环检测，
                // 再递归展开被包含文件（其相对路径基准换成该文件自己的目录）。
                let mut resolved = PathBuf::from(&inc_path);
                if resolved.is_relative() {
                    let base = if base_dir.is_empty() {
                        std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
                    } else {
                        PathBuf::from(base_dir)
                    };
                    resolved = lexically_normal(&base.join(&resolved));
                } else {
                    resolved = lexically_normal(&resolved);
                }
                // 循环包含检测：能规范化就规范化（与 C++ canonical 一致）
                let key =
                    fs::canonicalize(&resolved).map(strip_verbatim).unwrap_or_else(|_| resolved.clone());
                if stack.contains(&key) {
                    return Err(Error::new(
                        format!("%include 循环包含: {}", resolved.to_string_lossy()),
                        0,
                    ));
                }
                let included = match fs::read(&resolved) {
                    Ok(bytes) => bytes,
                    Err(_) => {
                        return Err(Error::new(
                            format!("%include 的文件打不开: {}", resolved.to_string_lossy()),
                            0,
                        ));
                    }
                };
                let included = String::from_utf8_lossy(&included).into_owned();
                let parent = resolved
                    .parent()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_default();
                stack.push(key);
                let expanded = expand_includes_recursive(&included, &parent, stack, out);
                if expanded.is_err() {
                    return expanded;
                }
                stack.pop();
                pos = next_pos;
                continue;
            }
        }
        out.push_str(line);
        if has_nl {
            out.push('\n');
        }
        pos = next_pos;
    }
    Ok(())
}

/// .gram 文法的完整加载入口（对应 C++ `GrammarLoader` 的静态方法）。
pub struct GrammarLoader;

impl GrammarLoader {
    /// 解析文法文本（无条件变量；`include "…"` 的相对路径按当前工作目录算）。
    ///
    /// # Errors
    /// 条件编译、CSV 词表展开或文法语法有误时返回 `Error`。
    pub fn load_grammar_text(text: &str) -> Result<GrammarConfig> {
        Self::load_grammar_text_with_defines(text, &DefineMap::new())
    }

    /// 解析文法文本（带条件变量）。
    ///
    /// # Errors
    /// 条件编译、CSV 词表展开或文法语法有误时返回 `Error`。
    pub fn load_grammar_text_with_defines(
        text: &str,
        defines: &DefineMap,
    ) -> Result<GrammarConfig> {
        // 没有文件上下文：`include "…"` 的相对路径按当前工作目录算。
        Self::parse_grammar(text, defines, "", "")
    }

    /// 文法的完整加载管线：条件编译预处理 → %token include 展开 → 语法解析。
    ///
    /// * `text`：.gram 原文。
    /// * `defines`：条件编译变量表（`--define` 的结果）。
    /// * `base_dir`：文法文件所在目录（`%token include "csv"` 与段标记上的
    ///   `include "…"` 相对路径按它解析；可为空）。
    /// * `gram_path`：`--grammar-file` 的路径原文（只用于报错；可为空）。
    ///
    /// # Errors
    /// 预处理、CSV 词表展开或文法解析任一步失败时返回带行号的 `Error`。
    pub fn parse_grammar(
        text: &str,
        defines: &DefineMap,
        base_dir: &str,
        gram_path: &str,
    ) -> Result<GrammarConfig> {
        // 条件编译在解析之前做：预处理层负责丢掉条件为假的整行，并把行号映射
        // 交给解析器，这样报错行号始终指向原文件。没有 %if 系列指令时这里是
        // 恒等变换（文本按原样返回），产物与从前逐字节一致。
        let processed = Preprocessor::run(text, defines)?;
        // %token NAME include "csv" 展开：Preprocessor 之后做，让 %if 假分支
        // 里的 include 不读 CSV；唯一性检查也走全量扫描（与「先展开后到」的
        // 顺序无关）。展开阶段再生成一份「预处理后行号 -> 原文件行号」的映射，
        // 把 Preprocessor 的映射与 TokenDict 的映射合成到 GramParser 用的那张表。
        let dict_expanded = TokenDict::expand(&processed.text, base_dir, gram_path)?;
        // 合成行号映射：TokenDict 没展开 → 直接用 Preprocessor 的；展开了若干
        // → 处理后第 N 行仍然对应原文件同一行（展开发生在原 include 行的内部，
        // 处理后行数与原行数逐行对应），所以最终映射就是 Preprocessor 的映射
        // 套到展开后文本上。
        let combined_line_map: Vec<usize> = if processed.line_map.is_empty() {
            Vec::new()
        } else {
            // dict_expanded.line_map[k] = 展开后第 k+1 行 → 处理前行号；
            // 再用 processed.line_map[处理前行号 - 1] = 原文件行号。
            dict_expanded
                .line_map
                .iter()
                .map(|&processed_line| {
                    processed_line
                        .checked_sub(1)
                        .and_then(|index| processed.line_map.get(index).copied())
                        .unwrap_or(0)
                })
                .collect()
        };
        let source = dict_expanded.text;
        // 容忍记事本等工具写出的 UTF-8 BOM
        let source = source.strip_prefix('\u{FEFF}').unwrap_or(&source);
        let line_map = if combined_line_map.is_empty() {
            processed.line_map
        } else {
            combined_line_map
        };
        GramParser::new(source, line_map, base_dir).parse()
    }

    /// 读取并解析文法文件（无条件变量）。
    ///
    /// # Errors
    /// 文件打不开，或文件级 include、条件编译、CSV 词表、文法解析失败时返回 `Error`。
    pub fn load_grammar_file(path: &str) -> Result<GrammarConfig> {
        Self::load_grammar_file_with_defines(path, &DefineMap::new())
    }

    /// 读取并解析文法文件（带条件变量）。
    ///
    /// 文件级 `%include "…"` 在这里展开（递归、防环、相对路径按包含文件所在
    /// 目录解析，仅展开顶层 include）；段标记上的 `include "…"` 与 %copy
    /// 一样，相对路径以文法文件所在目录为基准。
    ///
    /// # Errors
    /// 文件打不开，或文件级 include、条件编译、CSV 词表、文法解析失败时返回 `Error`。
    pub fn load_grammar_file_with_defines(
        path: &str,
        defines: &DefineMap,
    ) -> Result<GrammarConfig> {
        let content = fs::read(path)
            .map_err(|_| Error::new(format!("无法打开文法文件: {}", path), 0))?;
        let content = String::from_utf8_lossy(&content).into_owned();
        // 文件级 %include：把被引 .gram 的内容内联进来
        let content = {
            let self_key =
                fs::canonicalize(path).map(strip_verbatim).unwrap_or_else(|_| PathBuf::from(path));
            let mut include_stack = vec![self_key];
            let base_dir = Path::new(path)
                .parent()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            let mut expanded = String::new();
            expand_includes_recursive(&content, &base_dir, &mut include_stack, &mut expanded)?;
            expanded
        };
        // 段标记上的 `include "…"` 与 %copy 一样，相对路径以文法文件所在目录为基准
        let base = Path::new(path)
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut config = Self::parse_grammar(&content, defines, &base, path)?;
        for copy in &mut config.copies {
            if !copy.path.is_empty() && Path::new(&copy.path).is_relative() {
                let base_path = if base.is_empty() {
                    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
                } else {
                    PathBuf::from(&base)
                };
                copy.path = lexically_normal(&base_path.join(&copy.path))
                    .to_string_lossy()
                    .into_owned();
            }
        }
        Ok(config)
    }

    /// 内置的缺省文法文本（`--grammar-file` 缺省时用）。
    pub fn default_load_text() -> String {
        crate::utils::load_template("c99_default_grammar.gram").as_str().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;

    /// 建一个临时目录，返回目录路径。
    fn make_temp_dir(name: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!(
            "hareparse_loader_api_{}_{}",
            std::process::id(),
            name
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("临时目录创建失败");
        dir
    }

    #[test]
    /// 测试：`parse_grammar` 的完整管线产出含正确开始符的配置。
    fn parse_grammar_完整管线() {
        let config = GrammarLoader::parse_grammar(
            "%mode lalr\n%token A \"a\"\n%start s\ns := A { $$ = $1; } ;\n",
            &DefineMap::new(),
            "",
            "",
        )
        .expect("解析失败");
        assert_eq!(config.grammar.start, "s");
    }

    #[test]
    fn 条件编译假分支里的_include_不触发_csv_读取() {
        let dir = make_temp_dir("cond");
        let text = "%mode lalr\n%if UNSET\n%token A include \"no.csv\"\n%endif\n%token B \"b\"\n%start s\ns := B { $$ = $1; } ;\n";
        let config = GrammarLoader::parse_grammar(
            text,
            &DefineMap::new(),
            dir.to_str().expect("路径非法"),
            "",
        )
        .expect("解析失败");
        assert_eq!(config.grammar.start, "s");
    }

    #[test]
    fn 文件级_include_递归内联与循环检测() {
        let dir = make_temp_dir("incl");
        let main_gram = dir.join("main.gram");
        let part_gram = dir.join("part.gram");
        fs::write(&part_gram, "%token A \"a\"\n").expect("写文件失败");
        fs::write(
            &main_gram,
            "%mode lalr\n%start s\n%include \"part.gram\"\ns := A { $$ = $1; } ;\n",
        )
        .expect("写文件失败");
        let config = GrammarLoader::load_grammar_file(main_gram.to_str().expect("路径非法"))
            .expect("解析失败");
        assert_eq!(config.grammar.start, "s");

        // 循环包含：main 引 part，part 又引 main
        fs::write(&part_gram, "%include \"main.gram\"\n").expect("写文件失败");
        let error = GrammarLoader::load_grammar_file(main_gram.to_str().expect("路径非法"))
            .expect_err("应当报错");
        assert!(error.message.contains("%include 循环包含"));
    }

    #[test]
    /// 测试：文件不存在时给出固定格式的错误与行号 0。
    fn load_grammar_file_缺文件报错格式() {
        let error = GrammarLoader::load_grammar_file("no_such_file.gram").expect_err("应当报错");
        assert_eq!(error.message, "无法打开文法文件: no_such_file.gram");
        assert_eq!(error.line, 0);
    }

    #[test]
    fn 文法解析错误行号指向原文件() {
        // 条件编译丢掉前 3 行后，错误行应指回原文件第 6 行
        let text = "%if X\n%token Q \"q\"\n%endif\n%mode lalr\n%start s\ns := MISSING { $$ = $1; } ;\n";
        let error = GrammarLoader::load_grammar_text(text).expect_err("应当报错");
        assert_eq!(error.line, 6);
    }

    #[test]
    /// 测试：行首 `%include` 指令的形态识别（含引号写法与干扰项）。
    fn parse_top_level_include_形态() {
        assert_eq!(
            parse_top_level_include("%include \"a.gram\""),
            Some("a.gram".to_string())
        );
        assert_eq!(
            parse_top_level_include("  %include='b.gram'  "),
            Some("b.gram".to_string())
        );
        assert_eq!(parse_top_level_include("%include \"a.gram\" x"), None);
        assert_eq!(parse_top_level_include("%includea \"a.gram\""), None);
        assert_eq!(parse_top_level_include("%include \"\""), None);
        // 代码块内不算——这个函数只认行本身
        assert_eq!(parse_top_level_include("x = %include \"a.gram\""), None);
    }

    #[test]
    /// 测试：路径按词法规则消解 `.` 与 `..` 段。
    fn lexically_normal_消解点段() {
        assert_eq!(lexically_normal(Path::new("a/b/./c")), PathBuf::from("a/b/c"));
        assert_eq!(lexically_normal(Path::new("a/b/../c")), PathBuf::from("a/c"));
        assert_eq!(lexically_normal(Path::new("../a")), PathBuf::from("../a"));
        assert_eq!(
            lexically_normal(Path::new("D:/x/../y/z")),
            PathBuf::from("D:/y/z")
        );
    }
}

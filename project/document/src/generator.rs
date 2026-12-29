//! 文档生成核心逻辑：配置校验、模板渲染、片段替换与同步检查。

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::path::{Component, Path, PathBuf};

use crate::json::{self, Json};

/// 默认配置文件路径，相对仓库根目录。
pub const DEFAULT_CONFIG: &str = "project/document/documentation.json";

/// 整篇生成时写入的来源注释。
pub const GENERATED_STAMP: &str = "<!-- 由 project/document/generate.py 生成；请修改配置或模板。 -->\n\n";

/// 生成器错误，携带可直接展示给用户的中文描述。
#[derive(Debug)]
pub struct Error(pub String);

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Error(error.to_string())
    }
}

/// 根据可执行文件位置定位仓库根目录。
///
/// 优先使用编译期记录的清单路径，二进制被移走时从可执行文件所在目录向上查找。
///
/// # Errors
///
/// 找不到合法的仓库根目录时返回错误。
pub fn repository_root() -> Result<PathBuf, Error> {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    if let Some(root) = manifest_dir.ancestors().nth(2) {
        if root.join("project/document/Cargo.toml").is_file() {
            return canonicalize_like_python(root);
        }
    }
    let exe = std::env::current_exe()?;
    for ancestor in exe.ancestors() {
        if ancestor.join("project/document/Cargo.toml").is_file() {
            return canonicalize_like_python(ancestor);
        }
    }
    Err(Error("无法定位仓库根目录".to_string()))
}

/// 解析仓库内的路径，拒绝仓库外路径及符号链接逃逸。
///
/// # Errors
///
/// 路径为空、类型错误、越出仓库范围或文件系统访问失败时返回错误。
pub fn repository_path(root: &Path, value: &Json) -> Result<PathBuf, Error> {
    let text = match value.as_str() {
        Some(text) if !text.is_empty() => text,
        _ => return Err(Error("路径必须是非空字符串".to_string())),
    };
    let root_canon = canonicalize_like_python(root)?;
    let joined = if Path::new(text).is_absolute() {
        PathBuf::from(text)
    } else {
        root_canon.join(text)
    };
    let resolved = canonicalize_like_python(&normalize_lexical(&joined))?;
    if !resolved.starts_with(&root_canon) {
        return Err(Error(format!("路径超出仓库范围：{}", text)));
    }
    Ok(resolved)
}

/// 词法规范化路径中的 `.` 与 `..`，不改变符号链接语义。
fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => out.push(prefix.as_os_str()),
            Component::RootDir => out.push(Component::RootDir.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                }
            }
            Component::Normal(name) => out.push(name),
        }
    }
    out
}

/// 类似 Python `Path.resolve()`：解析已存在部分的符号链接，并规范化剩余部分。
fn canonicalize_like_python(path: &Path) -> Result<PathBuf, Error> {
    if let Ok(canonical) = fs::canonicalize(path) {
        return Ok(canonical);
    }
    let mut cursor = path.to_path_buf();
    let mut suffix = Vec::new();
    loop {
        if let Ok(canonical) = fs::canonicalize(&cursor) {
            let mut result = canonical;
            for part in suffix.iter().rev() {
                result.push(part);
            }
            return Ok(result);
        }
        match cursor.components().next_back() {
            Some(Component::Normal(name)) => {
                suffix.push(name.to_os_string());
                if !cursor.pop() {
                    break;
                }
            }
            _ => break,
        }
    }
    Err(Error(format!("无法解析路径：{}", path.display())))
}

/// 读取 UTF-8 文件，去除开头 BOM 并统一换行为 LF，与 Python 的通用换行一致。
///
/// # Errors
///
/// 文件不存在或不是合法 UTF-8 时返回错误。
pub fn read_text(path: &Path) -> Result<String, Error> {
    let bytes = fs::read(path)?;
    let text = String::from_utf8(bytes)
        .map_err(|_| Error(format!("文件不是有效的 UTF-8 文本：{}", path.display())))?;
    let without_bom = text.strip_prefix('\u{feff}').unwrap_or(&text);
    Ok(without_bom.replace("\r\n", "\n").replace('\r', "\n"))
}

/// 返回 Python `Path.suffix` 语义下的扩展名。
fn python_suffix(path: &Path) -> String {
    let name = match path.file_name().and_then(|name| name.to_str()) {
        Some(name) => name,
        None => return String::new(),
    };
    match name.rfind('.') {
        Some(index) if index > 0 && index + 1 < name.len() => name[index..].to_string(),
        _ => String::new(),
    }
}

/// 计算从输出文件所在目录回到仓库根目录的相对链接前缀。
fn relative_root_prefix(root: &Path, output_parent: &Path) -> Result<String, Error> {
    let root_parts: Vec<String> = root
        .components()
        .filter_map(|c| match c {
            Component::Normal(name) => name.to_str().map(str::to_string),
            _ => None,
        })
        .collect();
    let out_parts: Vec<String> = output_parent
        .components()
        .filter_map(|c| match c {
            Component::Normal(name) => name.to_str().map(str::to_string),
            _ => None,
        })
        .collect();
    let common = root_parts
        .iter()
        .zip(out_parts.iter())
        .take_while(|(a, b)| a == b)
        .count();
    let mut parts = Vec::new();
    for _ in common..out_parts.len() {
        parts.push("..".to_string());
    }
    for part in root_parts.iter().skip(common) {
        parts.push(part.clone());
    }
    if parts.is_empty() {
        Ok(String::new())
    } else {
        Ok(format!("{}/", parts.join("/")))
    }
}

fn is_placeholder_space(ch: char) -> bool {
    ch.is_whitespace() || ('\u{001c}'..='\u{001f}').contains(&ch)
}

fn skip_placeholder_space(text: &str, mut pos: usize) -> usize {
    while let Some(ch) = text[pos..].chars().next() {
        if is_placeholder_space(ch) {
            pos += ch.len_utf8();
        } else {
            break;
        }
    }
    pos
}

fn is_ident_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_'
}

fn is_ident_part(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// 单次替换 `{{字段名}}` 占位符；缺失字段报错，字段内容不二次展开。
///
/// # Errors
///
/// 模板中存在未提供值的字段时返回缺失字段列表。
pub fn render(template: &str, values: &BTreeMap<String, String>) -> Result<String, Error> {
    let bytes = template.as_bytes();
    let mut result = String::with_capacity(template.len());
    let mut missing = BTreeSet::new();
    let mut pos = 0;
    while pos < bytes.len() {
        if bytes[pos] == b'{' && bytes.get(pos + 1) == Some(&b'{') {
            let name_start = skip_placeholder_space(template, pos + 2);
            let mut name_end = name_start;
            if matches!(bytes.get(name_start), Some(&b) if is_ident_start(b)) {
                name_end += 1;
                while matches!(bytes.get(name_end), Some(&b) if is_ident_part(b)) {
                    name_end += 1;
                }
                let after = skip_placeholder_space(template, name_end);
                if template[after..].starts_with("}}") {
                    let name = &template[name_start..name_end];
                    match values.get(name) {
                        Some(value) => result.push_str(value),
                        None => {
                            missing.insert(name.to_string());
                        }
                    }
                    pos = after + 2;
                    continue;
                }
            }
        }
        match template[pos..].chars().next() {
            Some(ch) => {
                result.push(ch);
                pos += ch.len_utf8();
            }
            None => break,
        }
    }
    if !missing.is_empty() {
        return Err(Error(format!(
            "模板缺少字段：{}",
            missing.into_iter().collect::<Vec<_>>().join(", ")
        )));
    }
    let trimmed = result.trim_end_matches(is_placeholder_space);
    let mut output = String::with_capacity(trimmed.len() + 1);
    output.push_str(trimmed);
    output.push('\n');
    Ok(output)
}

/// 替换文档中唯一的受管理片段，保留标记外的手写内容。
///
/// # Errors
///
/// 片段名称非法，或 start/end 标记数量不是各一个、顺序错误时返回错误。
pub fn replace_block(document: &str, block: &Json, content: &str) -> Result<String, Error> {
    let name = match block.as_str() {
        Some(name) if name.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
            && name
                .as_bytes()
                .iter()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-') =>
        {
            name
        }
        _ => return Err(Error(format!("无效片段名称：{}", block.to_display_string()))),
    };
    let start = format!("<!-- docgen:{}:start -->", name);
    let end = format!("<!-- docgen:{}:end -->", name);
    if document.matches(&start).count() != 1 || document.matches(&end).count() != 1 {
        return Err(Error(format!(
            "片段 {} 必须有且仅有一对 start/end 标记",
            name
        )));
    }
    let first = match document.find(&start) {
        Some(index) => index,
        None => {
            return Err(Error(format!(
                "片段 {} 必须有且仅有一对 start/end 标记",
                name
            )))
        }
    };
    let last = match document.find(&end) {
        Some(index) => index,
        None => {
            return Err(Error(format!(
                "片段 {} 必须有且仅有一对 start/end 标记",
                name
            )))
        }
    };
    if first >= last {
        return Err(Error(format!("片段 {} 的标记顺序错误", name)));
    }
    let mut output = String::new();
    output.push_str(&document[..first]);
    output.push_str(&start);
    output.push('\n');
    output.push_str(content);
    output.push_str(&end);
    output.push_str(&document[last + end.len()..]);
    Ok(output)
}

/// 先校验并渲染全部任务，再按结果同步文档；检查模式不写文件。
///
/// # Errors
///
/// 配置结构、路径、模板字段、片段标记或文件访问出错时返回错误，且不会写入任何文件。
pub fn generate(root: &Path, config_path: &Path, check: bool) -> Result<i32, Error> {
    let config = json::parse(&read_text(config_path)?).map_err(Error)?;
    let config_map = match config.as_object() {
        Some(map) => map,
        None => return Err(Error("配置顶层必须是对象".to_string())),
    };
    let empty_object = Json::Object(BTreeMap::new());
    let common_map = match config_map.get("values") {
        None => None,
        Some(Json::Object(map)) => Some(map),
        Some(_) => {
            return Err(Error("配置需要 values 对象和非空 documents 数组".to_string()))
        }
    };
    let documents = match config_map.get("documents").and_then(Json::as_array) {
        Some(list) if !list.is_empty() => list,
        _ => return Err(Error("配置需要 values 对象和非空 documents 数组".to_string())),
    };

    let mut pending: Vec<(PathBuf, String)> = Vec::new();
    let mut claimed: BTreeSet<(PathBuf, Option<String>)> = BTreeSet::new();

    for entry in documents {
        let entry_map = match entry.as_object() {
            Some(map) => map,
            None => return Err(Error("documents 中的任务必须是对象".to_string())),
        };
        let template_value = entry_map
            .get("template")
            .ok_or_else(|| Error("任务缺少 template 字段".to_string()))?;
        let output_value = entry_map
            .get("output")
            .ok_or_else(|| Error("任务缺少 output 字段".to_string()))?;
        let template = repository_path(root, template_value)?;
        let output = repository_path(root, output_value)?;
        if python_suffix(&output) != ".md" {
            return Err(Error(format!("输出必须是 Markdown 文件：{}", output.display())));
        }
        let local = entry_map.get("values").unwrap_or(&empty_object);
        let local_map = match local.as_object() {
            Some(map) => map,
            None => return Err(Error("任务的 values 必须是对象".to_string())),
        };

        let mut values = BTreeMap::new();
        let mut all_values: Vec<(&str, &Json)> = Vec::new();
        if let Some(map) = common_map {
            for (key, value) in map {
                all_values.push((key.as_str(), value));
            }
        }
        for (key, value) in local_map {
            if let Some(pos) = all_values.iter().position(|(k, _)| *k == key.as_str()) {
                all_values[pos].1 = value;
            } else {
                all_values.push((key.as_str(), value));
            }
        }
        for (key, value) in all_values {
            match value.as_str() {
                Some(text) => {
                    values.insert(key.to_string(), text.to_string());
                }
                None => return Err(Error("模板字段名和字段值必须都是字符串".to_string())),
            }
        }
        let repo = relative_root_prefix(root, output.parent().unwrap_or(root))?;
        values.insert("repo".to_string(), repo);

        let block = match entry_map.get("block") {
            Some(Json::Null) | None => None,
            Some(value) => Some(value),
        };
        let claim = block.map(Json::to_json_string);
        let conflicts = claimed.contains(&(output.clone(), claim.clone()))
            || claimed.contains(&(output.clone(), None))
            || (claim.is_none() && pending.iter().any(|(path, _)| path == &output));
        if conflicts {
            return Err(Error(format!(
                "重复或冲突的输出任务：{}",
                output_value.to_display_string()
            )));
        }
        claimed.insert((output.clone(), claim));

        let mut content = render(&read_text(&template)?, &values)?;
        match block {
            Some(block_value) => {
                let document = match pending.iter().find(|(path, _)| path == &output) {
                    Some((_, text)) => text.clone(),
                    None => read_text(&output)?,
                };
                content = replace_block(&document, block_value, &content)?;
            }
            None => {
                content = format!("{}{}", GENERATED_STAMP, content);
            }
        }
        match pending.iter_mut().find(|(path, _)| path == &output) {
            Some((_, slot)) => *slot = content,
            None => pending.push((output, content)),
        }
    }

    let mut outdated = false;
    for (output, content) in &pending {
        if output.exists() && read_text(output)? == *content {
            continue;
        }
        outdated = true;
        if !check {
            if let Some(parent) = output.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(output, content)?;
        }
        let relative = output
            .strip_prefix(root)
            .unwrap_or(output)
            .to_string_lossy()
            .replace('\\', "/");
        println!("{}：{}", if check { "过期" } else { "已生成" }, relative);
    }
    if !outdated {
        println!("文档已同步。");
    }
    Ok(if check && outdated { 1 } else { 0 })
}

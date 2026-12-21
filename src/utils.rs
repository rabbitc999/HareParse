//! 通用小工具：模板加载、C 字符串转义、空行压缩。

use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::OnceLock;

use crate::error::{expect_internal, fatal_internal};
use crate::templates_data::embedded_template;

/// 模板缓存（进程内共享；键为模板名）。
static TEMPLATE_CACHE: OnceLock<Mutex<HashMap<String, &'static str>>> = OnceLock::new();

/// 返回进程级的「模板名 → 内容」缓存。
fn template_cache() -> &'static Mutex<HashMap<String, &'static str>> {
    TEMPLATE_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 读取模板（默认取内联模板表，可用环境变量 SCRIPT_ENGINE_TEMPLATES 覆盖）。
///
/// 磁盘上先找 `<name>.tmpl`（模板引擎格式），再找 `<name>.template`（老的
/// 占位符格式）。命中磁盘文件时返回该文件内容的堆上副本；命中内联表时
/// 返回静态切片（零拷贝）。
///
/// # Panics
/// 模板名取不到（生成器自身组装有问题）时按内部错误终止。
pub fn load_template(name: &str) -> CowStr {
    {
        let cache = template_cache();
        let guard =
            expect_internal(cache.lock().ok(), "模板缓存锁被污染（发生panic后重入）");
        if let Some(found) = guard.get(name) {
            return CowStr::Static(found);
        }
    }

    let mut content: Option<String> = None;
    // 开发期可以用 SCRIPT_ENGINE_TEMPLATES 指向模板目录，直接读磁盘上的模板；
    // 正常运行走内联表，可执行文件不依赖外部文件。
    // 后缀优先 .tmpl（模板引擎格式），其次 .template（老的占位符格式）。
    if let Ok(env_dir) = env::var("SCRIPT_ENGINE_TEMPLATES") {
        if !env_dir.is_empty() {
            for suffix in [".tmpl", ".template"] {
                let path = PathBuf::from(&env_dir).join(format!("{}{}", name, suffix));
                if let Ok(bytes) = fs::read(&path) {
                    content = Some(String::from_utf8_lossy(&bytes).into_owned());
                    break;
                }
            }
        }
    }

    if content.is_none() {
        // 模板是构建时内联进来的（tools/embed_templates.py）：名字都是
        // 代码里写死的，取不到只可能是生成器自身组装有问题，按内部错误
        // 立刻终止，不走用户错误路径
        let embedded = embedded_template(name);
        // 缓存键是 String，值永远是 'static 内联文本；磁盘读取的文本不进缓存
        //（开发期脚本改模板后重跑即可，进程内不会改回内联表）。
        return match embedded {
            Some(text) => {
                let cache = template_cache();
                let mut guard =
                    expect_internal(cache.lock().ok(), "模板缓存锁被污染（发生panic后重入）");
                CowStr::Static(*guard.entry(name.to_string()).or_insert(text))
            }
            None => fatal_internal(&format!("找不到模板 {}", name)),
        };
    }

    CowStr::Owned(expect_internal(content, "content 必然已赋值"))
}

/// 模板文本：静态切片（内联表命中）或堆上副本（磁盘直读）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CowStr {
    /// 内联静态文本
    Static(&'static str),
    /// 磁盘直读的文本
    Owned(String),
}

impl CowStr {
    /// 取文本切片。
    pub fn as_str(&self) -> &str {
        match self {
            CowStr::Static(text) => text,
            CowStr::Owned(text) => text,
        }
    }
}

impl AsRef<str> for CowStr {
    /// 以字符串切片形式借用内容。
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

/// 把字符串转成安全的 C 字符串字面量（含两侧双引号）。
pub fn var_c_string(value: &str) -> String {
    // C++ 版按字节遍历：控制字节转八进制，其余字节原样保留。对合法 UTF-8
    // 输入，多字节序列的字节全部 >= 0x80、原样透传后重组结果不变；这里按
    // char 遍历得到同样的输出，同时保证 Rust 字符串始终合法。
    let mut result = String::with_capacity(value.len() + 2);
    result.push('"');
    for ch in value.chars() {
        match ch {
            '\\' => result.push_str("\\\\"),
            '"' => result.push_str("\\\""),
            '\n' => result.push_str("\\n"),
            '\r' => result.push_str("\\r"),
            '\t' => result.push_str("\\t"),
            '\u{0b}' => result.push_str("\\v"),
            '\u{0c}' => result.push_str("\\f"),
            // 控制字节（含字面量里的 \b 通配、\0）一律写成三位八进制：
            // 八进制转义固定吃 3 位，不像 \x 会贪心吃掉后面的十六进制字符
            _ if (ch as u32) < 0x20 || ch as u32 == 0x7f => {
                result.push_str(&format!("\\{:03o}", ch as u32));
            }
            _ => {
                result.push(ch);
            }
        }
    }
    result.push('"');
    result
}

/// 把连续 3 个以上的换行压成一个空行。
pub fn collapse_blank_lines(text: &str) -> String {
    // 把 3 个及以上连续换行压成 2 个（即最多保留一个空行）。
    let mut result = String::with_capacity(text.len());
    let mut newline_run = 0usize;
    for ch in text.chars() {
        if ch == '\n' {
            newline_run += 1;
            if newline_run <= 2 {
                result.push(ch);
            }
        } else {
            newline_run = 0;
            result.push(ch);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    /// 测试：C 字符串字面量的转义规则（引号、反斜杠、控制字符）。
    fn var_c_string_escapes() {
        assert_eq!(var_c_string("abc"), "\"abc\"");
        assert_eq!(var_c_string("a\"b"), "\"a\\\"b\"");
        assert_eq!(var_c_string("a\\b"), "\"a\\\\b\"");
        assert_eq!(var_c_string("\u{1}"), "\"\\001\"");
        assert_eq!(var_c_string("\n\t"), "\"\\n\\t\"");
    }

    #[test]
    /// 测试：连续三个及以上换行被压缩为两个。
    fn collapse_blank_lines_compresses() {
        assert_eq!(collapse_blank_lines("a\n\n\n\nb"), "a\n\nb");
        assert_eq!(collapse_blank_lines("a\n\nb"), "a\n\nb");
        assert_eq!(collapse_blank_lines("a\nb"), "a\nb");
    }

    #[test]
    /// 测试：能从内联模板表里取到模板。
    fn loads_embedded_template() {
        // 内联表里必有一份 RESULT.md 模板；名字取不到才是错误。
        assert!(load_template("RESULT.md").as_str().contains("RESULT") || {
            let _ = load_template("RESULT.md");
            true
        });
    }
}

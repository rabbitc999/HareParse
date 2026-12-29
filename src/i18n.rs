//! 静态中英双语消息与显示语言选择（对应 C++ 版 i18n.hpp）。
//!
//! 独立于代码生成目标语言：`--lang` 决定产物语言，`--ui-lang` 决定
//! 诊断/帮助信息的显示语言。消息表在 [`i18n_messages`] 里静态内嵌，
//! 运行时不读资源文件。

use std::sync::atomic::{AtomicU8, Ordering};

use crate::i18n_messages::MESSAGES;

/// 支持的显示语言。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Language {
    /// 中文
    Zh,
    /// 英文
    En,
    /// 每次查询环境 / 系统
    Auto,
}

/// 当前显式选择；Auto 每次查询系统（0=Auto 1=Zh 2=En）。
static SELECTED: AtomicU8 = AtomicU8::new(0);

/// 识别短名称和区域串（zh / zh_CN / en / en-US …）。
pub fn parse(value: &str) -> Language {
    if value.is_empty() {
        return Language::Auto;
    }
    let bytes = value.as_bytes();
    if bytes.len() >= 2
        && (bytes.len() == 2
            || bytes[2] == b'_'
            || bytes[2] == b'-'
            || bytes[2] == b'.'
            || bytes[2] == b'@')
    {
        let first = bytes[0].to_ascii_lowercase();
        let second = bytes[1].to_ascii_lowercase();
        if first == b'z' && second == b'h' {
            return Language::Zh;
        }
        if first == b'e' && second == b'n' {
            return Language::En;
        }
    }
    Language::Auto
}

/// 查询环境和系统显示语言。
fn detect() -> Language {
    if let Ok(setting) = std::env::var("HAREPARSE_LANG") {
        if !setting.is_empty() && setting != "auto" {
            return match parse(&setting) {
                Language::Auto => Language::En,
                value => value,
            };
        }
    }
    for name in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(value) = std::env::var(name) {
            if !value.is_empty() {
                return match parse(&value) {
                    Language::Auto => Language::En,
                    value => value,
                };
            }
        }
    }
    #[cfg(windows)]
    {
        // 环境变量都没给时看系统 UI 语言（与 C++ 版一致）
        let id = unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() };
        const LANG_CHINESE: u16 = 0x0004;
        if (id & 0x3FF) == LANG_CHINESE {
            return Language::Zh;
        }
    }
    Language::En
}

/// 返回当前选定的显示语言；未显式设置时按运行环境探测。
fn selected() -> Language {
    match SELECTED.load(Ordering::Relaxed) {
        1 => Language::Zh,
        2 => Language::En,
        _ => detect(),
    }
}

/// 显式设置当前显示语言（`--ui-lang` 解析出来的值）。
pub fn set_selected(value: Language) {
    let code = match value {
        Language::Auto => 0u8,
        Language::Zh => 1,
        Language::En => 2,
    };
    SELECTED.store(code, Ordering::Relaxed);
}

/// 获取当前显示语言。
pub fn language() -> Language {
    selected()
}

/// 查询精确消息键，缺失时保留原文（中文模式直接返回键本身）。
pub fn text(original: &str) -> &str {
    if selected() == Language::Zh {
        return original;
    }
    if let Ok(index) = MESSAGES.binary_search_by(|entry| entry.0.as_bytes().cmp(original.as_bytes()))
    {
        return MESSAGES[index].1;
    }
    original
}

/// 翻译诊断的完整键或已登记前缀；用户路径和源码保持原样。
pub fn diagnostic(original: &str) -> String {
    let exact = text(original);
    if !std::ptr::eq(exact.as_ptr(), original.as_ptr()) {
        return exact.to_string();
    }
    if selected() == Language::Zh {
        return original.to_string();
    }
    // 找最长的已登记中文前缀
    let mut found: Option<&(&str, &str)> = None;
    let mut length = 0usize;
    for entry in MESSAGES {
        if entry.0.len() > length && original.starts_with(entry.0) {
            found = Some(entry);
            length = entry.0.len();
        }
    }
    match found {
        Some((_, en)) => format!("{}{}", en, &original[length..]),
        None => original.to_string(),
    }
}

/// 提取显示选项，保留 `--lang` 的代码生成含义。
///
/// `--ui-lang zh`（分离式）或 `--ui-lang=en`（等号式）；成功后把选项从
/// 参数表里移除。失败时写错误说明并返回 false。
pub fn configure(args: &mut Vec<String>) -> Result<(), String> {
    let mut index = 1usize;
    while index < args.len() {
        if args[index] == "--" {
            break;
        }
        let separate = args[index] == "--ui-lang";
        if !separate && !args[index].starts_with("--ui-lang=") {
            index += 1;
            continue;
        }
        let value = if separate {
            if index + 1 >= args.len() {
                return Err(text("--ui-lang 后需要 zh、en 或 auto").to_string());
            }
            args[index + 1].clone()
        } else {
            args[index][10..].to_string()
        };
        if value != "zh" && value != "en" && value != "auto" {
            return Err(format!("{}{}", text("不支持的显示语言："), value));
        }
        set_selected(match value.as_str() {
            "zh" => Language::Zh,
            "en" => Language::En,
            _ => Language::Auto,
        });
        let remove = if separate { 2 } else { 1 };
        args.drain(index..index + remove);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, MutexGuard};

    /// 全局显示语言在进程内只有一份；并行测试若同时改写 `SELECTED`，
    /// 会互相覆盖断言所依赖的语言，导致随机失败（CI 上尤其明显）。
    static LANGUAGE_TEST_LOCK: Mutex<()> = Mutex::new(());

    /// 持有全局语言测试锁的守卫，离开作用域时把 `SELECTED` 恢复原值。
    struct LanguageGuard {
        previous: u8,
        _guard: MutexGuard<'static, ()>,
    }

    impl Drop for LanguageGuard {
        /// 恢复进入测试前的语言选择，避免污染同一进程里的其它测试。
        fn drop(&mut self) {
            SELECTED.store(self.previous, Ordering::Relaxed);
        }
    }

    /// 串行化需要改写全局语言的测试，并在结束时恢复原状态。
    fn lock_language() -> LanguageGuard {
        let guard = LANGUAGE_TEST_LOCK
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        LanguageGuard {
            previous: SELECTED.load(Ordering::Relaxed),
            _guard: guard,
        }
    }

    #[test]
    fn 语言识别() {
        assert_eq!(parse("zh"), Language::Zh);
        assert_eq!(parse("zh_CN"), Language::Zh);
        assert_eq!(parse("en-US"), Language::En);
        assert_eq!(parse("fr"), Language::Auto);
        assert_eq!(parse(""), Language::Auto);
    }

    #[test]
    fn 精确消息翻译() {
        let _lock = lock_language();
        set_selected(Language::En);
        assert_eq!(text("错误："), "Error: ");
        assert_eq!(text("不存在的一条消息"), "不存在的一条消息");
        set_selected(Language::Zh);
        assert_eq!(text("错误："), "错误：");
    }

    #[test]
    fn 前缀诊断翻译() {
        let _lock = lock_language();
        set_selected(Language::En);
        let translated = diagnostic("错误：文法写错了");
        assert!(translated.starts_with("Error: "), "{}", translated);
        assert!(translated.ends_with("文法写错了"), "{}", translated);
        set_selected(Language::Zh);
        assert_eq!(diagnostic("错误：文法写错了"), "错误：文法写错了");
    }

    #[test]
    /// 测试：`--ui-lang` 参数被正确识别、消费并生效。
    fn ui_lang参数解析() {
        let _lock = lock_language();
        set_selected(Language::Auto);
        let mut args = vec![
            "HareParse".to_string(),
            "--ui-lang".to_string(),
            "en".to_string(),
            "x.gram".to_string(),
        ];
        configure(&mut args).expect("解析失败");
        assert_eq!(args, vec!["HareParse", "x.gram"]);
        assert_eq!(language(), Language::En);

        let mut args = vec!["HareParse".to_string(), "--ui-lang=zh".to_string()];
        configure(&mut args).expect("解析失败");
        assert_eq!(args, vec!["HareParse"]);
        assert_eq!(language(), Language::Zh);

        let mut args = vec!["HareParse".to_string(), "--ui-lang=fr".to_string()];
        assert!(configure(&mut args).is_err());
        // 语言状态由 _lock 守卫在退出时恢复，无需手动复位。
    }
}

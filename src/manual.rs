//! `HareParse man` 子命令：在终端里离线查询内嵌的手册。
//!
//! 对应 C++ `manual.cpp`。手册数据在构建期由 `tools/embed_manual.py` 生成到
//! [`crate::manual_data`]（正文用 `include_str!` 直接编进可执行文件），运行时
//! 不读仓库文件、也不依赖 Python。
//!
//! 输出在终端上带 ANSI 标题色、长文档走 `less -R` 分页；重定向到文件或管道时
//! 只写普通 UTF-8 文本。

use crate::i18n;
use crate::i18n::Language;
use crate::manual_data::{self, ManualEntry, ManualPage};
use std::io::{IsTerminal, Write};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

/// 把文本折成小写（只处理 ASCII，中文按原字节保留）。
fn lower(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.bytes() {
        out.push(ch.to_ascii_lowercase() as char);
    }
    out
}

/// 当前的界面语言短名（`zh` / `en`）。
fn language_tag() -> &'static str {
    match i18n::language() {
        Language::Zh => "zh",
        _ => "en",
    }
}

/// 解析 `--lang` 的取值（只认 `zh` / `en` / `auto`）。
fn parse_language(value: &str) -> Option<Language> {
    match lower(value).as_str() {
        "zh" => Some(Language::Zh),
        "en" => Some(Language::En),
        "auto" => Some(Language::Auto),
        _ => None,
    }
}

/// 按字节宽度给纯 ASCII 列补空格。
fn pad_to(text: &str, width: usize) -> String {
    if text.len() >= width {
        return text.to_string();
    }
    let mut out = String::with_capacity(width);
    out.push_str(text);
    out.push_str(&" ".repeat(width - text.len()));
    out
}

/// 去掉一段文本两端的空白（空格、制表符、回车）。
fn trim(text: &str) -> &str {
    text.trim_matches(|ch| ch == ' ' || ch == '\t' || ch == '\r')
}

/// 终端着色与分页；重定向时只写普通 UTF-8 文本。
///
/// 只在第一次调用 [`shell`] 时构造一次，进程退出时恢复 Windows 控制台模式。
struct Terminal {
    /// stdout 是不是终端
    terminal: bool,
    /// 是否输出 ANSI 颜色
    color: bool,
}

impl Terminal {
    /// 按终端能力启用 ANSI（Windows 打开虚拟终端处理），`NO_COLOR` 一律关色。
    fn new() -> Terminal {
        let terminal = std::io::stdout().is_terminal();
        #[cfg(windows)]
        let mut color = false;
        #[cfg(windows)]
        if terminal {
            if let Some(mode) = console_mode() {
                // 打开虚拟终端处理，转义序列才会被当成颜色而不是字面量
                color = set_console_mode(mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING);
            }
        }
        #[cfg(not(windows))]
        let color = terminal;
        let color = if std::env::var_os("NO_COLOR").is_some() { false } else { color };
        Terminal { terminal, color }
    }

    /// 标题加粗青色。
    fn title(&self, text: &str) -> String {
        if self.color {
            format!("\x1b[1;36m{text}\x1b[0m")
        } else {
            text.to_string()
        }
    }

    /// 次要信息用暗色。
    fn dim(&self, text: &str) -> String {
        if self.color {
            format!("\x1b[2m{text}\x1b[0m")
        } else {
            text.to_string()
        }
    }

    /// 输出文本；长文且 PATH 里有 less 时分页。
    fn print(&self, text: &str) {
        let mut pager = false;
        if self.terminal && text.bytes().filter(|byte| *byte == b'\n').count() > 24 {
            pager = pager_available();
        }
        if pager {
            if let Ok(mut child) = Command::new(pager_program())
                .arg("-R")
                .stdin(Stdio::piped())
                .spawn()
            {
                if let Some(mut stdin) = child.stdin.take() {
                    let _ = stdin.write_all(text.as_bytes());
                }
                let _ = child.wait();
                return;
            }
        }
        let mut out = std::io::stdout();
        let _ = out.write_all(text.as_bytes());
        let _ = out.flush();
    }
}

#[cfg(windows)]
const ENABLE_VIRTUAL_TERMINAL_PROCESSING: u32 = 0x0004;

/// 取当前 stdout 控制台模式（不是控制台时为 `None`）。
#[cfg(windows)]
fn console_mode() -> Option<u32> {
    use windows_sys::Win32::System::Console::{GetConsoleMode, GetStdHandle, STD_OUTPUT_HANDLE};
    let handle = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
    let mut mode = 0u32;
    if unsafe { GetConsoleMode(handle, &mut mode) } == 0 {
        return None;
    }
    Some(mode)
}

/// 设置 stdout 控制台模式。
#[cfg(windows)]
fn set_console_mode(mode: u32) -> bool {
    use windows_sys::Win32::System::Console::{SetConsoleMode, GetStdHandle, STD_OUTPUT_HANDLE};
    let handle = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
    (unsafe { SetConsoleMode(handle, mode) }) != 0
}

/// 分页程序名（Windows 上是 `less.exe`）。
fn pager_program() -> &'static str {
    if cfg!(windows) {
        "less.exe"
    } else {
        "less"
    }
}

/// PATH 里是否有分页程序。
fn pager_available() -> bool {
    let separator = if cfg!(windows) { ';' } else { ':' };
    let Ok(paths) = std::env::var("PATH") else { return false };
    for directory in paths.split(separator) {
        if directory.is_empty() {
            continue;
        }
        let mut candidate = directory.to_string();
        if !candidate.ends_with('/') && !candidate.ends_with('\\') {
            candidate.push('/');
        }
        candidate.push_str(pager_program());
        if std::fs::symlink_metadata(&candidate).is_ok() {
            return true;
        }
    }
    false
}

/// 进程内唯一的终端能力对象。
fn shell() -> &'static Terminal {
    static INSTANCE: OnceLock<Terminal> = OnceLock::new();
    INSTANCE.get_or_init(Terminal::new)
}

/// 转义成 JSON 字符串字面量（含首尾引号）。
fn json_string(text: &str) -> String {
    let mut bytes: Vec<u8> = Vec::with_capacity(text.len() + 2);
    bytes.push(b'"');
    for byte in text.bytes() {
        match byte {
            b'"' => bytes.extend_from_slice(b"\\\""),
            b'\\' => bytes.extend_from_slice(b"\\\\"),
            b'\n' => bytes.extend_from_slice(b"\\n"),
            b'\r' => bytes.extend_from_slice(b"\\r"),
            b'\t' => bytes.extend_from_slice(b"\\t"),
            other if other < 0x20 => {
                bytes.extend_from_slice(format!("\\u{other:04x}").as_bytes());
            }
            other => bytes.push(other),
        }
    }
    bytes.push(b'"');
    String::from_utf8_lossy(&bytes).into_owned()
}

/// 一条条目转成 JSON 对象。
fn json_entry(entry: &ManualEntry) -> String {
    format!(
        "{{\"name\":{},\"usage\":{},\"summary\":{},\"summaryEn\":{}}}",
        json_string(entry.name),
        json_string(entry.usage),
        json_string(entry.summary),
        json_string(entry.summary_en)
    )
}

/// 一批条目转成 JSON 数组。
fn json_entries(entries: &[ManualEntry]) -> String {
    let mut out = String::from("[");
    for (index, entry) in entries.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        out.push_str(&json_entry(entry));
    }
    out.push(']');
    out
}

/// 一页的元信息转成 JSON 对象。
fn json_page(page: &ManualPage) -> String {
    format!(
        "{{\"id\":{},\"stem\":{},\"file\":{},\"title\":{},\"titleEn\":{},\"summary\":{},\
         \"hasEnglish\":{}}}",
        json_string(page.id),
        json_string(page.stem),
        json_string(page.file),
        json_string(page.title),
        json_string(page.title_en),
        json_string(page.summary),
        if page.has_english { "true" } else { "false" }
    )
}

/// 该显示哪个标题：英文模式下优先取英文正文的一级标题。
fn page_title(page: &ManualPage, english: bool) -> &'static str {
    if english && !page.title_en.is_empty() {
        page.title_en
    } else {
        page.title
    }
}

/// JSON 文档头（未闭合，调用方接着写字段）。
fn json_head(kind: &str) -> String {
    format!(
        "{{\"schemaVersion\":1,\"kind\":{},\"language\":{}",
        json_string(kind),
        json_string(language_tag())
    )
}

/// 取一页的正文；没有对应正文时是空串。
fn page_body(page: &ManualPage, english: bool) -> &'static str {
    manual_data::page_body(page.file, english)
}

/// 按短编号 / 文件名 / 标题 / 文件名后缀找一页。
fn find_page(selector: &str) -> Option<usize> {
    let wanted = lower(selector);
    let mut best: Option<usize> = None;
    let mut best_rank = 0;
    for (index, page) in manual_data::PAGES.iter().enumerate() {
        let stem = lower(page.stem);
        let number = lower(page.id);
        let mut rank = 0;
        if wanted == stem || wanted == lower(page.file) {
            rank = 4;
        } else if !number.is_empty()
            && (wanted == number
                || (number.len() == 2
                    && number.as_bytes()[0] == b'0'
                    && wanted == number[1..]))
        {
            rank = 3;
        } else if wanted == lower(page.title) || wanted == lower(page.title_en) {
            rank = 2;
        } else if wanted.len() >= 3
            && stem.len() > wanted.len() + 1
            && stem.ends_with(&wanted)
            && stem.as_bytes()[stem.len() - wanted.len() - 1] == b'-'
        {
            rank = 1;
        }
        if rank > best_rank {
            best_rank = rank;
            best = Some(index);
        }
    }
    best
}

/// 在一批条目里按名字精确查找（不分大小写）。
fn find_entry(entries: &[ManualEntry], name: &str) -> Option<usize> {
    let wanted = lower(name);
    entries
        .iter()
        .position(|entry| wanted == lower(entry.name))
}

/// 取条目的说明；界面是英文而英文源缺失时回落到中文。
fn entry_summary(entry: &ManualEntry, english: bool) -> &str {
    if english && !entry.summary_en.is_empty() {
        entry.summary_en
    } else {
        entry.summary
    }
}

/// 把一句说明裁短到清单里放得下。
///
/// 先找第一个句号（中英文都认），找不到再按字节截断——截断时退到 UTF-8 字符
/// 边界，免得切出半个汉字；末尾补省略号。
fn brief(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_string();
    }
    let stops: [(&str, usize); 4] = [
        ("。", 3),
        ("；", 3),
        ("; ", 2),
        (". ", 2),
    ];
    for (marker, length) in stops {
        if let Some(at) = text.find(marker) {
            if at + length <= limit {
                return text[..at + length].to_string();
            }
        }
    }
    let bytes = text.as_bytes();
    let mut cut = limit;
    while cut > 0 && (bytes[cut] & 0xc0) == 0x80 {
        cut -= 1;
    }
    format!("{}…", &text[..cut])
}

/// 名字列的对齐宽度（按条目里最长的名字算）。
fn name_width(entries: &[ManualEntry]) -> usize {
    let mut width = 0usize;
    for entry in entries {
        width = width.max(entry.name.len());
    }
    width + 2
}

/// 把一批条目排成「名字 + 说明」或「名字 + 用法 — 说明」的清单。
fn render_entries(entries: &[ManualEntry], english: bool, with_usage: bool) -> String {
    let width = name_width(entries);
    let mut out = String::new();
    for entry in entries {
        out.push_str("  ");
        out.push_str(&pad_to(entry.name, width));
        let mut summary = brief(entry_summary(entry, english), 120);
        if with_usage && !entry.usage.is_empty() {
            out.push_str(entry.usage);
            if summary == entry.usage {
                summary.clear();
            }
            if !summary.is_empty() {
                out.push_str("  —  ");
                out.push_str(&summary);
            }
        } else {
            out.push_str(&summary);
        }
        out.push('\n');
    }
    out
}

/// 把 Markdown 正文改成终端可读的形式：图片写成一句提示，其余原样。
fn to_terminal(markdown: &str) -> String {
    let label = i18n::text("图片");
    let bytes = markdown.as_bytes();
    let mut out = String::with_capacity(markdown.len());
    let mut at = 0usize;
    while at < bytes.len() {
        if bytes[at] == b'!' && at + 1 < bytes.len() && bytes[at + 1] == b'[' {
            let close = markdown[at + 2..].find(']').map(|offset| at + 2 + offset);
            let open = match close {
                Some(close)
                    if close + 1 < bytes.len() && bytes[close + 1] == b'(' =>
                {
                    Some(close + 1)
                }
                _ => None,
            };
            let end = open.and_then(|open| markdown[open + 1..].find(')').map(|o| open + 1 + o));
            if let (Some(close), Some(open), Some(end)) = (close, open, end) {
                out.push('[');
                out.push_str(label);
                out.push_str("] ");
                out.push_str(&markdown[at + 2..close]);
                let path = &markdown[open + 1..end];
                if !path.is_empty() {
                    out.push_str(" (");
                    out.push_str(path);
                    out.push(')');
                }
                at = end + 1;
                continue;
            }
        }
        // 逐字节推进，遇到非 ASCII 时整字符复制
        let ch_len = utf8_len(bytes[at]);
        let stop = (at + ch_len).min(bytes.len());
        out.push_str(&markdown[at..stop]);
        at = stop;
    }
    out
}

/// 当前字节开启一个 UTF-8 字符时占几个字节（非法起始字节按 1 处理）。
fn utf8_len(byte: u8) -> usize {
    if byte < 0x80 {
        1
    } else if byte >> 5 == 0b110 {
        2
    } else if byte >> 4 == 0b1110 {
        3
    } else if byte >> 3 == 0b11110 {
        4
    } else {
        1
    }
}

/// 取正文里第一个含关键词的行，作为搜索结果的一行摘要。
fn first_match_line(body: &str, needle: &str) -> String {
    let mut start = 0usize;
    while start <= body.len() {
        let end = body[start..].find('\n').map(|offset| start + offset);
        let line = match end {
            Some(end) => &body[start..end],
            None => &body[start..],
        };
        let text = trim(line);
        if !text.is_empty() && lower(text).contains(needle) {
            if text.len() <= 140 {
                return text.to_string();
            }
            let bytes = text.as_bytes();
            let mut cut = 140;
            while cut > 0 && (bytes[cut] & 0xc0) == 0x80 {
                cut -= 1;
            }
            return format!("{}…", &text[..cut]);
        }
        match end {
            None => break,
            Some(end) => start = end + 1,
        }
    }
    String::new()
}

/// 手册用法。
fn print_usage(program: &str) {
    let mut out = String::new();
    if i18n::language() != Language::Zh {
        out.push_str(i18n::text("用法："));
        out.push_str(program);
        out.push_str(i18n::text(" man [目标] [选项]\n"));
        out.push_str(i18n::text("HareParse man 手册正文"));
        let mut stdout = std::io::stdout();
        let _ = stdout.write_all(out.as_bytes());
        let _ = stdout.flush();
        return;
    }
    out.push_str("用法：");
    out.push_str(program);
    out.push_str(concat!(
        " man [目标] [选项]\n",
        "查询构建期内联的手册：离线可用，运行时不读仓库文件。\n",
        "\n",
        "  man                    列出全部条目：文档页、文法指令、生成模式、目标语言、示例\n",
        "  man <页>               显示一页文档正文。页可以写短编号 01、文件名\n",
        "                         01-overview.md、去后缀的 01-overview 或标题片段\n",
        "  man directives         列出全部文法指令（%define / %token / %mode …）\n",
        "  man modes              列出十六种生成模式\n",
        "  man languages          列出全部目标语言（--lang 取值）\n",
        "  man examples           列出 example/ 下的示例文法\n",
        "  man %token             显示一条文法指令的用法与说明\n",
        "  man lalr               显示一个生成模式的说明\n",
        "  man python             显示一种目标语言的说明\n",
        "  man --search <文本>    在文档页、指令、模式、语言与示例里搜关键词\n",
        "\n",
        "  --json                 输出 JSON（可与任意目标组合）\n",
        "  --exact                配 --search：整串精确匹配\n",
        "  --lang zh|en|auto      界面与正文语言；等价于写在 man 之前的 --ui-lang\n",
        "\n",
        "示例：\n",
        "  ",
    ));
    out.push_str(program);
    out.push_str(concat!(
        " man 01\n",
        "  ",
    ));
    out.push_str(program);
    out.push_str(concat!(
        " man 08 --lang en\n",
        "  ",
    ));
    out.push_str(program);
    out.push_str(concat!(
        " man directives --json\n",
        "  ",
    ));
    out.push_str(program);
    out.push_str(" man --search 展望符\n");
    let mut stdout = std::io::stdout();
    let _ = stdout.write_all(out.as_bytes());
    let _ = stdout.flush();
}

/// 打印一条参数错误。
fn fail(message: &str, machine: bool) -> i32 {
    if machine {
        println!(
            "{},\"code\":\"PE1901\",\"message\":{}}}",
            json_head("error"),
            json_string(message)
        );
    } else {
        eprintln!("PE1901: {message}");
    }
    2
}

/// 默认视图：把所有条目列一个总览。
fn render_index(program: &str) -> String {
    let terminal = shell();
    let mut out = String::new();
    out.push_str(&terminal.title(i18n::text("HareParse 内嵌手册")));
    out.push('\n');
    out.push_str(&terminal.dim(&format!(
        "{}{}{}",
        i18n::text("用法："),
        program,
        i18n::text(" man <目标>")
    )));
    out.push_str("\n\n");
    let mut width = 0usize;
    for page in manual_data::PAGES {
        width = width.max(page.id.len() + page.file.len());
    }
    let width = width + 4;
    let english = i18n::language() != Language::Zh;
    out.push_str(&terminal.title(i18n::text("文档页")));
    out.push_str(&format!("  ({})\n", manual_data::PAGES.len()));
    for page in manual_data::PAGES {
        out.push_str("  ");
        out.push_str(&pad_to(&format!("{}  {}", page.id, page.file), width));
        out.push_str(page_title(page, english));
        if page.has_english {
            out.push_str(&terminal.dim("  [en]"));
        }
        out.push('\n');
    }
    out.push('\n');
    out.push_str(&terminal.title(i18n::text("文法指令")));
    out.push_str(&format!("  ({})   {program} man directives\n", manual_data::ENTRIES.len()));
    out.push_str(&terminal.title(i18n::text("生成模式")));
    out.push_str(&format!("  ({})   {program} man modes\n", manual_data::MODES.len()));
    out.push_str(&terminal.title(i18n::text("目标语言")));
    out.push_str(&format!("  ({})   {program} man languages\n", manual_data::LANGUAGES.len()));
    out.push_str(&terminal.title(i18n::text("示例文法")));
    out.push_str(&format!("  ({})   {program} man examples\n", manual_data::EXAMPLES.len()));
    out.push('\n');
    out.push_str(&terminal.dim(&format!(
        "{}{}{}",
        i18n::text("搜关键词："),
        program,
        i18n::text(" man --search <关键词>")
    )));
    out.push('\n');
    out
}

/// `man --search` 的结果（返回文本与命中条数）。
fn render_search(program: &str, query: &str, exact: bool, english: bool) -> (String, i32) {
    let terminal = shell();
    let needle = lower(query);
    let accepts = |text: &str| {
        let value = lower(text);
        if exact {
            value == needle
        } else {
            value.contains(&needle)
        }
    };
    let mut out = String::new();
    out.push_str(&terminal.title(&format!("{}{query}", i18n::text("搜索："))));
    out.push_str("\n\n");
    let mut hits = 0i32;

    let mut pages = String::new();
    for page in manual_data::PAGES {
        let mut matched = accepts(page.title)
            || accepts(page.title_en)
            || accepts(page.summary)
            || accepts(page.stem)
            || accepts(page.file);
        let mut excerpt = String::new();
        if !matched && !exact {
            let body = format!("{}{}", page_body(page, false), page_body(page, true));
            excerpt = first_match_line(&body, &needle);
            matched = !excerpt.is_empty();
        }
        if matched {
            hits += 1;
            pages.push_str("  ");
            pages.push_str(&pad_to(page.file, 26));
            pages.push_str(page_title(page, english));
            pages.push('\n');
            if !excerpt.is_empty() {
                pages.push_str(&terminal.dim(&format!("      {excerpt}")));
                pages.push('\n');
            }
        }
    }
    if !pages.is_empty() {
        out.push_str(&terminal.title(i18n::text("文档页")));
        out.push('\n');
        out.push_str(&pages);
        out.push('\n');
    }

    let groups: [(&str, &[ManualEntry]); 4] = [
        ("文法指令", manual_data::ENTRIES),
        ("生成模式", manual_data::MODES),
        ("目标语言", manual_data::LANGUAGES),
        ("示例文法", manual_data::EXAMPLES),
    ];
    for (label, entries) in groups {
        let mut body = String::new();
        for entry in entries {
            if accepts(entry.name)
                || accepts(entry.usage)
                || accepts(entry.summary)
                || accepts(entry.summary_en)
            {
                hits += 1;
                body.push_str("  ");
                body.push_str(&pad_to(entry.name, 20));
                body.push_str(&brief(entry_summary(entry, english), 90));
                body.push('\n');
            }
        }
        if !body.is_empty() {
            out.push_str(&terminal.title(i18n::text(label)));
            out.push('\n');
            out.push_str(&body);
            out.push('\n');
        }
    }
    if hits == 0 {
        out.push_str(&terminal.dim(&format!(
            "{}{}{}",
            i18n::text("提示："),
            program,
            i18n::text(" man 可看全部条目")
        )));
        out.push('\n');
    }
    (out, hits)
}

/// 一组清单：别名、JSON 的 kind、标题与数据源。
struct Listing {
    /// 小写别名
    aliases: &'static [&'static str],
    /// JSON 的 `kind`
    kind: &'static str,
    /// 中文标题
    label: &'static str,
    /// 数据源
    entries: &'static [ManualEntry],
    /// 尾部的「看详情」示例目标
    hint: Option<&'static str>,
    /// 是否输出用法列
    with_usage: bool,
}

/// 一条条目的详情页（指令 / 模式 / 目标语言共用）。
fn print_detail(kind: &str, entry: &ManualEntry, hint: &str, program: &str, machine: bool) {
    let terminal = shell();
    if machine {
        println!("{},\"entry\":{}}}", json_head(kind), json_entry(entry));
        return;
    }
    let english = i18n::language() != Language::Zh;
    let mut body = terminal.title(entry.name);
    body.push_str("\n\n");
    let summary = entry_summary(entry, english);
    if !entry.usage.is_empty() {
        body.push_str(i18n::text("用法："));
        body.push_str(entry.usage);
        body.push_str("\n\n");
    }
    if summary != entry.usage {
        body.push_str(summary);
        body.push_str("\n\n");
    }
    body.push_str(&terminal.dim(&format!(
        "{}{} man {hint}",
        i18n::text("用法："),
        program
    )));
    body.push('\n');
    terminal.print(&body);
}

/// 跑 `man` 子命令（`program` 是程序名，`args` 是 `man` 之后的参数）。
///
/// 返回退出码：0 成功，1 未找到目标，2 参数错误。
pub fn run_command_line(program: &str, args: &[String]) -> i32 {
    let mut machine = false;
    let mut exact = false;
    let mut language_given = false;
    let mut language = Language::Auto;
    let mut target = String::new();
    let mut query = String::new();

    let mut at = 0usize;
    while at < args.len() {
        let arg = args[at].clone();
        if arg == "--json" {
            machine = true;
        } else if arg == "--exact" {
            exact = true;
        } else if arg == "--lang" || arg == "--search" {
            let is_language = arg == "--lang";
            if at + 1 >= args.len() {
                return fail(
                    if is_language {
                        i18n::text("--lang 后需要 zh、en 或 auto")
                    } else {
                        i18n::text("--search 后需要关键词")
                    },
                    machine,
                );
            }
            at += 1;
            let value = args[at].clone();
            if is_language {
                match parse_language(&value) {
                    Some(parsed) => {
                        language = parsed;
                        language_given = true;
                    }
                    None => {
                        return fail(
                            &format!("{}{}", i18n::text("不支持的显示语言："), value),
                            machine,
                        );
                    }
                }
            } else {
                query = value;
            }
        } else if let Some(value) = arg.strip_prefix("--lang=") {
            match parse_language(value) {
                Some(parsed) => {
                    language = parsed;
                    language_given = true;
                }
                None => {
                    return fail(
                        &format!("{}{}", i18n::text("不支持的显示语言："), value),
                        machine,
                    );
                }
            }
        } else if let Some(value) = arg.strip_prefix("--search=") {
            query = value.to_string();
        } else if arg == "--help" || arg == "-h" {
            target = "--help".to_string();
        } else if arg.len() > 1 && arg.starts_with('-') {
            return fail(&format!("{}{}", i18n::text("手册参数无效："), arg), machine);
        } else if target.is_empty() {
            target = arg;
        } else {
            return fail(&format!("{}{}", i18n::text("手册参数无效："), arg), machine);
        }
        at += 1;
    }

    if language_given {
        i18n::set_selected(language);
    }
    let english = i18n::language() != Language::Zh;
    let terminal = shell();

    if target == "--help" {
        if machine {
            println!("{}}}", json_head("help"));
            return 0;
        }
        print_usage(program);
        return 0;
    }

    // --search：在全部条目里找关键词。
    if !query.is_empty() {
        if !target.is_empty() {
            return fail(&format!("{}{}", i18n::text("手册参数无效："), target), machine);
        }
        let (text, hits) = render_search(program, &query, exact, english);
        if machine {
            println!(
                "{},\"query\":{},\"exact\":{},\"hitCount\":{},\"text\":{}}}",
                json_head("search"),
                json_string(&query),
                if exact { "true" } else { "false" },
                hits,
                json_string(&text)
            );
        } else {
            terminal.print(&text);
        }
        return if hits > 0 { 0 } else { 1 };
    }

    // 没有目标：总览。
    if target.is_empty() {
        if machine {
            let mut pages = String::from("[");
            for (index, page) in manual_data::PAGES.iter().enumerate() {
                if index > 0 {
                    pages.push(',');
                }
                pages.push_str(&json_page(page));
            }
            println!(
                "{},\"pages\":{}],\"directives\":{},\"modes\":{},\"languages\":{},\
                 \"examples\":{}}}",
                json_head("index"),
                pages,
                json_entries(manual_data::ENTRIES),
                json_entries(manual_data::MODES),
                json_entries(manual_data::LANGUAGES),
                json_entries(manual_data::EXAMPLES)
            );
            return 0;
        }
        terminal.print(&render_index(program));
        return 0;
    }

    let key = lower(&target);
    let listings: [Listing; 4] = [
        Listing {
            aliases: &["directives", "directive", "指令"],
            kind: "directives",
            label: "文法指令",
            entries: manual_data::ENTRIES,
            hint: Some("%token"),
            with_usage: false,
        },
        Listing {
            aliases: &["modes", "mode", "模式"],
            kind: "modes",
            label: "生成模式",
            entries: manual_data::MODES,
            hint: Some("lalr"),
            with_usage: true,
        },
        Listing {
            aliases: &["languages", "language", "langs", "语言"],
            kind: "languages",
            label: "目标语言",
            entries: manual_data::LANGUAGES,
            hint: Some("python"),
            with_usage: true,
        },
        Listing {
            aliases: &["examples", "example", "示例"],
            kind: "examples",
            label: "示例文法",
            entries: manual_data::EXAMPLES,
            hint: None,
            with_usage: false,
        },
    ];
    if let Some(listing) = listings
        .iter()
        .find(|candidate| candidate.aliases.contains(&key.as_str()))
    {
        let count = listing.entries.len();
        if machine {
            println!(
                "{},\"count\":{},\"entries\":{}}}",
                json_head(listing.kind),
                count,
                json_entries(listing.entries)
            );
            return 0;
        }
        let mut body = String::new();
        if std::ptr::eq(listing.entries.as_ptr(), manual_data::EXAMPLES.as_ptr()) {
            // 示例的「用法」是验证过的语言档，「说明」是固定输入。
            let width = name_width(manual_data::EXAMPLES);
            for entry in manual_data::EXAMPLES {
                body.push_str("  ");
                body.push_str(&pad_to(entry.name, width));
                body.push_str(&pad_to(entry.usage, 34));
                if !entry.summary.is_empty() {
                    body.push_str(i18n::text("输入："));
                    body.push_str(entry.summary);
                }
                body.push('\n');
            }
        } else {
            body = render_entries(listing.entries, english, listing.with_usage);
        }
        if let Some(hint) = listing.hint {
            body.push('\n');
            body.push_str(&terminal.dim(&format!(
                "{}{} man {hint}",
                i18n::text("用法："),
                program
            )));
            body.push('\n');
        }
        let mut out = terminal.title(i18n::text(listing.label));
        out.push_str(&format!("  ({count})\n\n"));
        out.push_str(&body);
        terminal.print(&out);
        return 0;
    }

    // `man %token`：一条文法指令。
    if key.len() > 1 && key.starts_with('%') {
        let Some(index) = find_entry(manual_data::ENTRIES, &target) else {
            if machine {
                println!(
                    "{},\"code\":\"PE1901\",\"message\":{}}}",
                    json_head("error"),
                    json_string(&format!("{}{}", i18n::text("未找到手册目标："), target))
                );
                return 1;
            }
            eprintln!("{}{}", i18n::text("未找到手册目标："), target);
            return 1;
        };
        print_detail("directive", &manual_data::ENTRIES[index], "11-grammar-usage", program, machine);
        return 0;
    }

    // `man lalr`：一个生成模式。
    if let Some(index) = find_entry(manual_data::MODES, &target) {
        print_detail("mode", &manual_data::MODES[index], "12-modes", program, machine);
        return 0;
    }

    // `man python`：一种目标语言。
    if let Some(index) = find_entry(manual_data::LANGUAGES, &target) {
        print_detail(
            "language",
            &manual_data::LANGUAGES[index],
            "13-languages-and-products",
            program,
            machine,
        );
        return 0;
    }

    // 剩下的都当文档页。
    let Some(page_index) = find_page(&target) else {
        if machine {
            println!(
                "{},\"code\":\"PE1901\",\"message\":{}}}",
                json_head("error"),
                json_string(&format!("{}{}", i18n::text("未找到手册目标："), target))
            );
            return 1;
        }
        eprintln!("{}{}", i18n::text("未找到手册目标："), target);
        eprintln!("{}{} man", i18n::text("用法："), program);
        return 1;
    };
    let page = &manual_data::PAGES[page_index];
    let use_english = english && page.has_english;
    let body = page_body(page, use_english);
    if machine {
        println!(
            "{},\"page\":{},\"contentLanguage\":{},\"content\":{}}}",
            json_head("page"),
            json_page(page),
            json_string(if use_english { "en" } else { "zh" }),
            json_string(body)
        );
        return 0;
    }
    let mut out = terminal.title(&format!("[{}] {}", page.file, page_title(page, use_english)));
    out.push_str("\n\n");
    out.push_str(&to_terminal(body));
    out.push('\n');
    out.push_str(&terminal.dim(&format!("{}doc/{}", i18n::text("来源："), page.file)));
    if page.has_english {
        out.push_str(&terminal.dim(&format!(
            "    {}doc/en/{}",
            i18n::text("英文版："),
            page.file
        )));
    }
    out.push('\n');
    terminal.print(&out);
    0
}

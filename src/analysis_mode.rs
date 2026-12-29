//! 模式名归一化与模式分类（对应 C++ 版 analysis.cpp 的模式段）。
//!
//! `%mode` 写法随意（大小写、k 的位置），这里统一成小写规范名并抽出
//! 内联 k；`is_lr_mode` / `is_glr_mode` 等分类函数供后续分析阶段分流用。

/// 判断是否是 LR 家族模式（需要构建状态机的模式）。
pub fn is_lr_mode(mode: &str) -> bool {
    matches!(
        mode,
        "lr0" | "slr" | "lalr" | "lr1" | "ielr" | "glr" | "earley" | "cyk" | "lrk" | "lalrk"
            | "slrk"
    )
}

/// 判断是否是图结构栈模式（GLR / Earley / CYK，冲突保留到运行时）。
pub fn is_glr_mode(mode: &str) -> bool {
    matches!(mode, "glr" | "earley" | "cyk")
}

/// 判断是否是 DD 模式（带回溯的递归下降）。
pub fn is_dd_mode(mode: &str) -> bool {
    mode == "dd"
}

/// 判断是否是画树模式（分析结果带完整状态机与动作表的 LR 家族子集）。
pub fn is_tree_draw_mode(mode: &str) -> bool {
    matches!(mode, "lalr" | "lr1" | "ielr")
}

/// 判断是否是 LEX 模式（只导出词法器）。
pub fn is_lex_mode(mode: &str) -> bool {
    mode == "lex"
}

/// 产物注释里人读的模式标签（与 C++ 版 modeLabelText 逐字一致）。
pub fn mode_label_text(mode: &str) -> String {
    match mode {
        "lex" => "LEX".to_string(),
        "lr0" => "LR(0)".to_string(),
        "slr" => "SLR(1)".to_string(),
        "lalr" => "LALR(1)".to_string(),
        "lr1" => "LR(1)".to_string(),
        "ielr" => "IELR(1)".to_string(),
        "glr" => "GLR".to_string(),
        "earley" => "Earley".to_string(),
        "cyk" => "CYK".to_string(),
        "dd" => "DD".to_string(),
        "lrk" => "LR(k)".to_string(),
        "lalrk" => "LALR(k)".to_string(),
        "slrk" => "SLR(k)".to_string(),
        "llk" => "LL(k)".to_string(),
        "ll0" => "LL(0)".to_string(),
        _ => "LL(1)".to_string(),
    }
}

/// 文件名 / 缓存键里用的紧凑模式名（与 C++ 版 modeNameText 逐字一致）。
pub fn mode_name_text(mode: &str) -> String {
    match mode {
        "lr0" => "LR0".to_string(),
        "slr" => "SLR".to_string(),
        "lalr" => "LALR".to_string(),
        "lr1" => "LR1".to_string(),
        "ielr" => "IELR".to_string(),
        "glr" => "GLR".to_string(),
        "earley" => "EARLEY".to_string(),
        "cyk" => "CYK".to_string(),
        "dd" => "DD".to_string(),
        "lrk" => "LRK".to_string(),
        "lalrk" => "LALRK".to_string(),
        "slrk" => "SLRK".to_string(),
        "llk" => "LLK".to_string(),
        "ll0" => "LL0".to_string(),
        "lex" => "LEX".to_string(),
        _ => "LL".to_string(),
    }
}

/// 把 `%mode` 的写法归一化成规范模式名，并抽出内联 k。
///
/// 接受大小写随意、允许空白穿插、k 写在括号里（`LL(2)` / `LALR(k)` /
/// `LR(0)`）或直接贴在名字后面（`LL2` / `SLR3` / `LL12`）的写法：
///
/// * `LL`：`LL` → ll1，`LL(0)` / `LL0` → ll0，`LL(k)` / `LLk` → llk
///   （k≥2 时把 k 记进 lookahead）；`LL(1)` → ll1。
/// * `LR`：光写 `LR` 有歧义（LR(0) 与 LR(1) 是两种东西），必须带括号
///   或数字。
/// * `SLR` / `LALR`：`SLR(k)` / `LALR(k)` 的 k≠1 时归到 `slrk` / `lalrk`
///   并记录 k；`SLR` / `LALR` 本身退化为 SLR(1) / LALR(1)。
/// * `GLR` / `EARLEY` / `CYK` / `DD` / `LEX`：不允许带 k。
///
/// 返回 `Some((规范模式名, 内联 k))`；没有内联 k 时 k 为 -1。
/// 无法识别时返回 `None`。
pub fn normalize_mode_name(text: &str) -> Option<(String, i32)> {
    let mut lookahead = -1i32;
    // 去掉空白、统一成大写，再拆出「名字」与「括号里的 k」
    let mut name = String::with_capacity(text.len());
    for ch in text.bytes() {
        if ch == b' ' || ch == b'\t' {
            continue;
        }
        name.push(ch.to_ascii_uppercase() as char);
    }
    let mut inner = String::new();
    if let Some(open) = name.find('(') {
        let close = name[open..].find(')').map(|offset| open + offset)?;
        if close + 1 != name.len() {
            return None;
        }
        inner = name[open + 1..close].to_string();
        name = name[..open].to_string();
    }
    // 也接受不带括号、直接把 k 贴在后面的写法：LL2 / LR1 / SLR3 / LALR2 / LL12
    if inner.is_empty() && name.len() > 1 {
        let bytes = name.as_bytes();
        let mut digits = 0usize;
        while digits < bytes.len() && bytes[bytes.len() - 1 - digits].is_ascii_digit() {
            digits += 1;
        }
        if digits > 0 && digits < name.len() {
            inner = name[name.len() - digits..].to_string();
            name = name[..name.len() - digits].to_string();
        }
    }
    // 括号里（或贴在后面）的 k 是十进制非负整数；没有策略上限，只受 i32 限制。
    // 逐位累加并在每一步检查上限，拦住溢出。
    let parse_inline_k = |text: &str| -> Option<i32> {
        if text.is_empty() {
            return None;
        }
        let mut value: i64 = 0;
        for ch in text.bytes() {
            if !ch.is_ascii_digit() {
                return None;
            }
            value = value * 10 + (ch - b'0') as i64;
            if value > i32::MAX as i64 {
                return None;
            }
        }
        Some(value as i32)
    };
    // withLookahead 的闭包形态：inner 为空时退化为不带 k 的模式；
    // inner 是 "K" 时归到 kMode；inner 是数字且等于 plainK 时同样退化，
    // 否则归到 kMode 并记录 k。
    let mut with_lookahead = |mode: &str, plain_k: i32, k_mode: &str| -> Option<(String, i32)> {
        if inner.is_empty() {
            return Some((mode.to_string(), lookahead));
        }
        if inner == "K" {
            return Some((k_mode.to_string(), lookahead));
        }
        let k = parse_inline_k(&inner)?;
        if k == plain_k {
            return Some((mode.to_string(), lookahead));
        }
        lookahead = k;
        Some((k_mode.to_string(), lookahead))
    };
    let result = if name == "LL" {
        if inner.is_empty() {
            Some("ll1".to_string())
        } else if inner == "K" {
            Some("llk".to_string())
        } else if inner == "0" {
            Some("ll0".to_string())
        } else if inner == "1" {
            Some("ll1".to_string())
        } else if let Some(k) = parse_inline_k(&inner) {
            // LL(0) 是「不看 lookahead」单独一个模式，其它都是 llk 的某个 k
            lookahead = if k >= 2 { k } else { lookahead };
            Some(
                if k == 0 {
                    "ll0"
                } else if k == 1 {
                    "ll1"
                } else {
                    "llk"
                }
                .to_string(),
            )
        } else {
            None
        }
    } else if name == "LL0" {
        let ok = inner.is_empty() || inner == "0";
        if ok {
            Some("ll0".to_string())
        } else {
            None
        }
    } else if name == "LL1" {
        let ok = inner.is_empty() || inner == "1";
        if ok {
            Some("ll1".to_string())
        } else {
            None
        }
    } else if name == "LLK" {
        let ok = inner.is_empty() || inner == "K";
        if ok {
            Some("llk".to_string())
        } else {
            None
        }
    } else if name == "LR0" {
        with_lookahead("lr0", 0, "lrk").map(|(mode, _)| mode)
    } else if name == "LR1" {
        with_lookahead("lr1", 1, "lrk").map(|(mode, _)| mode)
    } else if name == "LRK" {
        let ok = inner.is_empty() || inner == "K";
        if ok {
            Some("lrk".to_string())
        } else {
            None
        }
    } else if name == "LR" {
        // 光写 LR 有歧义（LR(0) 与 LR(1) 是两种东西），必须带括号或数字
        if inner.is_empty() {
            None
        } else if inner == "K" {
            Some("lrk".to_string())
        } else if inner == "0" {
            Some("lr0".to_string())
        } else if inner == "1" {
            Some("lr1".to_string())
        } else if let Some(k) = parse_inline_k(&inner) {
            if k >= 2 {
                lookahead = k;
                Some("lrk".to_string())
            } else {
                None
            }
        } else {
            None
        }
    } else if name == "SLR" {
        with_lookahead("slr", 1, "slrk").map(|(mode, _)| mode)
    } else if name == "SLRK" {
        let ok = inner.is_empty() || inner == "K";
        if ok {
            Some("slrk".to_string())
        } else {
            None
        }
    } else if name == "LALR" {
        with_lookahead("lalr", 1, "lalrk").map(|(mode, _)| mode)
    } else if name == "LALRK" {
        let ok = inner.is_empty() || inner == "K";
        if ok {
            Some("lalrk".to_string())
        } else {
            None
        }
    } else if name == "IELR" {
        let ok = inner.is_empty() || inner == "1";
        if ok {
            Some("ielr".to_string())
        } else {
            None
        }
    } else if name == "GLR" {
        // %mode glr：保留冲突到运行时的图结构栈 GLR
        if inner.is_empty() {
            Some("glr".to_string())
        } else {
            None
        }
    } else if name == "EARLEY" || name == "CYK" {
        let mode = if name == "EARLEY" { "earley" } else { "cyk" };
        if inner.is_empty() {
            Some(mode.to_string())
        } else {
            None
        }
    } else if name == "DD" {
        // %mode dd：带回溯的递归下降（不需要表，直接照文法生成解析函数）
        if inner.is_empty() {
            Some("dd".to_string())
        } else {
            None
        }
    } else if name == "LEX" {
        // %mode lex：只导出词法器（不做语法分析，不需要产生式）
        if inner.is_empty() {
            Some("lex".to_string())
        } else {
            None
        }
    } else {
        None
    };
    result.map(|mode| (mode, lookahead))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 归一化_大小写与内联k() {
        assert_eq!(
            normalize_mode_name("LALR(k)"),
            Some(("lalrk".to_string(), -1))
        );
        assert_eq!(
            normalize_mode_name("ll2"),
            Some(("llk".to_string(), 2))
        );
        assert_eq!(
            normalize_mode_name("LR(0)"),
            Some(("lr0".to_string(), -1))
        );
        assert_eq!(
            normalize_mode_name("SLR(3)"),
            Some(("slrk".to_string(), 3))
        );
        assert_eq!(normalize_mode_name("LR"), None);
        assert_eq!(normalize_mode_name("GLR"), Some(("glr".to_string(), -1)));
        assert_eq!(normalize_mode_name("LEX"), Some(("lex".to_string(), -1)));
    }
}

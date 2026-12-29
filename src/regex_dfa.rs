//! 正则到 DFA 的编译器（对应 C++ 版 regex_dfa.cpp，逐函数忠实移植）。
//!
//! 分层：正则文本 →（UTF-8 解码）码点序列 → AST → Thompson NFA（转移符号是
//! 字符类编号）→ 子集构造 → 划分法最小化。字符域是 Unicode 码点，字符类划分
//! 用「区间端点」双向装桶，规模只与区间数成正比，不会随码点总数增长。
//!
//! 支持的正则语法（UTF-8 文本，字符域是 Unicode 码点）：
//!   - 字面量：任意 UTF-8 字符；元字符 `` \ . | ( ) [ ] { } * + ? ^ $ `` 要转义；
//!   - 预定义类：`\d \D \w \W \s \S \h \H`（`\h` 是十六进制数字）；
//!   - 转义：`\n \r \t \f \v \a \e \0`、`\xHH`、`\uHHHH`、`\u{H…}`（码点）、
//!     `\p{…}` / `\P{…}` 码点属性、`\o{…}`（八进制码点）；
//!   - 字符类 `[...]`：区间、`^` 取反、`[]` 里以字面量出现的 `]`、类内联合
//!     （`[[:alpha:]]` / `[[:^alpha:]]`、`\p{L}`、`\d` 等）
//!   - 上下文语法：`^` / `$`、`(?=...)` / `(?!...)`、`\b` / `\B`、捕获组与数字
//!     反向引用、模式开头的 `(?i)` / `(?u)` / `(?iu)`；由 [`crate::regex_vm`]
//!     或目标标准库执行，不能当作空串 DFA；
//!   - 重复 `*` `+` `?` `{m}` `{m,}` `{m,n}`（`m` 上限 [`MAX_REPEAT`]），以及四种
//!     非贪婪写法 `*?` `+?` `??` `{m,n}?`（最长匹配语义下等价于贪婪版）。

use std::collections::{BTreeMap, BTreeSet};

use crate::error::Error;
use crate::regex_unicode_data::{coarse_property_ranges, pe_unicode_property, PE_UNICODE_CASE_PAIRS};

/// 重复次数 `{m,n}` 里 m / n 的上限（超过就报错，避免展开后状态爆炸）。
pub const MAX_REPEAT: i32 = 1000;

const MAX_CODE_POINT: u32 = 0x10FFFF;
/// 未匹配的哨兵码点（越界时返回）。
const NONE: u32 = 0xFFFF_FFFF;

// ---------------------------------------------------------------------------
// AST
// ---------------------------------------------------------------------------

/// AST 节点类别。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NodeKind {
    /// 字符类，ranges 有效
    Class,
    /// 断言（^ / $）
    Assertion,
    /// 空串
    Empty,
    /// 连接，left / right 有效
    Concat,
    /// 选择，left / right 有效
    Alt,
    /// 闭包，left 有效
    Star,
    /// 正闭包，left 有效
    Plus,
    /// 可选，left 有效
    Opt,
    /// 捕获组，group 为从 1 开始的编号
    Group,
    /// 正前瞻，left 为断言表达式
    LookAhead,
    /// 负前瞻
    NegativeLookAhead,
    /// 单词边界
    WordBoundary,
    /// 非单词边界
    NotWordBoundary,
    /// 数字反向引用，group 为目标组号
    Backref,
    /// 有界重复 {m,n}，left 有效，min / max 有效
    Repeat,
}

/// 断言类别（Assertion 节点专用）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AssertionKind {
    /// `^`
    LineStart,
    /// `$`
    LineEnd,
}

/// 正则 AST 节点。
#[derive(Clone, Debug)]
pub struct RegexNode {
    /// 节点类别
    pub kind: NodeKind,
    /// Assertion 节点的类别
    pub assertion: AssertionKind,
    /// 捕获组或反向引用编号
    pub group: i32,
    /// 模式开头 (?u) 的码点语义
    pub unicode: bool,
    /// 大小写标记（字节模式 ASCII，Unicode 模式简单折叠）
    pub ignore_case: bool,
    /// 非贪婪标记（*? +? ?? {m,n}?）
    pub lazy: bool,
    /// 一元 / 二元子节点
    pub left: Option<Box<RegexNode>>,
    /// 二元子节点
    pub right: Option<Box<RegexNode>>,
    /// Class 节点的码点区间（闭区间，已排序去重，互不重叠）
    pub ranges: Vec<(u32, u32)>,
    /// Repeat 节点下限
    pub min: i32,
    /// Repeat 节点上限（-1 表示无上限）
    pub max: i32,
}

impl RegexNode {
    /// 创建一个指定类型的正则 AST 节点，其余字段取中性默认值。
    fn new(kind: NodeKind) -> Box<RegexNode> {
        Box::new(RegexNode {
            kind,
            assertion: AssertionKind::LineStart,
            group: 0,
            unicode: false,
            ignore_case: false,
            lazy: false,
            left: None,
            right: None,
            ranges: Vec::new(),
            min: 0,
            max: 0,
        })
    }

    /// 构造一元节点，把 `child` 挂到左子节点。
    fn unary(kind: NodeKind, child: Box<RegexNode>) -> Box<RegexNode> {
        let mut node = RegexNode::new(kind);
        node.left = Some(child);
        node
    }

    /// 构造二元节点，把 `left`、`right` 分别挂到左右子节点。
    fn binary(kind: NodeKind, left: Box<RegexNode>, right: Box<RegexNode>) -> Box<RegexNode> {
        let mut node = RegexNode::new(kind);
        node.left = Some(left);
        node.right = Some(right);
        node
    }
}

// ---------------------------------------------------------------------------
// 区间表运算
// ---------------------------------------------------------------------------

/// 区间表规范化：排序、合并重叠与相邻区间。
pub fn normalize_ranges(mut ranges: Vec<(u32, u32)>) -> Vec<(u32, u32)> {
    ranges.sort_unstable();
    let mut merged: Vec<(u32, u32)> = Vec::new();
    for range in ranges {
        if let Some(last) = merged.last_mut() {
            if range.0 <= last.1.saturating_add(1) {
                last.1 = last.1.max(range.1);
                continue;
            }
        }
        merged.push(range);
    }
    merged
}

/// 区间表求补（相对 0..U+10FFFF）。
pub fn complement_ranges(ranges: &[(u32, u32)]) -> Vec<(u32, u32)> {
    let normalized = normalize_ranges(ranges.to_vec());
    let mut result = Vec::new();
    let mut next = 0u32;
    for range in normalized {
        if range.0 > next {
            result.push((next, range.0 - 1));
        }
        next = range.1.saturating_add(1);
    }
    if next <= MAX_CODE_POINT {
        result.push((next, MAX_CODE_POINT));
    }
    result
}

/// 区间表并集：原地并入另一张区间表。
pub fn union_ranges(target: &mut Vec<(u32, u32)>, add: &[(u32, u32)]) {
    target.extend_from_slice(add);
    *target = normalize_ranges(std::mem::take(target));
}

/// 区间表是否包含某个码点（要求已规范化，二分查找）。
pub fn ranges_contain(ranges: &[(u32, u32)], point: u32) -> bool {
    let mut low = 0usize;
    let mut high = ranges.len();
    while low < high {
        let middle = low + (high - low) / 2;
        if ranges[middle].1 < point {
            low = middle + 1;
        } else if ranges[middle].0 > point {
            high = middle;
        } else {
            return true;
        }
    }
    false
}

// ---------------------------------------------------------------------------
// 码点属性表（粗粒度 / POSIX / 预定义逃逸）
// ---------------------------------------------------------------------------

/// 非 Unicode 模式 `\p{...}` 的粗粒度属性表（数据在 regex_unicode_data）。
fn property_ranges(name: &str) -> Option<Vec<(u32, u32)>> {
    coarse_property_ranges(name).map(|table| table.to_vec())
}

/// `[:alpha:]` 这类 POSIX 类名（正则库里的名字，不是 Unicode 属性名）。
fn posix_class_ranges(name: &str, negate: bool) -> Option<Vec<(u32, u32)>> {
    let mut out: Vec<(u32, u32)> = match name {
        "alpha" => vec![(0x41, 0x5A), (0x61, 0x7A)],
        "digit" => vec![(0x30, 0x39)],
        "alnum" => vec![(0x30, 0x39), (0x41, 0x5A), (0x61, 0x7A)],
        "upper" => vec![(0x41, 0x5A)],
        "lower" => vec![(0x61, 0x7A)],
        "space" => vec![(0x9, 0xD), (0x20, 0x20)],
        "blank" => vec![(0x9, 0x9), (0x20, 0x20)],
        "xdigit" => vec![(0x30, 0x39), (0x41, 0x46), (0x61, 0x66)],
        "punct" => vec![(0x21, 0x2F), (0x3A, 0x40), (0x5B, 0x60), (0x7B, 0x7E)],
        "cntrl" => vec![(0x0, 0x1F), (0x7F, 0x7F)],
        "print" => vec![(0x20, 0x7E)],
        "graph" => vec![(0x21, 0x7E)],
        "word" | "wordminus" => vec![(0x30, 0x39), (0x41, 0x5A), (0x5F, 0x5F), (0x61, 0x7A)],
        "ascii" => vec![(0x0, 0x7F)],
        "unicode" => vec![(0x0, MAX_CODE_POINT)],
        _ => return None,
    };
    if negate {
        out = complement_ranges(&out);
    }
    Some(out)
}

/// `\d` / `\w` / `\s` / `\h` 一类预定义逃逸返回区间表。
fn shorthand_ranges(ch: u8, negate: bool) -> Option<Vec<(u32, u32)>> {
    let mut out: Vec<(u32, u32)> = match ch {
        b'd' => vec![(0x30, 0x39)],
        b'w' => vec![(0x30, 0x39), (0x41, 0x5A), (0x5F, 0x5F), (0x61, 0x7A)],
        b's' => vec![(0x9, 0xD), (0x20, 0x20)],
        b'h' => vec![(0x30, 0x39), (0x41, 0x46), (0x61, 0x66)],
        _ => return None,
    };
    if negate {
        out = complement_ranges(&out);
    }
    Some(out)
}

/// 固定版本 Unicode 属性查表（对应 C++ 版解析器内的 unicodeRanges）。
fn unicode_ranges(name: &str) -> Option<Vec<(u32, u32)>> {
    let name = match name {
        "alnum" => {
            let mut out = unicode_ranges("L")?;
            union_ranges(&mut out, &unicode_ranges("N")?);
            return Some(normalize_ranges(out));
        }
        "blank" => {
            let mut out = unicode_ranges("Zs")?;
            out.push((9, 9));
            return Some(normalize_ranges(out));
        }
        "graph" | "print" => {
            let mut out = complement_ranges(&union_of(
                &unicode_ranges("C")?,
                &unicode_ranges("Z")?,
            ));
            if name == "print" {
                union_ranges(&mut out, &unicode_ranges("Zs")?);
            }
            return Some(normalize_ranges(out));
        }
        "xdigit" => return posix_class_ranges("xdigit", false),
        other => other,
    };
    let name = match name {
        "alpha" => "L",
        "digit" => "Nd",
        "lower" => "Ll",
        "upper" => "Lu",
        "word" => "Word",
        "space" => "White_Space",
        "ascii" => "ASCII",
        "cntrl" => "Cc",
        "punct" => "P",
        other => other,
    };
    let name = name.strip_prefix("gc=").unwrap_or(name);
    let name = name.strip_prefix("General_Category=").unwrap_or(name);
    let table = pe_unicode_property(name)?;
    Some(
        table
            .iter()
            .map(|&(start, end)| (start, end))
            .collect(),
    )
}

/// 两张区间表的并集（一次性合并）。
fn union_of(a: &[(u32, u32)], b: &[(u32, u32)]) -> Vec<(u32, u32)> {
    let mut merged = a.to_vec();
    merged.extend_from_slice(b);
    normalize_ranges(merged)
}

// ---------------------------------------------------------------------------
// UTF-8 解码
// ---------------------------------------------------------------------------

/// 把 UTF-8 文本解码成码点序列（无效字节映射成 U+DC00+值，便于报错）。
pub fn decode_text(text: &str) -> Vec<u32> {
    let bytes = text.as_bytes();
    let mut points = Vec::with_capacity(bytes.len());
    let mut index = 0usize;
    while index < bytes.len() {
        let lead = bytes[index];
        if lead < 0x80 {
            points.push(lead as u32);
            index += 1;
            continue;
        }
        let (extra, mut value, minimum) = if (lead & 0xE0) == 0xC0 {
            (1usize, (lead & 0x1F) as u32, 0x80u32)
        } else if (lead & 0xF0) == 0xE0 {
            (2, (lead & 0x0F) as u32, 0x800)
        } else if (lead & 0xF8) == 0xF0 {
            (3, (lead & 0x07) as u32, 0x10000)
        } else {
            points.push(0xDC00 + lead as u32);
            index += 1;
            continue;
        };
        if index + extra >= bytes.len() {
            // 截断的多字节序列：首字节按非法处理，逐个字节往后退
            points.push(0xDC00 + lead as u32);
            index += 1;
            continue;
        }
        let mut valid = true;
        for offset in 1..=extra {
            let follow = bytes[index + offset];
            if (follow & 0xC0) != 0x80 {
                valid = false;
                break;
            }
            value = (value << 6) | (follow & 0x3F) as u32;
        }
        if !valid || value < minimum || value > MAX_CODE_POINT || (0xD800..=0xDFFF).contains(&value)
        {
            points.push(0xDC00 + lead as u32);
            index += 1;
            continue;
        }
        points.push(value);
        index += extra + 1;
    }
    points
}

/// 码点渲染成错误信息里的一段文字。
fn render_point(point: u32) -> String {
    if point < 0x80 && (0x20..0x7F).contains(&point) {
        return (point as u8 as char).to_string();
    }
    format!("\\u{{{:X}}}", point)
}

// ---------------------------------------------------------------------------
// 递归下降解析器
// ---------------------------------------------------------------------------

/// 正则递归下降解析器（字符域是码点）。
struct RegexParser {
    unicode: bool,
    ignore_case: bool,
    capture_count: i32,
    max_reference: i32,
    points: Vec<u32>,
    pos: usize,
    error: Option<String>,
}

impl RegexParser {
    /// 用模式串构造正则解析器，先把文本解码成码点序列以便按码点匹配。
    fn new(pattern: &str) -> RegexParser {
        RegexParser {
            unicode: false,
            ignore_case: false,
            capture_count: 0,
            max_reference: 0,
            points: decode_text(pattern),
            pos: 0,
            error: None,
        }
    }

    /// 是否已经记录了语法错误。
    fn failed(&self) -> bool {
        self.error.is_some()
    }

    /// 记录第一个错误（错误槽已满时不覆盖）。
    fn fail(&mut self, message: String) {
        if self.error.is_none() {
            self.error = Some(message);
        }
    }

    /// 查看当前位置往后 `offset` 个码点；越界返回 `NONE`。
    fn peek(&self, offset: usize) -> u32 {
        let index = self.pos + offset;
        if index < self.points.len() {
            self.points[index]
        } else {
            NONE
        }
    }

    /// 把当前码点渲染成插入错误信息用的文本；越界返回 "结尾"。
    fn peek_text(&self) -> String {
        let point = self.peek(0);
        if point == NONE {
            return "结尾".to_string();
        }
        render_point(point)
    }

    /// 取出当前码点并前进一位；到末尾返回 `NONE`。
    fn next(&mut self) -> u32 {
        let point = self.peek(0);
        if point != NONE {
            self.pos += 1;
        }
        point
    }

    /// 判断码点是否为十进制数字。
    fn is_digit(point: u32) -> bool {
        (b'0' as u32..=b'9' as u32).contains(&point)
    }

    /// 判断码点是否为十六进制数字（大小写均可）。
    fn is_hex_digit(point: u32) -> bool {
        (b'0' as u32..=b'9' as u32).contains(&point)
            || (b'a' as u32..=b'f' as u32).contains(&point)
            || (b'A' as u32..=b'F' as u32).contains(&point)
    }

    /// 把十六进制数字码点转换成 0～15 的数值。
    fn hex_value(point: u32) -> u32 {
        if (b'0' as u32..=b'9' as u32).contains(&point) {
            return point - b'0' as u32;
        }
        if (b'a' as u32..=b'f' as u32).contains(&point) {
            return point - b'a' as u32 + 10;
        }
        point - b'A' as u32 + 10
    }

    /// 解析整条正则；语法有误返回 None 并置 error。
    fn parse(&mut self) -> Option<Box<RegexNode>> {
        if self.points.is_empty() {
            self.fail("正则表达式不能为空".to_string());
            return None;
        }
        while self.peek(0) == b'(' as u32
            && self.peek(1) == b'?' as u32
            && (self.peek(2) == b'i' as u32 || self.peek(2) == b'u' as u32)
        {
            let begin = self.pos;
            self.pos += 2;
            let mut ignore_case = self.ignore_case;
            let mut unicode = self.unicode;
            while self.peek(0) == b'i' as u32 || self.peek(0) == b'u' as u32 {
                if self.next() == b'i' as u32 {
                    ignore_case = true;
                } else {
                    unicode = true;
                }
            }
            if self.peek(0) != b')' as u32 {
                // 不是完整的 (?flags) 前缀（比如 (?i 后没右括号）就整体回退，
                // 交给后面的组解析器当普通分组处理并给出对应错误。
                self.pos = begin;
                break;
            }
            self.next();
            self.ignore_case = ignore_case;
            self.unicode = unicode;
        }
        let node = self.parse_alt();
        // 反向引用解析时只记录“见过最大的编号”，等整条正则建完、分组总数确定后
        // 再统一校验，否则前向引用会被误判为越界。
        if self.max_reference > self.capture_count {
            self.fail("反向引用编号超过捕获组数量".to_string());
        }
        if self.failed() {
            return None;
        }
        if self.pos != self.points.len() {
            let text = self.peek_text();
            self.fail(format!("位置 {} 处有多余字符 '{}'", self.pos, text));
            return None;
        }
        let mut node = node?;
        node.unicode = self.unicode;
        Some(node)
    }

    /// alt := concat ('|' concat)*
    fn parse_alt(&mut self) -> Option<Box<RegexNode>> {
        let mut node = self.parse_concat()?;
        while !self.failed() && self.peek(0) == b'|' as u32 {
            self.next();
            let right = self.parse_concat()?;
            node = RegexNode::binary(NodeKind::Alt, node, right);
        }
        Some(node)
    }

    /// concat := factor*；空串返回 Empty 节点。
    fn parse_concat(&mut self) -> Option<Box<RegexNode>> {
        let mut nodes: Vec<Box<RegexNode>> = Vec::new();
        while !self.failed()
            && self.peek(0) != NONE
            && self.peek(0) != b'|' as u32
            && self.peek(0) != b')' as u32
        {
            let factor = self.parse_factor()?;
            nodes.push(factor);
        }
        if self.failed() {
            return None;
        }
        if nodes.is_empty() {
            return Some(RegexNode::new(NodeKind::Empty));
        }
        // 上面已排除空序列，这里用 `?` 取值而不做内部 panic。
        let mut iter = nodes.into_iter();
        let mut node = iter.next()?;
        for right in iter {
            node = RegexNode::binary(NodeKind::Concat, node, right);
        }
        Some(node)
    }
    /// 解析因子：一个原子后接 `*`、`+`、`?` 等量词。
    fn parse_factor(&mut self) -> Option<Box<RegexNode>> {
        let mut node = self.parse_atom()?;
        while !self.failed() {
            let ch = self.peek(0);
            if ch == b'*' as u32 || ch == b'+' as u32 || ch == b'?' as u32 {
                self.next();
                let kind = if ch == b'*' as u32 {
                    NodeKind::Star
                } else if ch == b'+' as u32 {
                    NodeKind::Plus
                } else {
                    NodeKind::Opt
                };
                node = RegexNode::unary(kind, node);
                if self.peek(0) == b'?' as u32 {
                    // 非贪婪：DFA 本来就取最长接受前缀，这里只记下来（AST 语义完整）
                    self.next();
                    node.lazy = true;
                }
                continue;
            }
            if ch == b'{' as u32 {
                let repeated = self.parse_repeat(node)?;
                node = repeated;
                continue;
            }
            break;
        }
        if self.failed() {
            return None;
        }
        Some(node)
    }

    /// 读取 `{m}` / `{m,}` / `{m,n}` 里的十进制数字。
    /// 返回 None 表示「没有合法数字」（allowEmpty=false 且为空或超限报错）。
    fn read_repeat_count(&mut self, allow_empty: bool) -> Option<usize> {
        let mut digits = String::new();
        while Self::is_digit(self.peek(0)) {
            digits.push(self.next() as u8 as char);
        }
        if !(allow_empty || !digits.is_empty()) {
            return None;
        }
        let mut value = 0usize;
        for ch in digits.chars() {
            value = value * 10 + (ch as u8 - b'0') as usize;
            if value > MAX_REPEAT as usize {
                self.fail(format!("重复次数不能超过 {}", MAX_REPEAT));
                return None;
            }
        }
        Some(value)
    }

    /// 解析 {m} / {m,} / {m,n}（可带非贪婪后缀）成一个 Repeat 节点。
    fn parse_repeat(&mut self, node: Box<RegexNode>) -> Option<Box<RegexNode>> {
        self.next(); // '{'
        let minimum = match self.read_repeat_count(false) {
            Some(value) if !self.failed() => value,
            _ => {
                if !self.failed() {
                    self.fail("重复次数缺少下限数字".to_string());
                }
                return None;
            }
        };
        if self.failed() {
            return None;
        }
        let mut unbounded = false;
        let mut has_comma = false;
        let mut maximum = minimum;
        if self.peek(0) == b',' as u32 {
            has_comma = true;
            self.next();
            unbounded = !Self::is_digit(self.peek(0));
            match self.read_repeat_count(true) {
                Some(value) if !self.failed() => maximum = value,
                _ => return None,
            }
        }
        if self.peek(0) != b'}' as u32 {
            self.fail("重复次数缺少右花括号 }".to_string());
            return None;
        }
        self.next();
        if !has_comma {
            unbounded = false;
            maximum = minimum;
        }
        if !unbounded && maximum < minimum {
            self.fail("重复次数上限小于下限".to_string());
            return None;
        }
        let lazy = self.peek(0) == b'?' as u32;
        if lazy {
            self.next();
        }
        let mut result = RegexNode::new(NodeKind::Repeat);
        result.left = Some(node);
        result.lazy = lazy;
        result.min = minimum as i32;
        result.max = if unbounded { -1 } else { maximum as i32 };
        Some(result)
    }

    /// atom := '(' '?:'? alt ')' | '[' class ']' | '\' 转义 | '.' | 断言 | 普通字符
    fn parse_atom(&mut self) -> Option<Box<RegexNode>> {
        let ch = self.peek(0);
        if ch == b'(' as u32 {
            self.next();
            let mut kind = NodeKind::Group;
            let mut group = 0;
            if self.peek(0) == b'?' as u32 {
                self.next();
                if self.peek(0) == b':' as u32 {
                    kind = NodeKind::Empty;
                } else if self.peek(0) == b'=' as u32 {
                    kind = NodeKind::LookAhead;
                } else if self.peek(0) == b'!' as u32 {
                    kind = NodeKind::NegativeLookAhead;
                } else {
                    self.fail(
                        "不支持的组写法：支持 (...)、(?:...)、(?=...)、(?!...)；(?i) / (?u) 只能放在模式开头"
                            .to_string(),
                    );
                    return None;
                }
                self.next();
            } else {
                self.capture_count += 1;
                group = self.capture_count;
            }
            let child = self.parse_alt()?;
            if self.failed() {
                return None;
            }
            if self.peek(0) != b')' as u32 {
                self.fail("缺少右括号 )".to_string());
                return None;
            }
            self.next();
            if kind == NodeKind::Empty {
                return Some(child);
            }
            let mut node = RegexNode::unary(kind, child);
            node.group = group;
            return Some(node);
        }
        if ch == b'[' as u32 {
            return self.parse_class();
        }
        if ch == b'\\' as u32 {
            self.next();
            return self.parse_escape(false);
        }
        if ch == b'.' as u32 {
            self.next();
            let ranges = if self.unicode {
                vec![(0, 9), (11, 12), (14, 0x2027), (0x202A, MAX_CODE_POINT)]
            } else {
                vec![(0x0, 0x9), (0xB, 0xC), (0xE, MAX_CODE_POINT)]
            };
            return Some(self.make_class(ranges));
        }
        if ch == b'^' as u32 {
            self.next();
            let mut node = RegexNode::new(NodeKind::Assertion);
            node.assertion = AssertionKind::LineStart;
            return Some(node);
        }
        if ch == b'$' as u32 {
            self.next();
            let mut node = RegexNode::new(NodeKind::Assertion);
            node.assertion = AssertionKind::LineEnd;
            return Some(node);
        }
        if ch == NONE
            || ch == b'|' as u32
            || ch == b')' as u32
            || ch == b'*' as u32
            || ch == b'+' as u32
            || ch == b'?' as u32
            || ch == b'{' as u32
            || ch == b'}' as u32
        {
            let text = self.peek_text();
            self.fail(format!("意外的字符 '{}'", text));
            return None;
        }
        self.next();
        Some(self.make_class(vec![(ch, ch)]))
    }

    /// 读取 `\` 之后的转义（调用前 `\` 已消费）。
    ///
    /// 返回普通字符、预定义类、属性类、词边界或数字反向引用节点。
    /// 词边界和反向引用由有序运行时执行；类内 `\b` 表示退格。
    fn parse_escape(&mut self, in_class: bool) -> Option<Box<RegexNode>> {
        let ch = self.next();
        if ch == NONE {
            self.fail("反斜杠后没有字符".to_string());
            return None;
        }
        if matches!(
            ch,
            v if v == b'd' as u32 || v == b'D' as u32 || v == b'w' as u32 || v == b'W' as u32
                || v == b's' as u32 || v == b'S' as u32 || v == b'h' as u32 || v == b'H' as u32
        ) {
            let lowered = (ch as u8).to_ascii_lowercase();
            let negate = (ch as u8).is_ascii_uppercase();
            let ranges = if self.unicode
                && (lowered == b'd' || lowered == b'w' || lowered == b's')
            {
                let table = unicode_ranges(if lowered == b'd' {
                    "Nd"
                } else if lowered == b'w' {
                    "Word"
                } else {
                    "White_Space"
                })?;
                let folded = self.fold_case(table);
                if negate {
                    complement_ranges(&folded)
                } else {
                    folded
                }
            } else {
                shorthand_ranges(lowered, negate)?
            };
            if ranges.is_empty() {
                self.fail(format!("\\{} 是空字符集", lowered as char));
                return None;
            }
            let mut node = RegexNode::new(NodeKind::Class);
            node.ranges = ranges;
            node.ignore_case = self.ignore_case;
            return Some(node);
        }
        if ch == b'p' as u32 || ch == b'P' as u32 {
            let negate = ch == b'P' as u32;
            if self.peek(0) != b'{' as u32 {
                self.fail(format!(
                    "\\{} 后面应跟 {{属性名}}，例如 \\p{{L}}、\\p{{Lu}}、\\p{{Nd}}",
                    ch as u8 as char
                ));
                return None;
            }
            self.next();
            let mut name = String::new();
            while self.peek(0) != NONE && self.peek(0) != b'}' as u32 {
                let point = self.next();
                if point > 0x7F {
                    self.fail("\\p{...} 的属性名只能是 ASCII".to_string());
                    return None;
                }
                name.push(point as u8 as char);
            }
            if self.peek(0) != b'}' as u32 {
                self.fail("\\p{...} 缺少右花括号 }".to_string());
                return None;
            }
            self.next();
            let base = if self.unicode {
                match unicode_ranges(&name) {
                    Some(ranges) => ranges,
                    None => {
                        self.fail(format!("未知的 Unicode 17.0.0 属性：{}", name));
                        return None;
                    }
                }
            } else {
                match property_ranges(&name) {
                    Some(ranges) => ranges,
                    None => {
                        self.fail(format!(
                            "不支持的码点属性 \\p{{{}}}（可用：L / Lu / Ll / N / Nd / Z / Zs / P / S / C，或 POSIX 类名 alpha / digit / alnum / space / word …）",
                            name
                        ));
                        return None;
                    }
                }
            };
            let folded = self.fold_case(base);
            let ranges = if negate {
                complement_ranges(&folded)
            } else {
                folded
            };
            let mut node = RegexNode::new(NodeKind::Class);
            node.ranges = ranges;
            node.ignore_case = self.ignore_case;
            return Some(node);
        }
        if ch == b'o' as u32 {
            // \o{101} 八进制码点
            if self.peek(0) != b'{' as u32 {
                self.fail("\\o 后面应跟 {八进制码点}".to_string());
                return None;
            }
            self.next();
            let mut value = 0u32;
            let mut any = false;
            while (b'0' as u32..=b'7' as u32).contains(&self.peek(0)) {
                value = value * 8 + (self.next() - b'0' as u32);
                any = true;
                if value > MAX_CODE_POINT {
                    self.fail("八进制码点超出 Unicode 范围".to_string());
                    return None;
                }
            }
            if !any || self.peek(0) != b'}' as u32 {
                self.fail("\\o{...} 里的八进制码点不合法".to_string());
                return None;
            }
            self.next();
            return Some(self.make_class(vec![(value, value)]));
        }
        if (ch == b'b' as u32 && !in_class) || ch == b'B' as u32 {
            if in_class {
                self.fail("字符类内不支持 \\B".to_string());
                return None;
            }
            return Some(RegexNode::new(if ch == b'b' as u32 {
                NodeKind::WordBoundary
            } else {
                NodeKind::NotWordBoundary
            }));
        }
        if (b'1' as u32..=b'9' as u32).contains(&ch) {
            if in_class {
                self.fail("字符类内不支持反向引用".to_string());
                return None;
            }
            let mut group = (ch - b'0' as u32) as i32;
            while Self::is_digit(self.peek(0)) {
                if group > MAX_REPEAT {
                    self.fail("反向引用编号过大".to_string());
                    return None;
                }
                group = group * 10 + (self.next() - b'0' as u32) as i32;
            }
            self.max_reference = self.max_reference.max(group);
            let mut node = RegexNode::new(NodeKind::Backref);
            node.group = group;
            node.ignore_case = self.ignore_case;
            return Some(node);
        }
        if ch == b'k' as u32 || ch == b'g' as u32 {
            self.fail("暂不支持命名反向引用，请使用数字编号 \\1、\\2".to_string());
            return None;
        }
        let value = self.escaped_value(ch);
        Some(self.make_class(vec![(value, value)]))
    }

    /// 把简单转义还原成码点（`\n` / `\xHH` / `\uHHHH` / `\u{H…}`）。
    fn escaped_value(&mut self, ch: u32) -> u32 {
        match ch {
            v if v == b'n' as u32 => 0x0A,
            v if v == b'r' as u32 => 0x0D,
            v if v == b't' as u32 => 0x09,
            v if v == b'f' as u32 => 0x0C,
            v if v == b'v' as u32 => 0x0B,
            v if v == b'a' as u32 => 0x7,
            v if v == b'e' as u32 => 0x1B,
            v if v == b'b' as u32 => 0x8,
            v if v == b'0' as u32 => 0x0,
            _ => {
                if ch == b'x' as u32 {
                    return self.read_hex(2, "\\xHH");
                }
                if ch == b'u' as u32 {
                    if self.peek(0) == b'{' as u32 {
                        self.next();
                        let mut digits = Vec::new();
                        while Self::is_hex_digit(self.peek(0)) {
                            digits.push(self.next());
                        }
                        if digits.is_empty() || self.peek(0) != b'}' as u32 {
                            self.fail("\\u{...} 里的码点不合法".to_string());
                            return 0;
                        }
                        self.next();
                        let mut value = 0u32;
                        for digit in digits {
                            value = value * 16 + Self::hex_value(digit);
                            if value > MAX_CODE_POINT {
                                self.fail("\\u{...} 里的码点超出 Unicode 范围".to_string());
                                return 0;
                            }
                        }
                        return value;
                    }
                    return self.read_hex(4, "\\uHHHH");
                }
                if ch == b'U' as u32 {
                    return self.read_hex(8, "\\UHHHHHHHH");
                }
                ch
            }
        }
    }

    /// 读固定位数的十六进制转义；位数不够或超范围返回 0 并报错。
    fn read_hex(&mut self, count: usize, what: &str) -> u32 {
        let mut value = 0u32;
        for _ in 0..count {
            if !Self::is_hex_digit(self.peek(0)) {
                self.fail(format!("{} 需要 {} 位十六进制数字", what, count));
                return 0;
            }
            value = value * 16 + Self::hex_value(self.next());
        }
        if value > MAX_CODE_POINT {
            self.fail(format!("{} 超出 Unicode 范围", what));
            return 0;
        }
        value
    }

    /// class := '[' '^'? ('[' ':' … ':' ']' | item)* ']'
    #[allow(unused_assignments)] // 忠实移植 C++ 的控制流，先赋初值再覆盖
    fn parse_class(&mut self) -> Option<Box<RegexNode>> {
        self.next(); // '['
        let mut negate = false;
        if self.peek(0) == b'^' as u32 {
            self.next();
            negate = true;
        }
        let mut ranges: Vec<(u32, u32)> = Vec::new();
        let mut first = true;
        while !self.failed() {
            let ch = self.peek(0);
            if ch == NONE {
                self.fail("字符集缺少右括号 ]".to_string());
                return None;
            }
            if ch == b']' as u32 && !first {
                self.next();
                break;
            }
            // [[:alpha:]] / [[:^alpha:]]
            if ch == b'[' as u32 && self.peek(1) == b':' as u32 {
                self.next();
                self.next();
                let mut class_negate = false;
                if self.peek(0) == b'^' as u32 {
                    self.next();
                    class_negate = true;
                }
                let mut name = String::new();
                while self.peek(0) != NONE
                    && !(self.peek(0) == b':' as u32 && self.peek(1) == b']' as u32)
                {
                    let point = self.next();
                    if point > 0x7F {
                        self.fail("[[:...:]] 里的类名只能是 ASCII".to_string());
                        return None;
                    }
                    name.push(point as u8 as char);
                }
                if self.peek(0) == NONE {
                    self.fail("[[:...:]] 缺少结尾的 :]]".to_string());
                    return None;
                }
                self.next();
                self.next();
                let known_addition = if self.unicode {
                    match unicode_ranges(&name) {
                        Some(addition) => {
                            let folded = self.fold_case(addition);
                            let addition = if class_negate {
                                complement_ranges(&folded)
                            } else {
                                folded
                            };
                            Some(addition)
                        }
                        None => None,
                    }
                } else {
                    posix_class_ranges(&name, class_negate)
                };
                let addition = match known_addition {
                    Some(addition) => addition,
                    None => {
                        self.fail(format!("不支持的字符类名 [:{}:]", name));
                        return None;
                    }
                };
                union_ranges(&mut ranges, &addition);
                first = false;
                continue;
            }
            first = false;
            let mut start = 0u32;
            let mut is_single = false;
            if ch == b'\\' as u32 {
                self.next();
                let saved_case = self.ignore_case;
                if !matches!(
                    self.peek(0),
                    v if v == b'd' as u32 || v == b'D' as u32 || v == b'w' as u32 || v == b'W' as u32
                        || v == b's' as u32 || v == b'S' as u32 || v == b'h' as u32 || v == b'H' as u32
                        || v == b'p' as u32 || v == b'P' as u32
                ) {
                    self.ignore_case = false;
                }
                let node = self.parse_escape(true);
                self.ignore_case = saved_case;
                let node = node?;
                if node.ranges.len() != 1 || node.ranges[0].0 != node.ranges[0].1 {
                    union_ranges(&mut ranges, &node.ranges);
                    continue;
                }
                is_single = true;
                start = node.ranges[0].0;
            } else {
                self.next();
                start = ch;
                is_single = true;
            }
            if !is_single {
                continue;
            }
            // 区间 a-z：'-' 后面必须还有字符，且不是 ']'
            if self.peek(0) == b'-' as u32 && self.peek(1) != NONE && self.peek(1) != b']' as u32
            {
                self.next();
                let end = if self.peek(0) == b'\\' as u32 {
                    self.next();
                    let saved_case = self.ignore_case;
                    self.ignore_case = false;
                    let node = self.parse_escape(true);
                    self.ignore_case = saved_case;
                    let node = node?;
                    if node.kind != NodeKind::Class
                        || node.ranges.len() != 1
                        || node.ranges[0].0 != node.ranges[0].1
                    {
                        self.fail("字符集区间的右端点不能是字符类 / 预定义类".to_string());
                        return None;
                    }
                    node.ranges[0].0
                } else {
                    self.next()
                };
                if start > end {
                    self.fail(format!(
                        "字符集区间 {}-{} 顺序颠倒",
                        render_point(start),
                        render_point(end)
                    ));
                    return None;
                }
                ranges.push((start, end));
                continue;
            }
            ranges.push((start, start));
        }
        if self.failed() {
            return None;
        }
        let normalized = self.fold_case(normalize_ranges(ranges));
        let ranges = if negate {
            complement_ranges(&normalized)
        } else {
            normalized
        };
        if ranges.is_empty() {
            self.fail("字符集不能为空".to_string());
            return None;
        }
        let mut node = RegexNode::new(NodeKind::Class);
        node.ranges = ranges;
        node.ignore_case = self.ignore_case;
        Some(node)
    }

    /// 构造一个带码点区间的 Class 节点。
    fn make_class(&self, ranges: Vec<(u32, u32)>) -> Box<RegexNode> {
        let mut node = RegexNode::new(NodeKind::Class);
        node.ranges = self.fold_case(ranges);
        node.ignore_case = self.ignore_case;
        node
    }

    /// 按 ASCII / Unicode 简单折叠规则扩展字符集合。
    fn fold_case(&self, ranges: Vec<(u32, u32)>) -> Vec<(u32, u32)> {
        if !self.ignore_case {
            return normalize_ranges(ranges);
        }
        let original = normalize_ranges(ranges);
        let mut result = original.clone();
        if self.unicode {
            let mut targets: BTreeSet<u32> = BTreeSet::new();
            for &(a, b) in PE_UNICODE_CASE_PAIRS {
                if ranges_contain(&original, a) || ranges_contain(&original, b) {
                    targets.insert(b);
                }
            }
            for &(a, b) in PE_UNICODE_CASE_PAIRS {
                if targets.contains(&b) {
                    result.push((a, a));
                    result.push((b, b));
                }
            }
        } else {
            for ch in (b'A' as u32)..=(b'Z' as u32) {
                if ranges_contain(&original, ch) || ranges_contain(&original, ch + 32) {
                    result.push((ch, ch));
                    result.push((ch + 32, ch + 32));
                }
            }
        }
        normalize_ranges(result)
    }
}

// ---------------------------------------------------------------------------
// NFA / DFA
// ---------------------------------------------------------------------------

/// 划分出来的一个字符类（一列按码点排序的不相交区间）。
#[derive(Clone, Debug)]
pub struct RegexCell {
    /// 代表码点（用于取转移）
    pub representative: u32,
    /// 该类包含的码点区间
    pub ranges: Vec<(u32, u32)>,
}

/// 一条正则编译出的极小 DFA。
#[derive(Clone, Debug, Default)]
pub struct DfaProgram {
    /// 原始正则文本
    pub pattern: String,
    /// 状态数（含陷阱状态）
    pub state_count: i32,
    /// 起始状态编号
    pub start: i32,
    /// 陷阱状态编号
    pub trap: i32,
    /// 接受状态集合
    pub accept: BTreeSet<i32>,
    /// [状态][字符类] = 目标状态
    pub transitions: BTreeMap<i32, BTreeMap<i32, i32>>,
}

/// 一条已编译的正则（名字 + 模式 + DFA）。
#[derive(Clone, Debug, Default)]
pub struct CompiledRegex {
    /// Token 名
    pub name: String,
    /// 原始正则文本
    pub pattern: String,
    /// 编译结果
    pub dfa: DfaProgram,
}

/// 批量编译结果：共享一份字符类划分。
#[derive(Clone, Debug, Default)]
pub struct RegexCompileResult {
    /// 字符类划分（下标即 DFA 字母表）
    pub cells: Vec<RegexCell>,
    /// 字节(0..255) -> 字符类编号
    pub byte_map: Vec<i32>,
    /// 每条正则的编译结果
    pub compiled: Vec<CompiledRegex>,
}

/// Thompson 构造的 NFA；转移符号是字符类编号。
struct RegexNfa {
    cells: Vec<RegexCell>,
    trans: BTreeMap<i32, BTreeMap<i32, BTreeSet<i32>>>,
    eps: BTreeMap<i32, BTreeSet<i32>>,
    start: i32,
    accept: i32,
    state_count: i32,
}

impl RegexNfa {
    /// 用字符类单元格表 `cells` 构造 NFA 构建器。
    fn new(cells: Vec<RegexCell>) -> RegexNfa {
        RegexNfa {
            cells,
            trans: BTreeMap::new(),
            eps: BTreeMap::new(),
            start: 0,
            accept: 0,
            state_count: 0,
        }
    }

    /// 由 AST 构建 NFA，并记录起点状态与接受状态；AST 节点缺子节点时返回错误。
    ///
    /// # Errors
    /// 某类 AST 节点按语法应带子节点却为空时返回内部一致性错误。
    fn build(&mut self, ast: &RegexNode) -> Result<(), Error> {
        let (start, accept) = self.build_node(ast)?;
        self.start = start;
        self.accept = accept;
        Ok(())
    }

    /// 分配一个新状态编号并初始化其转移表与 ε 边表，返回该编号。
    fn new_state(&mut self) -> i32 {
        let state = self.state_count;
        self.state_count += 1;
        self.trans.insert(state, BTreeMap::new());
        self.eps.insert(state, BTreeSet::new());
        state
    }

    /// 把码点区间映射成字符类编号集合。
    fn symbols_of(&self, ranges: &[(u32, u32)]) -> Vec<i32> {
        let mut symbols = BTreeSet::new();
        for (index, cell) in self.cells.iter().enumerate() {
            if ranges_contain(ranges, cell.representative) {
                symbols.insert(index as i32);
            }
        }
        symbols.into_iter().collect()
    }

    /// 为 `start` 到 `end` 添加覆盖给定码点区间的全部字符类转移边。
    fn add_class_edges(&mut self, start: i32, end: i32, ranges: &[(u32, u32)]) {
        for symbol in self.symbols_of(ranges) {
            self.trans
                .entry(start)
                .or_default()
                .entry(symbol)
                .or_default()
                .insert(end);
        }
    }

    /// 递归构造某个 AST 子节点对应的 NFA 片段，返回 (起点, 终点)。
    ///
    /// # Errors
    /// 节点缺少语法要求的子节点时返回内部一致性错误，绝不 panic。
    fn build_node(&mut self, node: &RegexNode) -> Result<(i32, i32), Error> {
        // 取 AST 子节点；缺失时返回错误而不是内部 panic。
        fn child_of<'a>(opt: Option<&'a RegexNode>, kind: &str) -> Result<&'a RegexNode, Error> {
            opt.ok_or_else(|| Error {
                message: format!("{kind} 节点缺少子节点"),
                line: 0,
            })
        }
        match node.kind {
            NodeKind::Class => {
                let start = self.new_state();
                let end = self.new_state();
                self.add_class_edges(start, end, &node.ranges);
                Ok((start, end))
            }
            NodeKind::Group => {
                let child = child_of(node.left.as_deref(), "Group")?;
                self.build_node(child)
            }
            NodeKind::Assertion | NodeKind::Empty => {
                // build_dfa 在入口拒绝上下文断言，Assertion 分支不会用于生成可执行 DFA。
                let start = self.new_state();
                let end = self.new_state();
                self.eps.entry(start).or_default().insert(end);
                Ok((start, end))
            }
            NodeKind::Concat => {
                let left = child_of(node.left.as_deref(), "Concat 左")?;
                let right = child_of(node.right.as_deref(), "Concat 右")?;
                let (ls, le) = self.build_node(left)?;
                let (rs, re) = self.build_node(right)?;
                self.eps.entry(le).or_default().insert(rs);
                Ok((ls, re))
            }
            NodeKind::Alt => {
                let left = child_of(node.left.as_deref(), "Alt 左")?;
                let right = child_of(node.right.as_deref(), "Alt 右")?;
                let (ls, le) = self.build_node(left)?;
                let (rs, re) = self.build_node(right)?;
                let start = self.new_state();
                let end = self.new_state();
                self.eps.entry(start).or_default().insert(ls);
                self.eps.entry(start).or_default().insert(rs);
                self.eps.entry(le).or_default().insert(end);
                self.eps.entry(re).or_default().insert(end);
                Ok((start, end))
            }
            NodeKind::Star => {
                let sub_node = child_of(node.left.as_deref(), "Star")?;
                let (ss, se) = self.build_node(sub_node)?;
                let start = self.new_state();
                let end = self.new_state();
                self.eps.entry(start).or_default().insert(ss);
                self.eps.entry(start).or_default().insert(end);
                self.eps.entry(se).or_default().insert(ss);
                self.eps.entry(se).or_default().insert(end);
                Ok((start, end))
            }
            NodeKind::Plus => {
                let sub_node = child_of(node.left.as_deref(), "Plus")?;
                let (ss, se) = self.build_node(sub_node)?;
                let start = self.new_state();
                let end = self.new_state();
                self.eps.entry(start).or_default().insert(ss);
                self.eps.entry(se).or_default().insert(ss);
                self.eps.entry(se).or_default().insert(end);
                Ok((start, end))
            }
            NodeKind::Opt => {
                let sub_node = child_of(node.left.as_deref(), "Opt")?;
                let (ss, se) = self.build_node(sub_node)?;
                let start = self.new_state();
                let end = self.new_state();
                self.eps.entry(start).or_default().insert(ss);
                self.eps.entry(start).or_default().insert(end);
                self.eps.entry(se).or_default().insert(end);
                Ok((start, end))
            }
            NodeKind::Repeat | _ => {
                // {m,n}：串 m 份子片段，再接 n-m 份「可选」（子片段只构造一次就共享
                // 状态会破坏 Thompson 的「一个片段一个入口」约定，所以逐份重建）。
                let sub_node = child_of(node.left.as_deref(), "Repeat")?;
                let start = self.new_state();
                let mut tail = start;
                for _ in 0..node.min {
                    let (ps, pe) = self.build_node(sub_node)?;
                    self.eps.entry(tail).or_default().insert(ps);
                    tail = pe;
                }
                let end = self.new_state();
                if node.max < 0 {
                    let (ps, pe) = self.build_node(sub_node)?;
                    self.eps.entry(tail).or_default().insert(ps);
                    self.eps.entry(pe).or_default().insert(ps);
                    self.eps.entry(tail).or_default().insert(end);
                    self.eps.entry(pe).or_default().insert(end);
                    return Ok((start, end));
                }
                for _ in node.min..node.max {
                    let (ps, pe) = self.build_node(sub_node)?;
                    self.eps.entry(tail).or_default().insert(ps);
                    self.eps.entry(tail).or_default().insert(end);
                    tail = pe;
                }
                self.eps.entry(tail).or_default().insert(end);
                Ok((start, end))
            }
        }
    }
}

/// ε 闭包。
fn epsilon_closure(nfa: &RegexNfa, states: &BTreeSet<i32>) -> BTreeSet<i32> {
    let mut stack: Vec<i32> = states.iter().copied().collect();
    let mut closure = states.clone();
    while let Some(state) = stack.pop() {
        if let Some(targets) = nfa.eps.get(&state) {
            for &target in targets {
                if closure.insert(target) {
                    stack.push(target);
                }
            }
        }
    }
    closure
}

/// 子集构造：NFA -> DFA（补齐陷阱状态，转移全覆盖）。
///
/// 返回状态总数（含陷阱状态）；状态集合查表一律用 `get`，绝不靠字典下标
/// 假定键必然存在，避免内部数据异常时直接 panic。
///
/// # Errors
/// 队列里的状态集合没有编号时返回内部一致性错误。
#[allow(clippy::type_complexity)]
fn subset_construction(
    nfa: &RegexNfa,
    alphabet: &[i32],
    out_transitions: &mut BTreeMap<i32, BTreeMap<i32, i32>>,
    out_start: &mut i32,
    out_accept: &mut BTreeSet<i32>,
    out_trap: &mut i32,
) -> Result<i32, Error> {
    // 初始状态是 NFA 开始状态的 ε 闭包；每个闭包对应唯一一个 DFA 状态编号。
    let start_set: BTreeSet<i32> = [nfa.start].into_iter().collect();
    let start_closure = epsilon_closure(nfa, &start_set);
    let mut state_map: BTreeMap<BTreeSet<i32>, i32> = BTreeMap::new();
    state_map.insert(start_closure.clone(), 0);
    let mut transitions: BTreeMap<i32, BTreeMap<i32, i32>> = BTreeMap::new();
    let mut queue: std::collections::VecDeque<BTreeSet<i32>> = std::collections::VecDeque::new();
    queue.push_back(start_closure);
    let mut next_id = 1i32;
    // 广度优先展开每个 DFA 状态：先按字符类收集后继 NFA 状态，再求 ε 闭包并分配编号。
    while let Some(current) = queue.pop_front() {
        let current_id = match state_map.get(&current) {
            Some(&id) => id,
            None => {
                return Err(Error {
                    message: "子集构造：状态集合缺少编号".to_string(),
                    line: 0,
                })
            }
        };
        if current.contains(&nfa.accept) {
            out_accept.insert(current_id);
        }
        let mut row: BTreeMap<i32, i32> = BTreeMap::new();
        for &symbol in alphabet {
            let mut following = BTreeSet::new();
            for &state in &current {
                if let Some(row_map) = nfa.trans.get(&state) {
                    if let Some(targets) = row_map.get(&symbol) {
                        following.extend(targets.iter().copied());
                    }
                }
            }
            if following.is_empty() {
                continue;
            }
            let closure = epsilon_closure(nfa, &following);
            // 闭包首次出现时分配新编号并入队，之后只按编号填转移表。
            let target_id = match state_map.get(&closure) {
                Some(&id) => id,
                None => {
                    let id = next_id;
                    next_id += 1;
                    state_map.insert(closure.clone(), id);
                    queue.push_back(closure);
                    id
                }
            };
            row.insert(symbol, target_id);
        }
        transitions.insert(current_id, row);
    }
    // 补齐陷阱状态与各缺失转移，保证 DFA 的转移表在字母表上完全覆盖。
    let trap = next_id;
    for &symbol in alphabet {
        transitions
            .entry(trap)
            .or_default()
            .insert(symbol, trap);
    }
    for state in 0..next_id {
        for &symbol in alphabet {
            transitions
                .entry(state)
                .or_default()
                .entry(symbol)
                .or_insert(trap);
        }
    }
    *out_transitions = transitions;
    *out_start = 0;
    *out_trap = trap;
    Ok(next_id)
}

/// 划分法最小化（保留陷阱状态）；所有字典查表均走 `get`，缺项返回错误而非 panic。
///
/// # Errors
/// 转移表缺行、缺列，或起始／陷阱状态没有对应划分时返回错误。
#[allow(clippy::too_many_arguments)]
fn minimize(
    transitions: &BTreeMap<i32, BTreeMap<i32, i32>>,
    start: i32,
    accept: &BTreeSet<i32>,
    trap: i32,
    alphabet: &[i32],
    out_transitions: &mut BTreeMap<i32, BTreeMap<i32, i32>>,
    out_start: &mut i32,
    out_accept: &mut BTreeSet<i32>,
    out_trap: &mut i32,
    out_state_count: &mut i32,
) -> Result<(), Error> {
    // 取状态转移行；缺行时返回内部一致性错误。
    let row_of = |state: i32| -> Result<&BTreeMap<i32, i32>, Error> {
        transitions.get(&state).ok_or_else(|| Error {
            message: format!("最小化输入缺少状态 {state} 的转移行"),
            line: 0,
        })
    };
    // 取某一字符类上的目标状态；缺列时返回内部一致性错误。
    let target_of = |row: &BTreeMap<i32, i32>, symbol: i32| -> Result<i32, Error> {
        row.get(&symbol).copied().ok_or_else(|| Error {
            message: format!("最小化输入缺少字符类 {symbol} 的转移列"),
            line: 0,
        })
    };
    // 取状态所属的等价类编号；缺项时返回内部一致性错误。
    let group_of = |map: &BTreeMap<i32, i32>, state: i32| -> Result<i32, Error> {
        map.get(&state).copied().ok_or_else(|| Error {
            message: format!("最小化输入缺少状态 {state} 所属的等价类"),
            line: 0,
        })
    };

    // 可达性分析：从起始状态出发按字母表遍历
    let mut reachable = BTreeSet::new();
    let mut stack = vec![start];
    while let Some(state) = stack.pop() {
        if !reachable.insert(state) {
            continue;
        }
        let row = row_of(state)?;
        for &symbol in alphabet {
            stack.push(target_of(row, symbol)?);
        }
    }
    // 初始划分：非接受 / 接受两组（空组不占编号）
    let mut partitions: Vec<Vec<i32>> = Vec::new();
    let mut accepting = Vec::new();
    let mut others = Vec::new();
    for &state in &reachable {
        if accept.contains(&state) {
            accepting.push(state);
        } else {
            others.push(state);
        }
    }
    if !others.is_empty() {
        partitions.push(others);
    }
    if !accepting.is_empty() {
        partitions.push(accepting);
    }
    // 为一份划分重建「状态 -> 等价类编号」映射。
    let rebuild_groups = |partitions: &[Vec<i32>]| -> BTreeMap<i32, i32> {
        let mut map = BTreeMap::new();
        for (index, group) in partitions.iter().enumerate() {
            for &state in group {
                map.insert(state, index as i32);
            }
        }
        map
    };
    let mut state_to_group = rebuild_groups(&partitions);
    // Hopcroft 风格的反复细化：按「各符号的目标组」签名拆组，组数不再增加即收敛
    loop {
        let mut refined: Vec<Vec<i32>> = Vec::new();
        for group in &partitions {
            let mut buckets: Vec<(Vec<i32>, Vec<i32>)> = Vec::new();
            for &state in group {
                let mut signature = Vec::with_capacity(alphabet.len());
                let row = row_of(state)?;
                for &symbol in alphabet {
                    signature.push(group_of(&state_to_group, target_of(row, symbol)?)?);
                }
                match buckets.iter_mut().find(|(sig, _)| *sig == signature) {
                    Some((_, states)) => states.push(state),
                    None => buckets.push((signature, vec![state])),
                }
            }
            for (_, states) in buckets {
                refined.push(states);
            }
        }
        if refined.len() == partitions.len() {
            break;
        }
        partitions = refined;
        state_to_group = rebuild_groups(&partitions);
    }
    // 每个等价类选首个状态作代表，重建类间转移
    let mut new_transitions: BTreeMap<i32, BTreeMap<i32, i32>> = BTreeMap::new();
    for (index, group) in partitions.iter().enumerate() {
        let representative = match group.first() {
            Some(&state) => state,
            None => {
                return Err(Error {
                    message: "最小化输入出现空的等价类".to_string(),
                    line: 0,
                })
            }
        };
        let row = row_of(representative)?;
        for &symbol in alphabet {
            let group_id = group_of(&state_to_group, target_of(row, symbol)?)?;
            new_transitions
                .entry(index as i32)
                .or_default()
                .insert(symbol, group_id);
        }
    }
    out_accept.clear();
    for state in accept {
        if let Some(&group) = state_to_group.get(state) {
            out_accept.insert(group);
        }
    }
    *out_transitions = new_transitions;
    *out_start = group_of(&state_to_group, start)?;
    *out_trap = group_of(&state_to_group, trap)?;
    *out_state_count = partitions.len() as i32;
    Ok(())
}

// ---------------------------------------------------------------------------
// 公开 API
// ---------------------------------------------------------------------------

/// 解析一条正则，返回 AST；正则语法有误返回错误。
pub fn parse(pattern: &str) -> Result<Box<RegexNode>, Error> {
    let mut parser = RegexParser::new(pattern);
    match parser.parse() {
        Some(node) => Ok(node),
        None => {
            let message = parser
                .error
                .unwrap_or_else(|| "正则解析失败但未记录错误".to_string());
            Err(Error {
                message,
                line: 0,
            })
        }
    }
}

/// 收集 AST 里出现过的所有码点区间表，按出现顺序追加。
pub fn collect_class_sets(node: &RegexNode, found: &mut Vec<Vec<(u32, u32)>>) {
    match node.kind {
        NodeKind::Class => found.push(node.ranges.clone()),
        NodeKind::Concat | NodeKind::Alt => {
            if let Some(left) = node.left.as_deref() {
                collect_class_sets(left, found);
            }
            if let Some(right) = node.right.as_deref() {
                collect_class_sets(right, found);
            }
        }
        NodeKind::Group
        | NodeKind::LookAhead
        | NodeKind::NegativeLookAhead
        | NodeKind::Star
        | NodeKind::Plus
        | NodeKind::Opt
        | NodeKind::Repeat => {
            if let Some(left) = node.left.as_deref() {
                collect_class_sets(left, found);
            }
        }
        NodeKind::Assertion | NodeKind::Empty | NodeKind::WordBoundary
        | NodeKind::NotWordBoundary | NodeKind::Backref => {}
    }
}

/// 把若干码点区间表划分成互不相交的字符类。
///
/// 用「区间端点扫描」切分 0..U+10FFFF：每个端点把码点轴切开，落在同一段里的
/// 码点对各集合的属于关系完全相同，所以一段就是一个字符类。
/// 返回（字符类列表，字节(0..255) 到类编号的映射）。
pub fn char_classes(class_sets: &[Vec<(u32, u32)>]) -> (Vec<RegexCell>, Vec<i32>) {
    // 端点扫描：每个码点只要知道「是不是某个集合的区间起点 / 终点」，就能把
    // 0..U+10FFFF 切成一列等价的段。
    let mut starts: BTreeSet<u32> = BTreeSet::new();
    starts.insert(0);
    let mut range_lists: Vec<Vec<(u32, u32)>> = Vec::with_capacity(class_sets.len());
    for list in class_sets {
        let ranges = normalize_ranges(list.clone());
        for &(first, last) in &ranges {
            starts.insert(first);
            if last < MAX_CODE_POINT {
                starts.insert(last + 1);
            }
        }
        range_lists.push(ranges);
    }
    let bounds: Vec<u32> = starts.into_iter().collect();
    /// 按「所属码点区间签名」对码点轴分段时的一个片段：签名、起止码点。
    struct Segment {
        signature: Vec<bool>,
        first: u32,
        last: u32,
    }
    let mut segments: Vec<Segment> = Vec::new();
    for (index, &first) in bounds.iter().enumerate() {
        let last = if index + 1 < bounds.len() {
            bounds[index + 1] - 1
        } else {
            MAX_CODE_POINT
        };
        let signature: Vec<bool> = range_lists
            .iter()
            .map(|ranges| ranges_contain(ranges, first))
            .collect();
        if let Some(back) = segments.last_mut() {
            if back.signature == signature {
                back.last = last;
                continue;
            }
        }
        segments.push(Segment {
            signature,
            first,
            last,
        });
    }
    // 相邻且签名相同的段已在上面合并，所以每一段就是一个字符类
    let cells: Vec<RegexCell> = segments
        .into_iter()
        .map(|segment| RegexCell {
            representative: segment.first,
            ranges: vec![(segment.first, segment.last)],
        })
        .collect();
    // 字节映射：给定首字节（以及续字节个数的上下文），能命中的最低类编号。
    // 只用于运行时早退与「整段按字节判它不可能属于某类」的快速排除；真正判等
    // 仍然看整码点落在哪个类里，所以这里给保守值（同一首字节的类取最小编号）。
    let mut byte_map: Vec<i32> = vec![-1; 256];
    for (index, cell) in cells.iter().enumerate() {
        for &(first, last) in &cell.ranges {
            for code in 0..256i32 {
                if code < 0x80 {
                    let point = code as u32;
                    if point < first || point > last {
                        continue;
                    }
                    if byte_map[code as usize] < 0 {
                        byte_map[code as usize] = index as i32;
                    }
                    continue;
                }
                if code < 0xC2 {
                    continue; // 非法的首字节
                }
                let lead = code as u32;
                let (low, high) = if code < 0xE0 {
                    let low = (lead & 0x1F) << 6;
                    (low, low + 0x3F)
                } else if code < 0xF0 {
                    let low = (lead & 0x0F) << 12;
                    (low, low + 0xFFF)
                } else {
                    let low = (lead & 0x07) << 18;
                    (low, low + 0x3FFFF)
                };
                if high < first || low > last {
                    continue;
                }
                if byte_map[code as usize] < 0 {
                    byte_map[code as usize] = index as i32;
                }
            }
        }
    }
    for value in byte_map.iter_mut() {
        if *value < 0 {
            *value = 0;
        }
    }
    (cells, byte_map)
}

/// 把一条正则编译成极小 DFA；正则语法有误或包含上下文语法时返回错误。
pub fn build_dfa(pattern: &str, cells: &[RegexCell]) -> Result<DfaProgram, Error> {
    let ast = parse(pattern)?;
    if crate::regex_vm::context_required(Some(ast.as_ref())) {
        return Err(Error {
            message: "该正则包含上下文断言或反向引用，需要有序正则运行时".to_string(),
            line: 0,
        });
    }
    let mut nfa = RegexNfa::new(cells.to_vec());
    // Thompson 构造与子集构造都不使用内部 panic，异常输入一律向上返回 Error。
    nfa.build(&ast)?;
    let alphabet: Vec<i32> = (0..cells.len() as i32).collect();
    let mut transitions = BTreeMap::new();
    let mut start = 0i32;
    let mut trap = 0i32;
    let mut accept = BTreeSet::new();
    subset_construction(&nfa, &alphabet, &mut transitions, &mut start, &mut accept, &mut trap)?;
    // 子集构造后再做等价类合并，得到状态数更少但语言等价的 DFA。
    let mut minimized_transitions = BTreeMap::new();
    let mut minimized_accept = BTreeSet::new();
    let mut minimized_start = 0i32;
    let mut minimized_trap = 0i32;
    let mut minimized_count = 0i32;
    minimize(
        &transitions,
        start,
        &accept,
        trap,
        &alphabet,
        &mut minimized_transitions,
        &mut minimized_start,
        &mut minimized_accept,
        &mut minimized_trap,
        &mut minimized_count,
    )?;
    Ok(DfaProgram {
        pattern: pattern.to_string(),
        state_count: minimized_count,
        start: minimized_start,
        trap: minimized_trap,
        accept: minimized_accept,
        transitions: minimized_transitions,
    })
}

/// 把多条正则全部编译成 DFA，共用一份字符类划分。
pub fn compile_all(regex_defs: &[(String, String)]) -> Result<RegexCompileResult, Error> {
    let mut asts: Vec<Box<RegexNode>> = Vec::new();
    let mut class_sets: Vec<Vec<(u32, u32)>> = Vec::new();
    let mut defs: Vec<(String, String)> = Vec::new();
    for entry in regex_defs {
        let ast = parse(&entry.1)?;
        collect_class_sets(&ast, &mut class_sets);
        asts.push(ast);
        defs.push(entry.clone());
    }
    let (cells, byte_map) = char_classes(&class_sets);
    let mut out = RegexCompileResult {
        cells: cells.clone(),
        byte_map,
        compiled: Vec::new(),
    };
    for def in &defs {
        let dfa = build_dfa(&def.1, &cells)?;
        out.compiled.push(CompiledRegex {
            name: def.0.clone(),
            pattern: def.1.clone(),
            dfa,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 解析与dfa基本功能() {
        let ast = parse("[0-9]+").expect("解析失败");
        let (cells, _) = char_classes(&{
            let mut sets = Vec::new();
            collect_class_sets(&ast, &mut sets);
            sets
        });
        let dfa = build_dfa("[0-9]+", &cells).expect("编译失败");
        assert!(!dfa.accept.is_empty());
        // 空串不应被接受（+ 要求至少一次）
        assert!(!dfa.accept.contains(&dfa.start));
    }

    #[test]
    fn 零宽与上下文检查() {
        // 能匹配空串
        let ast = parse("a*").expect("解析失败");
        assert!(crate::regex_vm::nullable(Some(ast.as_ref())));
        // 上下文断言需要有序运行时
        let ast = parse("\\bword").expect("解析失败");
        assert!(crate::regex_vm::context_required(Some(ast.as_ref())));
        // buildDfa 应拒绝
        let (cells, _) = char_classes(&{
            let mut sets = Vec::new();
            collect_class_sets(&ast, &mut sets);
            sets
        });
        assert!(build_dfa("\\bword", &cells).is_err());
    }

    #[test]
    fn 空串dfa检测() {
        let ast = parse("a*").expect("解析失败");
        let mut sets = Vec::new();
        collect_class_sets(&ast, &mut sets);
        let (cells, _) = char_classes(&sets);
        let dfa = build_dfa("a*", &cells).expect("编译失败");
        // a* 能匹配空串：起始状态必须是接受状态
        assert!(dfa.accept.contains(&dfa.start));
    }

    #[test]
    /// 测试：非法与边界正则只返回错误或正常 DFA，不触发内部 panic。
    fn 异常正则编译不panic() {
        let (cells, _) = char_classes(&Vec::new());
        for pattern in ["", "(", "[", "*", "a{999999}", "(?:a|)+", "[^]", "a**"] {
            let _ = build_dfa(pattern, &cells);
        }
        // 合法但结构较深的式子也要能走完子集构造与最小化
        assert!(build_dfa("(a|b)*c{1,3}", &cells).is_ok());
    }
}

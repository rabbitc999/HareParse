//! 语言服务器共用的值类型：位置 / 区间 / 诊断 / 悬停 / 补全 / 大纲 / 语义高亮 / 编辑 / 代码动作。
//!
//! 位置约定与 LSP 一致：行、列都从 0 开始，列是 **UTF-16 代码单元**偏移
//! （中文一个字算 1 列，非 BMP 字符算 2 列）。

/// 文档里的一个位置（0 基行、0 基 UTF-16 列）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Position {
    /// 0 基行号。
    pub line: usize,
    /// 0 基列号，单位是 UTF-16 代码单元。
    pub column: usize,
}

impl Position {
    /// 造一个位置。
    ///
    /// # Panics
    /// 只做字段赋值，无算术与越界访问，任意取值都不会 panic。
    pub fn new(line: usize, column: usize) -> Self {
        Position { line, column }
    }
}

impl PartialOrd for Position {
    /// 借助 `Ord` 的全序实现偏序比较。
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Position {
    /// 位置比较：先比行号，行号相同再比列号。
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.line
            .cmp(&other.line)
            .then(self.column.cmp(&other.column))
    }
}

/// 一段区间（左闭右开）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Range {
    /// 起点。
    pub start: Position,
    /// 终点（不含）。
    pub end: Position,
}

impl Range {
    /// 造一段区间；不校验 `start <= end`，反转或空区间按空集处理。
    ///
    /// # Panics
    /// 只做字段赋值，任意起止位置都不会 panic。
    pub fn new(start: Position, end: Position) -> Self {
        Range { start, end }
    }

    /// 判断位置是否落在区间内（左闭右开：`start <= p < end`）。
    ///
    /// 反转或退化的区间自然不包含任何位置，不需要额外分支也不会 panic。
    pub fn contains(&self, position: Position) -> bool {
        position >= self.start && position < self.end
    }
}

/// 诊断级别；数值与 LSP 的 `DiagnosticSeverity` 对齐。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    /// 错误。
    Error = 1,
    /// 警告。
    Warning = 2,
    /// 提示信息。
    Information = 3,
    /// 弱提示（保留，暂未使用）。
    Hint = 4,
}

/// 一条诊断。
#[derive(Clone, Debug)]
pub struct Diagnostic {
    /// 出错区间。
    pub range: Range,
    /// 级别。
    pub severity: Severity,
    /// 稳定短码（`implicit-token` 之类），便于测试与抑制。
    pub code: String,
    /// 给用户看的中文说明。
    pub message: String,
}

/// 文档大纲里的一个符号。
#[derive(Clone, Debug)]
pub struct SymbolInfo {
    /// 显示名。
    pub name: String,
    /// 语义种类（`directive` / `token` / `rule`）。
    pub kind: String,
    /// 大纲里显示的补充说明。
    pub detail: String,
    /// 可跳转区间。
    pub range: Range,
}

/// 一个语义高亮 token。
#[derive(Clone, Debug)]
pub struct SemanticToken {
    /// 覆盖的区间（不能跨行）。
    pub range: Range,
    /// LSP 语义类型名（`keyword` / `type` / `function` …）。
    pub type_name: String,
}

/// 悬停结果。
#[derive(Clone, Debug, Default)]
pub struct HoverResult {
    /// 是否命中；未命中时其余字段无意义。
    pub found: bool,
    /// 命中的区间（编辑器据此画下划线）。
    pub range: Range,
    /// Markdown 正文。
    pub markdown: String,
}

/// 一条补全候选。
#[derive(Clone, Debug)]
pub struct CompletionItem {
    /// 候选文本（也是显示名）。
    pub label: String,
    /// 种类（`keyword` / `type` / `function` / `enum` / `file`）。
    pub kind: String,
    /// 补充说明。
    pub detail: String,
    /// 实际插入的文本（可能与 `label` 不同，例如带引号的路径）。
    pub insert_text: String,
}

/// 一次文本编辑。
#[derive(Clone, Debug)]
pub struct TextEdit {
    /// 被替换的区间。
    pub range: Range,
    /// 新文本。
    pub new_text: String,
}

/// 一个快速修复。
#[derive(Clone, Debug)]
pub struct CodeAction {
    /// 菜单标题。
    pub title: String,
    /// LSP 动作种类（`quickfix`）。
    pub kind: String,
    /// 要施加的编辑。
    pub edit: TextEdit,
}

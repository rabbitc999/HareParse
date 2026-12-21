//! 有序回溯正则虚拟机的编译器（对应 C++ 版 regex_vm.cpp）。
//!
//! 把 AST 编译成带显式后继的字节码：按分支顺序保存回溯点，保留捕获、
//! 零宽断言与反向引用。生成器只在规则的有序语义与 DFA 不等价（Unicode
//! 模式 / 大小写折叠 / 非贪婪 / 上下文断言 / 反向引用）时走这条路径，
//! 编译出的程序交给目标语言的运行时模板执行。

use crate::error::Error;
use crate::regex_dfa::{AssertionKind, NodeKind, RegexNode};

/// 操作码：匹配一条指令（与内嵌 C99 运行时模板保持一致）。
pub mod op {
    /// 程序结束
    pub const DONE: i32 = 0;
    /// 字符类匹配（字节位图或 Unicode 区间）
    pub const CHAR_CLASS: i32 = 1;
    /// 双分支：按序尝试
    pub const SPLIT: i32 = 2;
    /// 捕获组开 / 闭
    pub const SAVE: i32 = 3;
    /// 行首断言
    pub const LINE_START: i32 = 4;
    /// 行尾断言
    pub const LINE_END: i32 = 5;
    /// 词边界断言（value = 是否取反）
    pub const WORD_BOUNDARY: i32 = 6;
    /// 反向引用
    pub const BACKREF: i32 = 7;
    /// 前瞻断言（value = 是否取反，other = 子程序入口）
    pub const LOOKAHEAD: i32 = 8;
    /// 无界重复的防死循环卫哨
    pub const GUARD: i32 = 9;
}

/// 生成给 C99 运行时的单条正则指令。
#[derive(Clone, Debug)]
pub struct RegexVmInstruction {
    /// 操作码
    pub op: i32,
    /// 首选后继
    pub next: i32,
    /// 备选后继或断言入口
    pub other: i32,
    /// 捕获编号或断言标志
    pub value: i32,
    /// Unicode 区间在扁平表中的起点
    pub range_offset: i32,
    /// Unicode 区间数
    pub range_count: i32,
    /// 字节字符类位图
    pub bits: [u32; 32],
}

impl Default for RegexVmInstruction {
    /// 创建一条字段全零的回溯字节码指令。
    fn default() -> Self {
        RegexVmInstruction {
            op: 0,
            next: 0,
            other: 0,
            value: 0,
            range_offset: 0,
            range_count: 0,
            bits: [0; 32],
        }
    }
}

/// 一条有序回溯程序。
#[derive(Clone, Debug, Default)]
pub struct RegexVmProgram {
    /// 指令数组
    pub code: Vec<RegexVmInstruction>,
    /// 程序入口
    pub entry: i32,
    /// 是否按 UTF-8 码点执行
    pub unicode: bool,
    /// Unicode 区间的起止值
    pub ranges: Vec<u32>,
    /// 捕获组总数
    pub groups: i32,
}

/// 识别模式开头的 `(?u)` 标志。
pub fn unicode_mode(pattern: &str) -> bool {
    let bytes = pattern.as_bytes();
    let mut unicode = false;
    let mut pos = 0usize;
    while bytes.len() >= pos + 2 && &bytes[pos..pos + 2] == b"(?" {
        let mut end = pos + 2;
        let mut found = false;
        while end < bytes.len() && (bytes[end] == b'i' || bytes[end] == b'u') {
            if bytes[end] == b'u' {
                found = true;
            }
            end += 1;
        }
        if end == pos + 2 || end >= bytes.len() || bytes[end] != b')' {
            break;
        }
        unicode = unicode || found;
        pos = end + 1;
    }
    unicode
}

/// 检查 DFA 无法表达的上下文节点（断言 / 前瞻 / 词边界 / 反向引用）。
pub fn context_required(node: Option<&RegexNode>) -> bool {
    let Some(node) = node else {
        return false;
    };
    matches!(
        node.kind,
        NodeKind::Assertion
            | NodeKind::LookAhead
            | NodeKind::NegativeLookAhead
            | NodeKind::WordBoundary
            | NodeKind::NotWordBoundary
            | NodeKind::Backref
    ) || context_required(node.left.as_deref())
        || context_required(node.right.as_deref())
}

/// 判断表达式是否需要有序正则运行时（DFA 语义不等价的场合）。
pub fn required(node: Option<&RegexNode>) -> bool {
    let Some(node) = node else {
        return false;
    };
    node.unicode
        || node.ignore_case
        || node.lazy
        || matches!(
            node.kind,
            NodeKind::Assertion
                | NodeKind::LookAhead
                | NodeKind::NegativeLookAhead
                | NodeKind::WordBoundary
                | NodeKind::NotWordBoundary
                | NodeKind::Backref
        )
        || required(node.left.as_deref())
        || required(node.right.as_deref())
}

/// 收集捕获组的表达式（组号 -> 组体节点）。
fn collect_groups<'a>(
    node: Option<&'a RegexNode>,
    groups: &mut std::collections::BTreeMap<i32, &'a RegexNode>,
) {
    let Some(node) = node else {
        return;
    };
    if node.kind == NodeKind::Group {
        if let Some(body) = node.left.as_deref() {
            groups.insert(node.group, body);
        }
    }
    collect_groups(node.left.as_deref(), groups);
    collect_groups(node.right.as_deref(), groups);
}

/// 考虑捕获内容最小长度的零宽检查。
fn nullable_node(
    node: &RegexNode,
    groups: &std::collections::BTreeMap<i32, &RegexNode>,
    active: &mut std::collections::BTreeSet<i32>,
) -> bool {
    match node.kind {
        NodeKind::Class => false,
        NodeKind::Concat => {
            let left = node.left.as_deref().map_or(true, |n| {
                nullable_node(n, groups, active)
            });
            left && node
                .right
                .as_deref()
                .map_or(true, |n| nullable_node(n, groups, active))
        }
        NodeKind::Alt => {
            let left = node.left.as_deref().map_or(true, |n| {
                nullable_node(n, groups, active)
            });
            left
                || node
                    .right
                    .as_deref()
                    .map_or(true, |n| nullable_node(n, groups, active))
        }
        NodeKind::Group | NodeKind::Plus => node
            .left
            .as_deref()
            .map_or(true, |n| nullable_node(n, groups, active)),
        NodeKind::Repeat => {
            node.min == 0
                || node
                    .left
                    .as_deref()
                    .map_or(true, |n| nullable_node(n, groups, active))
        }
        NodeKind::Backref => match groups.get(&node.group) {
            // 未定义的组引用或自引用循环：按零宽处理
            None => true,
            Some(&body) => {
                if !active.insert(node.group) {
                    return true;
                }
                let result = nullable_node(body, groups, active);
                active.remove(&node.group);
                result
            }
        },
        // 空串 / 断言 / 词边界等其余类别都可能零宽
        _ => true,
    }
}

/// 检查规则是否可能不消耗输入（保守判断，可能零宽返回 true）。
pub fn nullable(node: Option<&RegexNode>) -> bool {
    let Some(node) = node else {
        return true;
    };
    let mut groups = std::collections::BTreeMap::new();
    collect_groups(Some(node), &mut groups);
    let mut active = std::collections::BTreeSet::new();
    nullable_node(node, &groups, &mut active)
}

/// AST 到有序回溯字节码的编译器。
struct VmCompiler {
    program: RegexVmProgram,
}

impl VmCompiler {
    /// 添加指令，返回指令地址。
    fn emit(&mut self, op: i32, next: i32) -> i32 {
        let instruction = RegexVmInstruction {
            op,
            next,
            ..RegexVmInstruction::default()
        };
        self.program.code.push(instruction);
        self.program.code.len() as i32 - 1
    }

    /// 编译子树，返回入口地址。
    fn build(&mut self, node: &RegexNode, next: i32) -> i32 {
        match node.kind {
            NodeKind::Empty => next,
            NodeKind::Class => {
                let pc = self.emit(op::CHAR_CLASS, next);
                let instruction = &mut self.program.code[pc as usize];
                if self.program.unicode {
                    instruction.range_offset = self.program.ranges.len() as i32;
                    instruction.range_count = node.ranges.len() as i32;
                    for &(first, last) in &node.ranges {
                        self.program.ranges.push(first);
                        self.program.ranges.push(last);
                    }
                    return pc;
                }
                for byte in 0u32..256 {
                    for &(first, last) in &node.ranges {
                        if byte >= first && byte <= last {
                            instruction.bits[(byte >> 3) as usize] |=
                                1u32 << (byte & 7);
                        }
                    }
                }
                pc
            }
            NodeKind::Concat => {
                let left = node.left.as_deref().expect_concat("Concat 缺少左子节点");
                let right = node.right.as_deref().expect_concat("Concat 缺少右子节点");
                let right_entry = self.build(right, next);
                self.build(left, right_entry)
            }
            NodeKind::Alt => {
                let pc = self.emit(op::SPLIT, 0);
                let left = node.left.as_deref().expect_concat("Alt 缺少左子节点");
                let right = node.right.as_deref().expect_concat("Alt 缺少右子节点");
                let left_entry = self.build(left, next);
                let right_entry = self.build(right, next);
                let instruction = &mut self.program.code[pc as usize];
                instruction.next = left_entry;
                instruction.other = right_entry;
                pc
            }
            NodeKind::Group => {
                self.program.groups = self.program.groups.max(node.group);
                let end = self.emit(op::SAVE, next);
                self.program.code[end as usize].value = 2 * node.group + 1;
                let body = node.left.as_deref().expect_concat("Group 缺少组体");
                let body_entry = self.build(body, end);
                let begin = self.emit(op::SAVE, body_entry);
                self.program.code[begin as usize].value = 2 * node.group;
                begin
            }
            NodeKind::Assertion => {
                let code = if node.assertion == AssertionKind::LineStart {
                    op::LINE_START
                } else {
                    op::LINE_END
                };
                self.emit(code, next)
            }
            NodeKind::WordBoundary | NodeKind::NotWordBoundary => {
                let pc = self.emit(op::WORD_BOUNDARY, next);
                self.program.code[pc as usize].value =
                    (node.kind == NodeKind::NotWordBoundary) as i32;
                pc
            }
            NodeKind::Backref => {
                let pc = self.emit(op::BACKREF, next);
                let instruction = &mut self.program.code[pc as usize];
                instruction.value = node.group;
                instruction.other = node.ignore_case as i32;
                pc
            }
            NodeKind::LookAhead | NodeKind::NegativeLookAhead => {
                let pc = self.emit(op::LOOKAHEAD, next);
                let body = node.left.as_deref().expect_concat("前瞻缺少表达式");
                let body_entry = self.build(body, 0);
                let instruction = &mut self.program.code[pc as usize];
                instruction.other = body_entry;
                instruction.value =
                    (node.kind == NodeKind::NegativeLookAhead) as i32;
                pc
            }
            // Star / Plus / Opt / Repeat：统一按 {m,n} 展开
            _ => {
                let minimum = match node.kind {
                    NodeKind::Plus => 1,
                    NodeKind::Repeat => node.min,
                    _ => 0,
                };
                let maximum = match node.kind {
                    NodeKind::Opt => 1,
                    NodeKind::Repeat => node.max,
                    _ => -1,
                };
                let body_node = node.left.as_deref().expect_concat("重复缺少子表达式");
                let mut tail = next;
                if maximum < 0 {
                    let split = self.emit(op::SPLIT, 0);
                    let guard = self.emit(op::GUARD, 0);
                    let body = self.build(body_node, split);
                    self.program.code[guard as usize].next = body;
                    let instruction = &mut self.program.code[split as usize];
                    instruction.next = if node.lazy { tail } else { guard };
                    instruction.other = if node.lazy { guard } else { tail };
                    tail = split;
                } else {
                    for _ in minimum..maximum {
                        let body = self.build(body_node, tail);
                        let split = self.emit(
                            op::SPLIT,
                            if node.lazy { tail } else { body },
                        );
                        self.program.code[split as usize].other =
                            if node.lazy { body } else { tail };
                        tail = split;
                    }
                }
                for _ in 0..minimum {
                    tail = self.build(body_node, tail);
                }
                tail
            }
        }
    }
}

/// 编译字节或 Unicode 码点字符域的有序正则程序。
pub fn compile(pattern: &str) -> Result<RegexVmProgram, Error> {
    let unicode = unicode_mode(pattern);
    // Unicode 模式下码点就是执行单位，文本原样交给解析器；字节模式把每个
    // 高位字节重编码成独立的双字节 UTF-8 码点，保证按字节匹配。
    let byte_pattern: String = if unicode {
        pattern.to_string()
    } else {
        let mut buffer = String::with_capacity(pattern.len());
        for &byte in pattern.as_bytes() {
            if byte < 128 {
                buffer.push(byte as char);
            } else {
                let lead = 0xC0u8 | (byte >> 6);
                let follow = 0x80u8 | (byte & 0x3F);
                let code_point =
                    (((lead & 0x1F) as u32) << 6) | ((follow & 0x3F) as u32);
                if let Some(ch) = char::from_u32(code_point) {
                    buffer.push(ch);
                }
            }
        }
        buffer
    };
    let ast = crate::regex_dfa::parse(&byte_pattern)?;
    let mut compiler = VmCompiler {
        program: RegexVmProgram {
            code: Vec::new(),
            entry: 0,
            unicode,
            ranges: Vec::new(),
            groups: 0,
        },
    };
    compiler.emit(op::DONE, 0);
    compiler.program.entry = compiler.build(&ast, 0);
    Ok(compiler.program)
}

/// [`crate::error::expect_internal`] 在本模块的简称（保持调用点简短）。
trait ExpectConcat<'a> {
    /// 取出串联节点引用；若不存在则按内部错误终止。
    fn expect_concat(self, message: &str) -> &'a RegexNode;
}

impl<'a> ExpectConcat<'a> for Option<&'a RegexNode> {
    /// `ExpectConcat` 的 `Option` 实现：缺失时按内部错误终止。
    /// # Panics
    /// 值为 `None` 时终止（仅允许用于生成器自身组装错误的场景）。
    fn expect_concat(self, message: &str) -> &'a RegexNode {
        crate::error::expect_internal(self, message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    /// 测试：识别模式前缀中的 Unicode 标志（`(?u)` / `(?iu)`）。
    fn unicode标志识别() {
        assert!(unicode_mode("(?u)abc"));
        assert!(unicode_mode("(?iu)abc"));
        assert!(!unicode_mode("(?i)abc"));
        assert!(!unicode_mode("abc"));
        assert!(!unicode_mode("(?x)abc"));
    }

    #[test]
    fn 编译基本程序() {
        let program = compile("(a|b)+").expect("编译失败");
        assert!(program.groups >= 1);
        assert!(program.entry >= 0);
        assert!(!program.code.is_empty());
    }

    #[test]
    fn 零宽与必需检查() {
        let ast = crate::regex_dfa::parse("a*").expect("解析失败");
        assert!(nullable(Some(ast.as_ref())));
        let ast = crate::regex_dfa::parse("[0-9]+").expect("解析失败");
        assert!(!nullable(Some(ast.as_ref())));
        assert!(!required(Some(ast.as_ref())));
        let ast = crate::regex_dfa::parse("(?i)abc").expect("解析失败");
        assert!(required(Some(ast.as_ref())));
    }
}

//! 四元式 / 三元式构建器：用链式调用直接造 IR，不必拼文本再解析。
//!
//! 构建器不做语义检查；操作名是否合法、标号是否存在仍由后端校验。

use quad_transfer::{read_quads, write_quads, Program as QuadProgram, Quad as CoreQuad};

use crate::ir::{self, TypedProgram};
use crate::irbridge::{self, Quads, Triples};

/// 四元式构建器。
#[derive(Clone, Debug, Default)]
pub struct QuadBuilder {
    program: QuadProgram,
}

impl QuadBuilder {
    /// 创建空构建器。
    pub fn new() -> Self {
        Self::default()
    }

    /// 原样追加一条四元式。
    pub fn raw(
        &mut self,
        op: &str,
        a: &str,
        b: &str,
        result: &str,
        extra: &str,
    ) -> &mut Self {
        self.program.push(CoreQuad {
            op: op.to_string(),
            a: a.to_string(),
            b: b.to_string(),
            result: result.to_string(),
            extra: extra.to_string(),
        });
        self
    }

    /// 追加变量声明 `(decl, 类型, global, 名字)`。
    pub fn declare(&mut self, name: &str, ty: &str) -> &mut Self {
        let ty = if ty.is_empty() { "i16" } else { ty };
        self.raw("decl", ty, "global", name, "_")
    }

    /// 追加赋值 `(:=, 值, _, 目标)`。
    pub fn assign(&mut self, value: &str, target: &str) -> &mut Self {
        self.raw(":=", value, "_", target, "_")
    }

    /// 追加任意二元运算；`ty` 非空时写成 `op:ty`。
    pub fn operation(&mut self, op: &str, a: &str, b: &str, target: &str, ty: &str) -> &mut Self {
        let full = if ty.is_empty() { op.to_string() } else { format!("{}:{}", op, ty) };
        self.raw(&full, a, b, target, "_")
    }

    /// 追加加法。
    pub fn add(&mut self, a: &str, b: &str, target: &str, ty: &str) -> &mut Self {
        self.operation("+", a, b, target, ty)
    }

    /// 追加减法。
    pub fn sub(&mut self, a: &str, b: &str, target: &str, ty: &str) -> &mut Self {
        self.operation("-", a, b, target, ty)
    }

    /// 追加乘法。
    pub fn mul(&mut self, a: &str, b: &str, target: &str, ty: &str) -> &mut Self {
        self.operation("*", a, b, target, ty)
    }

    /// 追加除法。
    pub fn div(&mut self, a: &str, b: &str, target: &str, ty: &str) -> &mut Self {
        self.operation("/", a, b, target, ty)
    }

    /// 追加标号。
    pub fn label(&mut self, name: &str) -> &mut Self {
        self.raw("label", "_", "_", name, "_")
    }

    /// 追加无条件跳转。
    pub fn jump(&mut self, name: &str) -> &mut Self {
        self.raw("j", "_", "_", name, "_")
    }

    /// 追加“为零则跳转”。
    pub fn jump_if_zero(&mut self, value: &str, name: &str) -> &mut Self {
        self.raw("jz", value, "_", name, "_")
    }

    /// 追加输出。
    pub fn write(&mut self, value: &str) -> &mut Self {
        self.raw("write", value, "_", "_", "_")
    }

    /// 追加停机。
    pub fn halt(&mut self) -> &mut Self {
        self.raw("halt", "_", "_", "_", "_")
    }

    /// 已攒出的四元式程序。
    pub fn program(&self) -> &QuadProgram {
        &self.program
    }

    /// 当前已追加多少条四元式（含 `decl`）。
    pub fn size(&self) -> usize {
        self.program.len()
    }

    /// 按稳定格式写出四元式文本。
    pub fn text(&self) -> String {
        write_quads(&self.program)
    }

    /// 转成带位数信息的统一 IR（TT3）。
    pub fn lower(&self) -> TypedProgram {
        ir::lower_quads(&self.program).program
    }

    /// `lower()` 的文本形式。
    pub fn lower_text(&self) -> String {
        ir::print(&self.lower())
    }
}

/// 三元式构建器；`add` 等方法返回本条三元式的下标。
#[derive(Clone, Debug, Default)]
pub struct TripleBuilder {
    triples: Triples,
}

impl TripleBuilder {
    /// 创建空构建器。
    pub fn new() -> Self {
        Self::default()
    }

    /// 追加一条三元式并返回下标。
    pub fn add(&mut self, op: &str, a: &str, b: &str) -> usize {
        self.triples.push(irbridge::Triple {
            op: op.to_string(),
            a: a.to_string(),
            b: b.to_string(),
        });
        self.triples.len() - 1
    }

    /// 追加赋值 `(:=, 值, 目标)`。
    pub fn assign(&mut self, value: &str, target: &str) -> usize {
        self.add(":=", value, target)
    }

    /// 追加二元运算，结果用返回的下标引用。
    pub fn arithmetic(&mut self, op: &str, a: &str, b: &str) -> usize {
        self.add(op, a, b)
    }

    /// 追加标号 `(label, 名字, _)`。
    pub fn label(&mut self, name: &str) -> usize {
        self.add("label", name, "_")
    }

    /// 追加无条件跳转 `(j, _, 标号)`。
    pub fn jump(&mut self, name: &str) -> usize {
        self.add("j", "_", name)
    }

    /// 追加条件跳转 `(jz, 值, 标号)`。
    pub fn jump_if_zero(&mut self, value: &str, name: &str) -> usize {
        self.add("jz", value, name)
    }

    /// 追加输出 `(write, 值, _)`。
    pub fn write(&mut self, value: &str) -> usize {
        self.add("write", value, "_")
    }

    /// 追加停机 `(halt, _, _)`。
    pub fn halt(&mut self) -> usize {
        self.add("halt", "_", "_")
    }

    /// 第 `index` 条三元式的结果引用：`ref(3)` → `(3)`。
    pub fn reference(index: usize) -> String {
        format!("({})", index)
    }

    /// 已攒出的三元式序列。
    pub fn triples(&self) -> &Triples {
        &self.triples
    }

    /// 当前已追加多少条三元式。
    pub fn size(&self) -> usize {
        self.triples.len()
    }

    /// 三元式文本。
    pub fn text(&self) -> String {
        irbridge::write_triples(&self.triples)
    }

    /// 转成四元式。
    pub fn to_quads(&self) -> Result<Quads, String> {
        let text = self.text();
        let triples = irbridge::read_triples(&text)
            .map_err(|errors| errors.first().cloned().unwrap_or_else(|| "三元式文本读取失败".to_string()))?;
        irbridge::triples_to_quads(&triples)
            .map_err(|errors| errors.first().cloned().unwrap_or_else(|| "三元式转四元式失败".to_string()))
    }

    /// 转成统一 IR（TT3）：三元式 → 四元式 → TT3。
    pub fn to_tt3(&self) -> Result<TypedProgram, String> {
        let quads = self.to_quads()?;
        let program = read_quads(&irbridge::to_transfer(&quads, false))?;
        Ok(ir::lower_quads(&program).program)
    }
}

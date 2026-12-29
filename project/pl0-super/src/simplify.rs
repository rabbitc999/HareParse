//! 简化器：树上跑三趟——常量折叠 / 代数化简 / 死分支。
//!
//! 对应原先 `simplify.cpp`。每改一处就给对应的计数 +1（`--stats` 会打印）；
//! 窥孔在代码生成之后做（见 `crate::codegen::peephole_lines`），记在同一个统计里。

use crate::ast::{Decl, Expr, ExprKind, Program, SimplifyStats, Stmt, StmtKind};
use crate::detail::{line_error, make_float, make_number};

/// 简化一趟时用的上下文：统计计数与错误信息。
struct Simplifier {
    stats: SimplifyStats,
}

impl Simplifier {
    fn new() -> Self {
        Simplifier {
            stats: SimplifyStats::default(),
        }
    }

    /// 整棵程序（声明里的过程体也要走一遍）。
    fn run(&mut self, program: &mut Program) -> Result<(), String> {
        self.run_decls(&mut program.decls)?;
        self.fold_stmts(&mut program.body)
    }

    fn run_decls(&mut self, decls: &mut [Decl]) -> Result<(), String> {
        for decl in decls.iter_mut() {
            if decl.kind != crate::ast::DeclKind::Proc {
                continue;
            }
            self.run_decls(&mut decl.decls)?;
            self.fold_stmts(&mut decl.body)?;
        }
        Ok(())
    }

    /// 语句序列：先把表达式折了，再按常量条件砍分支。
    fn fold_stmts(&mut self, stmts: &mut Vec<Stmt>) -> Result<(), String> {
        let mut kept = Vec::with_capacity(stmts.len());
        for mut stmt in stmts.drain(..) {
            match stmt.kind {
                StmtKind::Assign | StmtKind::Write => {
                    let arg = stmt.args.first().cloned().unwrap_or_default();
                    let folded = self.fold(arg)?;
                    if stmt.args.is_empty() {
                        stmt.args.push(folded);
                    } else if let Some(slot) = stmt.args.first_mut() {
                        *slot = folded;
                    }
                }
                StmtKind::If => {
                    let cond = stmt.args.first().cloned().unwrap_or_default();
                    let folded = self.fold(cond)?;
                    if let Some(slot) = stmt.args.first_mut() {
                        *slot = folded;
                    }
                    self.fold_stmts(&mut stmt.body)?;
                    if let Some(otherwise) = stmt.otherwise.as_mut() {
                        let mut one = vec![(**otherwise).clone()];
                        self.fold_stmts(&mut one)?;
                        stmt.otherwise = one.into_iter().next().map(Box::new);
                    }
                    let take = match stmt.args.first() {
                        Some(Expr {
                            kind: ExprKind::Number,
                            number,
                            ..
                        }) => Some(*number != 0),
                        _ => None,
                    };
                    if let Some(take) = take {
                        self.stats.dead_branch += 1;
                        if take {
                            kept.append(&mut stmt.body);
                        } else if let Some(otherwise) = stmt.otherwise.take() {
                            kept.push(*otherwise);
                        }
                        continue;
                    }
                }
                StmtKind::While => {
                    let cond = stmt.args.first().cloned().unwrap_or_default();
                    let folded = self.fold(cond)?;
                    if let Some(slot) = stmt.args.first_mut() {
                        *slot = folded;
                    }
                    self.fold_stmts(&mut stmt.body)?;
                    let dead = matches!(
                        stmt.args.first(),
                        Some(Expr {
                            kind: ExprKind::Number,
                            number: 0,
                            ..
                        })
                    );
                    if dead {
                        self.stats.dead_branch += 1; // `while 0` 整块删掉
                        continue;
                    }
                }
                StmtKind::For => {
                    let from = stmt.args.first().cloned().unwrap_or_default();
                    let folded_from = self.fold(from)?;
                    if let Some(slot) = stmt.args.first_mut() {
                        *slot = folded_from;
                    }
                    let to = stmt.args.get(1).cloned().unwrap_or_default();
                    let folded_to = self.fold(to)?;
                    if stmt.args.len() < 2 {
                        stmt.args.push(folded_to);
                    } else if let Some(slot) = stmt.args.get_mut(1) {
                        *slot = folded_to;
                    }
                    self.fold_stmts(&mut stmt.body)?;
                    // 初值、终值都是常量、方向已经走完 → 整块删掉。
                    let from_const = match stmt.args.first() {
                        Some(Expr {
                            kind: ExprKind::Number,
                            number,
                            ..
                        }) => Some(*number),
                        _ => None,
                    };
                    let to_const = match stmt.args.get(1) {
                        Some(Expr {
                            kind: ExprKind::Number,
                            number,
                            ..
                        }) => Some(*number),
                        _ => None,
                    };
                    if let (Some(from), Some(to)) = (from_const, to_const) {
                        if (!stmt.down && from > to) || (stmt.down && from < to) {
                            self.stats.dead_branch += 1;
                            continue;
                        }
                    }
                }
                StmtKind::Block => {
                    self.fold_stmts(&mut stmt.body)?;
                }
                // call / goto / label 没表达式
                StmtKind::Call | StmtKind::Goto | StmtKind::Label => {}
            }
            kept.push(stmt);
        }
        *stmts = kept;
        Ok(())
    }

    /// 表达式：先折子节点，再折自己。
    fn fold(&mut self, mut expr: Expr) -> Result<Expr, String> {
        let mut args = std::mem::take(&mut expr.args);
        for child in &mut args {
            let folded = self.fold(child.clone())?;
            *child = folded;
        }
        expr.args = args;
        match expr.kind {
            ExprKind::Binary => self.fold_binary(expr),
            ExprKind::Unary => self.fold_unary(expr),
            ExprKind::Convert => self.fold_convert(expr),
            _ => Ok(expr),
        }
    }

    /// 类型转换的常量折叠：`float(2)` → `2.0`、`int(3.7)` → `3`。
    fn fold_convert(&mut self, expr: Expr) -> Result<Expr, String> {
        let inner = expr.args.first();
        if let Some(inner) = inner {
            if inner.kind == ExprKind::Number && expr.text == "float" {
                self.stats.folded += 1;
                return Ok(make_float(inner.number as f64, expr.line));
            }
            if inner.kind == ExprKind::Float && expr.text == "int" {
                self.stats.folded += 1;
                return Ok(make_number(inner.real as i64, expr.line));
            }
        }
        Ok(expr)
    }

    /// 一元：取负与取反的常量折叠 + `--x`、`not not x` 化简。
    fn fold_unary(&mut self, expr: Expr) -> Result<Expr, String> {
        let inner = expr.args.first().cloned().unwrap_or_default();
        if expr.op == "neg" {
            match inner.kind {
                ExprKind::Number => {
                    self.stats.folded += 1;
                    return Ok(make_number(inner.number.saturating_neg(), expr.line));
                }
                ExprKind::Float => {
                    self.stats.folded += 1;
                    return Ok(make_float(-inner.real, expr.line));
                }
                ExprKind::Unary if inner.op == "neg" => {
                    self.stats.algebra += 1; // --x → x
                    return Ok(inner.args.first().cloned().unwrap_or_default());
                }
                _ => return Ok(expr),
            }
        }
        if expr.op == "not" {
            if inner.kind == ExprKind::Number {
                self.stats.folded += 1;
                return Ok(make_number(if inner.number == 0 { 1 } else { 0 }, expr.line));
            }
            if inner.kind == ExprKind::Unary && inner.op == "not" {
                self.stats.algebra += 1; // not not x → x
                return Ok(inner.args.first().cloned().unwrap_or_default());
            }
        }
        Ok(expr)
    }

    /// 二元：常量折叠 + 代数化简。
    fn fold_binary(&mut self, expr: Expr) -> Result<Expr, String> {
        let left = expr.args.first().cloned().unwrap_or_default();
        let right = expr.args.get(1).cloned().unwrap_or_default();
        let op = expr.op.clone();
        if expr.is_text {
            // 字符串拼接
            if left.kind == ExprKind::Text && right.kind == ExprKind::Text {
                self.stats.folded += 1;
                return Ok(Expr {
                    kind: ExprKind::Text,
                    text: format!("{}{}", left.text, right.text),
                    is_text: true,
                    line: expr.line,
                    ..Expr::default()
                });
            }
            return Ok(expr);
        }
        let left_const = matches!(left.kind, ExprKind::Number | ExprKind::Float);
        let right_const = matches!(right.kind, ExprKind::Number | ExprKind::Float);
        let is_float = left.is_float || right.is_float;
        let lhs = if left.kind == ExprKind::Float {
            left.real
        } else {
            left.number as f64
        };
        let rhs = if right.kind == ExprKind::Float {
            right.real
        } else {
            right.number as f64
        };
        let number = |value: f64, line: i32| {
            if is_float {
                make_float(value, line)
            } else {
                make_number(value as i64, line)
            }
        };
        let boolean = |value: bool, line: i32| make_number(if value { 1 } else { 0 }, line);

        if left_const && right_const {
            match op.as_str() {
                "+" => {
                    self.stats.folded += 1;
                    return Ok(number(lhs + rhs, expr.line));
                }
                "-" => {
                    self.stats.folded += 1;
                    return Ok(number(lhs - rhs, expr.line));
                }
                "*" => {
                    self.stats.folded += 1;
                    return Ok(number(lhs * rhs, expr.line));
                }
                "/" => {
                    if !is_float && (rhs as i64) == 0
                        || (is_float && rhs == 0.0)
                    {
                        return Err(line_error(expr.line, "除数是常量 0"));
                    }
                    self.stats.folded += 1;
                    return Ok(if is_float {
                        make_float(lhs / rhs, expr.line)
                    } else {
                        let quotient = (lhs as i64)
                            .checked_div(rhs as i64)
                            .ok_or_else(|| line_error(expr.line, "除数是常量 0"))?;
                        make_number(quotient, expr.line)
                    });
                }
                "%" => {
                    let divisor = rhs as i64;
                    let remainder = (lhs as i64).checked_rem(divisor).ok_or_else(|| {
                        line_error(expr.line, "% 的除数是常量 0")
                    })?;
                    self.stats.folded += 1;
                    return Ok(make_number(remainder, expr.line));
                }
                "<" => {
                    self.stats.folded += 1;
                    return Ok(boolean(lhs < rhs, expr.line));
                }
                "<=" => {
                    self.stats.folded += 1;
                    return Ok(boolean(lhs <= rhs, expr.line));
                }
                ">" => {
                    self.stats.folded += 1;
                    return Ok(boolean(lhs > rhs, expr.line));
                }
                ">=" => {
                    self.stats.folded += 1;
                    return Ok(boolean(lhs >= rhs, expr.line));
                }
                "=" => {
                    self.stats.folded += 1;
                    return Ok(boolean(lhs == rhs, expr.line));
                }
                "<>" => {
                    self.stats.folded += 1;
                    return Ok(boolean(lhs != rhs, expr.line));
                }
                "and" => {
                    self.stats.folded += 1;
                    return Ok(boolean(lhs != 0.0 && rhs != 0.0, expr.line));
                }
                "or" => {
                    self.stats.folded += 1;
                    return Ok(boolean(lhs != 0.0 || rhs != 0.0, expr.line));
                }
                _ => {}
            }
        }
        // 代数化简（只动整数，浮点保持原样，免得改变求值顺序）。
        let left_zero = left.kind == ExprKind::Number && left.number == 0;
        let right_zero = right.kind == ExprKind::Number && right.number == 0;
        let left_one = left.kind == ExprKind::Number && left.number == 1;
        let right_one = right.kind == ExprKind::Number && right.number == 1;
        match op.as_str() {
            "+" => {
                if right_zero && !is_float {
                    self.stats.algebra += 1;
                    return Ok(left);
                }
                if left_zero && !is_float {
                    self.stats.algebra += 1;
                    return Ok(right);
                }
            }
            "-" => {
                if right_zero && !is_float {
                    self.stats.algebra += 1;
                    return Ok(left);
                }
            }
            "*" => {
                if right_zero || left_zero {
                    self.stats.algebra += 1;
                    return Ok(make_number(0, expr.line));
                }
                if right_one && !is_float {
                    self.stats.algebra += 1;
                    return Ok(left);
                }
                if left_one && !is_float {
                    self.stats.algebra += 1;
                    return Ok(right);
                }
            }
            "/" if right_one && !is_float => {
                self.stats.algebra += 1;
                return Ok(left);
            }
            _ => {}
        }
        Ok(expr)
    }
}

/// 简化：树上跑三趟（常量折叠 / 代数化简 / 死分支），窥孔在 `compile` 之后统计。
///
/// 除数为常量 0 在编译期就报错；`x / 0` 这种运行期的由目标机报。
///
/// # Errors
///
/// 常量除数为 0 时返回带行号的中文错误说明。
pub fn simplify(program: &mut Program, stats: Option<&mut SimplifyStats>) -> Result<(), String> {
    let mut simplifier = Simplifier::new();
    simplifier.run(program)?;
    if let Some(stats) = stats {
        *stats = simplifier.stats;
    }
    Ok(())
}

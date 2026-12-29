//! 栈式目标机（自带解释器）：执行 pl0s 汇编文本并收集输出。
//!
//! 对应原先 `vm.cpp`。帧模型：每个过程调用压一层帧，变量名是 `过程$变量$字段`；
//! 查找变量时从最内层帧往外找第一个有这个名字的帧，等价于 PL/0 的静态链，
//! 但指令里不用传链指针。

use std::collections::BTreeMap;

use crate::ast::VmResult;
use crate::detail::format_float;

/// 目标机里的一个值：整数 / 浮点 / 文本。
#[derive(Clone, Debug, PartialEq)]
enum ValueKind {
    Int,
    Float,
    Text,
}

/// 目标机值。
#[derive(Clone, Debug)]
struct Value {
    kind: ValueKind,
    i: i64,
    f: f64,
    s: String,
}

impl Value {
    fn of_int(value: i64) -> Self {
        Value {
            kind: ValueKind::Int,
            i: value,
            f: 0.0,
            s: String::new(),
        }
    }

    fn of_float(value: f64) -> Self {
        Value {
            kind: ValueKind::Float,
            i: 0,
            f: value,
            s: String::new(),
        }
    }

    fn of_text(value: String) -> Self {
        Value {
            kind: ValueKind::Text,
            i: 0,
            f: 0.0,
            s: value,
        }
    }

    /// 打印形式（整数原样、浮点按 `format_float`、文本就是文本）。
    fn text(&self) -> String {
        match self.kind {
            ValueKind::Text => self.s.clone(),
            ValueKind::Float => format_float(self.f),
            ValueKind::Int => self.i.to_string(),
        }
    }

    /// 当数用（文本在编译期已经被挡掉，这里给 0 兜底）。
    fn number(&self) -> f64 {
        if self.kind == ValueKind::Float {
            self.f
        } else {
            self.i as f64
        }
    }

    fn is_float(&self) -> bool {
        self.kind == ValueKind::Float
    }

    fn is_text(&self) -> bool {
        self.kind == ValueKind::Text
    }
}

/// 目标机的一层调用帧。
struct Frame {
    #[allow(dead_code)]
    name: String,
    vars: BTreeMap<String, Value>,
    arrays: BTreeMap<String, Vec<Value>>,
}

/// 栈式目标机。
struct Vm<'a> {
    code: &'a [String],
    out: &'a mut VmResult,
    pc: usize,
    stack: Vec<Value>,
    frames: Vec<Frame>,
    labels: BTreeMap<String, usize>,
    strings: BTreeMap<String, String>,
}

impl<'a> Vm<'a> {
    fn new(code: &'a [String], out: &'a mut VmResult) -> Self {
        Vm {
            code,
            out,
            pc: 0,
            stack: Vec::new(),
            frames: Vec::new(),
            labels: BTreeMap::new(),
            strings: BTreeMap::new(),
        }
    }

    fn run(&mut self) -> Result<(), String> {
        self.scan_labels();
        self.frames.push(Frame {
            name: "main".to_string(),
            vars: BTreeMap::new(),
            arrays: BTreeMap::new(),
        });
        self.pc = self.label_of("p_main")?;
        while self.pc < self.code.len() {
            self.out.steps = self.out.steps.saturating_add(1);
            if self.out.steps > 5_000_000 {
                return Err("执行步数超过上限（死循环？）".to_string());
            }
            let line = strip(self.code.get(self.pc).map(|s| s.as_str()).unwrap_or(""));
            if !line.is_empty() && self.step(&line)? {
                continue;
            }
            self.pc = self.pc.saturating_add(1);
        }
        self.out.ok = true;
        Ok(())
    }

    /// 去掉首尾空白。
    fn strip(line: &str) -> String {
        strip(line)
    }

    /// 先把标号与字符串常量扫出来（跳转都是向前向后随便跳，所以不能边跑边建）。
    fn scan_labels(&mut self) {
        for (i, raw) in self.code.iter().enumerate() {
            let line = Self::strip(raw);
            if line.is_empty() {
                continue;
            }
            if let Some(at) = line.find(": .str ") {
                let name = line.get(..at).unwrap_or("").to_string();
                let text = unquote(line.get(at + 7..).unwrap_or(""));
                self.strings.insert(name, text);
                continue;
            }
            if let Some(rest) = line.strip_prefix("label ") {
                let mut name = rest.to_string();
                if name.ends_with(':') {
                    name.pop();
                }
                self.labels.insert(name, i);
                continue;
            }
            if let Some(name) = line.strip_suffix(':') {
                self.labels.insert(name.to_string(), i);
            }
        }
    }

    fn label_of(&self, name: &str) -> Result<usize, String> {
        self.labels
            .get(name)
            .copied()
            .ok_or_else(|| format!("找不到标号：{}", name))
    }

    /**
     * 找变量：从最内层帧往外找第一个有这个名字的帧。
     *
     * 变量名是"过程$变量$字段"这种全局唯一名（`$` 不在标识符里出现），所以
     * "最内层有它的那一帧"正好就是静态链指向的那一层：递归时拿到的是本次调用的副本，
     * 嵌套过程读外层变量时找的是外层的帧 —— 不用在指令里传链指针。
     */
    fn find_var(&self, name: &str) -> Option<&Value> {
        for frame in self.frames.iter().rev() {
            if let Some(value) = frame.vars.get(name) {
                return Some(value);
            }
        }
        None
    }

    fn find_var_mut(&mut self, name: &str) -> Option<&mut Value> {
        for frame in self.frames.iter_mut().rev() {
            if let Some(value) = frame.vars.get_mut(name) {
                return Some(value);
            }
        }
        None
    }

    fn find_array(&self, name: &str) -> Option<&Vec<Value>> {
        for frame in self.frames.iter().rev() {
            if let Some(array) = frame.arrays.get(name) {
                return Some(array);
            }
        }
        None
    }

    fn find_array_mut(&mut self, name: &str) -> Option<&mut Vec<Value>> {
        for frame in self.frames.iter_mut().rev() {
            if let Some(array) = frame.arrays.get_mut(name) {
                return Some(array);
            }
        }
        None
    }

    fn push_value(&mut self, value: Value) {
        self.stack.push(value);
    }

    fn pop_value(&mut self) -> Result<Value, String> {
        self.stack
            .pop()
            .ok_or_else(|| "运行时栈空了（指令不配对）".to_string())
    }

    fn call_frame(&mut self, name: &str) -> Result<(), String> {
        if self.frames.len() > 4096 {
            return Err("调用层数超过上限（递归太深？）".to_string());
        }
        self.frames.push(Frame {
            name: name.to_string(),
            vars: BTreeMap::new(),
            arrays: BTreeMap::new(),
        });
        Ok(())
    }

    /// 算术：整数对整数出整数，沾了浮点就提升；字符串只允许 `+`（拼接）。
    fn arithmetic(op: &str, a: &Value, b: &Value) -> Result<Value, String> {
        if op == "add" && (a.is_text() || b.is_text()) {
            if !a.is_text() || !b.is_text() {
                return Err("字符串拼接的两边都要是字符串".to_string());
            }
            return Ok(Value::of_text(format!("{}{}", a.s, b.s)));
        }
        if a.is_text() || b.is_text() {
            return Err("字符串不能做算术".to_string());
        }
        let is_float = a.is_float() || b.is_float();
        if op == "mod" {
            if is_float {
                return Err("% 只支持整数".to_string());
            }
            let remainder = a
                .i
                .checked_rem(b.i)
                .ok_or_else(|| "% 的除数是 0".to_string())?;
            return Ok(Value::of_int(remainder));
        }
        let left = a.number();
        let right = b.number();
        if op == "div" {
            if is_float {
                if right == 0.0 {
                    return Err("除数是 0".to_string());
                }
                return Ok(Value::of_float(left / right));
            }
            let quotient = a.i.checked_div(b.i).ok_or_else(|| "除数是 0".to_string())?;
            return Ok(Value::of_int(quotient)); // 整数除法向零截断
        }
        let result = match op {
            "add" => left + right,
            "sub" => left - right,
            "mul" => left * right,
            _ => return Err(format!("不认的算术指令：{}", op)),
        };
        Ok(if is_float {
            Value::of_float(result)
        } else {
            Value::of_int(result as i64)
        })
    }

    /// 比较：文本按字典序，数字按大小（整数浮点混比会提升）。
    fn compare(op: &str, a: &Value, b: &Value) -> Result<bool, String> {
        if a.is_text() || b.is_text() {
            if !a.is_text() || !b.is_text() {
                return Err("字符串和数字不能比".to_string());
            }
            return Ok(match op {
                "eq" => a.s == b.s,
                "ne" => a.s != b.s,
                "lt" => a.s < b.s,
                "le" => a.s <= b.s,
                "gt" => a.s > b.s,
                "ge" => a.s >= b.s,
                _ => return Err(format!("不认的比较指令：{}", op)),
            });
        }
        let left = a.number();
        let right = b.number();
        Ok(match op {
            "eq" => left == right,
            "ne" => left != right,
            "lt" => left < right,
            "le" => left <= right,
            "gt" => left > right,
            "ge" => left >= right,
            _ => return Err(format!("不认的比较指令：{}", op)),
        })
    }

    /// 执行一条指令：返回 true 表示 `pc` 已经自己改好了。
    fn step(&mut self, line: &str) -> Result<bool, String> {
        if line.starts_with(';')
            || line == ".data"
            || line == ".text"
            || line.ends_with(':')
            || line.contains(": .str ")
        {
            return Ok(false);
        }
        let mut parts = line.split_whitespace();
        let op = parts.next().unwrap_or("");
        let arg = parts.next().unwrap_or("");
        match op {
            "push" => self.push_value(Value::of_int(arg.parse::<i64>().unwrap_or(0))),
            "pushf" => self.push_value(Value::of_float(arg.parse::<f64>().unwrap_or(0.0))),
            "pushs" => {
                let text = self.strings.get(arg).cloned().unwrap_or_else(|| arg.to_string());
                self.push_value(Value::of_text(text));
            }
            "decl" => {
                let value = self.pop_value()?;
                if let Some(frame) = self.frames.last_mut() {
                    frame.vars.insert(arg.to_string(), value);
                }
            }
            "decla" => {
                let length = parts
                    .next()
                    .and_then(|text| text.parse::<usize>().ok())
                    .unwrap_or(0)
                    .min(1_000_000);
                if let Some(frame) = self.frames.last_mut() {
                    frame
                        .arrays
                        .insert(arg.to_string(), vec![Value::of_int(0); length]);
                }
            }
            "load" => {
                let value = self
                    .find_var(arg)
                    .cloned()
                    .ok_or_else(|| format!("读未声明的变量：{}", arg))?;
                self.push_value(value);
            }
            "store" => {
                let value = self.pop_value()?;
                let slot = self
                    .find_var_mut(arg)
                    .ok_or_else(|| format!("写未声明的变量：{}", arg))?;
                *slot = value;
            }
            "aload" | "astore" => {
                let index = self.pop_value()?;
                if index.kind != ValueKind::Int {
                    return Err("数组下标要是整数".to_string());
                }
                let written = if op == "astore" {
                    Some(self.pop_value()?)
                } else {
                    None
                };
                let at = usize::try_from(index.i).ok();
                if op == "aload" {
                    let array = self
                        .find_array(arg)
                        .ok_or_else(|| format!("数组 {} 没有声明", arg))?;
                    let value = at
                        .and_then(|pos| array.get(pos))
                        .cloned()
                        .ok_or_else(|| format!("数组 {} 下标越界：{}", arg, index.i))?;
                    self.push_value(value);
                } else {
                    let array = self
                        .find_array_mut(arg)
                        .ok_or_else(|| format!("数组 {} 没有声明", arg))?;
                    let slot = at
                        .and_then(|pos| array.get_mut(pos))
                        .ok_or_else(|| format!("数组 {} 下标越界：{}", arg, index.i))?;
                    *slot = written.unwrap_or_else(Value::default);
                }
            }
            "jmp" => {
                self.pc = self.label_of(arg)?;
                return Ok(true);
            }
            "jz" | "jnz" => {
                let cond = self.pop_value()?;
                let zero = cond.number() == 0.0;
                if (op == "jz") == zero {
                    self.pc = self.label_of(arg)?;
                    return Ok(true);
                }
            }
            "call" => {
                let back = self.pc.saturating_add(1);
                self.call_frame(arg)?;
                self.push_value(Value::of_int(back as i64));
                self.pc = self.label_of(&format!("p_{}", arg))?;
                return Ok(true);
            }
            "ret" => {
                let back = self.pop_value()?;
                if self.frames.len() <= 1 {
                    return Err("ret 时没有可返回的帧".to_string());
                }
                self.frames.pop();
                let target = usize::try_from(back.i)
                    .map_err(|_| "ret 的返回地址无效".to_string())?;
                self.pc = target;
                return Ok(true);
            }
            "dup" => {
                let value = self.pop_value()?;
                self.push_value(value.clone());
                self.push_value(value);
            }
            "swap" => {
                let first = self.pop_value()?;
                let second = self.pop_value()?;
                self.push_value(first);
                self.push_value(second);
            }
            "drop" => {
                self.pop_value()?;
            }
            "add" | "sub" | "mul" | "div" | "mod" => {
                let right = self.pop_value()?;
                let left = self.pop_value()?;
                let result = Self::arithmetic(op, &left, &right)?;
                self.push_value(result);
            }
            "neg" | "not" | "tof" | "toi" => {
                let value = self.pop_value()?;
                match op {
                    "neg" => {
                        if value.is_text() {
                            return Err("负号不能用在字符串上".to_string());
                        }
                        self.push_value(if value.is_float() {
                            Value::of_float(-value.f)
                        } else {
                            Value::of_int(value.i.saturating_neg())
                        });
                    }
                    "not" => self.push_value(Value::of_int(if value.number() == 0.0 { 1 } else { 0 })),
                    "tof" => {
                        if value.is_text() {
                            return Err("float(...) 不能用在字符串上".to_string());
                        }
                        self.push_value(Value::of_float(value.number()));
                    }
                    "toi" => {
                        if value.is_text() {
                            return Err("int(...) 不能用在字符串上".to_string());
                        }
                        self.push_value(Value::of_int(value.number() as i64));
                    }
                    _ => {}
                }
            }
            "lt" | "le" | "gt" | "ge" | "eq" | "ne" => {
                let right = self.pop_value()?;
                let left = self.pop_value()?;
                let result = Self::compare(op, &left, &right)?;
                self.push_value(Value::of_int(if result { 1 } else { 0 }));
            }
            "and" | "or" => {
                let right = self.pop_value()?;
                let left = self.pop_value()?;
                let lhs = left.number() != 0.0;
                let rhs = right.number() != 0.0;
                let result = if op == "and" { lhs && rhs } else { lhs || rhs };
                self.push_value(Value::of_int(if result { 1 } else { 0 }));
            }
            "write" => {
                let value = self.pop_value()?;
                self.out.output.push_str(&value.text());
                self.out.output.push('\n');
            }
            "halt" => {
                self.pc = self.code.len();
                return Ok(true);
            }
            "label" => {}
            _ => return Err(format!("不认的指令：{}", op)),
        }
        Ok(false)
    }
}

impl Default for Value {
    fn default() -> Self {
        Value::of_int(0)
    }
}

/// 去掉首尾空白。
fn strip(line: &str) -> String {
    line.trim_matches(|c| c == ' ' || c == '\t' || c == '\r').to_string()
}

/// 去掉字符串字面量的引号并解转义。
fn unquote(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '"' {
            i += 1;
            continue;
        }
        if chars[i] == '\\' {
            if let Some(next) = chars.get(i + 1) {
                out.push(if *next == 'n' { '\n' } else { *next });
                i += 2;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// 目标机：执行一段 pl0s 汇编（自带的解释器）。
///
/// # Errors
///
/// 发生运行时错误时 `out.ok` 为 `false`、`out.error` 里是中文说明，函数返回 `Err`；
/// 输出记号序列仍会填充到 `out.tokens` 中。
pub fn run_asm(asm_text: &str, out: &mut VmResult) -> Result<(), String> {
    *out = VmResult::default();
    let code: Vec<String> = asm_text
        .lines()
        .map(|line| line.trim_end_matches('\r').to_string())
        .collect();
    let result = {
        let mut vm = Vm::new(&code, out);
        vm.run()
    };
    out.tokens = out.output.split_whitespace().map(|s| s.to_string()).collect();
    result
}

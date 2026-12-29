//! 带版本、SHA-256 校验和原子发布的二进制分析缓存（对应 C++
//! `generation_cache.cpp`）。
//!
//! 档案是固定小端二进制：整数一律 8 字节、字符串按「长度 + 字节」、容器按
//! 「元素个数 + 元素」；所有读取都先校验剩余字节，坏数据只会让 [`Archive`]
//! 变成 `good = false`，不会 panic。字段顺序与 C++ 版逐项对齐——改顺序或加
//! 字段都必须同时提升缓存版本号（`VERSION`）。

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::analysis::{
    AnalysisResult, IelrSplit, LalrState, LrAction, LrActionKind, LrConflict, LrItem, LrResolution,
    SlrState,
};
use crate::grammar_types::{Grammar, PriorityConfig, Production};

/// 缓存上限 512 MiB。
const MAX_BYTES: usize = 512 * 1024 * 1024;
/// 文件头（含结尾的 NUL）。
const MAGIC: &[u8] = b"PECACHE\0";
/// 缓存版本；`AnalysisResult` 增删字段时必须 +1。
const VERSION: u64 = 1;

/// 固定小端二进制档案：同一个结构既用来写也用来读。
struct Archive {
    /// 字节缓冲
    bytes: Vec<u8>,
    /// 读取位置
    position: usize,
    /// 是否处于读取模式
    reading: bool,
    /// 数据是否仍然可信
    good: bool,
}

impl Archive {
    /// 新建写入档案。
    fn writer() -> Self {
        Archive {
            bytes: Vec::new(),
            position: 0,
            reading: false,
            good: true,
        }
    }

    /// 新建读取档案。
    fn reader(bytes: Vec<u8>) -> Self {
        Archive {
            bytes,
            position: 0,
            reading: true,
            good: true,
        }
    }

    /// 剩余字节数。
    fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.position)
    }

    /// 写一个 64 位整数；读模式下一律读 8 字节。
    fn uint(&mut self, value: u64) {
        if !self.good {
            return;
        }
        if !self.reading {
            for index in 0..8 {
                self.bytes.push(((value >> (8 * index)) & 0xFF) as u8);
            }
            return;
        }
        if self.remaining() < 8 {
            self.good = false;
            return;
        }
        self.uint_read(Some(value));
    }

    /// 读一个 64 位整数（`expected` 只在写模式用于参数统一）。
    fn uint_read(&mut self, _expected: Option<u64>) -> u64 {
        let mut value = 0u64;
        for index in 0..8 {
            value |= u64::from(self.bytes[self.position]) << (8 * index);
            self.position += 1;
        }
        value
    }
}

/// 编码 / 解码一个 `u64`。
fn io_u64(archive: &mut Archive, value: &mut u64) {
    if !archive.good {
        return;
    }
    if !archive.reading {
        archive.uint(*value);
    } else {
        if archive.remaining() < 8 {
            archive.good = false;
            return;
        }
        *value = archive.uint_read(None);
    }
}

/// 编码 / 解码 `i32`（越界即判坏）。
fn io_i32(archive: &mut Archive, value: &mut i32) {
    if !archive.good {
        return;
    }
    if !archive.reading {
        archive.uint(*value as u64);
        return;
    }
    let mut raw = 0u64;
    io_u64(archive, &mut raw);
    if !archive.good {
        return;
    }
    let signed = raw as i64;
    if signed < i64::from(i32::MIN) || signed > i64::from(i32::MAX) {
        archive.good = false;
        return;
    }
    *value = signed as i32;
}

/// 编码 / 解码 `usize`（越界即判坏）。
fn io_usize(archive: &mut Archive, value: &mut usize) {
    if !archive.good {
        return;
    }
    if !archive.reading {
        archive.uint(*value as u64);
        return;
    }
    let mut raw = 0u64;
    io_u64(archive, &mut raw);
    if !archive.good {
        return;
    }
    if raw > usize::MAX as u64 {
        archive.good = false;
        return;
    }
    *value = raw as usize;
}

/// 编码 / 解码 `bool`（按 8 字节整数写 0 / 1）。
fn io_bool(archive: &mut Archive, value: &mut bool) {
    if !archive.good {
        return;
    }
    if !archive.reading {
        archive.uint(u64::from(*value));
        return;
    }
    let mut raw = 0u64;
    io_u64(archive, &mut raw);
    if !archive.good {
        return;
    }
    if raw > 1 {
        archive.good = false;
        return;
    }
    *value = raw == 1;
}

/// 编码 / 解码字符串（长度 + 字节）。
fn io_text(archive: &mut Archive, value: &mut String) {
    let mut count = value.len();
    io_usize(archive, &mut count);
    if !archive.good {
        return;
    }
    if !archive.reading {
        archive.bytes.extend_from_slice(value.as_bytes());
        return;
    }
    if count > archive.remaining() {
        archive.good = false;
        return;
    }
    let end = archive.position + count;
    match std::str::from_utf8(&archive.bytes[archive.position..end]) {
        Ok(text) => *value = text.to_string(),
        Err(_) => archive.good = false,
    }
    archive.position = end;
}

/// 编码 / 解码原始字节块（长度 + 字节，语义同 C++ 的字符串字段）。
fn io_bytes(archive: &mut Archive, value: &mut Vec<u8>) {
    let mut count = value.len();
    io_usize(archive, &mut count);
    if !archive.good {
        return;
    }
    if !archive.reading {
        archive.bytes.extend_from_slice(value);
        return;
    }
    if count > archive.remaining() {
        archive.good = false;
        return;
    }
    let start = archive.position;
    value.clear();
    value.extend_from_slice(&archive.bytes[start..start + count]);
    archive.position += count;
}

/// 校验容器元素个数。
fn io_count(archive: &mut Archive, count: &mut usize) -> bool {
    io_usize(archive, count);
    if archive.reading && *count > archive.remaining() / 8 {
        archive.good = false;
    }
    archive.good
}

/// 编码 / 解码字符串序列。
fn io_vec_text(archive: &mut Archive, values: &mut Vec<String>) {
    let mut count = values.len();
    if !io_count(archive, &mut count) {
        return;
    }
    if !archive.reading {
        for value in values.iter() {
            let mut copy = value.clone();
            io_text(archive, &mut copy);
        }
        return;
    }
    values.clear();
    for _ in 0..count {
        if !archive.good {
            break;
        }
        let mut item = String::new();
        io_text(archive, &mut item);
        if archive.good {
            values.push(item);
        }
    }
}

/// 编码 / 解码有序字符串集合（重复元素判坏）。
fn io_set_text(archive: &mut Archive, values: &mut BTreeSet<String>) {
    let mut count = values.len();
    if !io_count(archive, &mut count) {
        return;
    }
    if !archive.reading {
        for value in values.iter() {
            let mut copy = value.clone();
            io_text(archive, &mut copy);
        }
        return;
    }
    values.clear();
    for _ in 0..count {
        if !archive.good {
            break;
        }
        let mut item = String::new();
        io_text(archive, &mut item);
        if archive.good && !values.insert(item) {
            archive.good = false;
        }
    }
}

/// 编码 / 解码 `STRING -> STRING` 映射（重复键判坏）。
fn io_map_text_text(archive: &mut Archive, values: &mut BTreeMap<String, String>) {
    let mut count = values.len();
    if !io_count(archive, &mut count) {
        return;
    }
    if !archive.reading {
        for (key, value) in values.iter() {
            let mut key_copy = key.clone();
            let mut value_copy = value.clone();
            io_text(archive, &mut key_copy);
            io_text(archive, &mut value_copy);
        }
        return;
    }
    values.clear();
    for _ in 0..count {
        if !archive.good {
            break;
        }
        let mut key = String::new();
        let mut value = String::new();
        io_text(archive, &mut key);
        io_text(archive, &mut value);
        if archive.good && values.insert(key, value).is_some() {
            archive.good = false;
        }
    }
}

/// 编码 / 解码 `STRING -> SET(STRING)` 映射。
fn io_map_text_set(archive: &mut Archive, values: &mut BTreeMap<String, BTreeSet<String>>) {
    let mut count = values.len();
    if !io_count(archive, &mut count) {
        return;
    }
    if !archive.reading {
        for (key, value) in values.iter() {
            let mut key_copy = key.clone();
            let mut value_copy = value.clone();
            io_text(archive, &mut key_copy);
            io_set_text(archive, &mut value_copy);
        }
        return;
    }
    values.clear();
    for _ in 0..count {
        if !archive.good {
            break;
        }
        let mut key = String::new();
        let mut value = BTreeSet::new();
        io_text(archive, &mut key);
        io_set_text(archive, &mut value);
        if archive.good && values.insert(key, value).is_some() {
            archive.good = false;
        }
    }
}

/// 编码 / 解码 `STRING -> i32` 映射。
fn io_map_text_i32(archive: &mut Archive, values: &mut BTreeMap<String, i32>) {
    let mut count = values.len();
    if !io_count(archive, &mut count) {
        return;
    }
    if !archive.reading {
        for (key, value) in values.iter() {
            let mut key_copy = key.clone();
            let mut value_copy = *value;
            io_text(archive, &mut key_copy);
            io_i32(archive, &mut value_copy);
        }
        return;
    }
    values.clear();
    for _ in 0..count {
        if !archive.good {
            break;
        }
        let mut key = String::new();
        let mut value = 0i32;
        io_text(archive, &mut key);
        io_i32(archive, &mut value);
        if archive.good && values.insert(key, value).is_some() {
            archive.good = false;
        }
    }
}

/// 编码 / 解码 `(i32, STRING) -> i32` 映射。
fn io_map_state_token_i32(archive: &mut Archive, values: &mut BTreeMap<(i32, String), i32>) {
    let mut count = values.len();
    if !io_count(archive, &mut count) {
        return;
    }
    if !archive.reading {
        for ((state, token), value) in values.iter() {
            let mut state_copy = *state;
            let mut token_copy = token.clone();
            let mut value_copy = *value;
            io_i32(archive, &mut state_copy);
            io_text(archive, &mut token_copy);
            io_i32(archive, &mut value_copy);
        }
        return;
    }
    values.clear();
    for _ in 0..count {
        if !archive.good {
            break;
        }
        let mut state = 0i32;
        let mut token = String::new();
        let mut value = 0i32;
        io_i32(archive, &mut state);
        io_text(archive, &mut token);
        io_i32(archive, &mut value);
        if archive.good && values.insert((state, token), value).is_some() {
            archive.good = false;
        }
    }
}

/// 编码 / 解码 `(i32, STRING) -> LrAction` 映射。
fn io_map_action(archive: &mut Archive, values: &mut BTreeMap<(i32, String), LrAction>) {
    let mut count = values.len();
    if !io_count(archive, &mut count) {
        return;
    }
    if !archive.reading {
        for ((state, token), action) in values.iter() {
            let mut state_copy = *state;
            let mut token_copy = token.clone();
            let mut action_copy = *action;
            io_i32(archive, &mut state_copy);
            io_text(archive, &mut token_copy);
            io_action(archive, &mut action_copy);
        }
        return;
    }
    values.clear();
    for _ in 0..count {
        if !archive.good {
            break;
        }
        let mut state = 0i32;
        let mut token = String::new();
        let mut action = LrAction {
            kind: LrActionKind::Shift,
            value: 0,
        };
        io_i32(archive, &mut state);
        io_text(archive, &mut token);
        io_action(archive, &mut action);
        if archive.good && values.insert((state, token), action).is_some() {
            archive.good = false;
        }
    }
}

/// 编码 / 解码 `(i32, STRING) -> Vec<LrAction>` 映射。
fn io_map_alternatives(archive: &mut Archive, values: &mut BTreeMap<(i32, String), Vec<LrAction>>) {
    let mut count = values.len();
    if !io_count(archive, &mut count) {
        return;
    }
    if !archive.reading {
        for ((state, token), actions) in values.iter() {
            let mut state_copy = *state;
            let mut token_copy = token.clone();
            let mut actions_copy = actions.clone();
            io_i32(archive, &mut state_copy);
            io_text(archive, &mut token_copy);
            io_actions(archive, &mut actions_copy);
        }
        return;
    }
    values.clear();
    for _ in 0..count {
        if !archive.good {
            break;
        }
        let mut state = 0i32;
        let mut token = String::new();
        let mut actions: Vec<LrAction> = Vec::new();
        io_i32(archive, &mut state);
        io_text(archive, &mut token);
        io_actions(archive, &mut actions);
        if archive.good && values.insert((state, token), actions).is_some() {
            archive.good = false;
        }
    }
}

/// 编码 / 解码 `(i32, i32) -> i32` 映射。
fn io_map_pair_i32(archive: &mut Archive, values: &mut BTreeMap<(i32, i32), i32>) {
    let mut count = values.len();
    if !io_count(archive, &mut count) {
        return;
    }
    if !archive.reading {
        for ((first, second), value) in values.iter() {
            let mut first_copy = *first;
            let mut second_copy = *second;
            let mut value_copy = *value;
            io_i32(archive, &mut first_copy);
            io_i32(archive, &mut second_copy);
            io_i32(archive, &mut value_copy);
        }
        return;
    }
    values.clear();
    for _ in 0..count {
        if !archive.good {
            break;
        }
        let mut first = 0i32;
        let mut second = 0i32;
        let mut value = 0i32;
        io_i32(archive, &mut first);
        io_i32(archive, &mut second);
        io_i32(archive, &mut value);
        if archive.good && values.insert((first, second), value).is_some() {
            archive.good = false;
        }
    }
}

/// 编码 / 解码 `(STRING, STRING) -> i32` 映射（LL 预测分析表）。
fn io_map_text_pair_i32(archive: &mut Archive, values: &mut BTreeMap<(String, String), i32>) {
    let mut count = values.len();
    if !io_count(archive, &mut count) {
        return;
    }
    if !archive.reading {
        for ((first, second), value) in values.iter() {
            let mut first_copy = first.clone();
            let mut second_copy = second.clone();
            let mut value_copy = *value;
            io_text(archive, &mut first_copy);
            io_text(archive, &mut second_copy);
            io_i32(archive, &mut value_copy);
        }
        return;
    }
    values.clear();
    for _ in 0..count {
        if !archive.good {
            break;
        }
        let mut first = String::new();
        let mut second = String::new();
        let mut value = 0i32;
        io_text(archive, &mut first);
        io_text(archive, &mut second);
        io_i32(archive, &mut value);
        if archive.good && values.insert((first, second), value).is_some() {
            archive.good = false;
        }
    }
}

/// 编码 / 解码 `(STRING, i32) -> STRING` 映射（`%prec` 覆盖表）。
fn io_map_prec(archive: &mut Archive, values: &mut BTreeMap<(String, i32), String>) {
    let mut count = values.len();
    if !io_count(archive, &mut count) {
        return;
    }
    if !archive.reading {
        for ((lhs, length), assoc) in values.iter() {
            let mut lhs_copy = lhs.clone();
            let mut length_copy = *length;
            let mut assoc_copy = assoc.clone();
            io_text(archive, &mut lhs_copy);
            io_i32(archive, &mut length_copy);
            io_text(archive, &mut assoc_copy);
        }
        return;
    }
    values.clear();
    for _ in 0..count {
        if !archive.good {
            break;
        }
        let mut lhs = String::new();
        let mut length = 0i32;
        let mut assoc = String::new();
        io_text(archive, &mut lhs);
        io_i32(archive, &mut length);
        io_text(archive, &mut assoc);
        if archive.good && values.insert((lhs, length), assoc).is_some() {
            archive.good = false;
        }
    }
}

/// 编码 / 解码产生式。
fn io_production(archive: &mut Archive, value: &mut Production) {
    let mut rhs = value.rhs.clone();
    let mut action = value.action.clone();
    let mut transform = value.transform.clone();
    let mut base_rhs_length = value.base_rhs_length;
    let mut owner = value.owner.clone();
    let mut id = value.id;
    let mut lhs = value.lhs.clone();
    let mut source_offset = value.source_offset;
    let mut action_line = value.action_line;
    io_vec_text(archive, &mut rhs);
    io_text(archive, &mut action);
    io_text(archive, &mut transform);
    io_i32(archive, &mut base_rhs_length);
    io_text(archive, &mut owner);
    io_i32(archive, &mut id);
    io_text(archive, &mut lhs);
    io_usize(archive, &mut source_offset);
    io_usize(archive, &mut action_line);
    if archive.reading && archive.good {
        value.rhs = rhs;
        value.action = action;
        value.transform = transform;
        value.base_rhs_length = base_rhs_length;
        value.owner = owner;
        value.id = id;
        value.lhs = lhs;
        value.source_offset = source_offset;
        value.action_line = action_line;
    }
}

/// 编码 / 解码文法。
fn io_grammar(archive: &mut Archive, value: &mut Grammar) {
    let mut start = value.start.clone();
    let mut rules = value.rules.clone();
    io_text(archive, &mut start);
    io_rules(archive, &mut rules);
    if archive.reading && archive.good {
        value.start = start;
        value.rules = rules;
    }
}

/// 编码 / 解码规则表（非终结符 -> 产生式列表）。
fn io_rules(archive: &mut Archive, rules: &mut BTreeMap<String, Vec<Production>>) {
    let mut count = rules.len();
    if !io_count(archive, &mut count) {
        return;
    }
    if !archive.reading {
        for (name, productions) in rules.iter() {
            let mut name_copy = name.clone();
            let mut productions_copy = productions.clone();
            io_text(archive, &mut name_copy);
            let mut inner = productions_copy.len();
            if !io_count(archive, &mut inner) {
                return;
            }
            for production in productions_copy.iter_mut() {
                io_production(archive, production);
            }
        }
        return;
    }
    rules.clear();
    for _ in 0..count {
        if !archive.good {
            break;
        }
        let mut name = String::new();
        io_text(archive, &mut name);
        let mut inner = 0usize;
        if !io_count(archive, &mut inner) {
            return;
        }
        let mut productions: Vec<Production> = Vec::new();
        for _ in 0..inner {
            if !archive.good {
                break;
            }
            let mut production = Production::default();
            io_production(archive, &mut production);
            if archive.good {
                productions.push(production);
            }
        }
        if archive.good && rules.insert(name, productions).is_some() {
            archive.good = false;
        }
    }
}

/// 编码 / 解码优先级配置。
fn io_priority(archive: &mut Archive, value: &mut PriorityConfig) {
    let mut precedence = value.precedence.clone();
    let mut associativity = value.associativity.clone();
    let mut production_prec = value.production_prec.clone();
    let expect_conflicts = value.expect_conflicts;
    io_map_text_i32(archive, &mut precedence);
    io_map_text_text(archive, &mut associativity);
    io_map_prec(archive, &mut production_prec);
    let mut present = expect_conflicts.is_some();
    io_bool(archive, &mut present);
    let mut conflicts = expect_conflicts.unwrap_or(0);
    if present && archive.good {
        io_i32(archive, &mut conflicts);
    }
    if archive.reading && archive.good {
        value.precedence = precedence;
        value.associativity = associativity;
        value.production_prec = production_prec;
        value.expect_conflicts = if present { Some(conflicts) } else { None };
    }
}

/// 编码 / 解码 LR 项。
fn io_item(archive: &mut Archive, value: &mut LrItem) {
    let mut lhs = value.lhs.clone();
    let mut prod = value.prod;
    let mut dot = value.dot;
    io_text(archive, &mut lhs);
    io_i32(archive, &mut prod);
    io_i32(archive, &mut dot);
    if archive.reading && archive.good {
        value.lhs = lhs;
        value.prod = prod;
        value.dot = dot;
    }
}

/// 编码 / 解码 LR(0) 状态。
fn io_slr_state(archive: &mut Archive, value: &mut SlrState) {
    let mut count = value.items.len();
    if !io_count(archive, &mut count) {
        return;
    }
    if !archive.reading {
        for item in value.items.iter() {
            let mut copy = item.clone();
            io_item(archive, &mut copy);
        }
        return;
    }
    value.items.clear();
    for _ in 0..count {
        if !archive.good {
            break;
        }
        let mut item = LrItem {
            lhs: String::new(),
            prod: 0,
            dot: 0,
        };
        io_item(archive, &mut item);
        if archive.good && !value.items.insert(item) {
            archive.good = false;
        }
    }
}

/// 编码 / 解码带展望符状态（core -> lookahead 集合）。
fn io_lalr_state(archive: &mut Archive, value: &mut LalrState) {
    let mut count = value.items.len();
    if !io_count(archive, &mut count) {
        return;
    }
    if !archive.reading {
        for (item, lookaheads) in value.items.iter() {
            let mut item_copy = item.clone();
            let mut lookahead_copy = lookaheads.clone();
            io_item(archive, &mut item_copy);
            io_set_text(archive, &mut lookahead_copy);
        }
        return;
    }
    value.items.clear();
    for _ in 0..count {
        if !archive.good {
            break;
        }
        let mut item = LrItem {
            lhs: String::new(),
            prod: 0,
            dot: 0,
        };
        let mut lookaheads = BTreeSet::new();
        io_item(archive, &mut item);
        io_set_text(archive, &mut lookaheads);
        if archive.good && value.items.insert(item, lookaheads).is_some() {
            archive.good = false;
        }
    }
}

/// 编码 / 解码一个动作（种类按 0..2 校验）。
fn io_action(archive: &mut Archive, value: &mut LrAction) {
    let mut kind = match value.kind {
        LrActionKind::Shift => 0i32,
        LrActionKind::Reduce => 1i32,
        LrActionKind::Accept => 2i32,
    };
    let mut amount = value.value;
    io_i32(archive, &mut kind);
    io_i32(archive, &mut amount);
    if !archive.good {
        return;
    }
    if !archive.reading {
        return;
    }
    value.kind = match kind {
        0 => LrActionKind::Shift,
        1 => LrActionKind::Reduce,
        2 => LrActionKind::Accept,
        _ => {
            archive.good = false;
            return;
        }
    };
    value.value = amount;
}

/// 编码 / 解码一串动作。
fn io_actions(archive: &mut Archive, values: &mut Vec<LrAction>) {
    let mut count = values.len();
    if !io_count(archive, &mut count) {
        return;
    }
    if !archive.reading {
        for action in values.iter() {
            let mut copy = *action;
            io_action(archive, &mut copy);
        }
        return;
    }
    values.clear();
    for _ in 0..count {
        if !archive.good {
            break;
        }
        let mut action = LrAction {
            kind: LrActionKind::Shift,
            value: 0,
        };
        io_action(archive, &mut action);
        if archive.good {
            values.push(action);
        }
    }
}

/// 编码 / 解码冲突记录。
fn io_conflict(archive: &mut Archive, value: &mut LrConflict) {
    let mut kind = value.kind.clone();
    let mut state = value.state;
    let mut token = value.token.clone();
    let mut text = value.text.clone();
    io_text(archive, &mut kind);
    io_i32(archive, &mut state);
    io_text(archive, &mut token);
    io_text(archive, &mut text);
    if archive.reading && archive.good {
        value.kind = kind;
        value.state = state;
        value.token = token;
        value.text = text;
    }
}

/// 编码 / 解码冲突消解记录。
fn io_resolution(archive: &mut Archive, value: &mut LrResolution) {
    let mut state = value.state;
    let mut token = value.token.clone();
    let mut kind = value.kind.clone();
    let mut reason = value.reason.clone();
    let mut chosen = value.chosen.clone();
    let mut discarded = value.discarded.clone();
    io_i32(archive, &mut state);
    io_text(archive, &mut token);
    io_text(archive, &mut kind);
    io_text(archive, &mut reason);
    io_text(archive, &mut chosen);
    io_text(archive, &mut discarded);
    if archive.reading && archive.good {
        value.state = state;
        value.token = token;
        value.kind = kind;
        value.reason = reason;
        value.chosen = chosen;
        value.discarded = discarded;
    }
}

/// 编码 / 解码 IELR 拆分记录。
fn io_split(archive: &mut Archive, value: &mut IelrSplit) {
    let mut lalr_state = value.lalr_state;
    let mut token = value.token.clone();
    let mut kind = value.kind.clone();
    let mut reason = value.reason.clone();
    let mut parts_count = value.parts.len();
    io_i32(archive, &mut lalr_state);
    io_text(archive, &mut token);
    io_text(archive, &mut kind);
    io_text(archive, &mut reason);
    if !io_count(archive, &mut parts_count) {
        return;
    }
    let mut parts: Vec<i32> = value.parts.clone();
    if !archive.reading {
        for part in parts.iter_mut() {
            io_i32(archive, part);
        }
    } else {
        parts.clear();
        for _ in 0..parts_count {
            if !archive.good {
                break;
            }
            let mut part = 0i32;
            io_i32(archive, &mut part);
            if archive.good {
                parts.push(part);
            }
        }
    }
    if archive.reading && archive.good {
        value.lalr_state = lalr_state;
        value.token = token;
        value.kind = kind;
        value.reason = reason;
        value.parts = parts;
    }
}

/// 编码 / 解码完整分析对象；字段顺序必须与 C++ 版逐项一致。
fn io_analysis(archive: &mut Archive, value: &mut AnalysisResult) {
    let mut mode = value.mode.clone();
    let mut grammar = value.grammar.clone();
    let mut terminals = value.terminals.clone();
    let mut nonterms = value.nonterms.clone();
    let mut first = value.first.clone();
    let mut follow = value.follow.clone();
    let mut has_follow = value.has_follow;
    let mut lr1_state_count = value.lr1_state_count;
    let mut productions = value.productions.clone();
    let mut slr_states = value.slr_states.clone();
    let mut lalr_states = value.lalr_states.clone();
    let mut transitions = value.transitions.clone();
    let mut action = value.action.clone();
    let mut lookahead_k = value.lookahead_k;
    let mut lookahead_columns = value.lookahead_columns.clone();
    let mut lookahead_column_index = value.lookahead_column_index.clone();
    let mut first_k = value.first_k.clone();
    let mut follow_k = value.follow_k.clone();
    let mut goto_table = value.goto_table.clone();
    let mut table = value.table.clone();
    let mut unresolved = value.unresolved.clone();
    let mut resolutions = value.resolutions.clone();
    let mut warnings = value.warnings.clone();
    let mut priority = value.priority.clone();
    let mut ielr_lalr_state_count = value.ielr_lalr_state_count;
    let mut ielr_splits = value.ielr_splits.clone();
    let mut glr_alternatives = value.glr_alternatives.clone();
    let mut dd_left_recursion_cycle = value.dd_left_recursion_cycle.clone();
    let mut lr1_merged_state_count = value.lr1_merged_state_count;
    let mut teach = value.teach;

    io_text(archive, &mut mode);
    io_grammar(archive, &mut grammar);
    io_vec_text(archive, &mut terminals);
    io_vec_text(archive, &mut nonterms);
    io_map_text_set(archive, &mut first);
    io_map_text_set(archive, &mut follow);
    io_bool(archive, &mut has_follow);
    io_i32(archive, &mut lr1_state_count);
    // 产生式列表
    let mut count = productions.len();
    if io_count(archive, &mut count) {
        if !archive.reading {
            for production in productions.iter_mut() {
                io_production(archive, production);
            }
        } else {
            productions.clear();
            for _ in 0..count {
                if !archive.good {
                    break;
                }
                let mut production = Production::default();
                io_production(archive, &mut production);
                if archive.good {
                    productions.push(production);
                }
            }
        }
    }
    // LR(0) 项集族
    let mut count = slr_states.len();
    if io_count(archive, &mut count) {
        if !archive.reading {
            for state in slr_states.iter_mut() {
                io_slr_state(archive, state);
            }
        } else {
            slr_states.clear();
            for _ in 0..count {
                if !archive.good {
                    break;
                }
                let mut state = SlrState::default();
                io_slr_state(archive, &mut state);
                if archive.good {
                    slr_states.push(state);
                }
            }
        }
    }
    // LALR / LR(1) 项集族
    let mut count = lalr_states.len();
    if io_count(archive, &mut count) {
        if !archive.reading {
            for state in lalr_states.iter_mut() {
                io_lalr_state(archive, state);
            }
        } else {
            lalr_states.clear();
            for _ in 0..count {
                if !archive.good {
                    break;
                }
                let mut state = LalrState::default();
                io_lalr_state(archive, &mut state);
                if archive.good {
                    lalr_states.push(state);
                }
            }
        }
    }
    io_map_state_token_i32(archive, &mut transitions);
    io_map_action(archive, &mut action);
    io_i32(archive, &mut lookahead_k);
    // k 元组列（Vec<Vec<String>>）
    let mut count = lookahead_columns.len();
    if io_count(archive, &mut count) {
        if !archive.reading {
            for column in lookahead_columns.iter_mut() {
                io_vec_text(archive, column);
            }
        } else {
            lookahead_columns.clear();
            for _ in 0..count {
                if !archive.good {
                    break;
                }
                let mut column: Vec<String> = Vec::new();
                io_vec_text(archive, &mut column);
                if archive.good {
                    lookahead_columns.push(column);
                }
            }
        }
    }
    io_map_text_i32(archive, &mut lookahead_column_index);
    io_map_text_set(archive, &mut first_k);
    io_map_text_set(archive, &mut follow_k);
    io_map_pair_i32(archive, &mut goto_table);
    io_map_text_pair_i32(archive, &mut table);
    // 冲突 / 消解 / 警告
    let mut count = unresolved.len();
    if io_count(archive, &mut count) {
        if !archive.reading {
            for conflict in unresolved.iter_mut() {
                io_conflict(archive, conflict);
            }
        } else {
            unresolved.clear();
            for _ in 0..count {
                if !archive.good {
                    break;
                }
                let mut conflict = LrConflict::default();
                io_conflict(archive, &mut conflict);
                if archive.good {
                    unresolved.push(conflict);
                }
            }
        }
    }
    let mut count = resolutions.len();
    if io_count(archive, &mut count) {
        if !archive.reading {
            for resolution in resolutions.iter_mut() {
                io_resolution(archive, resolution);
            }
        } else {
            resolutions.clear();
            for _ in 0..count {
                if !archive.good {
                    break;
                }
                let mut resolution = LrResolution::default();
                io_resolution(archive, &mut resolution);
                if archive.good {
                    resolutions.push(resolution);
                }
            }
        }
    }
    io_vec_text(archive, &mut warnings);
    io_priority(archive, &mut priority);
    io_i32(archive, &mut ielr_lalr_state_count);
    let mut count = ielr_splits.len();
    if io_count(archive, &mut count) {
        if !archive.reading {
            for split in ielr_splits.iter_mut() {
                io_split(archive, split);
            }
        } else {
            ielr_splits.clear();
            for _ in 0..count {
                if !archive.good {
                    break;
                }
                let mut split = IelrSplit::default();
                io_split(archive, &mut split);
                if archive.good {
                    ielr_splits.push(split);
                }
            }
        }
    }
    io_map_alternatives(archive, &mut glr_alternatives);
    io_vec_text(archive, &mut dd_left_recursion_cycle);
    io_i32(archive, &mut lr1_merged_state_count);
    io_bool(archive, &mut teach);

    if archive.reading && archive.good {
        value.mode = mode;
        value.grammar = grammar;
        value.terminals = terminals;
        value.nonterms = nonterms;
        value.first = first;
        value.follow = follow;
        value.has_follow = has_follow;
        value.lr1_state_count = lr1_state_count;
        value.productions = productions;
        value.slr_states = slr_states;
        value.lalr_states = lalr_states;
        value.transitions = transitions;
        value.action = action;
        value.lookahead_k = lookahead_k;
        value.lookahead_columns = lookahead_columns;
        value.lookahead_column_index = lookahead_column_index;
        value.first_k = first_k;
        value.follow_k = follow_k;
        value.goto_table = goto_table;
        value.table = table;
        value.unresolved = unresolved;
        value.resolutions = resolutions;
        value.warnings = warnings;
        value.priority = priority;
        value.ielr_lalr_state_count = ielr_lalr_state_count;
        value.ielr_splits = ielr_splits;
        value.glr_alternatives = glr_alternatives;
        value.dd_left_recursion_cycle = dd_left_recursion_cycle;
        value.lr1_merged_state_count = lr1_merged_state_count;
        value.teach = teach;
    }
}

/// 读取有界二进制文件。
fn read_bounded(path: &Path) -> Option<Vec<u8>> {
    let size = fs::metadata(path).ok()?.len();
    if size > MAX_BYTES as u64 {
        return None;
    }
    fs::read(path).ok()
}

/// 确认非 LL 模式的文法形状并刷新动作、行号与偏移。
fn refresh(grammar: &Grammar, result: &mut AnalysisResult) -> bool {
    // LL 键包含完整动作和位置。
    if result.mode == "ll1" || result.mode == "llk" || result.mode == "ll0" {
        return true;
    }
    for (name, rules) in &grammar.rules {
        let Some(cached) = result.grammar.rules.get_mut(name) else {
            return false;
        };
        if cached.len() != rules.len() {
            return false;
        }
        for (old, current) in cached.iter_mut().zip(rules.iter()) {
            if old.rhs != current.rhs
                || old.transform != current.transform
                || old.owner != current.owner
                || old.base_rhs_length != current.base_rhs_length
            {
                return false;
            }
            old.action = current.action.clone();
            old.source_offset = current.source_offset;
            old.action_line = current.action_line;
        }
    }
    let mut indices: BTreeMap<String, usize> = BTreeMap::new();
    for production in &mut result.productions {
        let Some(rules) = result.grammar.rules.get(&production.lhs) else {
            return false;
        };
        let index = indices.entry(production.lhs.clone()).or_insert(0);
        if *index >= rules.len() {
            return false;
        }
        let current = &rules[*index];
        *index += 1;
        if production.rhs != current.rhs || production.transform != current.transform {
            return false;
        }
        production.action = current.action.clone();
        production.source_offset = current.source_offset;
        production.action_line = current.action_line;
    }
    true
}

/// 分析缓存的对外入口。
pub struct GenerationCache;

impl GenerationCache {
    /// 计算标准 SHA-256。
    pub fn digest(bytes: &[u8]) -> String {
        const CONSTANTS: [u32; 64] = [
            0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
            0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
            0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
            0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
            0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
            0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
            0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
            0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
            0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
            0xc67178f2,
        ];
        let mut hash: [u32; 8] = [
            0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
            0x5be0cd19,
        ];
        let rotate = |value: u32, count: u32| value.rotate_right(count);
        let blocks = (bytes.len() + 9).div_ceil(64);
        let bit_length = (bytes.len() as u64).wrapping_mul(8);
        for block in 0..blocks {
            let mut words = [0u32; 64];
            for index in 0..64 {
                let offset = block * 64 + index;
                let byte: u8 = if offset < bytes.len() {
                    bytes[offset]
                } else if offset == bytes.len() {
                    0x80
                } else if offset >= blocks * 64 - 8 {
                    (bit_length >> (8 * (blocks * 64 - 1 - offset))) as u8
                } else {
                    0
                };
                words[index / 4] |= u32::from(byte) << (24 - 8 * (index % 4));
            }
            for index in 16..64 {
                let a = words[index - 15];
                let b = words[index - 2];
                let s0 = rotate(a, 7) ^ rotate(a, 18) ^ (a >> 3);
                let s1 = rotate(b, 17) ^ rotate(b, 19) ^ (b >> 10);
                words[index] = words[index - 16]
                    .wrapping_add(s0)
                    .wrapping_add(words[index - 7])
                    .wrapping_add(s1);
            }
            let (mut a, mut b, mut c, mut d) = (hash[0], hash[1], hash[2], hash[3]);
            let (mut e, mut f, mut g, mut h) = (hash[4], hash[5], hash[6], hash[7]);
            for index in 0..64 {
                let s1 = rotate(e, 6) ^ rotate(e, 11) ^ rotate(e, 25);
                let choose = (e & f) ^ ((!e) & g);
                let temp1 = h
                    .wrapping_add(s1)
                    .wrapping_add(choose)
                    .wrapping_add(CONSTANTS[index])
                    .wrapping_add(words[index]);
                let s0 = rotate(a, 2) ^ rotate(a, 13) ^ rotate(a, 22);
                let majority = (a & b) ^ (a & c) ^ (b & c);
                let temp2 = s0.wrapping_add(majority);
                h = g;
                g = f;
                f = e;
                e = d.wrapping_add(temp1);
                d = c;
                c = b;
                b = a;
                a = temp1.wrapping_add(temp2);
            }
            hash[0] = hash[0].wrapping_add(a);
            hash[1] = hash[1].wrapping_add(b);
            hash[2] = hash[2].wrapping_add(c);
            hash[3] = hash[3].wrapping_add(d);
            hash[4] = hash[4].wrapping_add(e);
            hash[5] = hash[5].wrapping_add(f);
            hash[6] = hash[6].wrapping_add(g);
            hash[7] = hash[7].wrapping_add(h);
        }
        let mut out = String::with_capacity(64);
        for word in hash {
            for shift in (0..32).step_by(4).map(|step| 28 - step) {
                let digit = (word >> shift) & 15;
                out.push(char::from_digit(digit, 16).unwrap_or('0'));
            }
        }
        out
    }

    /// 标识正在运行的生成器（可执行文件摘要）。
    pub fn build_id(executable: &str) -> String {
        let path = std::env::current_exe().unwrap_or_else(|_| PathBuf::from(executable));
        match read_bounded(&path) {
            Some(bytes) => Self::digest(&bytes),
            None => String::new(),
        }
    }

    /// 计算建表依赖键。
    #[allow(clippy::too_many_arguments)]
    pub fn key(
        grammar: &Grammar,
        tokens: &[String],
        priority: &PriorityConfig,
        mode: &str,
        k: i32,
        teach: bool,
        report_profile: &str,
        build: &str,
    ) -> String {
        let mut normalized = grammar.clone();
        let ll = mode == "ll1" || mode == "llk" || mode == "ll0";
        if !ll {
            for productions in normalized.rules.values_mut() {
                for production in productions.iter_mut() {
                    production.action.clear();
                    production.source_offset = 0;
                    production.action_line = 0;
                }
            }
        }
        let mut archive = Archive::writer();
        let mut grammar_copy = normalized;
        let mut token_copy = tokens.to_vec();
        let mut prec = priority.clone();
        let mut mode_copy = mode.to_string();
        let mut teach_copy = teach;
        let mut profile = report_profile.to_string();
        let mut build_copy = build.to_string();
        io_grammar(&mut archive, &mut grammar_copy);
        io_vec_text(&mut archive, &mut token_copy);
        io_priority(&mut archive, &mut prec);
        io_text(&mut archive, &mut mode_copy);
        let mut k_copy = k;
        io_i32(&mut archive, &mut k_copy);
        io_bool(&mut archive, &mut teach_copy);
        io_text(&mut archive, &mut profile);
        io_text(&mut archive, &mut build_copy);
        Self::digest(&archive.bytes)
    }

    /// 读取并校验二进制缓存。
    ///
    /// 未命中把原因写进 `Err`，命中返回「分析结果 + 报告」。
    pub fn load(
        directory: &str,
        key: &str,
        grammar: &Grammar,
    ) -> Result<(AnalysisResult, String), String> {
        let path = Path::new(directory).join(format!("analysis-{key}.bin"));
        let Some(bytes) = read_bounded(&path) else {
            return Err("不存在或无法读取".to_string());
        };
        // 魔数固定 8 字节：先挡掉过短文件和外来文件，再逐层校验版本、键与校验和。
        if bytes.len() < 8 || &bytes[..8] != MAGIC {
            return Err("文件头无效".to_string());
        }
        let mut archive = Archive::reader(bytes);
        archive.position = 8;
        let mut version = 0u64;
        let mut stored_key = String::new();
        let mut checksum = String::new();
        let mut payload: Vec<u8> = Vec::new();
        io_u64(&mut archive, &mut version);
        io_text(&mut archive, &mut stored_key);
        io_text(&mut archive, &mut checksum);
        io_bytes(&mut archive, &mut payload);
        if !archive.good
            || archive.remaining() != 0
            || version != VERSION
            || stored_key != key
            || Self::digest(&payload) != checksum
        {
            return Err("版本、键或校验和不匹配".to_string());
        }
        let mut body = Archive::reader(payload);
        let mut restored = AnalysisResult::default();
        let mut restored_report = String::new();
        io_analysis(&mut body, &mut restored);
        io_text(&mut body, &mut restored_report);
        // 校验和只证明字节没损坏，不能证明适用于当前文法；refresh 再核对文法形状
        // 并回填随 .gram 变化的动作、行号与偏移。
        if !body.good || body.remaining() != 0 || !refresh(grammar, &mut restored) {
            return Err("内容不完整或文法结构不匹配".to_string());
        }
        Ok((restored, restored_report))
    }

    /// 原子发布缓存。
    pub fn save(
        directory: &str,
        key: &str,
        analysis: &AnalysisResult,
        report: &str,
    ) -> Result<(), String> {
        let mut body = Archive::writer();
        let mut analysis_copy = analysis.clone();
        let mut report_copy = report.to_string();
        io_analysis(&mut body, &mut analysis_copy);
        io_text(&mut body, &mut report_copy);
        let checksum = Self::digest(&body.bytes);
        let mut archive = Archive::writer();
        archive.bytes.extend_from_slice(MAGIC);
        let mut version = VERSION;
        let mut key_copy = key.to_string();
        let mut checksum_copy = checksum;
        let mut payload = body.bytes;
        io_u64(&mut archive, &mut version);
        io_text(&mut archive, &mut key_copy);
        io_text(&mut archive, &mut checksum_copy);
        io_bytes(&mut archive, &mut payload);
        if archive.bytes.len() > MAX_BYTES {
            return Err("缓存超过 512 MiB".to_string());
        }
        let root = Path::new(directory);
        if let Err(error) = fs::create_dir_all(root) {
            return Err(error.to_string());
        }
        let path = root.join(format!("analysis-{key}.bin"));
        let serial = next_serial();
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or(0);
        // 临时名带进程号、纳秒时间戳与进程内序号：并发写同一个 key 时不会互相踩踏，
        // 写成功后再 rename 原子替换正式缓存。
        let temp = root.join(format!(
            ".analysis-{key}-{}-{}-{}.tmp",
            std::process::id(),
            stamp,
            serial
        ));
        if let Err(error) = fs::write(&temp, &archive.bytes) {
            let _ = fs::remove_file(&temp);
            return Err(format!("无法完整写入缓存：{error}"));
        }
        if fs::rename(&temp, &path).is_err() {
            // Windows 上 rename 不覆盖已存在文件：删掉旧的再试一次
            let _ = fs::remove_file(&path);
            if fs::rename(&temp, &path).is_err() {
                let _ = fs::remove_file(&temp);
                return Err("无法发布缓存文件".to_string());
            }
        }
        Ok(())
    }
}

/// 同一进程内的发布序号（临时文件名去重）。
fn next_serial() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SERIAL: AtomicU64 = AtomicU64::new(0);
    SERIAL.fetch_add(1, Ordering::Relaxed)
}

//! 文法分析：LL(1) / LL(k) / LR(0) / SLR / LALR / LR(1) / IELR / LR(k) /
//! SLR(k) / LALR(k) / GLR / DD 的文法分析、分析表构造与分析报告。
//!
//! 对应 C++ 版 `include/HareParse/analysis.hpp` 与 `source/src/analysis*.cpp`。
//! 有序容器一律 `BTreeMap` / `BTreeSet`（对应 `std::map` / `std::set` 的
//! 升序遍历语义，报告与冲突文本的顺序依赖它）。

use std::collections::{BTreeMap, BTreeSet};

use crate::error::Result;
use crate::grammar_types::{Grammar, PriorityConfig, Production, ERROR_TOKEN_NAME};

/// Earley / CYK / GLR 共用的图表文法表示。
pub mod chart_grammar;
/// 文法分析的基础数据结构与 FIRST / FOLLOW 等公共计算。
pub mod detail;
/// 规范 LR(1) 项集与转移构造。
pub mod lr1_detail;
/// LL(k) / LR 家族共用的快速项集核心。
pub mod lr_fast;
/// LR(k) 家族的项集族与前瞻计算。
pub mod lrk_detail;
/// 各分析模式（LL / LR / GLR / DD）的入口与报告格式化。
pub mod modes;

/// 公开再导出：文法增广、FIRST / FOLLOW 与有序去重工具。
pub use detail::{
    augment_grammar, compute_first, compute_follow, join_rhs, lookahead_encoding_max_k,
    unique_in_order,
};
/// 公开再导出：IELR 分析与报告。
pub use modes::ielr::{
    format_ielr_automaton, format_ielr_report, format_ielr_tables, ielr_analyze,
};
/// 公开再导出：LR(0) 分析与报告。
pub use modes::lr0::{format_lr0_automaton, format_lr0_report, format_lr0_tables, lr0_analyze};
/// 公开再导出：LALR 分析与报告。
pub use modes::lalr::{
    format_lalr_automaton, format_lalr_report, format_lalr_tables, lalr_analyze,
};
/// 公开再导出：规范 LR(1) 分析与报告。
pub use modes::lr1::{format_lr1_automaton, format_lr1_report, format_lr1_tables, lr1_analyze};
/// 公开再导出：LR(k) / SLR(k) / LALR(k) 家族分析与报告。
pub use modes::lrk::{
    format_lrk_tables, format_lalrk_report, format_lrk_family_automaton,
    format_lrk_report, format_slrk_report, lalrk_analyze, lrk_analyze, slrk_analyze,
};
/// 公开再导出：SLR 分析与报告。
pub use modes::slr::{
    format_slr_automaton, format_slr_report, format_slr_tables, slr_analyze,
};
/// 公开再导出：LL(1) / LL(k) 分析与报告。
pub use modes::ll::{
    format_grammar_report, format_llk_report, llk_analyze, prepare_grammar,
};
/// 公开再导出：DD 左递归检测与报告。
pub use modes::dd::{dd_analyze, format_dd_report};
/// 公开再导出：GLR 分析与报告。
pub use modes::glr::{
    format_glr_automaton, format_glr_report, format_glr_tables, glr_analyze,
};
/// 公开再导出：图表文法构造器与类型。
pub use chart_grammar::{build_chart_grammar, ChartGrammar};

/// 虚拟起始符号（SLR）。
pub const SLR_START_SYMBOL: &str = "__slr_start";
/// 虚拟起始符号（LR(0)）。
pub const LR0_START_SYMBOL: &str = "__lr0_start";
/// 虚拟起始符号（LALR）。
pub const LALR_START_SYMBOL: &str = "__lalr_start";
/// 虚拟起始符号（规范 LR(1)）。
pub const LR1_START_SYMBOL: &str = "__lr1_start";
/// 虚拟起始符号（IELR）。
pub const IELR_START_SYMBOL: &str = "__ielr_start";
/// 虚拟起始符号（LR(k)）。
pub const LRK_START_SYMBOL: &str = "__lrk_start";
/// 虚拟起始符号（LALR(k)）。
pub const LALRK_START_SYMBOL: &str = "__lalrk_start";
/// 虚拟起始符号（SLR(k)）。
pub const SLRK_START_SYMBOL: &str = "__slrk_start";
/// 虚拟起始符号（LL(k)）。
pub const LLK_START_SYMBOL: &str = "__llk_start";
/// 虚拟起始符号（GLR）。
pub const GLR_START_SYMBOL: &str = "__glr_start";

/// LR(0) / LALR 项：产生式 + 圆点位置。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LrItem {
    /// 左部非终结符
    pub lhs: String,
    /// 规则内产生式下标
    pub prod: i32,
    /// 圆点位置
    pub dot: i32,
}

/// LR(1) 项：LR(0) 项 + 单个 lookahead（LR(k) 时存 k 元组键）。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Lr1Item {
    /// 左部非终结符
    pub lhs: String,
    /// 规则内产生式下标
    pub prod: i32,
    /// 圆点位置
    pub dot: i32,
    /// 展望符（终结符；LR(k) 时是 k 元组键）
    pub lookahead: String,
}

/// ACTION 表项的动作类别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LrActionKind {
    /// 移进
    Shift,
    /// 归约
    Reduce,
    /// 接受
    Accept,
}

/// ACTION 表项。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LrAction {
    /// 动作类别
    pub kind: LrActionKind,
    /// 移进目标状态或归约产生式编号
    pub value: i32,
}

/// 未消解冲突记录。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LrConflict {
    /// 冲突种类文本
    pub kind: String,
    /// 状态编号
    pub state: i32,
    /// 触发冲突的 Token
    pub token: String,
    /// 完整说明文本
    pub text: String,
}

/// 已消解冲突记录。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LrResolution {
    /// 状态编号
    pub state: i32,
    /// 触发冲突的 Token
    pub token: String,
    /// 冲突种类文本
    pub kind: String,
    /// 消解理由
    pub reason: String,
    /// 选择（"移进" / "归约"）
    pub chosen: String,
    /// 被放弃的那个动作（归约/归约冲突时用来在警告里说清「丢了谁」）
    pub discarded: String,
}

/// SLR / LR(0) 状态：一个 LR(0) 项集。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SlrState {
    /// 项集
    pub items: BTreeSet<LrItem>,
}

/// LALR / LR(1) / IELR / LR(k) 状态：core -> lookahead 集合。
///
/// lookahead 集合只有一个元素时就是规范 LR(1) 项；LR(k) 的键是 k 元组键。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LalrState {
    /// 项集
    pub items: BTreeMap<LrItem, BTreeSet<String>>,
}

/// IELR 状态拆分记录（写进报告，说明哪些状态被拆分、为什么）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct IelrSplit {
    /// 拆分前的 LALR 状态编号
    pub lalr_state: i32,
    /// 触发拆分的 Token
    pub token: String,
    /// 冲突种类文本
    pub kind: String,
    /// 拆分原因
    pub reason: String,
    /// 拆分后的 IELR 状态编号
    pub parts: Vec<i32>,
}

/// 分析结果（LL / LR(0) / SLR / LALR / LR(1) / IELR / LR(k) / GLR / DD 共用）。
///
/// `Default`（见下方手写实现）给出「空结果」：词法模式（`lex`）在产物组装里
/// 只需要终结符表，用它拼一个只填 `mode` / `terminals` 的合成结果，与 C++ 的
/// `AnalysisResult lexical;` 语义一致。
#[derive(Debug, Clone)]
pub struct AnalysisResult {
    /// 模式名（ll1 / lr0 / slr / lalr / lr1 / ielr / …）
    pub mode: String,
    /// 最终文法（增广后）
    pub grammar: Grammar,
    /// 终结符
    pub terminals: Vec<String>,
    /// 非终结符
    pub nonterms: Vec<String>,
    /// FIRST 集合
    pub first: BTreeMap<String, BTreeSet<String>>,
    /// FOLLOW 集合
    pub follow: BTreeMap<String, BTreeSet<String>>,
    /// LALR / LR(1) 无 FOLLOW
    pub has_follow: bool,
    /// 规范 LR(1) 状态数（LALR / LR(1) / IELR）
    pub lr1_state_count: i32,
    /// 摊平的产生式
    pub productions: Vec<Production>,
    /// LR(0) 项集族（SLR / LR(0) / SLR(k)）
    pub slr_states: Vec<SlrState>,
    /// LALR / LR(1) / IELR / LR(k) 项集族
    pub lalr_states: Vec<LalrState>,
    /// GOTO 转移
    pub transitions: BTreeMap<(i32, String), i32>,
    /// ACTION 表（k > 1 时归约用 k 元组键）
    pub action: BTreeMap<(i32, String), LrAction>,
    /// LR(k) / LALR(k) 的 k；1 表示只看一个 Token
    pub lookahead_k: i32,
    /// ACTION 的 k 元组列（仅 k>1）
    pub lookahead_columns: Vec<Vec<String>>,
    /// k 元组键 -> 列号（仅 k>1）
    pub lookahead_column_index: BTreeMap<String, i32>,
    /// FIRST_k（仅 LR(k) / LALR(k) / LL(k)）
    pub first_k: BTreeMap<String, BTreeSet<String>>,
    /// FOLLOW_k（仅 SLR(k) / LL(k)）
    pub follow_k: BTreeMap<String, BTreeSet<String>>,
    /// GOTO 表
    pub goto_table: BTreeMap<(i32, i32), i32>,
    /// LL(1)/LL(k) 预测分析表
    pub table: BTreeMap<(String, String), i32>,
    /// 未消解冲突
    pub unresolved: Vec<LrConflict>,
    /// 已消解冲突
    pub resolutions: Vec<LrResolution>,
    /// 生成期警告（如 error 列上的冲突）
    pub warnings: Vec<String>,
    /// 优先级配置
    pub priority: PriorityConfig,
    /// 拆分前的 LALR 状态数（仅 IELR）
    pub ielr_lalr_state_count: i32,
    /// IELR 状态拆分记录
    pub ielr_splits: Vec<IelrSplit>,
    /// GLR 冲突单元的完整动作列表
    pub glr_alternatives: BTreeMap<(i32, String), Vec<LrAction>>,
    /// DD：检测到的左递归环路（空表示没有左递归）
    pub dd_left_recursion_cycle: Vec<String>,
    /// 同心合并后的 LALR 状态数（仅 LR(1)，教学对照）
    pub lr1_merged_state_count: i32,
    /// 教学模式（%teach / --teach）
    pub teach: bool,
}

impl Default for AnalysisResult {
    /// 构造空的分析结果：默认带 FOLLOW 集（SLR/LL/DD 用），各状态表留空。
    fn default() -> Self {
        AnalysisResult {
            mode: String::new(),
            grammar: Grammar::default(),
            terminals: Vec::new(),
            nonterms: Vec::new(),
            first: BTreeMap::new(),
            follow: BTreeMap::new(),
            // 与 C++ 一致：默认有 FOLLOW（SLR / LL / DD），LR(0) / LALR /
            // LR(1) / IELR / LR(k) 分析时显式置 false
            has_follow: true,
            lr1_state_count: 0,
            productions: Vec::new(),
            slr_states: Vec::new(),
            lalr_states: Vec::new(),
            transitions: BTreeMap::new(),
            action: BTreeMap::new(),
            // 与 C++ 一致：缺省 k = 1（LL(1) / SLR 这些模式不显式赋值）
            lookahead_k: 1,
            lookahead_columns: Vec::new(),
            lookahead_column_index: BTreeMap::new(),
            first_k: BTreeMap::new(),
            follow_k: BTreeMap::new(),
            goto_table: BTreeMap::new(),
            table: BTreeMap::new(),
            unresolved: Vec::new(),
            resolutions: Vec::new(),
            warnings: Vec::new(),
            priority: PriorityConfig::default(),
            ielr_lalr_state_count: 0,
            ielr_splits: Vec::new(),
            glr_alternatives: BTreeMap::new(),
            dd_left_recursion_cycle: Vec::new(),
            lr1_merged_state_count: 0,
            teach: false,
        }
    }
}

impl AnalysisResult {
    /// 状态总数（LR(0) / SLR / LALR / LR(1) / IELR / GLR 通用）。
    pub fn state_count(&self) -> usize {
        if matches!(
            self.mode.as_str(),
            "lalr" | "lr1" | "ielr" | "lrk" | "lalrk" | "glr" | "earley" | "cyk" | "slrk"
        ) {
            return self.lalr_states.len();
        }
        self.slr_states.len()
    }
}

/// 按模式分派分析（对应 C++ `Analysis::analyze`）。
///
/// * `tokens`：终结符列表。
/// * `priority`：优先级与冲突消解配置；`None` 等价 C++ 的 nullptr。
/// * `teach`：教学模式（%teach / --teach）；只对确定性 LR 模式生效。
/// * `lookahead_k`：LR(k) / LALR(k) / SLR(k) / LL(k) 的 k；其它模式忽略。
///
/// 返回分析结果；文法不满足所选模式时返回 `Err`。
pub fn analyze(
    grammar: &Grammar,
    tokens: &[String],
    mode: &str,
    priority: Option<&PriorityConfig>,
    teach: bool,
    lookahead_k: i32,
) -> Result<AnalysisResult> {
    let mut out = AnalysisResult::default();
    match mode {
        "lalr" => {
            modes::lalr::lalr_analyze(grammar, tokens, priority, teach, &mut out)?
        }
        "slr" => modes::slr::slr_analyze(grammar, tokens, priority, teach, &mut out)?,
        "lr0" => modes::lr0::lr0_analyze(grammar, tokens, priority, teach, &mut out)?,
        "lr1" => modes::lr1::lr1_analyze(grammar, tokens, priority, teach, &mut out)?,
        "ielr" => {
            modes::ielr::ielr_analyze(grammar, tokens, priority, teach, &mut out)?
        }
        "lrk" => modes::lrk::lrk_analyze(
            grammar,
            tokens,
            lookahead_k,
            priority,
            teach,
            &mut out,
        )?,
        "lalrk" => modes::lrk::lalrk_analyze(
            grammar,
            tokens,
            lookahead_k,
            priority,
            teach,
            &mut out,
        )?,
        "slrk" => modes::lrk::slrk_analyze(
            grammar,
            tokens,
            lookahead_k,
            priority,
            teach,
            &mut out,
        )?,
        "llk" => {
            modes::ll::llk_analyze(grammar, tokens, lookahead_k, teach, &mut out)?
        }
        "ll0" => modes::ll::llk_analyze(grammar, tokens, 0, teach, &mut out)?,
        "glr" => modes::glr::glr_analyze(grammar, tokens, priority, &mut out)?,
        // earley / cyk 复用 GLR 的分析（产物换图表运行时）；调用方按需改 mode
        "earley" | "cyk" => {
            modes::glr::glr_analyze(grammar, tokens, priority, &mut out)?;
            out.mode = mode.to_string();
        }
        "dd" => modes::dd::dd_analyze(grammar, tokens, priority, &mut out)?,
        // C++ 的缺省分支就是 LL(1)（prepareGrammar）
        _ => modes::ll::prepare_grammar(grammar, tokens, &mut out)?,
    }
    Ok(out)
}

/// 把一条冲突消解记录渲染成一行文本。
pub fn resolution_line(entry: &LrResolution) -> String {
    format!(
        "状态 {}，Token {}：{}，按{}选择{}",
        entry.state, entry.token, entry.kind, entry.reason, entry.chosen
    )
}

/// 把 k 元组展望符拼成 ACTION 表的键（k = 1 时就是那个 Token 名本身）。
pub fn lookahead_key_of(symbols: &[String]) -> String {
    symbols.join("\u{1}")
}

/// 把 k 元组键拆回符号列表（[`lookahead_key_of`] 的逆运算）。
pub fn lookahead_key_symbols(key: &str) -> Vec<String> {
    if key.is_empty() {
        return Vec::new();
    }
    key.split('\u{1}').map(|part| part.to_string()).collect()
}

/// 把 k 元组展望符渲染成可读文本（`a b c`）。
pub fn lookahead_key_text(key: &str) -> String {
    lookahead_key_symbols(key).join(" ")
}

/// 「每一行期望哪些 Token」的扁平表（语法错误时填 ParserError_T 用）。
///
/// LL 按非终结符分行（从预测表的列键反推），LR 按状态分行（从 ACTION 表
/// 的列头收集）；`error` 伪终结符不算期望。
pub fn expected_tokens_by_row(analysis: &AnalysisResult) -> Vec<Vec<String>> {
    let ll = matches!(analysis.mode.as_str(), "ll1" | "llk" | "ll0");
    let k = analysis.lookahead_k.max(0);
    if ll {
        if k == 0 {
            // LL(0) 只有 ε 一列，说不出「期望哪个 Token」
            return vec![Vec::new(); analysis.nonterms.len()];
        }
        let mut rows: Vec<Vec<String>> = vec![Vec::new(); analysis.nonterms.len()];
        let nonterm_ids: BTreeMap<&String, usize> = analysis
            .nonterms
            .iter()
            .enumerate()
            .map(|(index, name)| (name, index))
            .collect();
        let mut seen: Vec<std::collections::HashSet<String>> =
            vec![std::collections::HashSet::new(); rows.len()];
        // 同一个列键会在多行重复出现，只拆一次。
        let mut symbols_cache: std::collections::HashMap<String, Vec<String>> =
            std::collections::HashMap::new();
        for (nonterm, column) in analysis.table.keys() {
            let index = match nonterm_ids.get(nonterm) {
                Some(found) => *found,
                None => continue,
            };
            let symbols = match symbols_cache.get(column) {
                Some(cached) => cached.clone(),
                None => {
                    let symbols = lookahead_key_symbols(column);
                    symbols_cache.insert(column.clone(), symbols.clone());
                    symbols
                }
            };
            if symbols.is_empty() {
                continue;
            }
            if seen[index].insert(symbols[0].clone()) {
                rows[index].push(symbols[0].clone());
            }
        }
        return rows;
    }
    let mut rows: Vec<Vec<String>> = vec![Vec::new(); analysis.state_count()];
    for state in 0..analysis.state_count() {
        let target = &mut rows[state];
        for token in &analysis.terminals {
            if token == ERROR_TOKEN_NAME {
                continue;
            }
            if analysis.action.contains_key(&(state as i32, token.clone())) {
                target.push(token.clone());
            }
        }
        if k >= 2 {
            for column in &analysis.lookahead_columns {
                if column.is_empty() {
                    continue;
                }
                if !analysis
                    .action
                    .contains_key(&(state as i32, lookahead_key_of(column)))
                {
                    continue;
                }
                if !target.contains(&column[0]) {
                    target.push(column[0].clone());
                }
            }
        }
    }
    rows
}

/// 「期望表查不到」时的兜底说明（产物注释 / 错误信息用）。
pub fn expected_fallback_text(mode: &str) -> &'static str {
    if matches!(mode, "ll0" | "ll1" | "llk") {
        "该状态下无可用产生式"
    } else {
        "该状态下无可用动作"
    }
}

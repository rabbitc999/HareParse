//! GramParser 的语句分发、产生式解析与交叉校验
//! （对应 C++ 版 grammar_loader.cpp 的 parseStatement / parseProduction /
//! validateAndBuild / validateUnionUsage 段）。
//!
//! 公开的加载入口（loadGrammarText / loadGrammarFile，含预处理与 %token
//! include 展开）在 loader 侧模块，等 preprocessor / token_dict 移植后接线。

use std::collections::BTreeSet;

use super::GramParser;
use crate::analysis_mode::is_glr_mode;
use crate::grammar_loader::strip;
use crate::grammar_types::*;

impl GramParser {
    /// 解析一条产生式（含 `|` 分支写法）。
    pub(super) fn parse_production(&mut self) {
        let lhs = self.peek_text(0).to_string();
        if lhs.starts_with('%') {
            self.fail(format!("规则名不能以 % 开头: {}", lhs), 0);
            return;
        }
        if lhs == ERROR_TOKEN_NAME {
            self.fail0("error 是恢复用的保留伪终结符，不能作产生式左部");
            return;
        }
        self.pos += 1;
        self.expect(":=");
        if self.first_rule.is_none() {
            self.first_rule = Some(lhs.clone());
        }
        // | 分支写法：同一条规则的多个分支写在一起，每个分支各带动作，
        // 整体必须以 ';' 结束。单分支的旧写法（不加 ';'）继续可用。
        let mut branched = false;
        loop {
            // 记下这一条分支的起始偏移：后面做交叉校验（未定义符号 / 缺动作）时
            // 用它把报错行号指回原文件
            let alternative_offset = self.peek_token(0).map_or(0, |token| token.start);
            let (rhs, prec_token) = self.parse_alternative_rhs(&lhs);
            if self.failed() {
                return;
            }
            // 动作的起始位置（`{` 或行内动作的起点）：#line 要指回这一行
            let action_offset = self.peek_token(0).map_or(0, |token| token.start);
            let action = self.parse_alternative_action(&lhs);
            if self.failed() {
                return;
            }

            let production_index = match self.rules.get(&lhs) {
                Some(existing) => existing.len() as i32,
                None => 0,
            };
            let mut production = Production::default();
            production.rhs = rhs;
            production.action = action.clone();
            production.source_offset = alternative_offset;
            if !strip(&action).is_empty() {
                production.action_line = self.line_of(action_offset);
            }
            self.rules.entry(lhs.clone()).or_default().push(production);
            if let Some(prec) = prec_token {
                self.production_prec
                    .insert((lhs.clone(), production_index), prec);
            }

            // 分支结束：跳过换行，看下一行是 '|' 续写、';' 收尾还是新规则
            while self.peek_text(0) == "\n" {
                self.pos += 1;
            }
            if self.peek_text(0) == "|" {
                branched = true;
                self.pos += 1;
                continue;
            }
            if self.peek_text(0) == ";" {
                self.pos += 1;
                break;
            }
            if branched {
                self.fail(format!("规则 {} 的 | 分支必须以 ; 结束", lhs), 0);
                return;
            }
            break;
        }
    }

    /// 解析一条分支的右部；返回（右部符号列表，%prec Token）。
    pub(super) fn parse_alternative_rhs(
        &mut self,
        lhs: &str,
    ) -> (Vec<String>, Option<String>) {
        let mut rhs: Vec<String> = Vec::new();
        let mut prec_token: Option<String> = None;
        loop {
            if self.peek_token(0).is_none() {
                break;
            }
            let token = self.peek_text(0).to_string();
            let kind = self.peek_kind(0).to_string();
            if token == "{" {
                break;
            }
            if token == "|" || token == ";" {
                // 分支 / 规则结束
                break;
            }
            if token == ":=" {
                self.fail(format!("规则 {} 缺少语义动作", lhs), 0);
                return (Vec::new(), None);
            }
            if kind == "id" {
                if token == "%empty" {
                    self.pos += 1;
                    rhs.clear();
                    continue;
                }
                if token == "%prec" {
                    // %prec TOKEN 出现在右部末尾，覆盖产生式的优先级
                    self.pos += 1;
                    if self.peek_kind(0) != "id" || self.peek_text(0).starts_with('%') {
                        self.fail(format!("规则 {} 的 %prec 后应跟 Token 名", lhs), 0);
                        return (Vec::new(), None);
                    }
                    if self.peek_text(0) == ERROR_TOKEN_NAME {
                        self.fail(
                            format!(
                                "规则 {} 的 %prec 不能写 error：error 是恢复用的保留伪终结符，没有优先级",
                                lhs
                            ),
                            0,
                        );
                        return (Vec::new(), None);
                    }
                    prec_token = Some(self.peek_text(0).to_string());
                    self.pos += 1;
                    break;
                }
                if token == "def" || token == "delete" {
                    break;
                }
                if self.peek_text(1) == "(" {
                    break;
                }
                rhs.push(token);
                self.pos += 1;
                continue;
            }
            if token == "\n" {
                // 跳到下一行的第一个有效 token，判断是否开启新语句
                let mut index = self.pos;
                while index < self.tokens.len() && self.tokens[index].text == "\n" {
                    index += 1;
                }
                if index >= self.tokens.len() {
                    break;
                }
                let next_token = &self.tokens[index];
                if next_token.text.starts_with('%') {
                    break;
                }
                if next_token.text == "|" || next_token.text == ";" {
                    break;
                }
                if next_token.kind == "id"
                    && (index + 1 >= self.tokens.len()
                        || self.tokens[index + 1].text == ":=")
                {
                    break;
                }
                self.pos += 1;
                continue;
            }
            break;
        }
        if self.failed() {
            return (Vec::new(), None);
        }
        (rhs, prec_token)
    }

    /// 解析一条分支的语义动作（块动作 / 行内动作 / 无动作）。
    pub(super) fn parse_alternative_action(&mut self, lhs: &str) -> String {
        if self.peek_text(0) == "{" {
            return self.read_action_block();
        }
        if self.pos >= self.tokens.len() || self.tokens[self.pos].text == "\n" {
            // 行尾或文件尾：该分支没有动作；顺手吃掉一个换行
            if self.pos < self.tokens.len() && self.tokens[self.pos].text == "\n" {
                self.pos += 1;
            }
            return String::new();
        }
        if self.peek_text(0) == "|" || self.peek_text(0) == ";" {
            return String::new();
        }
        self.read_inline_action(lhs)
    }

    /// 读取 `{ ... }` 包裹的动作块原文。
    pub(super) fn read_action_block(&mut self) -> String {
        let start_token = match self.peek_token(0) {
            Some(token) => token.clone(),
            None => {
                self.fail0("期望动作 { ... }");
                return String::new();
            }
        };
        if start_token.text != "{" {
            self.fail0("期望动作 { ... }");
            return String::new();
        }
        let mut depth = 0i32;
        let mut index = self.pos;
        while index < self.tokens.len() {
            let token = &self.tokens[index];
            if token.kind == "op" {
                if token.text == "{" {
                    depth += 1;
                } else if token.text == "}" {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
            }
            index += 1;
        }
        if index >= self.tokens.len() {
            self.fail0("动作缺少右花括号 }");
            return String::new();
        }
        let body = self.text
            [start_token.start + 1..self.tokens[index].start]
            .to_string();
        self.pos = index + 1;
        strip(&body).to_string()
    }

    /// 读取行内动作（从当前 token 到行尾的原文）。
    pub(super) fn read_inline_action(&mut self, _lhs: &str) -> String {
        // 与 C++ / Python 版保持同一签名；lhs 只用于报错上下文
        let start = match self.peek_token(0) {
            Some(token) => token.start,
            None => return String::new(),
        };
        let mut end_pos = self.pos;
        while end_pos < self.tokens.len() && self.tokens[end_pos].text != "\n" {
            end_pos += 1;
        }
        if end_pos == 0 {
            self.fail0("行内动作缺少起点");
            return String::new();
        }
        let end = self.tokens[end_pos - 1].end;
        let body = self.text[start..end].to_string();
        self.pos = end_pos;
        if self.pos < self.tokens.len() && self.tokens[self.pos].text == "\n" {
            self.pos += 1;
        }
        strip(&body).to_string()
    }

    /// 解析一条语句（指令分发 / 产生式）。
    pub(super) fn parse_statement(&mut self) {
        let token = self.peek_text(0).to_string();
        match token.as_str() {
            "%token" => self.parse_token_directive(),
            "%define" => self.parse_define_directive(),
            "%start" => self.parse_start_directive(),
            "%example" => self.parse_example_directive(),
            "%mode" => self.parse_mode_directive(),
            "%lookahead" => self.parse_lookahead_directive(),
            "%lang" => self.parse_lang_directive(),
            "%build_files" => self.parse_build_files_directive(),
            "%package" => self.parse_package_directive(),
            "%import" => self.parse_import_directive(),
            "%class" => self.parse_class_directive(),
            "%namespace" => self.parse_namespace_directive(),
            "%prefix" => self.parse_prefix_directive(),
            "%naming_style" => self.parse_naming_style_directive(),
            "%lexer" => self.parse_lexer_directive(),
            "%cpp_lexer" => self.parse_cpp_lexer_directive(),
            "%rust_lexer" => self.parse_rust_lexer_directive(),
            "%go_lexer" => self.parse_go_lexer_directive(),
            "%runtime" => self.parse_runtime_directive(),
            "%value_type" => self.parse_value_type_directive(),
            "%sync" => self.parse_sync_directive(),
            "%tree" => self.parse_tree_directive(),
            "%teach" => {
                let mut target = self.teach_enabled;
                self.parse_toggle_directive("%teach", &mut target);
                self.teach_enabled = target;
            }
            "%error_context" => {
                // 打开后错误记录里多一段「出错那一行 + ^ 指示」（费内存，默认关）
                let mut target = self.error_context;
                self.parse_toggle_directive("%error_context", &mut target);
                self.error_context = target;
                self.error_context_declared = true;
            }
            "%destructor" => self.parse_destructor_directive(),
            "%mermaid" => {
                let mut target = self.mermaid_enabled;
                self.parse_toggle_directive("%mermaid", &mut target);
                self.mermaid_enabled = target;
            }
            "%cpp_only" => {
                let mut target = self.cpp_only;
                self.parse_toggle_directive("%cpp_only", &mut target);
                self.cpp_only = target;
            }
            "%copy" => self.parse_copy_directive(),
            "%var_max_count" => self.parse_var_max_count_directive(),
            "%max_stack_depth" => {
                let mut target = self.max_stack_depth;
                self.parse_capacity_directive(
                    "%max_stack_depth",
                    1,
                    MAX_STACK_DEPTH_LIMIT,
                    &mut target,
                );
                self.max_stack_depth = target;
            }
            "%max_errors" => {
                let mut target = self.max_errors;
                self.parse_capacity_directive("%max_errors", 1, MAX_ERRORS_LIMIT, &mut target);
                self.max_errors = target;
            }
            "%error_recovery_tokens" => {
                let mut target = self.error_recovery_tokens;
                self.parse_capacity_directive(
                    "%error_recovery_tokens",
                    0,
                    ERROR_RECOVERY_TOKENS_LIMIT,
                    &mut target,
                );
                self.error_recovery_tokens = target;
            }
            "%union" => self.parse_union_directive(),
            "%type" => self.parse_type_directive(),
            "%var" => self.parse_var_directive(),
            "%left" | "%right" | "%nonassoc" => self.parse_precedence_directive(),
            "%expect" => self.parse_expect_directive(),
            "%regex" => self.parse_regex_directive(),
            "%identifier" => self.parse_identifier_directive(),
            "%commit" => self.parse_commit_directive(),
            "%trivia" => self.parse_trivia_directive(),
            "%space" => self.parse_space_directive(),
            _ => {
                if self.peek_kind(0) == "id" && self.peek_text(1) == ":=" && !token.starts_with('%')
                {
                    self.parse_production();
                } else {
                    self.fail(
                        format!(
                            "无法解析的语句起点: '{}'（第 {} 个 token）",
                            token, self.pos
                        ),
                        0,
                    );
                }
            }
        }
    }

    /// 解析完成后的交叉校验与 GrammarConfig 构建；失败返回 None（错误已记录）。
    pub(super) fn validate_and_build(&mut self) -> Option<GrammarConfig> {
        // %mode lex：只导出词法器。文法里可以完全没有产生式，解析相关的指令
        // （%start / %tree / %sync / %destructor / %expect）一律不参与
        // 产物——这里跳过它们的校验，入口处会打一句「已忽略」的提醒。
        let lex_mode = self.mode == "lex";
        if self.start.is_none() {
            if self.first_rule.is_none() {
                if !lex_mode {
                    self.fail0("没有找到任何文法规则");
                    return None;
                }
            } else {
                self.start = self.first_rule.clone();
            }
        }
        // error 是保留的伪终结符：扫一遍右部就知道这份文法用没用它
        for productions in self.rules.values() {
            for production in productions {
                if production.rhs.iter().any(|symbol| symbol == ERROR_TOKEN_NAME) {
                    self.uses_error = true;
                }
            }
        }
        // 校验：%sync 里的 Token 必须已声明
        if !lex_mode {
            for name in self.sync_tokens.clone() {
                if !self.token_names.contains(&name) {
                    self.fail(
                        format!(
                            "%sync 里的 Token {} 还没有声明（用 %token / %define / %token regex 声明它）",
                            name
                        ),
                        0,
                    );
                    return None;
                }
            }
        }
        // 校验：error 产生式与 %sync 的模式限制。文法自己写了 %mode 时在这里就
        // 拦住；没写 %mode 时实际模式由命令行决定（--mode 覆盖），入口会再查一次。
        if !lex_mode && self.mode_declared && (self.uses_error || self.sync_declared) {
            if self.mode == "ll1" && self.uses_error {
                self.fail(
                    "%mode ll1 不支持 error 产生式：自顶向下分析没有「弹栈到最近的恢复点」这个动作，请改用 lr0 / slr / lalr / lr1 / ielr（或 lrk / lalrk / slrk），或改成 %sync SEMI 这种同步 Token".to_string(),
                    0,
                );
                return None;
            }
            if self.mode == "llk" && self.uses_error {
                self.fail(
                    "%mode llk 不支持 error 产生式：自顶向下分析没有「弹栈到最近的恢复点」这个动作，请改用 lrk / lalrk / slrk 等 LR 模式，或改成 %sync SEMI 这种同步 Token".to_string(),
                    0,
                );
                return None;
            }
            if is_glr_mode(&self.mode) && self.uses_error {
                self.fail(
                    format!(
                        "%mode {} 不支持 error 产生式：GSS 的多路径探索本身就是恢复，显式 error 会让「哪些路径进入错误状态」无法定义；请改用 slr / lalr / lr1 / ielr（或 lr0）",
                        self.mode
                    ),
                    0,
                );
                return None;
            }
            if self.mode == "dd" && self.uses_error {
                self.fail(
                    "%mode dd 不支持 error 产生式：递归下降是「照产生式右部往下调用」，没有「弹栈到最近的恢复点」这个动作；请改用 slr / lalr / lr1 / ielr，或改成 %sync SEMI 这种同步 Token".to_string(),
                    0,
                );
                return None;
            }
            /* %sync 在 GLR 下是允许的：GLR 的恢复是「死路时吞 Token」，
             * 同步 Token 就是吞的边界（吞到锚点为止）。 */
            /* %sync 在 DD 下也是允许的：递归下降没有恢复栈，解析失败时把
             * 同步 Token 当锚点往外跳过一段，再接着试。 */
        }
        // 校验：%lookahead 只配 lrk / lalrk / slrk / llk / ll0。文法自己写了
        // %mode 时在这里就拦住；没写 %mode 时实际模式由命令行决定（--mode
        // 覆盖），入口会再查一次。
        if !lex_mode
            && self.lookahead_declared
            && self.mode_declared
            && self.mode != "lrk"
            && self.mode != "lalrk"
            && self.mode != "slrk"
            && self.mode != "llk"
            && self.mode != "ll0"
        {
            self.fail(
                format!(
                    "%lookahead 只配 %mode lrk / lalrk / slrk / llk / ll0，当前是 %mode {}：展望符长度要按 k 元组建表，只有这几种模式这么做",
                    self.mode
                ),
                0,
            );
            return None;
        }
        // 校验：模式名里写了 k（LL(2) / SLR(3) …）就不再接受另一个 %lookahead
        if self.mode_lookahead >= 0
            && self.lookahead_declared
            && self.lookahead != self.mode_lookahead
        {
            self.fail(
                format!(
                    "模式名里已经写了 k = {}，%lookahead 又给了 {}：两处必须一致（选一处写就够了）",
                    self.mode_lookahead, self.lookahead
                ),
                0,
            );
            return None;
        }
        // 校验：k = 0 只有 LL 家族有意义（LR(0) 是另一个模式，见 %mode lr0）
        if (self.mode_lookahead == 0 || (self.lookahead_declared && self.lookahead == 0))
            && self.mode_declared
            && self.mode != "ll0"
            && self.mode != "llk"
            && self.mode != "ll1"
        {
            self.fail0(
                "k = 0 只有 LL 家族有意义（那就是 LL(0)，等价于 %mode ll0）：LR 家族的 k = 0 是另一个模式 %mode lr0",
            );
            return None;
        }
        // 校验：%destructor 必须配 %union，成员必须存在，且只在 C / C++17 里有意义
        for (member, _) in self.destructors.clone() {
            if lex_mode {
                break; // lex 模式没有「丢弃语义值」这一层，%destructor 被忽略
            }
            let line = self.destructor_lines.get(&member).copied().unwrap_or(0);
            if !self.union_declared {
                self.fail(
                    format!(
                        "%destructor <{}> 需要 %union：清理代码绑在 %union 成员上，请先写 %union {{ ... }}",
                        member
                    ),
                    line,
                );
                return None;
            }
            let declared = self.union_members.iter().any(|c| c.name == member);
            if !declared {
                self.fail(
                    format!(
                        "%union 里没有成员 {}（%destructor <{}> 绑定的）",
                        member, member
                    ),
                    line,
                );
                return None;
            }
            if self.lang_declared && self.lang == "python" {
                self.fail(
                    "%lang python 不支持 %destructor：Python 的语义值是任意对象，靠引用计数回收，没有「丢弃时调清理代码」这一层".to_string(),
                    line,
                );
                return None;
            }
            if self.lang_declared && self.lang == "rust" {
                self.fail(
                    "%lang rust 不支持 %destructor：Rust 的语义值按值拷贝，丢弃时由所有权自动回收，没有「丢弃时调清理代码」这一层".to_string(),
                    line,
                );
                return None;
            }
            if self.lang_declared && self.lang == "go" {
                self.fail(
                    "%lang go 不支持 %destructor：Go 的语义值由 GC 回收，没有「丢弃时调清理代码」这一层".to_string(),
                    line,
                );
                return None;
            }
            if self.mode_declared && is_glr_mode(&self.mode) {
                self.fail(
                    format!(
                        "%mode {} 不支持 %destructor：结果重建的丢弃发生在路径合并里，哪些值被丢、丢几次都没有确定答案；请改用 lr0 / slr / lalr / lr1 / ielr",
                        self.mode
                    ),
                    line,
                );
                return None;
            }
            if self.mode_declared && self.mode == "dd" {
                self.fail(
                    "%mode dd 不支持 %destructor：回溯式解析会把同一条产生式试很多遍，哪些值被丢弃、丢几次都没有确定答案；请改用 lr0 / slr / lalr / lr1 / ielr".to_string(),
                    line,
                );
                return None;
            }
        }
        // 缺省目标语言本来就是 cpp17，命令行再传 --lang c 由入口拦。
        if self.cpp_only && self.lang_declared && self.lang != "cpp17" {
            self.fail(
                format!(
                    "%cpp_only 与 %lang {} 冲突：%cpp_only 表示这份文法只能生成 C++17 产物",
                    self.lang
                ),
                0,
            );
            return None;
        }
        // 校验：RHS 符号必须已声明为终结符或非终结符
        let mut known: BTreeSet<String> = self.token_names.iter().cloned().collect();
        if self.uses_error {
            // error 是伪终结符，允许出现在右部（它不在 token_names 里）
            known.insert(ERROR_TOKEN_NAME.to_string());
        }
        for lhs in self.rules.keys() {
            known.insert(lhs.clone());
        }
        for (lhs, productions) in self.rules.clone() {
            if known.contains(&lhs) && self.token_names.contains(&lhs) {
                self.fail(format!("非终结符 {} 与终结符同名", lhs), 0);
                return None;
            }
            for production in &productions {
                for symbol in &production.rhs {
                    if !known.contains(symbol) {
                        let line = self.line_of(production.source_offset);
                        self.fail(
                            format!("规则 {} 使用了未定义的符号 {}", lhs, symbol),
                            line,
                        );
                        return None;
                    }
                }
            }
        }
        // 校验：%type <成员> / %token <成员> 绑的符号必须真的存在（是已声明的 Token，
        // 或某条规则的左部）。写错名字时以前是静默通过——成员绑定挂在了一个不存在的
        // 符号上，产物照常生成，要等动作里引用到才发现侧面信息。
        for (symbol, member) in self.symbol_value_member.clone() {
            if known.contains(&symbol) {
                continue;
            }
            let line = self.symbol_member_lines.get(&symbol).copied().unwrap_or(0);
            self.fail(
                format!(
                    "符号 {} 没有定义：%type <{}> / %token <{}> 只能绑到已声明的 Token 或某条规则的左部（名字写错了？）",
                    symbol, member, member
                ),
                line,
            );
            return None;
        }
        // 校验：%start 必须指向已定义的非终结符
        // （漏了这一步，%start 写错名会一路走到 FIRST/FOLLOW 计算，最后以
        // 「键不存在」这种内部错误暴露出来，看不出是文法写错了）
        if !lex_mode {
            if let Some(start) = self.start.clone() {
                if !self.rules.contains_key(&start) {
                    let line = self.line_of(self.start_offset);
                    self.fail(
                        format!(
                            "%start {} 不是已定义的非终结符；请把 %start 指向某条规则左部",
                            start
                        ),
                        line,
                    );
                    return None;
                }
            }
        }
        // 校验：%prec 指定的 Token 必须已声明
        for (lhs, productions) in self.rules.clone() {
            for (index, production) in productions.iter().enumerate() {
                let prec = match self.production_prec.get(&(lhs.clone(), index as i32)) {
                    Some(prec) => prec.clone(),
                    None => continue,
                };
                if !self.token_names.contains(&prec) {
                    let line = self.line_of(production.source_offset);
                    self.fail(
                        format!("规则 {} 的 %prec 引用了未声明的 Token {}", lhs, prec),
                        line,
                    );
                    return None;
                }
            }
        }
        // 校验：%identifier 与 VARIABLE 的词法规则不能同时声明
        if self.identifier_pattern.is_some()
            && (self.token_defs.contains_key("VARIABLE") || self.regex_defs.contains_key("VARIABLE"))
        {
            self.fail0(
                "%identifier 与 VARIABLE 的词法规则冲突：%identifier 已经定义了 VARIABLE（关键字另查表），请二选一",
            );
            return None;
        }
        // 校验：每条产生式都必须有语义动作，除非文法是 %tree
        if !self.tree_enabled && !lex_mode {
            for (lhs, productions) in self.rules.clone() {
                for production in &productions {
                    if strip(&production.action).is_empty() {
                        let line = self.line_of(production.source_offset);
                        self.fail(
                            format!(
                                "规则 {} 缺少语义动作；请写动作或启用 %tree",
                                lhs
                            ),
                            line,
                        );
                        return None;
                    }
                    // $code / $message 读的是「最近一条错误」，只有 error 产生式里
                    // 才有意义——写在别处只会读到一条陈旧的（或没有）错误。
                    if production.action.contains("$code") || production.action.contains("$message")
                    {
                        let has_error = production.rhs.iter().any(|s| s == ERROR_TOKEN_NAME);
                        if !has_error {
                            let line = self.line_of(production.source_offset);
                            self.fail(
                                format!(
                                    "规则 {} 的动作里用了 $code / $message，但它们只在 error 产生式里有意义（读的是当前这条错误的码与说明）；请写进 `stmt := error SEMI {{ ... }}` 这样的规则里",
                                    lhs
                                ),
                                line,
                            );
                            return None;
                        }
                    }
                }
            }
        }
        // 校验：%union / %type / %token <成员> 的完整性与自洽性
        self.validate_union_usage()?;
        if self.failed() {
            return None;
        }

        let mut config = GrammarConfig::default();
        config.tokens = self.token_names.clone();
        config.token_defs = self.token_defs.clone();
        // lex 模式可以没有产生式（也就没有起始符号）；其它模式上面已经保证有值
        config.grammar.start = self.start.clone().unwrap_or_default();
        config.grammar.rules = self.rules.clone();
        config.tree = self.tree_enabled;
        config.teach = self.teach_enabled;
        config.mermaid = self.mermaid_enabled;
        config.max_stack_depth = self.max_stack_depth;
        config.max_errors = self.max_errors;
        config.error_recovery_tokens = self.error_recovery_tokens;
        config.uses_error = self.uses_error;
        config.uses_sync = self.sync_declared;
        config.sync_tokens = self.sync_tokens.clone();
        config.mode = self.mode.clone();
        config.mode_declared = self.mode_declared;
        config.example_input = self.example_input.clone();
        // k 的来源有两处：模式名里的括号（LL(2) / SLR(k)）与 %lookahead；
        // 前者优先（上面已经校验过两者不冲突）
        config.destructors = self.destructors.clone();
        config.destructor_lines = self.destructor_lines.clone();
        config.error_context = self.error_context;
        config.error_context_declared = self.error_context_declared;
        config.lookahead = if self.mode_lookahead >= 0 {
            self.mode_lookahead
        } else {
            self.lookahead
        };
        config.lookahead_declared = self.lookahead_declared || self.mode_lookahead >= 0;
        config.lang = self.lang.clone();
        config.lang_declared = self.lang_declared;
        config.build_files = self.build_files;
        config.build_files_declared = self.build_files_declared;
        config.cpp_only = self.cpp_only;
        config.python_class = self.python_class.clone();
        config.python_class_explicit = self.python_class_declared;
        config.package_name = self.package_name.clone();
        config.package_declared = self.package_declared;
        config.package_line = self.package_line;
        config.imports = self.imports.clone();
        config.import_lines = self.import_lines.clone();
        config.has_class_body = self.has_class_body;
        config.post_lex = self.post_lex.clone();
        config.post_tokens = self.post_tokens.clone();
        config.class_body = self.class_body.clone();
        config.class_body_line = self.class_body_line;
        config.cpp_namespace = self.cpp_namespace.clone();
        config.cpp_namespace_explicit = self.cpp_namespace_declared;
        config.c_prefix = self.c_prefix.clone();
        config.c_prefix_explicit = self.c_prefix_declared;
        config.snake_case = self.snake_case.unwrap_or(false);
        config.lexer_declared = self.lexer_declared;
        config.cpp_lexer = self.cpp_lexer.clone();
        config.cpp_lexer_declared = self.cpp_lexer_declared;
        config.rust_lexer = self.rust_lexer.clone();
        config.rust_lexer_declared = self.rust_lexer_declared;
        config.go_lexer = self.go_lexer.clone();
        config.go_lexer_declared = self.go_lexer_declared;
        for part in &self.user_code_parts {
            config.user_code.push_str(part);
        }
        config.user_blocks = self.user_code_parts.clone();
        config.has_epilogue = self.has_epilogue;
        config.epilogue = self.epilogue.clone();
        config.epilogue_line = self.epilogue_line;
        config.main_blocks = self.main_blocks.clone();
        config.main_block_lines = self.main_block_lines.clone();
        config.user_block_lines = self.user_block_lines.clone();
        config.union_line = self.union_line;
        config.priority.precedence = self.precedence.clone();
        config.priority.associativity = self.associativity.clone();
        config.priority.production_prec = self.production_prec.clone();
        config.priority.expect_conflicts = self.expect_conflicts;
        config.regex_defs = self.regex_defs.clone();
        config.regex_diagnostics = self.regex_diagnostics.clone();
        config.identifier_pattern = self.identifier_pattern.clone();
        config.commits = self.commits.clone();
        config.token_lex_order = self.token_lex_order.clone();
        config.token_aliases = self.token_aliases.clone();
        config.space_declared = self.space_declared;
        config.space_chars = self.space_chars.clone();
        config.copies = self.copies.clone();
        config.value_type = self.value_type.clone();
        config.union_members = self.union_members.clone();
        config.has_union = self.union_declared;
        config.union_body = self.union_body.clone();
        config.symbol_value_member = self.symbol_value_member.clone();
        Some(config)
    }

    /// %union / %type / %token <成员> 的完整性与自洽性校验。
    /// 失败时记录错误并返回 None。
    fn validate_union_usage(&mut self) -> Option<()> {
        // %value_type 与 %union 都在定义 ParserValue_T，只能选一个
        if self.value_type.is_some() && self.union_declared {
            self.fail0(
                "%value_type 与 %union 不能同时写：%union 已经定义了 ParserValue_T，两者只能选一个",
            );
            return None;
        }
        // 写了 %value_type 时 ParserValue_T 由生成器给出，用户代码里不能再定义
        if self.value_type.is_some() {
            for (index, part) in self.user_code_parts.iter().enumerate() {
                if super::user_code_defines_parser_value_t(part) {
                    self.fail(
                        format!(
                            "第 {} 个 %code 代码块里定义了 ParserValue_T，与 %value_type 冲突：写了 %value_type 时这个类型由生成器生成（typedef {} ParserValue_T;），请删掉用户代码里的定义，或去掉 %value_type",
                            index + 1,
                            self.value_type.clone().unwrap_or_default()
                        ),
                        0,
                    );
                    return None;
                }
            }
        }
        if !self.union_declared {
            if !self.symbol_value_member.is_empty() {
                self.fail0(
                    "文法里写了 %type <成员> / %token <成员>，但没有 %union 声明这些成员",
                );
                return None;
            }
            return Some(());
        }
        // %type / %token <...> 引用的成员必须在 %union 里
        for (symbol, member) in self.symbol_value_member.clone() {
            let declared = self.union_members.iter().any(|c| c.name == member);
            if declared {
                continue;
            }
            let known = self
                .union_members
                .iter()
                .map(|c| c.name.clone())
                .collect::<Vec<_>>()
                .join(" / ");
            self.fail(
                format!(
                    "%union 里没有成员 {}（符号 {} 绑定的）；已声明的成员：{}",
                    member, symbol, known
                ),
                0,
            );
            return None;
        }
        // 写了 %union 时 ParserValue_T 由生成器给出，用户代码块里不能再定义
        for (index, part) in self.user_code_parts.iter().enumerate() {
            if super::user_code_defines_parser_value_t(part) {
                self.fail(
                    format!(
                        "第 {} 个 %code 代码块里定义了 ParserValue_T，与 %union 冲突：写了 %union 时这个类型由生成器生成（typedef union {{ ... }} ParserValue_T;），请删掉用户代码里的定义，或去掉 %union",
                        index + 1
                    ),
                    0,
                );
                return None;
            }
        }
        // 动作里引用到的符号（$n 的右部符号、$$ 的左部符号）必须都绑定了成员
        let rules = self.rules.clone();
        for (lhs, productions) in &rules {
            for (ordinal, production) in productions.iter().enumerate() {
                if strip(&production.action).is_empty() {
                    continue;
                }
                let where_text = format!(
                    "规则 {} 的第 {} 条（{} := {}）",
                    lhs,
                    ordinal + 1,
                    lhs,
                    crate::grammar_loader::join_symbol_names(&production.rhs)
                );
                let refs = super::collect_dollar_references(&production.action);
                for (reference, offset) in refs {
                    if reference == "$$" {
                        if !self.symbol_value_member.contains_key(lhs) {
                            self.fail(
                                format!(
                                    "{}的 $$（左部符号 {}，动作里第 {} 个字符）没有绑定 %union 成员；请用 %type <成员> {} 绑定，或去掉 %union",
                                    where_text,
                                    lhs,
                                    offset + 1,
                                    lhs
                                ),
                                0,
                            );
                            return None;
                        }
                        continue;
                    }
                    // $n：n 是引用文本 $ 后面的十进制数字
                    let slot: i32 = match reference[1..].parse::<i32>() {
                        Ok(value) => value,
                        Err(_) => continue,
                    };
                    if slot < 1 || slot as usize > production.rhs.len() {
                        continue;
                    }
                    let symbol = &production.rhs[slot as usize - 1];
                    if self.symbol_value_member.contains_key(symbol) {
                        continue;
                    }
                    self.fail(
                        format!(
                            "{}的 {}（第 {} 个符号 {}，动作里第 {} 个字符）没有绑定 %union 成员；请用 %type <成员> 或 %token <成员> 绑定它",
                            where_text,
                            reference,
                            slot,
                            symbol,
                            offset + 1
                        ),
                        0,
                    );
                    return None;
                }
            }
        }
        Some(())
    }
}

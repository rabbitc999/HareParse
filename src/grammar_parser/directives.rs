//! GramParser 的各 `%` 指令解析（对应 C++ 版 grammar_loader.cpp 的指令段）。

use super::{is_dotted_name_text, is_valid_c_prefix_name, GramParser};
use crate::grammar_loader::{
    cpp_keywords, decode_regex_literal, decode_string_literal, find_union_close,
    is_cpp_identifier, parse_num_text, python_repr, split_define_literal,
    split_union_members, strip,
};
use crate::grammar_types::*;
use crate::regex_check::{check_regex_pattern, RegexCheckResult};

impl GramParser {
    /// 解析 %token 指令。
    pub(super) fn parse_token_directive(&mut self) {
        let directive_line =
            self.peek_token(0).map_or(0, |token| self.line_of(token.start));
        self.pos += 1;
        // %union 成员标签：%token <成员名> A B 里标签作用于后续符号（yacc 语义），
        // 直到下一个标签或本指令结束
        let mut tag = String::new();
        let mut tag_used = false;
        loop {
            if self.pos >= self.tokens.len() {
                break;
            }
            let token = self.peek_text(0).to_string();
            if token == "\n" {
                self.pos += 1;
                break;
            }
            if token == "," {
                self.pos += 1;
                continue;
            }
            // 形式零：%token <成员名> ...
            if token == "<" {
                if self.peek_kind(1) != "id" || self.peek_text(2) != ">" {
                    self.fail0(
                        "%token 后的 <成员名> 写法不完整，应写成 %token <成员名> NAME ...",
                    );
                    return;
                }
                tag = self.peek_text(1).to_string();
                tag_used = false;
                self.pos += 3;
                continue;
            }
            // 形式一：%token [<成员名>] regex NAME "pattern"
            if token == "regex" && self.peek_kind(1) == "id" && self.peek_kind(2) == "str" {
                let name = self.peek_text(1).to_string();
                self.pos += 2;
                let pattern = self.read_regex_pattern(&format!("%token regex {}", name));
                self.register_regex_token(&name, &pattern);
                self.read_alias(&name);
                if !tag.is_empty() {
                    self.bind_symbol_member(&name, &tag, "%token", directive_line);
                    tag_used = true;
                }
                continue;
            }
            // 形式二：%token [<成员名>] NAME "字面量"
            if self.peek_kind(0) == "id" && !token.starts_with('%') && self.peek_kind(1) == "str" {
                let name = token.clone();
                let literal_text = self.peek_text(1).to_string();
                self.pos += 2;
                self.register_literal_token(&name, &literal_text, &format!("%token {}", name), true);
                self.read_alias(&name);
                if !tag.is_empty() {
                    self.bind_symbol_member(&name, &tag, "%token", directive_line);
                    tag_used = true;
                }
                continue;
            }
            if self.peek_kind(0) != "id" || token.starts_with('%') {
                self.fail(format!(
                    "%token 只能包含标识符、字面量或 regex 定义，实际得到 '{}'",
                    token
                ), 0);
                return;
            }
            if token == ERROR_TOKEN_NAME {
                self.fail0("error 是恢复用的保留伪终结符，不能用作 Token 名");
                return;
            }
            if !self.token_names.iter().any(|name| *name == token) {
                self.token_names.push(token.clone());
            }
            if !tag.is_empty() {
                self.bind_symbol_member(&token, &tag, "%token", directive_line);
                tag_used = true;
            }
            self.pos += 1;
            self.read_alias(&token);
        }
        if !tag.is_empty() && !tag_used {
            self.fail(format!("%token <{}> 后面没有跟任何 Token 名", tag), 0);
        }
    }

    /// %token / %regex / %define / %identifier 的 `alias "文本"` 后缀。
    fn read_alias(&mut self, name: &str) {
        if self.peek_kind(0) == "id" && self.peek_text(0) == "alias" && self.peek_kind(1) == "str" {
            self.pos += 1;
            let value = decode_string_literal(self.peek_text(0));
            self.pos += 1;
            self.token_aliases.insert(name.to_string(), value);
        }
    }

    /// 解析 %sync 指令。
    pub(super) fn parse_sync_directive(&mut self) {
        self.pos += 1;
        let mut names = Vec::new();
        self.read_symbol_name_list("%sync", &mut names, "Token 名");
        for name in names {
            if name == ERROR_TOKEN_NAME {
                self.fail0(
                    "%sync 不能写 error：error 是恢复用的保留伪终结符，不是真正的 Token",
                );
                return;
            }
            if !self.sync_tokens.iter().any(|existing| *existing == name) {
                self.sync_tokens.push(name);
            }
        }
        self.sync_declared = true;
    }

    /// 解析 %left / %right / %nonassoc。
    pub(super) fn parse_precedence_directive(&mut self) {
        let keyword = self.peek_text(0).to_string();
        self.pos += 1;
        let assoc = match keyword.as_str() {
            "%left" => "left",
            "%right" => "right",
            _ => "nonassoc",
        }
        .to_string();
        let mut names: Vec<String> = Vec::new();
        while self.pos < self.tokens.len() {
            let token = self.peek_text(0).to_string();
            if token == "\n" {
                self.pos += 1;
                break;
            }
            if token == "," {
                self.pos += 1;
                continue;
            }
            if self.peek_kind(0) != "id" || token.starts_with('%') {
                self.fail(
                    format!("{} 只能包含 Token 名，实际得到 '{}'", keyword, token),
                    0,
                );
                return;
            }
            names.push(token);
            self.pos += 1;
        }
        if names.is_empty() {
            self.fail(format!("{} 至少需要一个 Token 名", keyword), 0);
            return;
        }
        for name in names {
            if self.precedence.contains_key(&name) {
                self.fail(format!("Token {} 的优先级重复声明", name), 0);
                return;
            }
            self.precedence_level += 1;
            self.precedence.insert(name.clone(), self.precedence_level);
            self.associativity.insert(name.clone(), assoc.clone());
            if !self.token_names.iter().any(|existing| *existing == name) {
                self.token_names.push(name);
            }
        }
    }

    /// 解析 %expect 指令。
    pub(super) fn parse_expect_directive(&mut self) {
        let keyword = self.peek_text(0).to_string();
        self.pos += 1;
        if self.peek_kind(0) != "num" {
            self.fail(
                format!(
                    "{} 后应跟非负整数，实际得到 '{}'",
                    keyword,
                    self.peek_text(0)
                ),
                0,
            );
            return;
        }
        let raw = match parse_num_text(self.peek_text(0)) {
            Some(raw) if raw <= f64::from(i32::MAX) => raw,
            _ => {
                self.fail(
                    format!(
                        "{} 后应跟非负整数，实际得到 '{}'",
                        keyword,
                        self.peek_text(0)
                    ),
                    0,
                );
                return;
            }
        };
        let value = raw as i32;
        if value < 0 {
            self.fail0("%expect 不能为负数");
            return;
        }
        if self.expect_conflicts.is_some() {
            self.fail0("%expect 只能声明一次");
            return;
        }
        self.expect_conflicts = Some(value);
        self.pos += 1;
        if self.peek_text(0) == "\n" {
            self.pos += 1;
        } else if self.peek_token(0).is_some() {
            self.fail(
                format!("%expect 后有多余内容 '{}'", self.peek_text(0)),
                0,
            );
        }
    }

    /// 读取正则字面量并用自带编译器检查一遍。
    ///
    /// 返回解码后的正则文本；硬错误时 `failed()` 已置位。
    pub(super) fn read_regex_pattern(&mut self, what: &str) -> String {
        let quoted = self.peek_text(0).to_string();
        let bytes = quoted.as_bytes();
        if self.peek_kind(0) != "str"
            || quoted.is_empty()
            || (bytes[0] != b'"' && bytes[0] != b'\'')
        {
            self.fail(format!("{} 后应跟引号包起来的正则，例如 \"[0-9]+\"", what), 0);
            return String::new();
        }
        self.pos += 1;
        let pattern = decode_regex_literal(&quoted);
        // 自带编译器认不下这条正则时**不在这里报错**：记成诊断，由 main 按目标
        // 语言分流（C99 要拿它编 DFA 表，那边是硬错误；其余各档只警告）。正则层的
        // 说明统一加「<谁> 的正则 "<原文>" 有误：」前缀，指到出错的指令上。
        match check_regex_pattern(&pattern) {
            RegexCheckResult::ParseFailed { message, is_unicode } => {
                if is_unicode {
                    self.fail(
                        format!("{} 的 Unicode 正则 {} 有误：{}", what, quoted, message),
                        0,
                    );
                    return String::new();
                }
                self.regex_diagnostic(format!("{} 的正则 {} 有误：{}", what, quoted, message));
                return pattern;
            }
            RegexCheckResult::ZeroWidth => {
                self.fail(
                    format!("{} 的正则 {} 可能零宽匹配，Lexer 无法前进", what, quoted),
                    0,
                );
                return String::new();
            }
            RegexCheckResult::Required => return pattern,
            RegexCheckResult::DfaFailed { message } => {
                self.regex_diagnostic(format!("{} 的正则 {} 有误：{}", what, quoted, message));
                return pattern;
            }
            RegexCheckResult::DfaAcceptsEmpty => {
                // 「能匹配空串」与用哪个引擎无关：哪个语言的 Lexer 都没法前进
                self.fail(
                    format!("{} 的正则 {} 可以匹配空串，Lexer 无法前进", what, quoted),
                    0,
                );
                return String::new();
            }
            RegexCheckResult::Ok => return pattern,
        }
    }

    /// 消费指令末尾的换行；若还有别的内容则报错。
    pub(super) fn end_directive(&mut self, what: &str) {
        if self.peek_text(0) == "\n" {
            self.pos += 1;
        } else if self.peek_token(0).is_some() {
            self.fail(format!("{} 后有多余内容 '{}'", what, self.peek_text(0)), 0);
        }
    }

    /// 登记一个由正则定义的 Token。
    pub(super) fn register_regex_token(&mut self, name: &str, pattern: &str) {
        if name == ERROR_TOKEN_NAME {
            self.fail0("error 是恢复用的保留伪终结符，不能用作 Token 名");
            return;
        }
        if self.token_defs.contains_key(name) || self.regex_defs.contains_key(name) {
            self.fail(format!("Token {} 重复定义", name), 0);
            return;
        }
        for commit in &self.commits {
            if commit.pattern == pattern {
                self.fail(
                    format!(
                        "正则 {} 已经由第 {} 行的 %commit 声明：同一个模式不能既当 Token 又当 commit",
                        python_repr(pattern),
                        commit.line
                    ),
                    0,
                );
                return;
            }
        }
        if !self.token_names.iter().any(|existing| existing == name) {
            self.token_names.push(name.to_string());
        }
        self.regex_defs.insert(name.to_string(), pattern.to_string());
        if !self.token_lex_order.contains_key(name) {
            self.token_lex_order.insert(name.to_string(), self.lex_order);
            self.lex_order += 1;
        }
    }

    /// 解析 %regex 指令。
    pub(super) fn parse_regex_directive(&mut self) {
        self.pos += 1;
        if self.peek_kind(0) != "id" || self.peek_text(0).starts_with('%') {
            self.fail0("%regex 后应跟 Token 名");
            return;
        }
        let name = self.peek_text(0).to_string();
        self.pos += 1;
        let pattern = self.read_regex_pattern(&format!("%regex {}", name));
        self.register_regex_token(&name, &pattern);
        if self.peek_kind(0) == "id" && self.peek_text(0) == "alias" && self.peek_kind(1) == "str" {
            self.pos += 1;
            let value = decode_string_literal(self.peek_text(0));
            self.token_aliases.insert(name.clone(), value);
            self.pos += 1;
        }
        self.end_directive(&format!("%regex {}", name));
    }

    /// 解析 %identifier 指令。
    pub(super) fn parse_identifier_directive(&mut self) {
        self.pos += 1;
        if self.identifier_pattern.is_some() {
            self.fail0("%identifier 只能声明一次");
            return;
        }
        self.identifier_pattern = Some(self.read_regex_pattern("%identifier"));
        if self.peek_kind(0) == "id" && self.peek_text(0) == "alias" && self.peek_kind(1) == "str" {
            self.pos += 1;
            let value = decode_string_literal(self.peek_text(0));
            self.token_aliases.insert("VARIABLE".to_string(), value);
            self.pos += 1;
        }
        self.end_directive("%identifier");
    }

    /// 解析 %commit 指令（匹配到的文本收进容器，不进语法层）。
    ///
    /// 三种形式：`%commit <type> "<pattern>"`、`%commit "<pattern>"`
    /// （类型缺省 "default"）、`%commit skip "<pattern>"`（匹配即丢）。
    #[allow(unused_assignments)] // 忠实移植 C++ 的控制流，先赋初值再覆盖
    pub(super) fn parse_commit_directive(&mut self) {
        let directive_line =
            self.peek_token(0).map_or(0, |token| self.line_of(token.start));
        self.pos += 1;
        let mut spec_type = String::new();
        let mut is_skip = false;
        let mut explicit_type = false;
        if self.peek_kind(0) == "str" {
            // 形式二：%commit "<pattern>"，类型缺省 "default"
            spec_type = "default".to_string();
        } else if self.peek_kind(0) == "id" && self.peek_text(0) == "skip" {
            // 形式三：%commit skip "<pattern>"，匹配即丢
            spec_type = "skip".to_string();
            is_skip = true;
            self.pos += 1;
            explicit_type = true;
        } else if self.peek_kind(0) == "id" && !self.peek_text(0).starts_with('%') {
            // 形式一：%commit <type> "<pattern>"
            spec_type = self.peek_text(0).to_string();
            self.pos += 1;
            explicit_type = true;
        } else {
            self.fail(
                "%commit 后面要跟匹配模式，或者先写类型名 / skip（例如 \
                 %commit block \"/\\*([^*]|\\*+[^*/])*\\*+/\"、\
                 %commit \"0x[0-9a-fA-F]+\"、%commit skip \"//[^\\n]*\"）"
                    .to_string(),
                directive_line,
            );
            return;
        }
        let what = if explicit_type {
            format!("%commit {}", spec_type)
        } else {
            "%commit".to_string()
        };
        let pattern = self.read_regex_pattern(&what);
        if self.failed() {
            return;
        }
        let mut alias = String::new();
        if self.peek_kind(0) == "id" && self.peek_text(0) == "alias" && self.peek_kind(1) == "str" {
            self.pos += 1;
            alias = decode_string_literal(self.peek_text(0));
            self.pos += 1;
        }
        self.register_commit_rule("%commit", &spec_type, &pattern, is_skip, directive_line, &alias);
        self.end_directive("%commit");
    }

    /// 解析 %trivia 指令；keep 将匹配原文记为 comment 片段。
    pub(super) fn parse_trivia_directive(&mut self) {
        let directive_line =
            self.peek_token(0).map_or(0, |token| self.line_of(token.start));
        self.pos += 1;
        let keep = self.peek_kind(0) == "id" && self.peek_text(0) == "keep";
        if keep {
            self.pos += 1;
        }
        let pattern = self.read_regex_pattern("%trivia");
        if self.failed() {
            return;
        }
        let mut alias = String::new();
        if self.peek_kind(0) == "id" && self.peek_text(0) == "alias" && self.peek_kind(1) == "str" {
            self.pos += 1;
            alias = decode_string_literal(self.peek_text(0));
            self.pos += 1;
        }
        self.register_commit_rule(
            "%trivia",
            if keep { "comment" } else { "skip" },
            &pattern,
            !keep,
            directive_line,
            &alias,
        );
        self.end_directive("%trivia");
    }

    /// 登记一条 %commit / %trivia 规则（含与 Token 的模式冲突检查）。
    pub(super) fn register_commit_rule(
        &mut self,
        what: &str,
        kind: &str,
        pattern: &str,
        is_skip: bool,
        line: usize,
        alias: &str,
    ) {
        // 同一个模式不能既当 Token 又当 %commit / %trivia（字面量与正则都算）
        if let Some(owner) = self.literal_owners.get(pattern) {
            self.fail(
                format!(
                    "{} 的模式 {} 已经由 Token {} 的固定字面量声明：同一个模式不能既当 Token 又当 {}",
                    what,
                    python_repr(pattern),
                    owner,
                    what
                ),
                line,
            );
            return;
        }
        for (name, existing_pattern) in &self.regex_defs {
            if existing_pattern == pattern {
                self.fail(
                    format!(
                        "{} 的模式 {} 已经由 Token {} 的 %token regex 声明：同一个模式不能既当 Token 又当 {}",
                        what,
                        python_repr(pattern),
                        name,
                        what
                    ),
                    line,
                );
                return;
            }
        }
        let spec = CommitSpec {
            kind: kind.to_string(),
            pattern: pattern.to_string(),
            is_skip,
            line,
            order: self.lex_order,
            alias: alias.to_string(),
        };
        self.lex_order += 1;
        self.commits.push(spec);
    }

    /// 登记固定字符串 Token。
    pub(super) fn register_literal_token(
        &mut self,
        token_name: &str,
        literal_text: &str,
        what: &str,
        allow_placeholder: bool,
    ) {
        if token_name == ERROR_TOKEN_NAME {
            self.fail0("error 是恢复用的保留伪终结符，不能用作 Token 名");
            return;
        }
        let mut branches: Vec<String> = Vec::new();
        if !(allow_placeholder && literal_text == "\"\"") {
            match split_define_literal(literal_text, what) {
                Ok(split) => branches = split,
                Err(message) => {
                    self.fail(message, 0);
                    return;
                }
            }
        }
        if self.token_defs.contains_key(token_name) || self.regex_defs.contains_key(token_name) {
            self.fail(format!("Token {} 重复定义", token_name), 0);
            return;
        }
        for literal in &branches {
            for commit in &self.commits {
                if commit.pattern == *literal {
                    self.fail(
                        format!(
                            "字面量 {} 已经由第 {} 行的 %commit 声明：同一个模式不能既当 Token 又当 commit",
                            python_repr(literal),
                            commit.line
                        ),
                        0,
                    );
                    return;
                }
            }
            if let Some(owner) = self.literal_owners.get(literal) {
                self.fail(
                    format!("字面量 {} 已由 Token {} 定义", python_repr(literal), owner),
                    0,
                );
                return;
            }
            self.literal_owners.insert(literal.clone(), token_name.to_string());
        }
        if branches.is_empty() && (token_name == "END" || token_name == "INVALID") {
            self.fail(format!("占位 Token 不能使用保留名 {}", token_name), 0);
            return;
        }
        self.token_defs.insert(token_name.to_string(), branches.clone());
        if !self.token_names.iter().any(|existing| existing == token_name) {
            self.token_names.push(token_name.to_string());
        }
        // 词法声明序：%commit 与 Token 规则同长度时比较先后用
        if !branches.is_empty() && !self.token_lex_order.contains_key(token_name) {
            self.token_lex_order.insert(token_name.to_string(), self.lex_order);
            self.lex_order += 1;
        }
    }

    /// 解析 %define 指令。
    pub(super) fn parse_define_directive(&mut self) {
        self.pos += 1;
        if self.peek_kind(0) != "id" || self.peek_text(0).starts_with('%') {
            self.fail0("%define 后应跟 Token 名");
            return;
        }
        let token_name = self.peek_text(0).to_string();
        self.pos += 1;
        if self.peek_kind(0) != "str" || !self.peek_text(0).starts_with('"') {
            self.fail0("%define 规则必须使用双引号");
            return;
        }
        let literal_text = self.peek_text(0).to_string();
        self.pos += 1;
        self.register_literal_token(&token_name, &literal_text, &format!("%define {}", token_name), false);
        if self.peek_kind(0) == "id" && self.peek_text(0) == "alias" && self.peek_kind(1) == "str" {
            self.pos += 1;
            let value = decode_string_literal(self.peek_text(0));
            self.token_aliases.insert(token_name.clone(), value);
            self.pos += 1;
        }
        self.end_directive(&format!("%define {}", token_name));
    }

    /// 解析 %space 指令（取 Token 前跳过的空白字符集）。
    pub(super) fn parse_space_directive(&mut self) {
        self.pos += 1;
        if self.space_declared {
            self.fail0("%space 只能声明一次");
            return;
        }
        if self.peek_kind(0) != "str" || !self.peek_text(0).starts_with('"') {
            self.fail0(
                "%space 后面要跟一个双引号字面量，例如 %space \"\\b\"（跳过全部空白）或 %space \" \\t\"（只跳过空格与制表）",
            );
            return;
        }
        let literal_text = self.peek_text(0).to_string();
        self.pos += 1;
        let mut branches: Vec<String> = Vec::new();
        if literal_text == "\"\"" {
            // 空集：一个空白都不跳过（空白必须由 Token 覆盖，否则词法报错）
        } else {
            match split_define_literal(&literal_text, "%space") {
                Ok(split) => branches = split,
                Err(message) => {
                    self.fail(message, 0);
                    return;
                }
            }
        }
        let mut chars: Vec<char> = Vec::new();
        let mut wildcard = false;
        for branch in &branches {
            for ch in branch.chars() {
                if ch == BLANK_WILDCARD_CHAR {
                    wildcard = true;
                    continue;
                }
                if !is_blank_char(ch) {
                    self.fail(
                        format!(
                            "%space 里只能写空白字符（空格 / \\t / \\n / \\v / \\f / \\r）或 \\b（代表全部空白），'{}' 不是空白字符",
                            python_repr(&(ch.to_string()))
                        ),
                        0,
                    );
                    return;
                }
                if !chars.contains(&ch) {
                    chars.push(ch);
                }
            }
        }
        if wildcard {
            for ch in blank_chars().chars() {
                if !chars.contains(&ch) {
                    chars.push(ch);
                }
            }
        }
        chars.sort();
        self.space_chars = chars.into_iter().collect();
        self.space_declared = true;
        self.end_directive("%space");
    }

    /// 解析 %start 指令。
    pub(super) fn parse_start_directive(&mut self) {
        self.pos += 1;
        if self.peek_kind(0) != "id" {
            self.fail0("%start 后应跟起始非终结符名");
            return;
        }
        if self.peek_text(0) == ERROR_TOKEN_NAME {
            self.fail0("%start 不能写 error：error 是恢复用的保留伪终结符，不是非终结符");
            return;
        }
        self.start = Some(self.peek_text(0).to_string());
        self.start_offset = self.tokens[self.pos].start;
        self.pos += 1;
        self.skip_nl();
        if self.peek_text(0) == "\n" {
            self.pos += 1;
        }
    }

    /// 解析 `%example "..."` 文档示例输入。
    pub(super) fn parse_example_directive(&mut self) {
        self.pos += 1;
        if self.example_input.is_some() {
            self.fail0("%example 只能声明一次");
            return;
        }
        if self.peek_kind(0) != "str" {
            self.fail0("%example 后应跟一个带引号的示例输入（例如 %example \"1 + 2\"）");
            return;
        }
        let value = decode_string_literal(self.peek_text(0));
        if value.contains('\0') {
            self.fail0("%example 不能包含 NUL 字节：示例输入需要能通过命令行传给演示程序");
            return;
        }
        self.example_input = Some(value);
        self.pos += 1;
        self.end_directive("%example");
    }

    /// 解析 %tree 指令。
    pub(super) fn parse_tree_directive(&mut self) {
        self.pos += 1;
        self.tree_enabled = true;
        if self.peek_text(0) == "\n" {
            self.pos += 1;
        } else if self.peek_token(0).is_some() {
            self.fail(
                format!("%tree 指令不能带参数，实际得到 '{}'", self.peek_text(0)),
                0,
            );
        }
    }

    /// 解析不带参数的开关键指令（%teach / %mermaid / %cpp_only）。
    pub(super) fn parse_toggle_directive(&mut self, name: &str, target: &mut bool) {
        self.pos += 1;
        *target = true;
        if self.peek_text(0) == "\n" {
            self.pos += 1;
        } else if self.peek_token(0).is_some() {
            self.fail(
                format!("{} 指令不能带参数，实际得到 '{}'", name, self.peek_text(0)),
                0,
            );
        }
    }

    /// 解析 %destructor <成员> { 清理代码 }。
    ///
    /// 与 %union 一样「原样收集」花括号里的正文（不解析 C），用 $$ 指被丢弃的值。
    /// 只在 C / C++17 产物里有意义：Python 的语义值是任意对象，不接这套，
    /// 写在那种模式下直接报错。
    pub(super) fn parse_destructor_directive(&mut self) {
        let directive_line =
            self.peek_token(0).map_or(0, |token| self.line_of(token.start));
        self.pos += 1;
        if self.peek_text(0) != "<" {
            self.fail0("%destructor 后应跟 <成员名>，例如 %destructor <str> { free($$); }");
            return;
        }
        if self.peek_kind(1) != "id" || self.peek_text(2) != ">" {
            self.fail0(
                "%destructor 的 <成员名> 写法不完整，应写成 %destructor <成员名> { ... }",
            );
            return;
        }
        let member = self.peek_text(1).to_string();
        self.pos += 3;
        self.skip_nl();
        if self.peek_text(0) != "{" {
            self.fail(
                format!(
                    "%destructor <{}> 后应跟 {{ 包裹的清理代码，实际得到 '{}'",
                    member,
                    self.peek_text(0)
                ),
                0,
            );
            return;
        }
        let open_index = match self.peek_token(0) {
            Some(token) => token.start,
            None => return,
        };
        let close_index = match find_union_close(&self.text, open_index) {
            Ok(close) => close,
            Err(message) => {
                self.fail(message, 0);
                return;
            }
        };
        let close_index = match close_index {
            Some(close) => close,
            None => {
                self.fail(format!("%destructor <{}> 的 {{ 没有闭合", member), 0);
                return;
            }
        };
        let body = self.text[open_index + 1..close_index].to_string();
        if self.destructors.contains_key(&member) {
            self.fail(
                format!(
                    "%destructor <{}> 已经声明过了：同一个成员只能有一条清理代码",
                    member
                ),
                0,
            );
            return;
        }
        self.destructors.insert(member.clone(), body);
        self.destructor_lines.insert(member.clone(), directive_line);
        // 跳过整个 { ... }
        while let Some(token) = self.peek_token(0) {
            if token.start < close_index + 1 {
                self.pos += 1;
            } else {
                break;
            }
        }
        if self.peek_text(0) == "\n" {
            self.pos += 1;
        } else if self.peek_token(0).is_some() {
            self.fail(
                format!("%destructor <{}> 后有多余内容 '{}'", member, self.peek_text(0)),
                0,
            );
        }
    }

    /// 解析 %mode 指令。
    pub(super) fn parse_mode_directive(&mut self) {
        self.pos += 1;
        // 括号形式（LL(2) / LALR(k)）在词法上被拆成 `LALR` `(` `k` `)` 四个
        // token，这里拼回一个字符串再交给 normalize_mode_name
        let mut token = self.peek_text(0).to_string();
        let mut consumed = 1usize;
        if self.peek_text(1) == "(" {
            let inner = self.peek_text(2).to_string();
            if inner.is_empty() || inner == "\n" || inner == "None" || self.peek_text(3) != ")" {
                self.fail0("%mode 的括号写法要写成 LL(2) / LALR(k) / LR(0) 这样");
                return;
            }
            token = format!("{}({})", token, inner);
            consumed = 4;
        }
        // 模式名大小写随意，也可以把 k 写在括号里（LL(2) / LALR(k) / LR(0) …）
        let (normalized, inline_k) = match crate::analysis_mode::normalize_mode_name(&token) {
            Some(result) => result,
            None => {
                self.fail(
                    format!(
                        "%mode 只支持 ll0、ll1、llk、lr0、slr、slrk、lalr、lalrk、lr1、lrk 或 ielr（大小写随意，也可以写成 LL(1) / LL(2) / LALR(k) 这种带 k 的形式），实际得到 '{}'",
                        token
                    ),
                    0,
                );
                return;
            }
        };
        if self.mode_declared {
            self.fail0("%mode 只能声明一次");
            return;
        }
        self.mode = normalized;
        self.mode_declared = true;
        if inline_k >= 0 {
            // 模式名里写了 k（LL(2) / SLR(3) …）：直接当 %lookahead 用；
            // 后面若再写 %lookahead，validate_and_build 会发现两者不一致并报错
            self.mode_lookahead = inline_k;
        }
        self.pos += consumed;
        if self.peek_text(0) == "\n" {
            self.pos += 1;
        } else if self.peek_token(0).is_some() {
            self.fail(
                format!("%mode {} 后有多余内容 '{}'", token, self.peek_text(0)),
                0,
            );
        }
    }

    /// 解析 %lookahead 指令（LR(k) / LALR(k) 的 k）。
    pub(super) fn parse_lookahead_directive(&mut self) {
        self.pos += 1;
        let token = self.peek_text(0).to_string();
        if self.peek_kind(0) != "num" {
            self.fail(
                format!("%lookahead 后应跟非负整数 k，实际得到 '{}'", token),
                0,
            );
            return;
        }
        let raw = match parse_num_text(&token) {
            Some(raw) if raw <= f64::from(i32::MAX) => raw,
            _ => {
                self.fail(
                    format!("%lookahead 后应跟非负整数 k，实际得到 '{}'", token),
                    0,
                );
                return;
            }
        };
        let value = raw as i32;
        if value < 0 {
            self.fail(format!("%lookahead 不能是负数，实际得到 {}", value), 0);
            return;
        }
        if self.lookahead_declared {
            self.fail0("%lookahead 只能声明一次");
            return;
        }
        self.lookahead = value;
        self.lookahead_declared = true;
        self.pos += 1;
        if self.peek_text(0) == "\n" {
            self.pos += 1;
        } else if self.peek_token(0).is_some() {
            self.fail(
                format!("%lookahead {} 后有多余内容 '{}'", token, self.peek_text(0)),
                0,
            );
        }
    }

    /// 解析 %lang 指令。
    pub(super) fn parse_lang_directive(&mut self) {
        self.pos += 1;
        let token = self.peek_text(0).to_string();
        if !matches!(
            token.as_str(),
            "c" | "cpp17" | "python" | "csharp" | "rust" | "go" | "java" | "js" | "lepus" | "gram"
        ) {
            self.fail(
                format!(
                    "%lang 只支持 c / cpp17 / python / csharp / rust / go / java / js / lepus / gram，实际得到 '{}'",
                    token
                ),
                0,
            );
            return;
        }
        if self.lang_declared {
            self.fail0("%lang 只能声明一次");
            return;
        }
        self.lang = token.clone();
        self.lang_declared = true;
        self.pos += 1;
        if self.peek_text(0) == "\n" {
            self.pos += 1;
        } else if self.peek_token(0).is_some() {
            self.fail(
                format!("%lang {} 后有多余内容 '{}'", token, self.peek_text(0)),
                0,
            );
        }
    }

    /// 解析 `%build_files on|off` 指令。
    pub(super) fn parse_build_files_directive(&mut self) {
        self.pos += 1;
        let token = self.peek_text(0).to_string();
        if token != "on" && token != "off" {
            self.fail(format!("%build_files 只支持 on / off，实际得到 '{}'", token), 0);
            return;
        }
        if self.build_files_declared {
            self.fail0("%build_files 只能声明一次");
            return;
        }
        self.build_files = token == "on";
        self.build_files_declared = true;
        self.pos += 1;
        if self.peek_text(0) == "\n" {
            self.pos += 1;
        } else if self.peek_token(0).is_some() {
            self.fail(
                format!("%build_files {} 后有多余内容 '{}'", token, self.peek_text(0)),
                0,
            );
        }
    }

    /// 解析 %namespace 指令（C++17 产物的命名空间名 + 文件名前缀）。
    pub(super) fn parse_namespace_directive(&mut self) {
        self.pos += 1;
        let token = self.peek_text(0).to_string();
        if self.peek_token(0).is_none() {
            self.fail0("%namespace 后面要写命名空间名（例如 %namespace myapp）");
            return;
        }
        // `%namespace my::lang` 里 `my` 是标识符、`::` 是单独的 token：先给这条
        // 专门的提示，别让它落到"名字不合法"上
        if token.contains("::") || self.peek_text(1) == ":" || self.peek_text(1) == "::" {
            self.fail0(
                "%namespace 第一版只支持单级名字，不支持 '::'（写 %namespace 后面一个标识符即可）",
            );
            return;
        }
        if !is_cpp_identifier(&token, false) {
            if cpp_keywords().contains(token.as_str()) {
                self.fail(format!("%namespace 不能用 C++ 关键字：'{}'", token), 0);
                return;
            }
            self.fail(
                format!(
                    "%namespace 的名字必须是 C++ 标识符（[A-Za-z_][A-Za-z0-9_]*），实际得到 '{}'",
                    token
                ),
                0,
            );
            return;
        }
        if self.cpp_namespace_declared {
            self.fail0("%namespace 只能声明一次");
            return;
        }
        self.cpp_namespace = token.clone();
        self.cpp_namespace_declared = true;
        self.pos += 1;
        if self.peek_text(0) == "\n" {
            self.pos += 1;
        } else if self.peek_token(0).is_some() {
            self.fail(
                format!("%namespace {} 后有多余内容 '{}'", token, self.peek_text(0)),
                0,
            );
        }
    }

    /// 解析 %class 指令（Python 产物的解析器类名）。
    pub(super) fn parse_class_directive(&mut self) {
        self.pos += 1;
        let token = self.peek_text(0).to_string();
        if self.peek_token(0).is_none() {
            self.fail0("%class 后面要写类名（例如 %class MyParser）");
            return;
        }
        if crate::grammar_loader::python_keywords().contains(token.as_str()) {
            self.fail(format!("%class 不能用 Python 关键字：'{}'", token), 0);
            return;
        }
        if !is_cpp_identifier(&token, false) {
            self.fail(
                format!(
                    "%class 的名字必须是标识符（[A-Za-z_][A-Za-z0-9_]*），实际得到 '{}'",
                    token
                ),
                0,
            );
            return;
        }
        if self.python_class_declared {
            self.fail0("%class 只能声明一次");
            return;
        }
        self.python_class = token.clone();
        self.python_class_declared = true;
        self.pos += 1;
        if self.peek_text(0) == "\n" {
            self.pos += 1;
        } else if self.peek_token(0).is_some() {
            self.fail(
                format!("%class {} 后有多余内容 '{}'", token, self.peek_text(0)),
                0,
            );
        }
    }

    /// 解析 %package 指令（C# 的 namespace 名）。
    pub(super) fn parse_package_directive(&mut self) {
        let directive_line =
            self.peek_token(0).map_or(0, |token| self.line_of(token.start));
        self.pos += 1;
        let name = self.read_directive_rest_of_line();
        if name.is_empty() {
            self.fail(
                "%package 后面要写包名 / 命名空间名（例如 %package com.example）".to_string(),
                directive_line,
            );
            return;
        }
        if !is_dotted_name_text(&name, false) {
            self.fail(
                format!(
                    "%package 的名字必须是点分标识符（[A-Za-z_][A-Za-z0-9_]* 用 '.' 连接，例如 com.example），实际得到 '{}'",
                    name
                ),
                directive_line,
            );
            return;
        }
        if self.package_declared {
            self.fail("%package 只能声明一次".to_string(), directive_line);
            return;
        }
        self.package_name = name;
        self.package_declared = true;
        self.package_line = directive_line;
    }

    /// 解析 %import 指令（C# 的 using；可重复）。
    pub(super) fn parse_import_directive(&mut self) {
        let directive_line =
            self.peek_token(0).map_or(0, |token| self.line_of(token.start));
        self.pos += 1;
        let name = self.read_directive_rest_of_line();
        if name.is_empty() {
            self.fail(
                "%import 后面要写要导入的名字（例如 %import System.Collections）".to_string(),
                directive_line,
            );
            return;
        }
        // 带引号的写法（`%import "math/rand"` 或 `别名 "路径"`）是给 Go 留的口子：
        // Go 的 import 路径里有 `/`，点分标识符那套校验套不上，原样收下交给
        // 目标语言的编译器判（code_gen_go 会把 `::` 归一成 `/`）。
        if !name.contains('"') && !is_dotted_name_text(&name, true) {
            self.fail(
                format!(
                    "%import 的名字必须是点分标识符（末段可以是 '*'，例如 System.Collections.*），实际得到 '{}'",
                    name
                ),
                directive_line,
            );
            return;
        }
        self.imports.push(name);
        self.import_lines.push(directive_line);
    }

    /// %runtime 指令已删除：语义值运行时只有 custom（也是缺省值），
    /// 写了直接报错并给出提示。
    pub(super) fn parse_runtime_directive(&mut self) {
        self.fail0(
            "%runtime 已删除：语义值运行时只有 custom，也是缺省值（不写就等于 custom），删掉这一行即可；历史上的 builtin 运行时也已移除",
        );
    }

    /// 解析 %value_type 指令（语义值类型）。
    pub(super) fn parse_value_type_directive(&mut self) {
        self.pos += 1;
        let first = match self.peek_token(0) {
            Some(token) if token.text != "\n" => token.clone(),
            _ => {
                self.fail0("%value_type 后面应跟语义值类型，例如 %value_type double");
                return;
            }
        };
        // 类型名可能含空格（`unsigned long`、`struct Point *`），按行取原文
        let start_offset = first.start;
        let mut end_offset = first.end;
        while self.pos < self.tokens.len() && self.peek_text(0) != "\n" {
            end_offset = self.tokens[self.pos].end;
            self.pos += 1;
        }
        let type_text = strip(&self.text[start_offset..end_offset]).to_string();
        if type_text.is_empty() {
            self.fail0("%value_type 后面应跟语义值类型，例如 %value_type double");
            return;
        }
        if self.value_type.is_some() {
            self.fail0("%value_type 只能声明一次");
            return;
        }
        self.value_type = Some(type_text);
        if self.peek_text(0) == "\n" {
            self.pos += 1;
        }
    }

    /// 解析 %copy 指令。
    pub(super) fn parse_copy_directive(&mut self) {
        self.pos += 1;
        let mut kind = "file".to_string();
        if let Some(first) = self.peek_token(0) {
            if first.text == "file" || first.text == "dir" {
                // 只有 file / dir 与后面的路径之间有空白时才把它当作类型关键字，
                // 这样 %copy file.txt 会被当成路径 "file.txt"，而不是类型 + ".txt"
                if let Some(next) = self.peek_token(1) {
                    if next.text != "\n" && next.start > first.end {
                        kind = first.text.clone();
                        self.pos += 1;
                    }
                }
            }
        }
        let mut path = String::new();
        if self.peek_kind(0) == "str" {
            path = decode_string_literal(self.peek_text(0));
            self.pos += 1;
        } else {
            while self.pos < self.tokens.len() {
                match self.peek_token(0) {
                    Some(token) if token.text != "\n" => {
                        path.push_str(&token.text);
                        self.pos += 1;
                    }
                    _ => break,
                }
            }
        }
        if path.is_empty() {
            self.fail0("%copy 缺少要拷贝的文件 / 目录路径");
            return;
        }
        self.copies.push(CopySpec { kind, path });
        if self.peek_text(0) == "\n" {
            self.pos += 1;
        }
    }

    /// %var_max_count 指令：builtin 运行时已被移除，只给迁移提示。
    pub(super) fn parse_var_max_count_directive(&mut self) {
        self.fail0(
            "%var_max_count 需要 builtin 运行时，已被移除；请在 %code ... %endcode 里自行实现变量表",
        );
    }

    /// 解析容量宏指令（%max_stack_depth / %max_errors / %error_recovery_tokens）。
    pub(super) fn parse_capacity_directive(
        &mut self,
        directive: &str,
        minimum: i32,
        maximum: i32,
        target: &mut Option<i32>,
    ) {
        self.pos += 1;
        if self.peek_kind(0) != "num" {
            self.fail(
                format!(
                    "{} 后应跟{}，实际得到 '{}'",
                    directive,
                    if minimum == 0 { "非负整数" } else { "正整数" },
                    self.peek_text(0)
                ),
                0,
            );
            return;
        }
        let raw = match parse_num_text(self.peek_text(0)) {
            Some(raw) if raw >= 0.0 && raw.fract() == 0.0 => raw,
            _ => {
                self.fail(
                    format!("{} 后应跟整数，实际得到 '{}'", directive, self.peek_text(0)),
                    0,
                );
                return;
            }
        };
        if raw < f64::from(minimum) || raw > f64::from(maximum) {
            self.fail(
                format!(
                    "{} 必须在 {}..{} 之间，实际得到 {}",
                    directive,
                    minimum,
                    maximum,
                    crate::grammar_loader::num_text_for_error(raw, self.peek_text(0))
                ),
                0,
            );
            return;
        }
        let value = raw as i32;
        self.pos += 1;
        if self.peek_text(0) == "\n" {
            self.pos += 1;
        } else if self.peek_token(0).is_some() {
            self.fail(
                format!(
                    "{} {} 后有多余内容 '{}'",
                    directive,
                    value,
                    self.peek_text(0)
                ),
                0,
            );
            return;
        }
        if target.is_some() {
            self.fail(format!("{} 只能声明一次", directive), 0);
            return;
        }
        *target = Some(value);
    }

    /// 解析 %union { ... } 指令。
    pub(super) fn parse_union_directive(&mut self) {
        // #line 要指回 %union 那一行
        self.union_line = self.peek_token(0).map_or(0, |token| self.line_of(token.start));
        self.pos += 1;
        self.skip_nl();
        if self.union_declared {
            self.fail0("%union 只能声明一次");
            return;
        }
        if self.peek_text(0) != "{" {
            self.fail(
                format!("%union 后应跟 {{ 包裹成员声明，实际得到 '{}'", self.peek_text(0)),
                0,
            );
            return;
        }
        let open_index = match self.peek_token(0) {
            Some(token) => token.start,
            None => return,
        };
        let close_index = match find_union_close(&self.text, open_index) {
            Ok(close) => close,
            Err(message) => {
                self.fail(message, 0);
                return;
            }
        };
        let close_index = match close_index {
            Some(close) => close,
            None => {
                self.fail(
                    format!(
                        "%union 的括号不配平：从位置 {} 开始的 {{ 一直到文件结束都没有配对的 }}",
                        open_index
                    ),
                    0,
                );
                return;
            }
        };
        self.union_body = self.text[open_index + 1..close_index].to_string();
        let segments = match split_union_members(&self.union_body, open_index + 1) {
            Ok(segments) => segments,
            Err(message) => {
                self.fail(message, 0);
                return;
            }
        };
        if segments.is_empty() {
            self.fail0("%union 至少要声明一个成员");
            return;
        }
        for (index, segment) in segments.iter().enumerate() {
            let name = match crate::grammar_loader::extract_union_member_name(segment, index + 1) {
                Ok(name) => name,
                Err(message) => {
                    self.fail(message, 0);
                    return;
                }
            };
            let member = UnionMember { name: name.clone(), c_type: segment.clone() };
            if self.union_members.iter().any(|existing| existing.name == member.name) {
                self.fail(format!("%union 成员名重复：{}", member.name), 0);
                return;
            }
            self.union_members.push(member);
        }
        self.union_declared = true;
        // body 里的 token 已经被词法器切好，这里按位置整体跳过
        while self.pos < self.tokens.len() && self.tokens[self.pos].start <= close_index {
            self.pos += 1;
        }
    }

    /// 解析 %type <成员> 符号... 指令。
    pub(super) fn parse_type_directive(&mut self) {
        let directive_line =
            self.peek_token(0).map_or(0, |token| self.line_of(token.start));
        self.pos += 1;
        self.skip_nl();
        if self.peek_text(0) != "<" {
            self.fail(
                format!("%type 需要写成 %type <成员名> 符号...，实际得到 '{}'", self.peek_text(0)),
                0,
            );
            return;
        }
        if self.peek_kind(1) != "id" || self.peek_text(2) != ">" {
            self.fail0("%type 的 <成员名> 写法不完整");
            return;
        }
        let member = self.peek_text(1).to_string();
        self.pos += 3;
        let mut names = Vec::new();
        self.read_symbol_name_list("%type", &mut names, "非终结符名");
        for name in names {
            self.bind_symbol_member(&name, &member, "%type", directive_line);
        }
    }

    /// 读一串非终结符名（%type / %sync 共用）。
    pub(super) fn read_symbol_name_list(&mut self, keyword: &str, names: &mut Vec<String>, what: &str) {
        while self.pos < self.tokens.len() {
            let token = self.peek_text(0).to_string();
            if token == "\n" {
                self.pos += 1;
                continue;
            }
            if self.peek_kind(0) == "id" && !token.starts_with('%') {
                // 下一行若是产生式（名字后跟 :=），说明名字列表已经结束
                if self.peek_text(1) == ":=" {
                    break;
                }
                if !names.iter().any(|name| *name == token) {
                    names.push(token.clone());
                }
                self.pos += 1;
                continue;
            }
            if token.starts_with('%') {
                break;
            }
            self.fail(
                format!("{} 只能包含{}，实际得到 '{}'", keyword, what, token),
                0,
            );
            return;
        }
        if names.is_empty() {
            self.fail(format!("{} 至少需要一个{}", keyword, what), 0);
        }
    }

    /// 记录「符号 -> %union 成员」绑定。
    pub(super) fn bind_symbol_member(&mut self, symbol: &str, member: &str, what: &str, line: usize) {
        if symbol == ERROR_TOKEN_NAME {
            self.fail0(format!(
                "{} 不能给 error 绑定成员：error 是恢复用的保留伪终结符，语义值是未定义的占位值",
                what
            ));
            return;
        }
        if let Some(existing) = self.symbol_value_member.get(symbol) {
            if existing == member {
                return;
            }
            self.fail(
                format!(
                    "{} 把符号 {} 绑定到了两个 %union 成员：{} / {}（同一符号只能有一个成员）",
                    what, symbol, existing, member
                ),
                0,
            );
            return;
        }
        self.symbol_value_member.insert(symbol.to_string(), member.to_string());
        self.symbol_member_lines.insert(symbol.to_string(), line);
    }

    /// 解析 %var 声明：builtin 运行时已被移除，只给迁移提示。
    pub(super) fn parse_var_directive(&mut self) {
        self.fail0(
            "%var 需要 builtin 运行时，已被移除；请在 %code ... %endcode 里自行实现变量表",
        );
    }

    /// 解析 %naming_style 指令（C/C++ 产物）。
    pub(super) fn parse_naming_style_directive(&mut self) {
        let line = match self.peek_token(0) {
            Some(token) => self.line_of(token.start),
            None => 0,
        };
        self.pos += 1;
        let style = self.peek_text(0).to_string();
        if style != "legacy" && style != "snake_case" {
            self.fail("%naming_style 只接受 legacy 或 snake_case".to_string(), line);
            return;
        }
        if self.snake_case.is_some() {
            self.fail("%naming_style 只能声明一次".to_string(), line);
            return;
        }
        self.pos += 1;
        if self.peek_text(0) == "\n" {
            self.pos += 1;
        } else if self.peek_token(0).is_some() {
            self.fail(format!("%naming_style 后有多余内容 '{}'", self.peek_text(0)), line);
            return;
        }
        self.snake_case = Some(style == "snake_case");
    }

    /// 解析 %cpp_lexer 指令（C++17 产物的词法引擎：std / dfa / vm）。
    pub(super) fn parse_cpp_lexer_directive(&mut self) {
        let line = self.peek_token(0).map_or(0, |token| self.line_of(token.start));
        self.pos += 1;
        let token = self.peek_text(0).to_string();
        if self.peek_token(0).is_none() || token == "\n" {
            self.fail(
                "%cpp_lexer 后面要写词法引擎：std（缺省，交给 std::regex）或 dfa（等价子集使用 DFA 表）或 vm（支持资源预算的有序运行时）".to_string(),
                line,
            );
            return;
        }
        if token != "std" && token != "dfa" && token != "vm" {
            self.fail(
                format!("%cpp_lexer 只接受 std、dfa 或 vm，实际得到 '{}'", token),
                line,
            );
            return;
        }
        if self.cpp_lexer_declared {
            self.fail("%cpp_lexer 只能声明一次".to_string(), line);
            return;
        }
        self.cpp_lexer = token.clone();
        self.cpp_lexer_declared = true;
        self.pos += 1;
        if self.peek_text(0) == "\n" {
            self.pos += 1;
        } else if self.peek_token(0).is_some() {
            self.fail(
                format!("%cpp_lexer {} 后有多余内容 '{}'", token, self.peek_text(0)),
                line,
            );
        }
    }

    /// 解析 %rust_lexer 指令（Rust 产物的词法引擎：std / dfa）。
    pub(super) fn parse_rust_lexer_directive(&mut self) {
        let line = self.peek_token(0).map_or(0, |token| self.line_of(token.start));
        self.pos += 1;
        let token = self.peek_text(0).to_string();
        if self.peek_token(0).is_none() || token == "\n" {
            self.fail(
                "%rust_lexer 后面要写词法引擎：std（缺省，交给 regex crate）或 dfa（等价子集使用独立 DFA 表，产物不依赖 regex）".to_string(),
                line,
            );
            return;
        }
        if token != "std" && token != "dfa" {
            self.fail(format!("%rust_lexer 只接受 std 或 dfa，实际得到 '{}'", token), line);
            return;
        }
        if self.rust_lexer_declared {
            self.fail("%rust_lexer 只能声明一次".to_string(), line);
            return;
        }
        self.rust_lexer = token.clone();
        self.rust_lexer_declared = true;
        self.pos += 1;
        if self.peek_text(0) == "\n" {
            self.pos += 1;
        } else if self.peek_token(0).is_some() {
            self.fail(
                format!("%rust_lexer {} 后有多余内容 '{}'", token, self.peek_text(0)),
                line,
            );
        }
    }

    /// 解析 `%lexer std|dfa|vm` 指令（统一词法引擎声明）。
    ///
    /// 统一指令一次写入 C++17 / Rust / Go 三种目标用到的引擎字段，但不打上
    /// 各目标的「显式声明」标记：这样对不支持某个取值的目标（比如 Rust / Go
    /// 的 `vm`）就能静默忽略，不会触发旧 `%cpp_lexer` / `%rust_lexer` 的
    /// 「只对某语言有意义」提示。旧指令仍然兼容，显式写过时提示照旧。
    pub(super) fn parse_lexer_directive(&mut self) {
        let line = self.peek_token(0).map_or(0, |token| self.line_of(token.start));
        self.pos += 1;
        let token = self.peek_text(0).to_string();
        if self.peek_token(0).is_none() || token == "\n" {
            self.fail(
                "%lexer 后面要写词法引擎：std（缺省，按目标语言选标准正则库）或 dfa（等价 ASCII 子集编译成生成期 DFA 表）或 vm（仅 C++17 支持，其余目标忽略）".to_string(),
                line,
            );
            return;
        }
        if token != "std" && token != "dfa" && token != "vm" {
            self.fail(
                format!("%lexer 只接受 std、dfa 或 vm，实际得到 '{}'", token),
                line,
            );
            return;
        }
        if self.lexer_declared {
            self.fail("%lexer 只能声明一次".to_string(), line);
            return;
        }
        self.lexer_declared = true;
        self.cpp_lexer = token.clone();
        self.rust_lexer = token.clone();
        self.go_lexer = token.clone();
        self.pos += 1;
        if self.peek_text(0) == "\n" {
            self.pos += 1;
        } else if self.peek_token(0).is_some() {
            self.fail(
                format!("%lexer {} 后有多余内容 '{}'", token, self.peek_text(0)),
                line,
            );
        }
    }

    /// 解析 %go_lexer 指令（Go 产物的词法引擎：std / dfa）。
    pub(super) fn parse_go_lexer_directive(&mut self) {
        let line = self.peek_token(0).map_or(0, |token| self.line_of(token.start));
        self.pos += 1;
        let token = self.peek_text(0).to_string();
        if self.peek_token(0).is_none() || token == "\n" {
            self.fail(
                "%go_lexer 后面要写词法引擎：std（缺省，交给标准库 regexp）或 dfa（等价 ASCII 子集使用生成期 DFA 表，产物不依赖 regexp）".to_string(),
                line,
            );
            return;
        }
        if token != "std" && token != "dfa" {
            self.fail(format!("%go_lexer 只接受 std 或 dfa，实际得到 '{}'", token), line);
            return;
        }
        if self.go_lexer_declared {
            self.fail("%go_lexer 只能声明一次".to_string(), line);
            return;
        }
        self.go_lexer = token.clone();
        self.go_lexer_declared = true;
        self.pos += 1;
        if self.peek_text(0) == "\n" {
            self.pos += 1;
        } else if self.peek_token(0).is_some() {
            self.fail(
                format!("%go_lexer {} 后有多余内容 '{}'", token, self.peek_text(0)),
                line,
            );
        }
    }

    /// 解析 %prefix 指令（C99 公开符号前缀）。
    pub(super) fn parse_prefix_directive(&mut self) {
        let line = self.peek_token(0).map_or(0, |token| self.line_of(token.start));
        self.pos += 1;
        let token = self.peek_text(0).to_string();
        if self.peek_token(0).is_none() || token == "\n" {
            if token == "\n" {
                self.pos += 1;
            }
            return;
        }
        if !is_valid_c_prefix_name(&token) {
            self.fail(
                format!(
                    "%prefix 的名字必须是 C 标识符（[A-Za-z_][A-Za-z0-9_]*）、不能以 Parser/PARSER 开头且不能是关键字，实际得到 '{}'",
                    token
                ),
                line,
            );
            return;
        }
        if self.c_prefix_declared {
            self.fail("%prefix 只能声明一次".to_string(), line);
            return;
        }
        self.c_prefix = token.clone();
        self.c_prefix_declared = true;
        self.pos += 1;
        if self.peek_text(0) == "\n" {
            self.pos += 1;
        } else if self.peek_token(0).is_some() {
            self.fail(
                format!("%prefix {} 后有多余内容 '{}'", token, self.peek_text(0)),
                line,
            );
        }
    }
}

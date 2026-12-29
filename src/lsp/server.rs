//! LSP 传输与服务器：`Content-Length` 帧 + JSON-RPC 分派。
//!
//! 一个最小但完整的 `.gram` 语言服务器：
//! initialize / initialized / shutdown / exit、didOpen / didChange / didClose、
//! hover、completion、definition、documentSymbol、semanticTokens/full、
//! formatting、codeAction，以及 didOpen / didChange 后的 publishDiagnostics。
//!
//! # 为什么是单线程
//!
//! C++ 版为了「读帧」和「算模型」并行，专门开了一个工作线程，再叠一层取消与
//! didChange 合并。Rust 版按顺序处理：一条报文进来、算完、写回。编辑器发的是
//! 请求-响应式的往返，串行处理在本地进程内没有可感知的延迟，换来的是没有共享
//! 状态、没有锁、没有线程池——这一层的价值在正确性，不在吞吐。
//!
//! 取消了工作线程，`$/cancelRequest` 就退化成「收到即忽略」：请求总是在下一次
//! 读取之前就算完了。VT Code 与其它客户端只在用户连续敲键时才发取消，忽略它不会
//! 造成协议错误（取消本来就是 best-effort）。

use std::collections::BTreeMap;
use std::io::{BufRead, Write};

use super::grammar::GrammarDocument;
use super::json::Json;
use super::types::{Diagnostic, Position, Range};

/// 服务器名（`initialize` 的 `serverInfo.name`）。
const SERVER_NAME: &str = "HareParse-lsp";
/// 服务器版本。跟生成器版本走，`lsp --version` 才不会与发行版对不上。
const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

/// 需要已打开文档的方法；在文档检查之前按这张表拦下未知方法，保证它们统一回 `-32601`。
const DOCUMENT_METHODS: [&str; 7] = [
    "textDocument/hover",
    "textDocument/completion",
    "textDocument/definition",
    "textDocument/documentSymbol",
    "textDocument/semanticTokens/full",
    "textDocument/formatting",
    "textDocument/codeAction",
];

/// 单条 LSP 报文正文的字节数上限。
///
/// `Content-Length` 来自客户端，直接拿它分配缓冲区会让一个恶意的头把服务器撑爆；
/// 超过这个上限一律按格式错误拒绝，不尝试读取正文。
const MAX_MESSAGE_BYTES: usize = 64 * 1024 * 1024;

/// 语义高亮的 token 类型表；`initialize` 的 legend 与编码时的下标共用这一份。
const SEMANTIC_TOKEN_TYPES: [&str; 10] = [
    "keyword",
    "type",
    "function",
    "string",
    "number",
    "comment",
    "operator",
    "variable",
    "parameter",
    "macro",
];

/// 把一段 JSON 打包成 LSP 消息（`Content-Length: N\r\n\r\n{…}`）。
pub fn frame_message(payload: &str) -> String {
    format!("Content-Length: {}\r\n\r\n{}", payload.len(), payload)
}

/// 从流里读一条消息。
///
/// 返回 `Ok(None)` 表示流正常结束（没有更多报文）；`Err` 是格式问题，调用方记一行
/// 日志就够了——编辑器关掉管道时也会走到这里。
///
/// # Errors
/// 报文头不是合法整数、缺少 `Content-Length` 对应的正文、正文被截断，或者声明的
/// 长度超过 [`MAX_MESSAGE_BYTES`] 时返回中文原因；所有情形都不会 panic 或耗尽内存。
pub fn read_message<R: BufRead>(input: &mut R) -> Result<Option<String>, String> {
    // 第一段：空行之前的都是报文头。逐行读到 `\n`，只认大小写不敏感的
    // `Content-Length`，其它头（例如 `Content-Type`）原样忽略。
    let mut length: Option<usize> = None;
    let mut line = Vec::new();
    loop {
        line.clear();
        let read = input
            .read_until(b'\n', &mut line)
            .map_err(|error| format!("读取报文头失败：{error}"))?;
        if read == 0 {
            return Ok(None);
        }
        while matches!(line.last(), Some(b'\n') | Some(b'\r')) {
            line.pop();
        }
        if line.is_empty() {
            break;
        }
        let text = String::from_utf8_lossy(&line).into_owned();
        let Some((key, value)) = text.split_once(':') else {
            continue;
        };
        if key.trim().eq_ignore_ascii_case("content-length") {
            match value.trim().parse::<usize>() {
                Ok(parsed) => length = Some(parsed),
                Err(_) => return Err("Content-Length 不是合法的整数".to_string()),
            }
        }
    }
    // 第二段：按声明的长度读正文。长度经过上限校验后才分配，坏头不会触发大块分配。
    let Some(length) = length else {
        return Ok(None);
    };
    if length > MAX_MESSAGE_BYTES {
        return Err(format!("Content-Length 超过上限（{MAX_MESSAGE_BYTES} 字节）"));
    }
    let mut payload = vec![0u8; length];
    if length > 0 {
        read_exact(input, &mut payload)?;
    }
    Ok(Some(String::from_utf8_lossy(&payload).into_owned()))
}

/// 读完正好 `buffer.len()` 个字节；读不满就是报文被截断。
fn read_exact<R: BufRead>(input: &mut R, buffer: &mut [u8]) -> Result<(), String> {
    let mut filled = 0;
    while filled < buffer.len() {
        let rest = buffer
            .get_mut(filled..)
            .ok_or_else(|| "报文读取偏移越界".to_string())?;
        let read = input
            .read(rest)
            .map_err(|error| format!("读取报文正文失败：{error}"))?;
        if read == 0 {
            return Err("报文被截断".to_string());
        }
        filled = filled.saturating_add(read);
    }
    Ok(())
}

/// 把无符号下标转成 JSON 整数；超过 `i64` 上限时钳到 `i64::MAX`，避免回绕成负数。
fn json_integer(value: usize) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

/// 把内部区间转成 LSP 的 `{"start":{…},"end":{…}}`。
fn range_json(range: Range) -> Json {
    Json::from_pairs([
        (
            "start",
            Json::from_pairs([
                ("line", Json::integer(json_integer(range.start.line))),
                ("character", Json::integer(json_integer(range.start.column))),
            ]),
        ),
        (
            "end",
            Json::from_pairs([
                ("line", Json::integer(json_integer(range.end.line))),
                ("character", Json::integer(json_integer(range.end.column))),
            ]),
        ),
    ])
}

/// 补全种类 → LSP 的 `CompletionItemKind`。
fn completion_kind(kind: &str) -> i64 {
    match kind {
        "keyword" => 14,
        "function" => 3,
        "enum" => 13,
        "file" => 17,
        _ => 7, // type / class
    }
}

/// 大纲符号种类 → LSP 的 `SymbolKind`。
fn symbol_kind(kind: &str) -> i64 {
    match kind {
        "directive" => 20, // Key
        "token" => 22,     // EnumMember
        _ => 12,           // Function
    }
}

/// 把 `file://` URI 转成本地路径的目录部分。
///
/// 只处理 `%include` 路径补全需要的那一档：去掉 `file://` 前缀、解 `%XX`、Windows
/// 下把 `/C:/dir` 还原成 `C:/dir`。非 `file:` 的 URI（`untitled:` 之类）返回空串——
/// 调用方拿到空串就当「不知道文档在哪」，退化成占位符候选。
fn uri_directory(uri: &str) -> String {
    let Some(rest) = uri.strip_prefix("file://") else {
        return String::new();
    };
    // 去掉可选的 authority（`file://host/path` 里的 host，正常是空的）。
    let path = if rest.starts_with('/') {
        rest
    } else {
        match rest.find('/') {
            Some(slash) => rest.get(slash..).unwrap_or(""),
            None => return String::new(),
        }
    };
    // 百分号解码按字节扫描；非 `%XX` 的字节原样拷贝，非法 UTF-8 由调用方容错处理。
    let bytes = path.as_bytes();
    let mut decoded: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'%' {
            if let (Some(&high_byte), Some(&low_byte)) = (
                bytes.get(index.saturating_add(1)),
                bytes.get(index.saturating_add(2)),
            ) {
                let hex = |byte: u8| -> Option<u8> {
                    match byte {
                        b'0'..=b'9' => Some(byte - b'0'),
                        b'a'..=b'f' => Some(byte - b'a' + 10),
                        b'A'..=b'F' => Some(byte - b'A' + 10),
                        _ => None,
                    }
                };
                if let (Some(high), Some(low)) = (hex(high_byte), hex(low_byte)) {
                    decoded.push(high * 16 + low);
                    index = index.saturating_add(3);
                    continue;
                }
            }
        }
        decoded.push(byte);
        index = index.saturating_add(1);
    }
    let mut decoded = String::from_utf8_lossy(&decoded).into_owned();
    // Windows 上 `/C:/dir` 的盘符前那个斜杠要去掉；UNC 的 `//server/share` 保持原样。
    let drive_path = decoded.as_bytes();
    if cfg!(windows)
        && decoded.len() >= 3
        && drive_path.first() == Some(&b'/')
        && drive_path.get(2) == Some(&b':')
    {
        decoded.remove(0);
    }
    match decoded.rfind(['/', '\\']) {
        Some(slash) => decoded.get(..slash).unwrap_or("").to_string(),
        None => String::new(),
    }
}

/// 把协议里的 UTF-16 行列转换成 UTF-8 字节偏移；落在代理对中间的位置视为非法。
fn edit_offset(text: &str, point: &Json, offset: &mut usize) -> bool {
    let line = point.get_integer("line", -1);
    let character = point.get_integer("character", -1);
    if line < 0 || character < 0 {
        return false;
    }
    // 第一段：按行号跳过前面的行；行号超过实际行数时直接判非法。
    let bytes = text.as_bytes();
    let mut index = 0usize;
    for _ in 0..line {
        let Some(rest) = text.get(index..) else {
            return false;
        };
        match rest.find('\n') {
            Some(newline) => index = index.saturating_add(newline).saturating_add(1),
            None => return false,
        }
    }
    // 第二段：逐字符累计 UTF-16 代码单元。停在代理对中间或行尾控制符上时返回 false，
    // 保证最终字节偏移一定是合法的 UTF-8 字符边界，供 `replace_range` 安全使用。
    let mut units: i64 = 0;
    while units < character && index < bytes.len() {
        let Some(&lead) = bytes.get(index) else {
            return false;
        };
        if lead == b'\r' || lead == b'\n' {
            return false;
        }
        let width = if lead < 0x80 {
            1
        } else if lead & 0xe0 == 0xc0 {
            2
        } else if lead & 0xf0 == 0xe0 {
            3
        } else {
            4
        };
        let columns = if width == 4 { 2 } else { 1 };
        if units.saturating_add(columns) > character || width > bytes.len().saturating_sub(index) {
            return false;
        }
        index = index.saturating_add(width);
        units = units.saturating_add(columns);
    }
    *offset = index;
    units == character
}

/// 一份已打开的文档。
struct Document {
    text: String,
    /// 客户端文档版本；旧客户端未提供时为 -1。
    version: i64,
    model: GrammarDocument,
}

/// `.gram` 语言服务器。
#[derive(Default)]
pub struct Server {
    documents: BTreeMap<String, Document>,
    shutdown: bool,
    exit_requested: bool,
    exit_code: i32,
}

impl Server {
    /// 造一台空服务器。
    pub fn new() -> Self {
        Self::default()
    }

    /// 是否已经收到 `exit`。
    pub fn exit_requested(&self) -> bool {
        self.exit_requested
    }

    /// 进程该用的退出码：收到 `shutdown` 之后再 `exit` 才是 0。
    pub fn exit_code(&self) -> i32 {
        self.exit_code
    }

    /// 处理一条 JSON-RPC 报文，返回要写回的报文（已经带 `Content-Length` 头）。
    ///
    /// 没有响应（通知、被忽略的请求）时返回空串。
    ///
    /// # Panics
    /// 对任意客户端报文都不 panic：解析失败回 `-32700`，未知方法回 `-32601`，
    /// 位置或区间非法时按通知静默或回空结果。
    pub fn handle_message(&mut self, payload: &str) -> String {
        // 第一段：解析 JSON-RPC 信封，区分请求（带 id）与通知（无 id）。
        let message = match Json::parse(payload) {
            Ok(message) => message,
            Err(error) => {
                let body = self.error(&Json::Null, -32700, &format!("JSON 解析失败：{error}"));
                return frame_message(&body.dump());
            }
        };
        let id = message.get("id");
        let method = message.get_string("method", "");
        let params = message.get("params");
        // JSON-RPC 里带 id 的才是请求（要回复），没有 id 的是通知（只处理、不回）。
        let is_request = !id.is_null();
        if method.is_empty() {
            return String::new();
        }

        // 第二段：不依赖已打开文档的方法（生命周期、文档同步、工作区符号索引）。
        match method.as_str() {
            "initialize" => {
                let mut types = Json::array();
                for name in SEMANTIC_TOKEN_TYPES {
                    types.push(Json::string(name));
                }
                let legend = Json::from_pairs([
                    ("tokenTypes", types),
                    ("tokenModifiers", Json::array()),
                ]);
                let semantic = Json::from_pairs([
                    ("legend", legend),
                    ("full", Json::boolean(true)),
                ]);
                let sync = Json::from_pairs([
                    ("openClose", Json::boolean(true)),
                    // 2 = 范围增量同步；客户端也能直接发全文变更。
                    ("change", Json::integer(2)),
                ]);
                let mut triggers = Json::array();
                for trigger in ["%", "<", " ", "$"] {
                    triggers.push(Json::string(trigger));
                }
                let completion = Json::from_pairs([("triggerCharacters", triggers)]);
                let capabilities = Json::from_pairs([
                    ("textDocumentSync", sync),
                    ("hoverProvider", Json::boolean(true)),
                    ("completionProvider", completion),
                    ("definitionProvider", Json::boolean(true)),
                    ("documentSymbolProvider", Json::boolean(true)),
                    ("semanticTokensProvider", semantic),
                    ("documentFormattingProvider", Json::boolean(true)),
                    ("codeActionProvider", Json::boolean(true)),
                ]);
                let info = Json::from_pairs([
                    ("name", Json::string(SERVER_NAME)),
                    ("version", Json::string(SERVER_VERSION)),
                ]);
                let result = Json::from_pairs([("capabilities", capabilities), ("serverInfo", info)]);
                return frame_message(&self.response(&id, result).dump());
            }
            "initialized" => return String::new(),
            "shutdown" => {
                self.shutdown = true;
                return frame_message(&self.response(&id, Json::Null).dump());
            }
            "exit" => {
                self.exit_requested = true;
                // 协议约定：先 shutdown 再 exit 才是正常退出（0）；跳过 shutdown 直接
                // exit 视为异常终止（1），让编辑器能察觉服务器不是被干净关掉的。
                self.exit_code = if self.shutdown { 0 } else { 1 };
                return String::new();
            }
            "$/cancelRequest" => return String::new(),
            "textDocument/didOpen" => {
                let document = params.get("textDocument");
                let uri = document.get_string("uri", "");
                let text = document.get_string("text", "");
                let version = document.get_integer("version", -1);
                let mut model = GrammarDocument::new();
                // 路径补全（`%include "…"`）要知道文档在哪；解不出来就留空。
                model.set_base_dir(uri_directory(&uri));
                model.set_text(text.clone());
                self.documents.insert(
                    uri.clone(),
                    Document {
                        text,
                        version,
                        model,
                    },
                );
                let diagnostics = self
                    .documents
                    .get(&uri)
                    .map(|doc| doc.model.diagnostics().to_vec())
                    .unwrap_or_default();
                let notification = self.publish_diagnostics(&uri, &diagnostics, "grammar");
                return frame_message(&notification.dump());
            }
            "textDocument/didChange" => {
                let document = params.get("textDocument");
                let uri = document.get_string("uri", "");
                let version = document.get_integer("version", -1);
                let Some(existing) = self.documents.get(&uri) else {
                    return String::new();
                };
                if version >= 0 && existing.version >= version {
                    return String::new();
                }
                let mut text = existing.text.clone();
                for change in params.get("contentChanges").items() {
                    // 全量变更直接换掉文本；增量变更把 UTF-16 行列换算成 UTF-8 偏移。
                    let range = change.get("range");
                    if range.is_null() {
                        text = change.get_string("text", "");
                        continue;
                    }
                    let mut start = 0usize;
                    let mut end = 0usize;
                    if !edit_offset(&text, &range.get("start"), &mut start)
                        || !edit_offset(&text, &range.get("end"), &mut end)
                        || end < start
                        || text.get(start..end).is_none()
                    {
                        return String::new();
                    }
                    let replacement = change.get_string("text", "");
                    // 两个偏移都来自合法 UTF-8 字符边界，且落在 `start <= end` 范围内。
                    text.replace_range(start..end, &replacement);
                }
                if let Some(doc) = self.documents.get_mut(&uri) {
                    doc.text = text.clone();
                    doc.version = version;
                    doc.model.set_text(text);
                }
                let diagnostics = self
                    .documents
                    .get(&uri)
                    .map(|doc| doc.model.diagnostics().to_vec())
                    .unwrap_or_default();
                let notification = self.publish_diagnostics(&uri, &diagnostics, "grammar");
                return frame_message(&notification.dump());
            }
            "textDocument/didClose" => {
                let uri = params.get("textDocument").get_string("uri", "");
                let version = self.documents.get(&uri).map(|doc| doc.version);
                self.documents.remove(&uri);
                let mut notification = self.publish_diagnostics(&uri, &[], "grammar");
                if let Some(version) = version {
                    if version >= 0 {
                        let mut new_params = notification.get("params");
                        new_params.set("version", Json::integer(version));
                        notification.set("params", new_params);
                    }
                }
                return frame_message(&notification.dump());
            }
            // 编辑器工作区索引只建立文法符号模型，不读磁盘、不改已打开的文档。
            "hareparse/symbolIndex" => {
                let mut text = params.get_string("text", "");
                if let Some(stripped) = text.strip_prefix('\u{feff}') {
                    text = stripped.to_string();
                }
                let mut model = GrammarDocument::new();
                model.set_text(text);
                let mut occurrences = Json::array();
                for item in model.occurrences() {
                    occurrences.push(Json::from_pairs([
                        ("name", Json::string(item.name)),
                        ("range", range_json(item.range)),
                        ("declaration", Json::boolean(item.declaration)),
                        ("priority", Json::boolean(item.priority)),
                        ("kind", Json::string(item.kind)),
                    ]));
                }
                let mut includes = Json::array();
                for path in model.include_paths() {
                    includes.push(Json::string(path));
                }
                let mut code = Json::array();
                for block in model.embedded_code() {
                    code.push(Json::string(block));
                }
                let incomplete = model
                    .diagnostics()
                    .iter()
                    .any(|diagnostic| diagnostic.code.starts_with("unterminated-"));
                let result = Json::from_pairs([
                    ("incomplete", Json::boolean(incomplete)),
                    ("occurrences", occurrences),
                    ("includes", includes),
                    ("code", code),
                ]);
                return frame_message(&self.response(&id, result).dump());
            }
            _ => {}
        }

        // 第三段：先识别文档级方法，未知方法直接回 -32601（或静默），
        // 避免没有 params.textDocument 时被后面的「未打开文档」误判为 -32602。
        if !DOCUMENT_METHODS.contains(&method.as_str()) {
            return if is_request {
                let body = self.error(&id, -32601, &format!("未实现的方法：{method}"));
                frame_message(&body.dump())
            } else {
                String::new()
            };
        }
        // 其余方法都要按 `textDocument.uri` 找已打开的文档；
        // 行列先钳到非负 usize，越界的行列在分析层只会落空，不会引发算术下溢。
        let uri = params.get("textDocument").get_string("uri", "");
        if !self.documents.contains_key(&uri) {
            return if is_request {
                let body = self.error(&id, -32602, "未打开的文本文档");
                frame_message(&body.dump())
            } else {
                String::new()
            };
        }
        let position_json = params.get("position");
        let position = Position::new(
            usize::try_from(position_json.get_integer("line", 0)).unwrap_or(0),
            usize::try_from(position_json.get_integer("character", 0)).unwrap_or(0),
        );

        // 第四段：文档级请求；末尾的未知分支只作兜底防御。
        match method.as_str() {
            "textDocument/hover" => {
                let Some(doc) = self.documents.get(&uri) else {
                    return String::new();
                };
                let hover = doc.model.hover(position);
                if !hover.found {
                    return frame_message(&self.response(&id, Json::Null).dump());
                }
                let contents = Json::from_pairs([
                    ("kind", Json::string("markdown")),
                    ("value", Json::string(hover.markdown)),
                ]);
                let result = Json::from_pairs([
                    ("contents", contents),
                    ("range", range_json(hover.range)),
                ]);
                frame_message(&self.response(&id, result).dump())
            }
            "textDocument/completion" => {
                let Some(doc) = self.documents.get(&uri) else {
                    return String::new();
                };
                let mut items = Json::array();
                for item in doc.model.completion(position) {
                    items.push(Json::from_pairs([
                        ("label", Json::string(item.label)),
                        ("kind", Json::integer(completion_kind(&item.kind))),
                        ("detail", Json::string(item.detail)),
                        ("insertText", Json::string(item.insert_text)),
                    ]));
                }
                let result = Json::from_pairs([
                    ("isIncomplete", Json::boolean(false)),
                    ("items", items),
                ]);
                frame_message(&self.response(&id, result).dump())
            }
            "textDocument/definition" => {
                let Some(doc) = self.documents.get(&uri) else {
                    return String::new();
                };
                let mut locations = Json::array();
                for range in doc.model.definition(position) {
                    locations.push(Json::from_pairs([
                        ("uri", Json::string(uri.clone())),
                        ("range", range_json(range)),
                    ]));
                }
                frame_message(&self.response(&id, locations).dump())
            }
            "textDocument/documentSymbol" => {
                let Some(doc) = self.documents.get(&uri) else {
                    return String::new();
                };
                let mut symbols = Json::array();
                for symbol in doc.model.symbols() {
                    symbols.push(Json::from_pairs([
                        ("name", Json::string(symbol.name)),
                        ("kind", Json::integer(symbol_kind(&symbol.kind))),
                        ("detail", Json::string(symbol.detail)),
                        ("range", range_json(symbol.range)),
                        ("selectionRange", range_json(symbol.range)),
                    ]));
                }
                frame_message(&self.response(&id, symbols).dump())
            }
            "textDocument/semanticTokens/full" => {
                let Some(doc) = self.documents.get(&uri) else {
                    return String::new();
                };
                // 编码：deltaLine、deltaStart、length、tokenType、tokenModifiers。
                let mut data = Json::array();
                let mut last_line = 0usize;
                let mut last_column = 0usize;
                for token in doc.model.semantic_tokens() {
                    let type_index = SEMANTIC_TOKEN_TYPES
                        .iter()
                        .position(|name| *name == token.type_name)
                        .unwrap_or(0);
                    let delta_line = token.range.start.line.saturating_sub(last_line);
                    let delta_start = if delta_line == 0 {
                        token.range.start.column.saturating_sub(last_column)
                    } else {
                        token.range.start.column
                    };
                    // 区间反转或跨行时长度按 0 跳过，绝不直接做可能下溢的减法。
                    let length = if token.range.start.line == token.range.end.line {
                        token.range.end.column.saturating_sub(token.range.start.column)
                    } else {
                        0
                    };
                    if length == 0 {
                        continue;
                    }
                    data.push(Json::integer(json_integer(delta_line)));
                    data.push(Json::integer(json_integer(delta_start)));
                    data.push(Json::integer(json_integer(length)));
                    data.push(Json::integer(json_integer(type_index)));
                    data.push(Json::integer(0));
                    last_line = token.range.start.line;
                    last_column = token.range.start.column;
                }
                let result = Json::from_pairs([("data", data)]);
                frame_message(&self.response(&id, result).dump())
            }
            "textDocument/formatting" => {
                let Some(doc) = self.documents.get(&uri) else {
                    return String::new();
                };
                let formatted = doc.model.format();
                let mut edits = Json::array();
                if formatted != doc.text {
                    let lines = doc.text.matches('\n').count().saturating_add(1);
                    let whole = Range::new(Position::new(0, 0), Position::new(lines, 0));
                    edits.push(Json::from_pairs([
                        ("range", range_json(whole)),
                        ("newText", Json::string(formatted)),
                    ]));
                }
                frame_message(&self.response(&id, edits).dump())
            }
            "textDocument/codeAction" => {
                let Some(doc) = self.documents.get(&uri) else {
                    return String::new();
                };
                let mut actions = Json::array();
                for action in doc.model.code_actions() {
                    let mut edits = Json::array();
                    edits.push(Json::from_pairs([
                        ("range", range_json(action.edit.range)),
                        ("newText", Json::string(action.edit.new_text)),
                    ]));
                    let mut changes = Json::object();
                    changes.set(&uri, edits);
                    let workspace_edit = Json::from_pairs([("changes", changes)]);
                    actions.push(Json::from_pairs([
                        ("title", Json::string(action.title)),
                        ("kind", Json::string(action.kind)),
                        ("edit", workspace_edit),
                    ]));
                }
                frame_message(&self.response(&id, actions).dump())
            }
            _ => {
                if is_request {
                    let body = self.error(&id, -32601, &format!("未实现的方法：{method}"));
                    return frame_message(&body.dump());
                }
                String::new()
            }
        }
    }

    /// 直接校验一份文法文本（`--check` 与测试用）。
    pub fn check_text(text: &str, path: &str) -> String {
        GrammarDocument::check_text(text, path)
    }

    /// 造一条 JSON-RPC 成功响应。
    fn response(&self, id: &Json, result: Json) -> Json {
        Json::from_pairs([
            ("jsonrpc", Json::string("2.0")),
            ("id", id.clone()),
            ("result", result),
        ])
    }

    /// 造一条 JSON-RPC 错误响应。
    ///
    /// 用 JSON-RPC 标准码（-32700 解析失败、-32601 方法不存在、-32602 参数不合法）。
    fn error(&self, id: &Json, code: i64, message: &str) -> Json {
        Json::from_pairs([
            ("jsonrpc", Json::string("2.0")),
            ("id", id.clone()),
            (
                "error",
                Json::from_pairs([
                    ("code", Json::integer(code)),
                    ("message", Json::string(message)),
                ]),
            ),
        ])
    }

    /// 造一条 `textDocument/publishDiagnostics` 通知。
    fn publish_diagnostics(
        &self,
        uri: &str,
        diagnostics: &[Diagnostic],
        source: &str,
    ) -> Json {
        let mut items = Json::array();
        for diagnostic in diagnostics {
            items.push(Json::from_pairs([
                ("range", range_json(diagnostic.range)),
                ("severity", Json::integer(diagnostic.severity as i64)),
                ("code", Json::string(diagnostic.code.clone())),
                ("source", Json::string(source)),
                ("message", Json::string(diagnostic.message.clone())),
            ]));
        }
        let mut params = Json::from_pairs([("uri", Json::string(uri))]);
        if let Some(version) = self.documents.get(uri).map(|doc| doc.version) {
            if version >= 0 {
                params.set("version", Json::integer(version));
            }
        }
        params.set("diagnostics", items);
        Json::from_pairs([
            ("jsonrpc", Json::string("2.0")),
            ("method", Json::string("textDocument/publishDiagnostics")),
            ("params", params),
        ])
    }
}

/// 标准输入输出上的服务器主循环。
///
/// Windows 上不需要把 stdio 切成二进制模式：Rust 的 `std::io` 本来就不做 CRLF
/// 转换（那是 C 的 `FILE*` 干的），`Content-Length` 帧可以原样进出。
pub fn run_stdio<R: BufRead, O: Write, L: Write>(
    server: &mut Server,
    input: &mut R,
    output: &mut O,
    log: &mut L,
) -> i32 {
    // 串行主循环：读一帧、算一条、写回一帧。读帧失败只记日志并退出，
    // 不把异常帧继续喂给请求分派；收到 `exit` 后同样跳出。
    loop {
        match read_message(input) {
            Ok(Some(payload)) => {
                let response = server.handle_message(&payload);
                if !response.is_empty() {
                    let _ = output.write_all(response.as_bytes());
                    let _ = output.flush();
                }
                if server.exit_requested() {
                    break;
                }
            }
            Ok(None) => break,
            Err(error) => {
                let _ = writeln!(log, "读取 LSP 消息失败：{error}");
                break;
            }
        }
    }
    server.exit_code()
}

/// 命令行帮助（`HareParse lsp --help`）。
fn print_help() {
    println!(
        "HareParse-lsp {SERVER_VERSION} —— `.gram` 文法语言服务器\n\
         \n\
         用法：\n  \
         HareParse lsp --stdio            在标准输入输出上跑 LSP（编辑器默认用法）\n  \
         HareParse lsp --check FILE...    直接校验文法，输出 FILE:行:列: 级别: 消息\n  \
         HareParse lsp --version          版本\n  \
         HareParse lsp --help             本帮助\n\
         \n\
         能力：诊断、悬停、补全、跳转定义、文档大纲、语义高亮、保守格式化、快速修复。\n"
    );
}

/// 读整个文件并去掉 UTF-8 BOM。
fn read_whole_file(path: &str) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    Some(match text.strip_prefix('\u{feff}') {
        Some(stripped) => stripped.to_string(),
        None => text,
    })
}

/// 命令行入口：`--stdio` / `--check FILE...` / `--version` / `--help`。
///
/// `arguments` 是**去掉** `HareParse lsp` 之后的参数。
///
/// 返回进程退出码：正常为零；`--check` 有 error 为一；参数错误为二。
pub fn run_command_line(arguments: &[String]) -> i32 {
    let mut mode = "--stdio";
    let mut files: Vec<&str> = Vec::new();
    for argument in arguments {
        match argument.as_str() {
            "--help" | "-h" => {
                print_help();
                return 0;
            }
            "--version" | "-v" => {
                println!("HareParse-lsp {SERVER_VERSION}");
                return 0;
            }
            "--check" => mode = "--check",
            "--stdio" => mode = "--stdio",
            other => files.push(other),
        }
    }
    if mode == "--check" {
        if files.is_empty() {
            eprintln!("用法：HareParse lsp --check FILE...");
            return 2;
        }
        let mut errors = 0;
        for file in files {
            let Some(text) = read_whole_file(file) else {
                println!("{file}: error: 无法读取文件");
                errors += 1;
                continue;
            };
            let report = Server::check_text(&text, file);
            print!("{report}");
            if report.contains(": error:") {
                errors += 1;
            }
        }
        return if errors == 0 { 0 } else { 1 };
    }
    let mut server = Server::new();
    let stdin = std::io::stdin();
    let mut input = std::io::BufReader::new(stdin.lock());
    let stdout = std::io::stdout();
    let mut output = stdout.lock();
    let stderr = std::io::stderr();
    let mut log = stderr.lock();
    run_stdio(&mut server, &mut input, &mut output, &mut log)
}

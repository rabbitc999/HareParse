'use strict';

/**
 * Token / 语法树预览运行器。
 *
 * 只使用 Node 内置库：让 HareParse 生成隔离的 Rust 词法器与解析器工程，
 * 用生成期 DFA 取 Token 流，再用一段小型 Rust 驱动把语法树转成 JSON。
 * Rust 产物零外部依赖，因此预览可以在离线环境里跑。
 */

const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

const engine = require('./hareParse');

const SUPPORTED_MODES = new Set(['lalr', 'lr1', 'ielr', 'glr']);

const PARSER_DRIVER = String.raw`#![allow(dead_code, non_snake_case, unused_variables, unused_mut)]
#![allow(unused_imports, unused_assignments)]
mod parser;
mod token;
use parser::*;
use token::Token;

fn json_escape(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c < ' ' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

fn tree_json(node: &Tree) -> String {
    let (line, column) = match node.location() {
        Some(loc) => (loc.line, loc.column),
        None => (0, 0),
    };
    let children: Vec<String> = node.children.iter().map(tree_json).collect();
    format!(
        "{{\"name\":\"{}\",\"text\":\"{}\",\"line\":{},\"column\":{},\"children\":[{}]}}",
        json_escape(&node.name), json_escape(&node.text), line, column, children.join(",")
    )
}

fn main() {
    let mut text = String::new();
    let _ = std::io::Read::read_to_string(&mut std::io::stdin(), &mut text);
    let mut engine = Parser::new();
    let mut ok = true;
    let mut trees: Vec<String> = Vec::new();
    __PARSE_BRANCH__
    let errors: Vec<String> = engine.errors().iter()
        .map(|item| format!("\"{}\"", json_escape(&item.message)))
        .collect();
    println!(
        "{{\"ok\":{},\"tokens\":[],\"trees\":[{}],\"errors\":[{}]}}",
        ok, trees.join(","), errors.join(",")
    );
}
`;

/**
 * 解析 Rust 词法器 demo 的输出行。
 *
 * @param {string} output demo 的 stdout。
 * @returns {Array<object>} Token 列表。
 */
function parseLexerOutput(output) {
  const tokens = [];
  for (const line of output.split(/\r?\n/)) {
    const match = /^(\S+)\s+"(.*)"\s+(\d+):(\d+)\s*$/.exec(line);
    if (!match) continue;
    tokens.push({
      type: match[1],
      text: match[2],
      line: Number(match[3]),
      column: Number(match[4]),
    });
  }
  return tokens;
}

/**
 * 运行一次解析预览。
 *
 * @param {string} hareParse HareParse 路径。
 * @param {{grammarFile: string, input: string, mode: string}} options 参数。
 * @returns {Promise<{ok: boolean, tokens: Array<object>, trees: Array<object>,
 *                    errors: string[], output: string}>}
 */
async function runPreview(hareParse, options) {
  const mode = SUPPORTED_MODES.has(options.mode) ? options.mode : 'ielr';
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'hareparse-vscode-preview-'));
  const lexerDir = path.join(root, 'lexer');
  const parserDir = path.join(root, 'parser');

  /**
   * 构造一个失败结果。
   */
  const fail = (message, detail) => ({
    ok: false,
    tokens: [],
    trees: [],
    errors: [`${message}${detail ? `：${detail}` : ''}`],
    output: detail || '',
  });

  try {
    const lexer = await engine.generate(hareParse, {
      grammarFile: options.grammarFile,
      outputDir: lexerDir,
      mode: 'lex',
      lang: 'rust',
      syntaxOnly: true,
    });
    if (lexer.code !== 0) return fail('生成预览词法器失败', lexer.output);

    const parser = await engine.generate(hareParse, {
      grammarFile: options.grammarFile,
      outputDir: parserDir,
      mode,
      lang: 'rust',
      syntaxOnly: true,
    });
    if (parser.code !== 0) return fail('生成预览解析器失败', parser.output);

    const parseBranch = mode === 'glr'
      ? `ok = engine.run_glr_tree(&text).is_ok();
    if ok {
        for index in 0..engine.glr_result_count() {
            if let Some(tree) = engine.glr_tree(index) {
                trees.push(tree_json(tree));
            }
        }
    }`
      : `match engine.parse_tree(&text) {
        Ok(tree) => trees.push(tree_json(&tree)),
        Err(_) => ok = false,
    }`;
    const driver = path.join(parserDir, 'src', 'main.rs');
    fs.writeFileSync(driver, PARSER_DRIVER.replace('__PARSE_BRANCH__', parseBranch), 'utf8');

    const lexResult = await engine.runProcess('cargo', ['run', '--quiet'], {
      cwd: lexerDir, timeoutMs: 180000, input: options.input || '',
    });
    if (lexResult.code !== 0) return fail('运行预览词法器失败', lexResult.output);

    const parseResult = await engine.runProcess('cargo', ['run', '--quiet'], {
      cwd: parserDir, timeoutMs: 180000, input: options.input || '',
    });
    if (parseResult.code !== 0) return fail('运行预览解析器失败', parseResult.output);

    let parsed;
    try {
      parsed = JSON.parse(parseResult.output.trim().split(/\r?\n/).pop() || '');
    } catch (error) {
      return fail('预览结果不是有效 JSON', `${error.message}\n${parseResult.output}`);
    }

    return {
      ok: !!parsed.ok,
      tokens: parseLexerOutput(lexResult.output),
      trees: Array.isArray(parsed.trees) ? parsed.trees : [],
      errors: Array.isArray(parsed.errors) ? parsed.errors.map(String) : [],
      output: [lexer.output, parser.output].filter(Boolean).join('\n'),
    };
  } catch (error) {
    return fail('预览失败', error.message);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
}

module.exports = {
  SUPPORTED_MODES,
  runPreview,
};

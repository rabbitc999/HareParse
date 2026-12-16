//! C++ 版 `printUsage` 的中文正文（由 `tools/legacy/embed_usage.py` 生成，勿手改）。
//!
//! 与 C++ 版逐字一致；`@@PROGRAM@@` 是程序名占位（对应 C++ 里的 `program`），
//! 打印时用实际程序名替换。重新生成需要一个 v1.4.x 检出：
//! `HAREPARSE_CPP_ROOT=<旧检出> python tools/legacy/embed_usage.py`。

/// 中文用法正文（`@@PROGRAM@@` 为程序名占位）。
pub const HELP_BODY_ZH: &str = r#"用法：@@PROGRAM@@ [文法文件] [选项]
       @@PROGRAM@@ clear --out-dir 目录
       文法文件可以直接写在命令行上（等价于 --grammar-file 文件）：
         @@PROGRAM@@ example/calculator/calc.gram --out-dir /tmp/calc --lang c
       不写文法文件时从标准输入读（管线里最常见：cat x.gram | @@PROGRAM@@ --lang python）
  --out-dir 目录        输出目录（默认 . 当前目录）
  --grammar-file 文件   文法文件（与位置参数等价，二者只能给一个）
  --report 文件         把文法分析报告另存为 UTF-8 文本
  --full-report         RESULT.md 里带上完整分析报告：默认是简化版，写到
                        「未消解冲突」就收尾，省略末尾的「## 文法分析报告」
                        （那一节的正文随时可以用 --report 文件单独导出）
  --mode {lex,ll0,ll1,llk,lr0,slr,slrk,lalr,lalrk,lr1,lrk,ielr,glr,earley,cyk,dd} 生成模式（默认 ielr）
                        文法没写 %mode 时用它。lr0 / lr1 算规范 LR(0) / LR(1)
                        自动机与分析表，不用任何开关就能用，未消解冲突
                        只报不中止；dd 是带回溯的递归下降（不建表，
                        直接照文法生成每个非终结符的解析函数）
                        clear 是维护模式：不读取文法，只删除 --out-dir
                        内产物清单登记的生成文件；等价于位置子命令 clear
  --lookahead K         llk / lrk / slrk / lalrk 的展望长度（默认 2）；
                        可用 %lookahead 指定。上限取决于终结符数和 64 位编码。
  --lang {c,cpp17,cpp,python,rust,report}  目标语言（默认 cpp17；
                        也可用 %lang 指定；cpp 是 cpp17 的简写）
                        python 产物是 parser.py + main.py（类名可用
                        %class / --class 改），不需要编译
                        rust 产物是 Cargo 工程（src/parser.rs +
                        src/token.rs + src/main.rs），只用标准库，
                        crate 名可用 %package 改（cargo run）
                        report 档不生成代码：只把分析报告（report.txt）
                        与 RESULT.md 导出到 --out-dir
  --namespace NAME      C++17 产物的命名空间名与文件名前缀（也可用
                        %namespace 指定；命令行优先）。NAME 取
                        [A-Za-z_][A-Za-z0-9_]*、不能是 C++ 关键字；
                        不传或传空串 = 命名空间 Parser、文件名不带前缀
  --naming-style {legacy,snake_case} C/C++ 命名风格（覆盖 %naming_style，默认 legacy）
  --lexer {std,dfa,vm} 词法引擎（也可用 %lexer 指定；命令行优先）。
                        std（缺省）用各目标自带的正则库（C++17 std::regex /
                        Python re / Rust regex）；dfa 把等价 ASCII 子集编译
                        成生成期 DFA 表，不兼容的规则整份回退标准库；
                        vm 只对 C++17 有意义，Rust / Python 会回退 std。
  --prefix NAME        C99 产物的公开符号前缀（也可用 %prefix 指定；
                        命令行优先；不能以 Parser/PARSER 开头）
  --class NAME          Python 产物的解析器类名（也可用 %class 指定；
                        命令行优先）。NAME 取 [A-Za-z_][A-Za-z0-9_]*、
                        不能是 Python 关键字；不传 = 类名 Parser
  --teach / --no-teach  教学模式开关（也可用 %teach 指定；默认关闭）
                        开启后 slr / lalr / ielr 的未消解冲突不再中止生成，
                        报告多出 [教学提示] 与 [教学对照]
  --mermaid / --no-mermaid  生成 Mermaid 状态机图示（也可用 %mermaid 指定；
                        默认关闭），写进产物的 mermaid/ 目录；与教学模式无关
  --build-files / --no-build-files  是否导出工程构建文件（也可用 %build_files
                        指定；默认打开）。关闭时只写目标语言源码与 RESULT.md，
                        CMakeLists / Makefile / Cargo.toml 留给用户自己写
                        （命令行优先）
  --define NAME[=VALUE] 条件编译变量（%if 用）：NAME 等价 NAME=1；
                        0/false/no/off 为假（大小写不敏感），其余非空为真；
                        可重复，同名后传覆盖先传
  --incremental        复用持久化二进制分析缓存，加速重复生成
  --cache-dir DIR      指定缓存目录并启用增量生成
  --rebuild            忽略旧缓存，重新分析并更新缓存
  --no-incremental     关闭分析缓存
  --check              在内存中完成生成校验并打印正则报告，不写出产物
  --strict-regex       拒绝未证明共享语义的原生正则（别名 --strict）
  --syntax-only        预览生成：强制启用语法树，忽略语义动作、用户代码与
                        目标语言专属类型；用于 Token / 语法树可视化
  --preprocess-only     [调试] 只跑 %if 条件编译预处理，打印处理后的文本
                        与行号映射，不生成产物
  --dump-sections       [调试] 只打印收集到的 %epilogue / %main 段（含行号），
                        不生成产物
  --dump-lr-automaton   打印 LR(0) / SLR(1) / LALR(1) / LR(1) / IELR(1)
                        状态、项集与转移
  --dump-slr-tables     打印 ACTION / GOTO 表
  --dump-mermaid        打印 Mermaid 状态机图（文法 LR 自动机与词法 DFA）
  -h, --help            显示本帮助
  --ui-lang zh|en|auto   显示语言；默认自动检测，与 --lang 目标语言独立
  lsp [--stdio|--check FILE...]  内嵌的 `.gram` 语言服务器（编辑器用法；
                        诊断 / 悬停 / 补全 / 跳转 / 大纲 / 高亮 / 格式化 /
                        快速修复，另含 hareparse/symbolIndex 供工作区重命名）
  man [目标] [--json]   内嵌手册：列出文档页、文法指令、生成模式、目标语言
                        与示例；`man <页>` 显示正文，`man --search <文本>` 搜
                        关键词，`man --help` 看全部用法（--lang 选正文语言）
  zip [out FILE.zip]    调用 Python 3.11+ 发布脚本打包当前可执行文件

文法指令（%token / %define / %mode / %if …，含 %token NAME include "csv"
这种从 CSV 追加字面量别名的写法）见 doc/07-grammar-usage.md 与 doc/05-grammar.md。
"#;

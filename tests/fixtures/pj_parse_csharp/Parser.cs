/* Parser.cs —— IELR(1) 解析器（C# 产物）
 *
 * 由 HareParse 自动生成，请勿手工修改。
 *
 * 目标语言是 C#（只用标准库，没有第三方依赖）：
 *   - 语义动作按 C# 表达式翻译：`$$` 写 `result.value`，`$1` 读
 *     `values[0]`（LR 归约）/ `values[1]`（LL 展开），与 Python 一致；
 *   - 语义值类型由 `%value_type` / `%union` 决定（`%union` 会生成一个带成员
 *     字段的 `ParserValue` 类），两者都没写时是 `object`；
 *   - `%code … %endcode` / `%code … %endcode` 的正文插在本文件 namespace 之后、
 *     类之前（文件级；里面请写 C# 类）；
 *   - `%class_body` … `%endbody` 的正文插在解析器类内部；`%epilogue` 贴到
 *     本文件末尾；`%main` 替换 Program.cs 的演示体；
 *   - 没有 `%destructor`（C# 的语义值由 GC 回收）；
 *   - 类型名首字母大写（Parser / Token / Tree），公开方法统一为
 *     runText / errors / lastError / result。
 *
 * 典型用法：
 *
 *     Parser engine = new Parser();
 *     int status = engine.runText("1+2*3");
 *     if (status == Parser.STATUS_OK) {
 *         System.Console.WriteLine(engine.result());
 *     } else {
 *         System.Console.WriteLine(engine.lastError());
 *     }
 */
using System.Text;
using System.Collections.Generic;
using System.Text.RegularExpressions;

namespace Demo;



public class Parser
{
    // ============================================================
    // 状态码 / 容量常量（数值与 C / C++17 / Python 产物一致）
    // ============================================================

    public const int STATUS_OK = 0;
    public const int STATUS_ERR_STACK = -20;
    public const int STATUS_ERR_SYNTAX = -21;
    public const int STATUS_ERR_LEXER = -22;
    public const int STATUS_ERR_DUPLICATE = -23;
    public const int STATUS_ERR_UNDEFINED = -24;
    public const int STATUS_ERR_SYSTEM = -25;
    public const int STATUS_ERR_EXPECTED = -26;
    public const int STATUS_ERR_UNEXPECTED_EOF = -27;
    public const int STATUS_ERR_LEX_UNTERMINATED = -28;
    public const int STATUS_ERR_LEX_CHAR = -29;

    /** 分析栈最大深度（`%max_stack_depth`），0 表示不限。 */
    public const int MAX_STACK_DEPTH = 0;
    /** 一次解析最多记录多少条错误（`%max_errors`）。 */
    public const int MAX_ERRORS = 8;
    /** 恢复成功后要连续移进多少个真实 Token 才退出错误状态。 */
    public const int ERROR_RECOVERY_TOKENS = 3;
    /** 语义动作里 `$1..$n` 的槽位个数。 */
    public const int VALUE_SLOTS = 6;

    private const int MAX_EXPECTED = 8;
    private const int INVALID_STATE = 0xFFFF;
    private const int INVALID_INDEX = 0xFFFF;
    private const int ACCEPT_ACTION = 2147483647;
    /** `_lexNextRaw` 的内部哨兵：%commit 命中（吃掉原文后继续取 Token）。 */
    private const int _LEX_COMMIT_CONSUMED = 1;

    // Token 类型别名（常量表在 Token.cs 里）
    private const int TOKEN_INVALID = Token.TOKEN_INVALID;
    private const int TOKEN_END = Token.TOKEN_END;
    private const int TOKEN_STRING = Token.TOKEN_STRING;
    private const int TOKEN_NUMBER = Token.TOKEN_NUMBER;
    private const int TOKEN_VARIABLE = Token.TOKEN_VARIABLE;

    // Token 个数（含 END）/ 非终结符个数 / 起始非终结符编号。
    private const int _TERMINAL_COUNT = 6;
    private const int _NONTERM_COUNT = 3;
    private const int _START_ID = 0;
    private const int _STATE_COUNT = 6;
    private const int _LOOKAHEAD_K = 1;
    private const int _LOOKAHEAD_COLUMN_COUNT = 0;
    private const int _MAX_PATH_DEPTH = 64;
    private const int _MAX_PATH_VISITS = 200000;
    // 每一行「期望的 Token」：语法错误时用来填 expected。
    private static readonly int[][] _EXPECTED = {
        new int[] {3},
        new int[] {5},
        new int[] {4, 5},
        new int[] {4, 5},
        new int[] {3},
        new int[] {4, 5},
    };
    // 期望集为空时的兜底说明（LL 说「产生式」、LR 说「动作」）。
    private const string _EXPECTED_FALLBACK = "该状态下无可用动作";


    // 固定字面量词法规则（按长度降序；第 4 张表说明该字面量以
    // 空白 / \b 通配开头，跳空白时要先看它能不能命中）。
    private static readonly string[] _LEX_RULES_TEXT = {
        "123",
        "+",
    };
    private static readonly int[] _LEX_RULES_TYPE = {
        3,
        4,
    };
    private static readonly int[] _LEX_RULES_LENGTH = {
        3,
        1,
    };
    private static readonly int[] _LEX_RULES_BLANK = {
        0,
        0,
    };
    // 词法声明序（%commit 与 Token 同长度时比较「谁先声明」）。
    private static readonly int[] _LEX_RULES_ORDER = {
        0,
        1,
    };
    // 取 Token 前跳过的空白字符（%space；空串表示一个都不跳过）。
    private const string _LEX_SKIP_CHARS = " \t\n\u000b\u000c\r";
    // %token regex 声明的 Token：与固定字面量一起做最长匹配，
    // 同长度时字面量优先（关键字不会被正则吃掉）。
    private static readonly Regex[] _REGEX_RE_LIST = {
    };
    private static readonly int[] _REGEX_TYPES = {
    };
    private static readonly int[] _REGEX_ORDERS = {
    };
    // %identifier 声明的标识符正则（命中关键字时换成关键字 Token）；
    // 没写 %identifier 时是 null，词法器退回内建的标识符规则。
    private static readonly Regex _IDENTIFIER_RE = null;
    // %commit 声明的片段：与 %token 一起做最长匹配；
    // 同长度时按声明序，先声明优先（skip 命中直接丢掉）。
    private static readonly Regex[] _COMMIT_RE_LIST = {
    };
    private static readonly string[] _COMMIT_TYPES = {
    };
    /** %commit/%trivia 类型到显示别名的映射。 */
    private static readonly Dictionary<string, string> COMMIT_ALIASES = new Dictionary<string, string>
    {
    };
    private static readonly bool[] _COMMIT_SKIPS = {
    };
    private static readonly int[] _COMMIT_ORDERS = {
    };

    // ---------- 分析表 ----------
    // ACTION：0 出错，>0 移进到 action-1，<0 归约 -action-1；
    // GOTO：INVALID_STATE 出错。
    private static readonly int[][] _ACTION = {
        new int[] {0, 0, 0, 4, 0, 0},
        new int[] {0, 0, 0, 0, 0, 2147483647},
        new int[] {0, 0, 0, 0, 5, -4},
        new int[] {0, 0, 0, 0, -3, -3},
        new int[] {0, 0, 0, 6, 0, 0},
        new int[] {0, 0, 0, 0, -2, -2},
    };
    private static readonly int[][] _GOTO = {
        new int[] {65535, 2, 1},
        new int[] {65535, 65535, 65535},
        new int[] {65535, 65535, 65535},
        new int[] {65535, 65535, 65535},
        new int[] {65535, 65535, 65535},
        new int[] {65535, 65535, 65535},
    };
    // k = 1：没有第二层（占位让常量始终存在）。
    private static readonly int[][] _REDUCE = new int[0][];
    private static readonly long[] _LOOKAHEAD_CODE = new long[0];
    private static readonly int[] _LOOKAHEAD_COLUMN = new int[0];
    private static readonly int[] _PRODUCTION_LENGTH = {1, 3, 1, 1};
    private static readonly int[] _PRODUCTION_LHS = {0, 1, 1, 2};

    // %sync 声明的同步 Token / error 伪终结符。
    private static readonly int[] _SYNC_TOKENS = {};
    private const bool _HAS_ERROR_TOKEN = false;
    private const int _ERROR_TOKEN_ID = 0;

    // 非终结符名表（%tree 建内部分支节点用）。
    private static readonly string[] _TREE_NONTERM_NAMES = {
        "__ielr_start",
        "a",
        "s",
    };


    /** 取状态码的名字（如 "Ok" / "ErrSyntax"）。 */
    public static string statusName(int status)
    {
        switch (status)
        {
        case STATUS_OK: return "Ok";
        case STATUS_ERR_STACK: return "ErrStack";
        case STATUS_ERR_SYNTAX: return "ErrSyntax";
        case STATUS_ERR_LEXER: return "ErrLexer";
        case STATUS_ERR_DUPLICATE: return "ErrDuplicate";
        case STATUS_ERR_UNDEFINED: return "ErrUndefined";
        case STATUS_ERR_SYSTEM: return "ErrSystem";
        default: return "Unknown";
        }
    }

    // ============================================================
    // 解析错误 / 语法树
    // ============================================================

    /** 一条解析错误：一次解析可以累积多条（错误恢复时）。 */
    public class ParserError
    {
        /** 错误码（STATUS_* 或细分码）。 */
        public int code;
        /** 行号（1 起）。 */
        public int line;
        /** 列号（1 起）。 */
        public int column;
        /** 说明文本。 */
        public string message;
        /** 实际看到的 Token 类型（语法错误时有内容）。 */
        public int tokenType;
        /** 实际看到的 Token 词素。 */
        public string tokenText;
        /** LR 状态号 / LL 栈顶符号编号。 */
        public int state;
        /** 这里期望的 Token 类型列表。 */
        public int[] expected;

        /** 建一条错误。 */
        public ParserError(int code, int line, int column, string message)
        {
            this.code = code;
            this.line = line;
            this.column = column;
            this.message = message;
            this.tokenType = TOKEN_INVALID;
            this.tokenText = "";
            this.state = 0;
            this.expected = new int[0];
        }

        public override string ToString()
        {
            return "第 " + line + " 行第 " + column + " 列：" + message;
        }
    }

    /** `%commit` 收集到的一条片段：行号 + 类型 + 原文（不可变）。 */
    public sealed class Commit
    {
        /** 片段起始行号（1 起）。 */
        public int Line { get; }
        /** `%commit` 的类型名（缺省 "default"；skip 不进容器）。 */
        public string Type { get; }
        /** 匹配到的原文（含字面量本身）。 */
        public string Text { get; }
        /** 起始列号（1 起）。 */
        public int Column { get; }
        /** UTF-8 字节偏移（0 起）。 */
        public int Offset { get; }

        /** 建一条片段。 */
        public Commit(int line, string type, string text, int column = 0, int offset = 0)
        {
            Line = line;
            Column = column;
            Offset = offset;
            Type = type;
            Text = text;
        }
    }

    /** 输入里的一个位置：行 / 列（1 起）+ UTF-8 字节偏移（0 起，值类型）。 */
    public readonly struct Location
    {
        /** 行号（1 起）。 */
        public int Line { get; }
        /** 列号（1 起）。 */
        public int Column { get; }
        /** UTF-8 字节偏移（0 起）。 */
        public int Offset { get; }

        /** 建一个位置。 */
        public Location(int line, int column, int offset)
        {
            Line = line;
            Column = column;
            Offset = offset;
        }
    }

    /** 语法树节点（`%tree` 文法）：名字 + 词素 + 子节点。 */
    public class Tree
    {
        /** 符号名（终结符 / 非终结符）。 */
        public string name;
        /** 终结符词素；非终结符是空串。 */
        public string text;
        /** 子节点。 */
        public readonly List<Tree> children = new List<Tree>();
        /** 节点位置（私有后备字段；外面用 Location 属性取）。 */
        private Location _location;
        /** 位置是否已设置（Location 是值类型，用 bool 单独记）。 */
        private bool _hasLocation = false;

        /** 建一个节点。 */
        public Tree(string name, string text)
        {
            this.name = name;
            this.text = text;
        }

        /** 子节点个数。 */
        public int childCount()
        {
            return children.Count;
        }

        /** 取第 index 个子节点；越界返回 null。 */
        public Tree child(int index)
        {
            if ((index < 0) || (index >= children.Count))
            {
                return null;
            }
            return children[index];
        }

        /** 追加一个子节点（null 会被忽略）。 */
        public void addChild(Tree node)
        {
            if (node != null)
            {
                children.Add(node);
            }
        }

        /** 设置节点位置（叶节点创建时由词法器位置填入）。 */
        public void SetLocation(Location location)
        {
            _location = location;
            _hasLocation = true;
        }

        /**
         * 节点位置：自己的没有就退到第一个有位置的子节点（覆盖文本的起点）。
         */
        public Location Location
        {
            get
            {
                if (_hasLocation)
                {
                    return _location;
                }
                for (int index = 0; index < children.Count; index++)
                {
                    if (children[index]._hasLocation ||
                        (children[index].children.Count > 0))
                    {
                        return children[index].Location;
                    }
                }
                return default(Location);
            }
        }

        /** 深拷贝整棵子树。 */
        public Tree clone()
        {
            Tree copy = new Tree(name, text);
            copy._location = _location;
            copy._hasLocation = _hasLocation;
            for (int index = 0; index < children.Count; index++)
            {
                copy.children.Add(children[index].clone());
            }
            return copy;
        }

        /** 取整棵树的缩进文本（每层两个空格）。 */
        public override string ToString()
        {
            System.Text.StringBuilder outText = new System.Text.StringBuilder();
            _appendText(this, 0, outText);
            return outText.ToString();
        }

        /** 打印整棵树（写到标准输出）。 */
        public void print()
        {
            System.Console.Out.Write(ToString());
            System.Console.Out.Flush();
        }

        private static void _appendText(Tree node, int depth,
                                        System.Text.StringBuilder outText)
        {
            for (int index = 0; index < depth; index++)
            {
                outText.Append("  ");
            }
            outText.Append(node.name);
            if ((node.text != null) && (node.text.Length > 0))
            {
                outText.Append("(").Append(node.text).Append(")");
            }
            outText.Append("\n");
            for (int index = 0; index < node.children.Count; index++)
            {
                _appendText(node.children[index], depth + 1, outText);
            }
        }
    }

    /** 一次归约的语义结果壳：动作里的 `$$` 就是它的 value。 */
    private class _Holder
    {
        public object value = _newValue();
    }

    /** LL 语义帧：一个非终结符展开期间的全部语义槽。 */
    private class _LlFrame
    {
        public int parentFrame = INVALID_INDEX;
        public int parentValue = 0;
        public readonly object[] values =
            new object[VALUE_SLOTS + 1];
        public readonly string[] names = new string[VALUE_SLOTS + 1];
        public object resultValue = _newValue();
        public bool discarded = false;
    }

    // ============================================================
    // 解析状态
    // ============================================================

    private readonly List<ParserError> _errors = new List<ParserError>();
    private object _result;

    private string _input = "";
    private int _textPos = 0;
    private bool _textMode = true;
    private readonly List<Token> _tokens = new List<Token>();
    private int _tokenPos = 0;
    private Token _current = new Token();
    private readonly List<Token> _lookahead = new List<Token>();
    private int _line = 1;
    private int _column = 1;
    /** 当前输入位置的 UTF-8 字节偏移（0 起；CurrentLocation 用）。 */
    private int _bytePos = 0;
    /** 上一字符是（已经按 4 字节计过的）代理对的高位，下一位不再重复计。 */
    private bool _bytePosPairPending = false;
    private string _lexeme = "";
    private int _errorStatus = 0;
    /** `%commit` 收集到的片段（按出现顺序）。 */
    private readonly List<Commit> _commits = new List<Commit>();

    // LR 分析栈
    private int[] _states = new int[16];
    private int[] _symbols = new int[16];
    private object[] _values = new object[16];
    private string[] _names = new string[16];
    private Tree[] _nodes = new Tree[16];
    private int _top = 0;
    private readonly object[] _actionValues =
        new object[VALUE_SLOTS + 1];

    // LL
    private readonly List<int[]> _llStack = new List<int[]>();
    private readonly List<_LlFrame> _llFrames = new List<_LlFrame>();
    private object _rootResult;
    private Tree _treeRoot = null;
    private readonly List<Tree> _treePath = new List<Tree>();

    /** 建一个解析器（状态在每次解析开始时复位）。 */
    public Parser()
    {
        _resetStates();
    }

    // ---------- 只读查询 ----------

    /** 本次解析累积的错误。 */
    public List<ParserError> errors()
    {
        return _errors;
    }

    /** 最近一条错误；没有错误时返回 null。 */
    public ParserError lastError()
    {
        return (_errors.Count == 0) ? null : _errors[_errors.Count - 1];
    }

    /** `%commit` 收集到的片段（按出现顺序；没写 %commit 时恒为空）。 */
    public IReadOnlyList<Commit> Commits
    {
        get { return _commits; }
    }

    /**
     * 当前 lookahead 的位置（行 / 列 1 起，Offset 是 UTF-8 字节偏移）。
     * 语义动作里的 `$line` / `$column` 读的就是这里的值。
     */
    public Location CurrentLocation
    {
        get { return new Location(_current.line, _current.column,
                                  _current.offset); }
    }

    /** 最近一次解析的语义结果。 */
    public object result()
    {
        return _result;
    }

    /** `$line` 用的当前行号。 */
    public int currentLine()
    {
        return _current.line;
    }

    /** `$column` 用的当前列号。 */
    public int currentColumn()
    {
        return _current.column;
    }

    /** `$token` 用的当前词素。 */
    public string currentTokenText()
    {
        return (_current.text == null) ? "" : _current.text;
    }

    /** `$code` 用的最近一条错误码。 */
    public int lastErrorCode()
    {
        return (_errors.Count == 0) ? 0 : _errors[_errors.Count - 1].code;
    }

    /** `$message` 用的最近一条错误说明。 */
    public string lastErrorMessage()
    {
        return (_errors.Count == 0) ? ""
                                    : _errors[_errors.Count - 1].message;
    }

    /** `yyerrok`：清掉「正在恢复」状态。 */
    public void yyErrOk()
    {
        _errorStatus = 0;
    }

    /** `yyclearin`：丢掉当前 lookahead。 */
    public void yyClearIn()
    {
        if (_current.type != TOKEN_END)
        {
            _advance();
        }
    }

    // ---------- 错误记录 ----------

    /** @brief 错误提示函数。
     * @param code 错误码。@param line 行号。@param column 列号。
     * @param message 默认提示。@return 自定义文案；null 保留默认。
     */
    public delegate string ErrorFormatter(int code, int line, int column, string message);
    private ErrorFormatter _errorFormatter;

    /** @brief 设置错误提示函数，null 恢复默认，配置跨解析保留。
     * @param formatter 提示函数；不得重入当前实例，异常向调用方传播。
     */
    public void setErrorFormatter(ErrorFormatter formatter)
    {
        _errorFormatter = formatter;
    }

    private void _appendError(ParserError item)
    {
        if (_errorFormatter != null)
            item.message = _errorFormatter(item.code, item.line, item.column, item.message) ?? item.message;
        _errors.Add(item);
    }

    private void _setError(int code, int line, int column, string message)
    {
        if (_errors.Count >= MAX_ERRORS)
        {
            return;
        }
        _appendError(new ParserError(code, line, column, message));
    }

    private void _setExpectedOneError(int expectedType)
    {
        if (_errors.Count >= MAX_ERRORS)
        {
            return;
        }
        ParserError item = new ParserError(
            STATUS_ERR_EXPECTED, _current.line, _current.column,
            "语法错误：期望 " + Token.tokenName(expectedType) + "，实际是 " +
                Token.tokenName(_current.type));
        item.tokenType = _current.type;
        item.tokenText = (_current.text == null) ? "" : _current.text;
        item.expected = new int[] {expectedType};
        _appendError(item);
    }

    private void _setSyntaxError(int row, int[] expectedTypes)
    {
        if (_errors.Count >= MAX_ERRORS)
        {
            return;
        }
        int count = System.Math.Min(expectedTypes.Length, MAX_EXPECTED);
        int[] expected = new int[count];
        System.Array.Copy(expectedTypes, 0, expected, 0, count);
        int total = expectedTypes.Length;
        int listed = System.Math.Min(count, 4);
        System.Text.StringBuilder names = new System.Text.StringBuilder();
        for (int index = 0; index < listed; index++)
        {
            if (index != 0)
            {
                names.Append(" / ");
            }
            names.Append(Token.tokenName(expected[index]));
        }
        string message;
        if (total == 0)
        {
            message = "语法错误：" + _EXPECTED_FALLBACK;
        }
        else if (total == 1)
        {
            message = "语法错误：期望 " + names + "，实际是 " +
                      Token.tokenName(_current.type);
        }
        else
        {
            message = "语法错误：期望 " + names;
            if (total > listed)
            {
                message += " 等 " + total + " 个";
                message += "之一";
            }
            else
            {
                message += " 之一";
            }
            message += "，实际是 " + Token.tokenName(_current.type);
        }
        int code = (total == 0)
                       ? STATUS_ERR_SYNTAX
                       : ((_current.type == TOKEN_END)
                              ? STATUS_ERR_UNEXPECTED_EOF
                              : STATUS_ERR_EXPECTED);
        ParserError item = new ParserError(code, _current.line,
                                           _current.column, message);
        item.tokenType = _current.type;
        item.tokenText = (_current.text == null) ? "" : _current.text;
        item.state = row;
        item.expected = expected;
        _appendError(item);
    }

    // ---------- 解析入口 ----------

    private int _prepareText(string text)
    {
        _input = (text == null) ? "" : text;
        _textPos = 0;
        _textMode = true;
        return _prepareCommon();
    }

    private int _prepareTokens(List<Token> tokens)
    {
        _tokens.Clear();
        if (tokens != null)
        {
            _tokens.AddRange(tokens);
        }
        _tokenPos = 0;
        _textMode = false;
        _input = "";
        _textPos = 0;
        return _prepareCommon();
    }

    private int _prepareCommon()
    {
        _errors.Clear();
        _commits.Clear();
        _lexeme = "";
        _errorStatus = 0;
        _line = 1;
        _column = 1;
        _bytePos = 0;
        _bytePosPairPending = false;
        _current = new Token();
        _result = _defaultValue();
        if (_advance() != STATUS_OK)
        {
            return STATUS_ERR_LEXER;
        }
        return _fillLookaheadWindow();
    }

    /** 语义值的缺省值（值类型是 0 / false，引用类型是 null）。 */
    private static object _defaultValue()
    {
        return default(object);
    }

    private int _fillLookaheadWindow()
    {
        _lookahead.Clear();
        if (_LOOKAHEAD_K <= 1)
        {
            return STATUS_OK;
        }
        Token head = _current;
        for (int index = 1; index < _LOOKAHEAD_K; index++)
        {
            int status = _advance();
            if (status != STATUS_OK)
            {
                return status;
            }
            _lookahead.Add(_current);
        }
        _current = head;
        return STATUS_OK;
    }

    private int _advanceWindow()
    {
        if (_LOOKAHEAD_K <= 1)
        {
            return _advance();
        }
        int status = _advance();
        if (status != STATUS_OK)
        {
            return status;
        }
        Token fresh = _current;
        _current = _lookahead[0];
        for (int index = 0; index + 1 < _lookahead.Count; index++)
        {
            _lookahead[index] = _lookahead[index + 1];
        }
        _lookahead[_lookahead.Count - 1] = fresh;
        return STATUS_OK;
    }

    private int _peekChar(int offset)
    {
        int index = _textPos + offset;
        if ((index < 0) || (index >= _input.Length))
        {
            return -1;
        }
        return _input[index];
    }

    private char _readChar()
    {
        char ch = _input[_textPos];
        _textPos++;
        // UTF-8 字节偏移：ASCII 1、两字节 2、三字节 3、代理对 4（与 C99 对齐）
        if (_bytePosPairPending)
        {
            _bytePosPairPending = false;
        }
        else if ((ch >= 0xD800) && (ch <= 0xDBFF) &&
                 (_textPos < _input.Length) &&
                 (_input[_textPos] >= 0xDC00) && (_input[_textPos] <= 0xDFFF))
        {
            _bytePos += 4;
            _bytePosPairPending = true;
        }
        else if (ch < 0x80)
        {
            _bytePos += 1;
        }
        else if (ch < 0x800)
        {
            _bytePos += 2;
        }
        else
        {
            _bytePos += 3;
        }
        if (ch == '\n')
        {
            _line++;
            _column = 1;
        }
        else
        {
            _column++;
        }
        return ch;
    }

    private int _advance()
    {
        if (!_textMode)
        {
            if (_tokenPos < _tokens.Count)
            {
                _current = _tokens[_tokenPos];
                _tokenPos++;
            }
            else
            {
                _current = new Token(TOKEN_END);
            }
            return STATUS_OK;
        }
        Token item = new Token(TOKEN_INVALID, "", _line, _column);
        int status = _lexNext(item);
        if (status != STATUS_OK)
        {
            string why = (status == STATUS_ERR_LEX_UNTERMINATED)
                             ? "字符串没有闭合"
                             : ((status == STATUS_ERR_LEX_CHAR)
                                    ? "认不出来的字符"
                                    : "词法解析失败");
            _setError((status == STATUS_ERR_LEX_UNTERMINATED) ||
                              (status == STATUS_ERR_LEX_CHAR)
                          ? status
                          : STATUS_ERR_LEXER,
                      item.line, item.column, why);
            item.type = TOKEN_INVALID;
            _current = item;
            return status;
        }
        _current = item;
        return STATUS_OK;
    }

    /** 解析一段文本。语义结果读 result()。 */
    public int runText(string text)
    {
        if (_prepareText(text) != STATUS_OK)
        {
            return STATUS_ERR_LEXER;
        }
        return _runLoop(false);
    }

    /** 解析已经切好的 Token 序列。 */
    public int run(List<Token> tokens)
    {
        if (_prepareTokens(tokens) != STATUS_OK)
        {
            return STATUS_ERR_LEXER;
        }
        return _runLoop(false);
    }

    /** 解析文本并构建语法树（只建树，不跑语义动作）。 */
    public Tree parseTree(string text)
    {
        _treeRoot = null;
        if (_prepareText(text) != STATUS_OK)
        {
            return null;
        }
        if (_runLoop(true) != STATUS_OK)
        {
            return null;
        }
        return _treeRoot;
    }

    /** 本模式的解析主循环（`%tree` 时只建树）。 */
    private int _runLoop(bool treeMode)
    {
        return _runLrLoop(treeMode);
    }


    private void _resetStates()
    {
        _states[0] = 0;
        _symbols[0] = INVALID_INDEX;
        _values[0] = _defaultValue();
        _names[0] = "";
        _nodes[0] = null;
        _top = 1;
    }

    private static string _tokenTypeText(int type)
    {
        return Token.tokenName(type);
    }

    private static bool _isDigit(int ch)
    {
        return (ch >= '0') && (ch <= '9');
    }

    private static bool _isAlpha(int ch)
    {
        return ((ch >= 'a') && (ch <= 'z')) || ((ch >= 'A') && (ch <= 'Z'));
    }

    private static bool _isAlnum(int ch)
    {
        return _isAlpha(ch) || _isDigit(ch);
    }

    private static bool _isWord(int ch)
    {
        return _isAlnum(ch) || (ch == '_');
    }

    private static bool _isSpace(int ch)
    {
        return (ch == ' ') || (ch == '\t') || (ch == '\n') || (ch == '\v') ||
               (ch == '\f') || (ch == '\r');
    }

    /** 字面量里的 \b 占位符（生成期写成 0x1F）。 */
    private const char _BLANK_WILDCARD = '\u001f';

    private static bool _lexRuleHit(string rule, string text, int start)
    {
        for (int offset = 0; offset < rule.Length; offset++)
        {
            int code = ((start + offset) < text.Length)
                           ? text[start + offset]
                           : -1;
            char ch = rule[offset];
            if (ch == _BLANK_WILDCARD)
            {
                if (!_isSpace(code))
                {
                    return false;
                }
            }
            else if (code != ch)
            {
                return false;
            }
        }
        return true;
    }

    private static bool _lexBlankRuleHit(string text, int start)
    {
        for (int index = 0; index < _LEX_RULES_TEXT.Length; index++)
        {
            if ((_LEX_RULES_BLANK[index] == 1) &&
                _lexRuleHit(_LEX_RULES_TEXT[index], text, start))
            {
                return true;
            }
        }
        return false;
    }

    private static bool _lexIsSkipChar(int ch)
    {
        return (ch >= 0) && (_LEX_SKIP_CHARS.IndexOf((char) ch) >= 0);
    }

    /** 用 .NET 的 Regex 从 start 起匹配，返回匹配到的字符数（0 = 不匹配）。
     *
     * 词法器要的是「这个位置能匹配多长就匹配多长」，`Regex` 的贪婪匹配给出的就是
     * 最长匹配（`%token regex` / `%identifier` / `%commit` 的正则都放在静态字段里，
     * 只构造一次）。注意 `Regex.Match(text, start)` 是**从 start 往后找**、并不锚定
     * 在 start 上，所以要自己确认 `Match.Index == start`。
     */
    private static int _lexRegexMatch(Regex pattern, string text, int start)
    {
        if (pattern == null)
        {
            return 0;
        }
        Match match = pattern.Match(text, start);
        if (!match.Success || (match.Index != start))
        {
            return 0;
        }
        return match.Length;
    }

    private static string _treeName(int symbolId)
    {
        if (symbolId < _NONTERM_COUNT)
        {
            return _TREE_NONTERM_NAMES[symbolId];
        }
        return "?";
    }

    private static Tree _makeLeaf(Token item)
    {
        Tree node = new Tree(_tokenTypeText(item.type),
                             (item.text == null) ? "" : item.text);
        node.SetLocation(new Location(item.line, item.column, item.offset));
        return node;
    }

    private static Tree _makeBranch(Tree[] nodes, string name, int baseIndex,
                                    int length)
    {
        Tree node = new Tree(name, "");
        for (int index = 0; index < length; index++)
        {
            Tree child = nodes[baseIndex + index];
            if (child != null)
            {
                node.addChild(child);
            }
        }
        return node;
    }

    private static bool _isSyncToken(int type)
    {
        for (int index = 0; index < _SYNC_TOKENS.Length; index++)
        {
            if (_SYNC_TOKENS[index] == type)
            {
                return true;
            }
        }
        return false;
    }

    /** 新建一个语义值（%union 时是新的 ParserValue）。 */
    private static object _newValue()
    {
        return default(object);
    }

    /** 把 Token 词素转成语义值（按 %value_type / %union 生成）。 */
    private static object _valueFromText(int type, string text)
    {
        return text;
    }

    /** 把数字词素转成语义值（按 %value_type / %union 生成）。 */
    private static object _valueFromNumber(double number, bool isFloat)
    {
        return isFloat ? (object) number
                       : (object) (int) number;
    }




    // ---------- 词法器 ----------

    /**
     * 取下一个词法单元。
     *
     * `%commit` 命中的片段不是 Token：吃掉原文（收进容器或丢掉）后继续取，
     * 直到拿到真正的 Token 或词法错误。
     *
     * @param item 输出词法单元。
     * @return 状态码。
     */
    private int _lexNext(Token item)
    {
        while (true)
        {
            int status = _lexNextRaw(item);
            if (status != _LEX_COMMIT_CONSUMED)
            {
                return status;
            }
        }
    }

    /**
     * 取下一个词法单元（单趟；`%commit` 命中时返回哨兵状态）。
     *
     * 顺序与 C 目标一致：跳过空白（%space）→ 双引号字符串 → %token regex 与
     * 固定字面量一起做最长匹配（字面量优先）→ 数字 → 标识符。
     *
     * @param item 输出词法单元。
     * @return 状态码；词法错误时是 STATUS_ERR_LEXER 或细分码。
     */
    private int _lexNextRaw(Token item)
    {
        while (_lexIsSkipChar(_peekChar(0)))
        {
            // 空白也可能是 Token（%token NL "\n" / %token SP "\b"）：
            // 命中以空白开头的字面量就停手，交给词法匹配
            if (_lexBlankRuleHit(_input, _textPos))
            {
                break;
            }
            _readChar();
        }
        // 位置在跳完空白之后再定（与 C / C++17 / Python 目标的列号一致）
        item.line = _line;
        item.column = _column;
        item.offset = _bytePos;
        if (_peekChar(0) < 0)
        {
            item.type = TOKEN_END;
            return STATUS_OK;
        }

        // 内建双引号字符串：词法阶段完成反转义，结果就是语义值。
        if (_peekChar(0) == '"')
        {
            _lexeme = "";
            _readChar();
            while ((_peekChar(0) >= 0) && (_peekChar(0) != '"'))
            {
                char ch = _readChar();
                if (ch == '\\')
                {
                    char escaped = _readChar();
                    if (escaped == 'n')
                    {
                        ch = '\n';
                    }
                    else if (escaped == 'r')
                    {
                        ch = '\r';
                    }
                    else if (escaped == 't')
                    {
                        ch = '\t';
                    }
                    else if (escaped == '\\')
                    {
                        ch = '\\';
                    }
                    else if (escaped == '"')
                    {
                        ch = '"';
                    }
                    else
                    {
                        return STATUS_ERR_LEXER;
                    }
                }
                _lexeme += ch;
            }
            if (_peekChar(0) != '"')
            {
                return STATUS_ERR_LEX_UNTERMINATED;
            }
            _readChar();
            item.type = TOKEN_STRING;
            item.text = _lexeme;
            item.value = _valueFromText(TOKEN_STRING, _lexeme);
            return STATUS_OK;
        }


        // 固定字面量与 %token regex 一起做最长匹配，字面量优先。
        int bestLength = 0;
        int bestType = TOKEN_INVALID;
        bool bestFromRegex = false;
        bool bestWildcard = false;
        string bestText = "";
        int bestOrder = 0;
        int matchStart = _textPos;
        for (int ruleIndex = 0; ruleIndex < _LEX_RULES_TEXT.Length; ruleIndex++)
        {
            string ruleText = _LEX_RULES_TEXT[ruleIndex];
            int ruleType = _LEX_RULES_TYPE[ruleIndex];
            int ruleLength = _LEX_RULES_LENGTH[ruleIndex];
            if (!_lexRuleHit(ruleText, _input, matchStart))
            {
                continue;
            }
            char last = ruleText[ruleText.Length - 1];
            int next = _peekChar(ruleLength);
            if (_isWord(last) && _isWord(next))
            {
                continue;
            }
            if (ruleLength > bestLength)
            {
                bestLength = ruleLength;
                bestType = ruleType;
                bestFromRegex = false;
                bestWildcard = ruleText.IndexOf(_BLANK_WILDCARD) >= 0;
                bestText = ruleText;
                bestOrder = _LEX_RULES_ORDER[ruleIndex];
            }
        }

        // %commit：与 Token 规则共用一份最长匹配；同长度时按声明序，
        // 先声明优先（skip 命中不算 Token，直接丢掉）。
        int commitLength = 0;
        int commitIndex = 0;
        for (int index = 0; index < _COMMIT_RE_LIST.Length; index++)
        {
            int matched = _lexRegexMatch(_COMMIT_RE_LIST[index], _input,
                                         matchStart);
            if (matched > commitLength)
            {
                commitLength = matched;
                commitIndex = index;
            }
        }
        if ((commitLength != 0) &&
            ((commitLength > bestLength) ||
             ((commitLength == bestLength) &&
              ((bestType == TOKEN_INVALID) ||
               (_COMMIT_ORDERS[commitIndex] < bestOrder)))))
        {
            if (!_COMMIT_SKIPS[commitIndex] &&
                (_commits.Count == 0 || _commits[_commits.Count - 1].Offset < item.offset))
            {
                _commits.Add(new Commit(_line, _COMMIT_TYPES[commitIndex],
                                        _input.Substring(
                                            matchStart, commitLength), item.column, item.offset));
            }
            for (int index = 0; index < commitLength; index++)
            {
                _readChar();
            }
            return _LEX_COMMIT_CONSUMED;
        }
        if (bestType != TOKEN_INVALID)
        {
            for (int index = 0; index < bestLength; index++)
            {
                _readChar();
            }
            item.type = bestType;
            if (bestFromRegex || bestWildcard)
            {
                _lexeme = _input.Substring(matchStart, bestLength);
                item.text = _lexeme;
            }
            else
            {
                item.text = bestText;
            }
            item.value = _valueFromText(item.type, item.text);
            return STATUS_OK;
        }


        // 小数点和指数决定浮点，后缀 d 决定 double；后缀 u 只用于整数。
        if (_isDigit(_peekChar(0)) ||
            ((_peekChar(0) == '.') && _isDigit(_peekChar(1))))
        {
            int numberStart = _textPos;
            bool hasDot = false;
            bool hasExponent = false;
            char suffix = (char) 0;
            while (_isDigit(_peekChar(0)))
            {
                _readChar();
            }
            if (_peekChar(0) == '.')
            {
                hasDot = true;
                _readChar();
                while (_isDigit(_peekChar(0)))
                {
                    _readChar();
                }
            }
            if ((_peekChar(0) == 'e') || (_peekChar(0) == 'E'))
            {
                hasExponent = true;
                _readChar();
                if ((_peekChar(0) == '+') || (_peekChar(0) == '-'))
                {
                    _readChar();
                }
                if (!_isDigit(_peekChar(0)))
                {
                    return STATUS_ERR_LEXER;
                }
                while (_isDigit(_peekChar(0)))
                {
                    _readChar();
                }
            }
            if (_isAlpha(_peekChar(0)))
            {
                suffix = _readChar();
            }
            if (_isAlpha(_peekChar(0)))
            {
                return STATUS_ERR_LEXER;
            }
            _lexeme = _input.Substring(numberStart, _textPos - numberStart);
            if (suffix != (char) 0)
            {
                _lexeme = _lexeme.Substring(0, _lexeme.Length - 1);
            }
            long _lexNumberLong = 0L;
            double _lexNumberDouble = 0.0;
            bool _lexNumberIsFloat = false;
            try
            {
                if ((suffix == 'u') || (suffix == 'U'))
                {
                    if (hasDot || hasExponent)
                    {
                        return STATUS_ERR_LEXER;
                    }
                    _lexNumberLong = long.Parse(_lexeme,
                        System.Globalization.CultureInfo.InvariantCulture);
                    if ((_lexNumberLong < 0L) ||
                        (_lexNumberLong > 0xFFFFFFFFL))
                    {
                        return STATUS_ERR_LEXER;
                    }
                }
                else if ((suffix == 'd') || (suffix == 'D'))
                {
                    if (!hasDot && !hasExponent)
                    {
                        return STATUS_ERR_LEXER;
                    }
                    _lexNumberDouble = double.Parse(_lexeme,
                        System.Globalization.CultureInfo.InvariantCulture);
                    _lexNumberIsFloat = true;
                }
                else if (suffix != (char) 0)
                {
                    return STATUS_ERR_LEXER;
                }
                else if (hasDot || hasExponent)
                {
                    _lexNumberDouble = double.Parse(_lexeme,
                        System.Globalization.CultureInfo.InvariantCulture);
                    _lexNumberIsFloat = true;
                }
                else
                {
                    _lexNumberLong = long.Parse(_lexeme,
                        System.Globalization.CultureInfo.InvariantCulture);
                    if ((_lexNumberLong < -2147483648L) ||
                        (_lexNumberLong > 2147483647L))
                    {
                        return STATUS_ERR_LEXER;
                    }
                }
            }
            catch (System.FormatException)
            {
                return STATUS_ERR_LEXER;
            }
            item.type = TOKEN_NUMBER;
            item.text = _lexeme;
            item.value = _valueFromNumber(
                _lexNumberIsFloat ? _lexNumberDouble : (double) _lexNumberLong,
                _lexNumberIsFloat);
            return STATUS_OK;
        }


        // 标识符：没有 %identifier 时的内建 C 风格规则。
        if (_isAlpha(_peekChar(0)) || (_peekChar(0) == '_'))
        {
            int identStart = _textPos;
            while (_isWord(_peekChar(0)))
            {
                _readChar();
            }
            _lexeme = _input.Substring(identStart, _textPos - identStart);
            item.type = TOKEN_VARIABLE;
            item.text = _lexeme;
            item.value = _valueFromText(TOKEN_VARIABLE, _lexeme);
            return STATUS_OK;
        }


        // 一条规则都没命中：认不出来的字符（细分码，与其它目标一致）
        return STATUS_ERR_LEX_CHAR;
    }

    // ---------- 语义动作 ----------

    /**
     * 执行一个产生式的语义动作。
     * @param production 产生式编号。
     * @param values 右部语义值切片（`$1` 就是 values[0]）。
     * @param result 语义结果（动作写它的 value）。
     */
    private int _applyAction(int production, object[] values,
                             _Holder result)
    {
        if (production == 0)
        {
            return STATUS_OK;
        }
        else if (production == 1)
        {
        // 在 tests/gram/parse_csharp.gram 的第 9 行
            result.value = values[0] + values[2];
            // 继续 Parser.cs 的正文
            return STATUS_OK;
        }
        else if (production == 2)
        {
        // 在 tests/gram/parse_csharp.gram 的第 10 行
            result.value = values[0];
            // 继续 Parser.cs 的正文
            return STATUS_OK;
        }
        else if (production == 3)
        {
        // 在 tests/gram/parse_csharp.gram 的第 8 行
            result.value = values[0];
            // 继续 Parser.cs 的正文
            return STATUS_OK;
        }

        return STATUS_ERR_SYNTAX;
    }
    // ---------- LR 分析栈 ----------

    private int _lrPush(int state, int symbol, object value, string name,
                        Tree node)
    {
        if (MAX_STACK_DEPTH != 0 && _top >= MAX_STACK_DEPTH)
        {
            return STATUS_ERR_STACK;
        }
        if (_top == _states.Length)
        {
            // 各数组使用相同的下标，按倍数扩容以摊薄入栈成本。
            int capacity = checked(_top * 2);
            System.Array.Resize(ref _symbols, capacity);
            System.Array.Resize(ref _values, capacity);
            System.Array.Resize(ref _names, capacity);
            System.Array.Resize(ref _nodes, capacity);
            System.Array.Resize(ref _states, capacity);
        }
        _states[_top] = state;
        _symbols[_top] = symbol;
        _values[_top] = value;
        _names[_top] = name;
        _nodes[_top] = node;
        _top++;
        return STATUS_OK;
    }

    private void _lrPopTo(int newTop)
    {
        if (newTop >= _top)
        {
            return;
        }
        for (int index = newTop; index < _top; index++)
        {
            _values[index] = default(object);
            _names[index] = "";
            _nodes[index] = null;
        }
        _top = newTop;
    }

    private void _lrDiscardTop()
    {
        if (_top > 0)
        {
            _lrPopTo(_top - 1);
        }
    }

    /** 移进：把当前 Token 压栈；`%tree` 时顺带建一个叶子节点。 */
    private int _lrShift(int state, bool treeMode)
    {
        Token item = _current;
        Tree node = treeMode ? _makeLeaf(item) : null;
        return _lrPush(state, item.type, item.value, item.text, node);
    }

    /** 归约：执行语义动作、弹出右部、按 GOTO 压回结果。 */
    private int _lrReduce(int production, bool treeMode)
    {
        int length = _PRODUCTION_LENGTH[production];
        int lhs = _PRODUCTION_LHS[production];
        if (length > _top)
        {
            return STATUS_ERR_STACK;
        }
        int baseIndex = _top - length;
        Tree node = null;
        object resultValue = _defaultValue();
        if (treeMode)
        {
            node = _makeBranch(_nodes, _treeName(lhs), baseIndex, length);
        }
        else
        {
            for (int index = 0; index < length; index++)
            {
                _actionValues[index] = _values[baseIndex + index];
            }
            _Holder result = new _Holder();
            if (_applyAction(production, _actionValues, result) != STATUS_OK)
            {
                return STATUS_ERR_SYNTAX;
            }
            resultValue = result.value;
        }
        _lrPopTo(baseIndex);
        if (_top == 0)
        {
            _setError(STATUS_ERR_STACK, _current.line, _current.column,
                      "归约后分析栈为空");
            return STATUS_ERR_STACK;
        }
        int state = _GOTO[_states[_top - 1]][lhs];
        if (state == INVALID_STATE)
        {
            _setError(STATUS_ERR_SYNTAX, _current.line, _current.column,
                      "GOTO 表没有匹配项");
            return STATUS_ERR_SYNTAX;
        }
        return _lrPush(state, lhs, resultValue, "", node);
    }

    /** panic reduce：`%sync` 恢复时先把栈顶状态上待归约的项做掉。 */
    private int _lrPanicReduce(int state, bool treeMode)
    {
        if (_LOOKAHEAD_K > 1)
        {
            for (int column = 0; column < _LOOKAHEAD_COLUMN_COUNT; column++)
            {
                int action = _REDUCE[state][column];
                if (action >= 0)
                {
                    continue;
                }
                int production = -action - 1;
                int length = _PRODUCTION_LENGTH[production];
                if (length == 0)
                {
                    continue;
                }
                if (length > _top)
                {
                    return STATUS_ERR_SYNTAX;
                }
                return _lrReduce(production, treeMode);
            }
            return STATUS_ERR_SYNTAX;
        }
        for (int terminal = 0; terminal < _TERMINAL_COUNT; terminal++)
        {
            int action = _ACTION[state][terminal];
            if (action >= 0)
            {
                continue;
            }
            int production = -action - 1;
            int length = _PRODUCTION_LENGTH[production];
            if (length == 0)
            {
                continue;
            }
            if (length > _top)
            {
                return STATUS_ERR_SYNTAX;
            }
            return _lrReduce(production, treeMode);
        }
        return STATUS_ERR_SYNTAX;
    }

    private long _lookaheadCodeLong(int headType)
    {
        long code = headType;
        long scale = _TERMINAL_COUNT;
        for (int index = 1; index < _LOOKAHEAD_K; index++)
        {
            code += (long) _lookahead[index - 1].type * scale;
            scale *= _TERMINAL_COUNT;
        }
        return code;
    }

    /** 二分查找窗口对应的归约列；没有这一列返回 -1。 */
    private int _findLookaheadColumn(long code)
    {
        int low = 0;
        int high = _LOOKAHEAD_COLUMN_COUNT - 1;
        while (low <= high)
        {
            int mid = low + ((high - low) / 2);
            long midCode = _LOOKAHEAD_CODE[mid];
            if (midCode == code)
            {
                return _LOOKAHEAD_COLUMN[mid];
            }
            if (midCode < code)
            {
                low = mid + 1;
            }
            else
            {
                high = mid - 1;
            }
        }
        return -1;
    }

    /** 两层查表：先按 k 元组展望符查归约列，再按窗口首个 Token 查移进。 */
    private int _lookupWindowAction(int state, int headType)
    {
        if (_LOOKAHEAD_K <= 1)
        {
            return _ACTION[state][headType];
        }
        int column = _findLookaheadColumn(_lookaheadCodeLong(headType));
        if (column >= 0)
        {
            int reduced = _REDUCE[state][column];
            if (reduced != 0)
            {
                return reduced;
            }
        }
        return _ACTION[state][headType];
    }

    private int _lookupWindowAction(int state)
    {
        return _lookupWindowAction(state, _current.type);
    }

    private bool _lrCanShiftSyncToken(int state)
    {
        if (_SYNC_TOKENS.Length == 0)
        {
            return false;
        }
        for (int index = 0; index < _SYNC_TOKENS.Length; index++)
        {
            int tokenType = _SYNC_TOKENS[index];
            if (_ACTION[state][tokenType] > 0)
            {
                return true;
            }
        }
        return false;
    }

    /** 语法错误恢复：error 产生式优先，`%sync` 兜底。 */
    private int _lrRecover(bool treeMode)
    {
        if (_errorStatus > 0)
        {
            while (_current.type != TOKEN_END)
            {
                if (_advanceWindow() != STATUS_OK)
                {
                    return STATUS_ERR_LEXER;
                }
                int tokenType = _current.type;
                if ((tokenType >= 0) && (tokenType < _TERMINAL_COUNT) &&
                    (_lookupWindowAction(_states[_top - 1]) != 0))
                {
                    _errorStatus = ERROR_RECOVERY_TOKENS;
                    return STATUS_OK;
                }
            }
            return STATUS_ERR_SYNTAX;
        }
        if (_HAS_ERROR_TOKEN)
        {
            while (_top > 0)
            {
                int action = _ACTION[_states[_top - 1]][_ERROR_TOKEN_ID];
                if (action > 0)
                {
                    if (_lrPush(action - 1, _ERROR_TOKEN_ID, _defaultValue(),
                                "error", null) != STATUS_OK)
                    {
                        return STATUS_ERR_STACK;
                    }
                    _errorStatus = ERROR_RECOVERY_TOKENS;
                    return STATUS_OK;
                }
                _lrDiscardTop();
            }
        }
        if (_SYNC_TOKENS.Length > 0)
        {
            int reduceBudget = 256;
            while (_top > 0)
            {
                int state = _states[_top - 1];
                if (_lrCanShiftSyncToken(state))
                {
                    while ((_current.type != TOKEN_END) &&
                           !_isSyncToken(_current.type))
                    {
                        if (_advanceWindow() != STATUS_OK)
                        {
                            return STATUS_ERR_LEXER;
                        }
                    }
                    if (_current.type == TOKEN_END)
                    {
                        return STATUS_ERR_SYNTAX;
                    }
                    int action = _ACTION[state][_current.type];
                    if (action > 0)
                    {
                        if (_lrShift(action - 1, treeMode) != STATUS_OK)
                        {
                            return STATUS_ERR_STACK;
                        }
                        if (_advanceWindow() != STATUS_OK)
                        {
                            return STATUS_ERR_LEXER;
                        }
                        _errorStatus = ERROR_RECOVERY_TOKENS;
                        return STATUS_OK;
                    }
                }
                else if ((reduceBudget > 0) &&
                         (_lrPanicReduce(state, treeMode) == STATUS_OK))
                {
                    reduceBudget--;
                    if (_LOOKAHEAD_K > 1)
                    {
                        if (_lookupWindowAction(_states[_top - 1]) != 0)
                        {
                            _errorStatus = ERROR_RECOVERY_TOKENS;
                            return STATUS_OK;
                        }
                    }
                    continue;
                }
                _lrDiscardTop();
            }
        }
        return STATUS_ERR_SYNTAX;
    }

    /** LR 主循环：移进 / 归约 / 接受。 */
    private int _runLrLoop(bool treeMode)
    {
        _resetStates();
        while (true)
        {
            int state = _states[_top - 1];
            int tokenType = _current.type;
            if ((state >= _STATE_COUNT) || (tokenType >= _TERMINAL_COUNT))
            {
                _setError(STATUS_ERR_SYNTAX, _current.line, _current.column,
                          "状态或 Token 越界");
                return STATUS_ERR_SYNTAX;
            }
            int action = _lookupWindowAction(state);
            if (action == ACCEPT_ACTION)
            {
                _result = _values[_top - 1];
                if (treeMode)
                {
                    _treeRoot = _nodes[_top - 1];
                }
                return STATUS_OK;
            }
            if (action > 0)
            {
                if (_lrShift(action - 1, treeMode) != STATUS_OK)
                {
                    _setError(STATUS_ERR_STACK, _current.line, _current.column,
                              "分析栈已满");
                    return STATUS_ERR_STACK;
                }
                if (_advanceWindow() != STATUS_OK)
                {
                    return STATUS_ERR_LEXER;
                }
                if (_errorStatus > 0)
                {
                    _errorStatus--;
                }
                continue;
            }
            if (action < 0)
            {
                if (_lrReduce(-action - 1, treeMode) != STATUS_OK)
                {
                    return STATUS_ERR_SYNTAX;
                }
                continue;
            }
            if (_errorStatus == 0)
            {
                _setSyntaxError(state, _EXPECTED[state]);
                if (_errors.Count >= MAX_ERRORS)
                {
                    return STATUS_ERR_SYNTAX;
                }
            }
            if (_lrRecover(treeMode) != STATUS_OK)
            {
                return STATUS_ERR_SYNTAX;
            }
        }
    }




}

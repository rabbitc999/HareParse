# -*- coding: utf-8 -*-
"""parser.py —— LL(1) 解析器（Python 产物）

由 HareParse 自动生成，请勿手工修改。

目标语言是 Python（只用标准库，没有第三方依赖）：

  - 语义值是**任意 Python 对象**：动作里 ``$$`` 写 ``result.value``，
    ``$1`` 读 ``values[0]``（``$n`` 就是右部第 n 个符号的语义值）；
  - 语义动作按 Python 表达式翻译（``&&`` / ``||`` 请写成 ``and`` / ``or``）；
  - ``%code … %endcode`` / ``%code … %endcode`` 的正文插在本模块 import 之后、
    常量之前（缩进按 Python 规则归一化：去掉公共缩进、行首 tab 换成 4 空格），
    ``%epilogue`` 追加到模块末尾，``%main`` 替换 main.py 的演示体；
  - 没有 ``%union`` / ``%value_type`` / ``%token <成员>``：Python 里这些 C
    专属的语义值模型都不需要，写了生成器会直接报错；
  - 词法 / 语法表都是生成期算好的常量，运行时只做查表；
  - 内存由 Python 自己管，没有分配器与释放钩子。

典型用法：

    import parser

    engine = parser.CalcParser()
    status = engine.run_text("1+2*3")
    if status == parser.STATUS_OK:
        print(engine.result)
    else:
        print(engine.last_error)

``%tree`` 文法（只做语法分析并生成具体语法树）：

    tree = parser.CalcParser().parse_tree("1+2*3")
    if tree is not None:
        tree.print()
"""

import re
import sys
from collections import namedtuple

# ============ 状态码（数值与 C / C++17 目标一致，方便三份产物对照）============

STATUS_OK = 0
STATUS_ERR_STACK = -20
STATUS_ERR_SYNTAX = -21
STATUS_ERR_LEXER = -22
STATUS_ERR_DUPLICATE = -23
STATUS_ERR_UNDEFINED = -24
STATUS_ERR_SYSTEM = -25
STATUS_ERR_EXPECTED = -26           # 期望若干 Token，实际是别的
STATUS_ERR_UNEXPECTED_EOF = -27     # 提前遇到输入末尾
STATUS_ERR_LEX_UNTERMINATED = -28   # 未闭合的字符串 / 注释
STATUS_ERR_LEX_CHAR = -29           # 认不出来的字符
# 内部哨兵：%commit 命中（不是 Token，吃掉原文后继续取）；不会交给调用方
_LEX_COMMIT_CONSUMED = 1
# 每条错误最多记几个「期望 Token」（与 C 目标的 PARSER_MAX_EXPECTED 一致）
_MAX_EXPECTED = 8

_STATUS_NAMES = {
    STATUS_OK: "Ok",
    STATUS_ERR_STACK: "ErrStack",
    STATUS_ERR_SYNTAX: "ErrSyntax",
    STATUS_ERR_LEXER: "ErrLexer",
    STATUS_ERR_DUPLICATE: "ErrDuplicate",
    STATUS_ERR_UNDEFINED: "ErrUndefined",
    STATUS_ERR_SYSTEM: "ErrSystem",
}


def status_name(status):
    """取状态码的名字（如 ``"Ok"`` / ``"ErrSyntax"``）。

    :param status: 状态码。
    :return: 名字；未知状态返回 ``"Unknown"``。
    """
    return _STATUS_NAMES.get(status, "Unknown")


# ============ 容量常量 ============

# Token 个数（含 END）/ 非终结符个数 / 起始非终结符编号。
_TERMINAL_COUNT = 6
_NONTERM_COUNT = 3
_START_ID = 2
# LR 自动机状态个数（LL(1) 模式没有状态机，这里是 0）。
_STATE_COUNT = 0
# ACTION 表里的「接受」标记 / 无效状态 / 无效下标。
_ACCEPT_ACTION = 2147483647
# LR(k) / LALR(k) 的展望符长度与归约列数（k = 1 时不用第二层）。
_LOOKAHEAD_K = 1
_LOOKAHEAD_COLUMN_COUNT = 0
_INVALID_STATE = 0xFFFF
_INVALID_INDEX = 0xFFFF
# 语义动作里 `$1..$n` 的槽位个数（LL 的帧里第 0 个槽位留空）。
_VALUE_SLOTS = 5
# 每一行「期望的 Token」：语法错误时用来填 ParserError.expected。
_EXPECTED = [
            [3],
            [5, 4],
            [3],
]
# 期望集为空时的兜底说明（LL 说「产生式」、LR 说「动作」）。
_EXPECTED_FALLBACK = "该状态下无可用产生式"


# ============ Token 类型 ============

TOKEN_STRING = 0
TOKEN_NUMBER = 1
TOKEN_VARIABLE = 2
TOKEN_NUM = 3
TOKEN_PLUS = 4
TOKEN_END = 5
TOKEN_INVALID = 6

# Token 名称表：下标就是 Token 类型的值（末尾多一个 INVALID）。
TOKEN_NAMES = (
    "STRING",
    "NUMBER",
    "VARIABLE",
    "NUM",
    "PLUS",
    "END",
    "INVALID",
)
TOKEN_ALIASES = {
}



class Token(object):
    """词法单元：类型 + 词素 + 语义值 + 行列号。

    语义值（``value``）由词法器按 Token 种类给出：字符串 Token 是去掉引号
    并解好转义的 ``str``，数字 Token 是 ``int`` / ``float``，标识符与固定
    字面量是词素文本本身，EOF / ``error`` 伪 Token 是 ``None``。
    """

    __slots__ = ("type", "text", "value", "line", "column", "offset")

    def __init__(self, type=TOKEN_INVALID, text="", value=None, line=1,
                 column=1, offset=0):
        self.type = type
        self.text = text
        self.value = value
        self.line = line
        self.column = column
        # 从输入开头算起的 UTF-8 字节偏移（0 起；Token 数组模式由调用方给）
        self.offset = offset

    def __repr__(self):
        return "Token(type=%s, text=%r, line=%d, column=%d, offset=%d)" % (
            token_name(self.type), self.text, self.line, self.column,
            self.offset)


def token_name(type_id):
    """取 Token 类型名（去掉 ``TOKEN_`` 前缀之前的枚举名原样返回）。

    :param type_id: Token 类型。
    :return: 名字；越界返回 ``None``。
    """
    if not isinstance(type_id, int):
        return None
    if (type_id < 0) or (type_id >= len(TOKEN_NAMES)):
        return None
    name = TOKEN_NAMES[type_id]
    alias = TOKEN_ALIASES.get(name)
    return name if not alias else name + "(" + alias + ")"


def token_text(token):
    """取 Token 的显示文本：优先词素，没有词素时退回类型名。

    :param token: 词法单元。
    :return: 文本。
    """
    if token.text:
        return token.text
    name = token_name(token.type)
    return name if name is not None else ""


# ============ %commit 容器元素 ============

# ``%commit`` 收集到的一条片段：行号（1 起）+ 类型名 + 匹配到的原文（含
# 字面量本身）。文法里没写 %commit 时 ``engine.commits`` 恒为空列表；
# ``%commit skip`` 命中的片段不进容器。
ParserCommit = namedtuple("ParserCommit", ("line", "type", "text", "column", "offset"), defaults=(0, 0))

# 输入里的一个位置：行 + 列 + UTF-8 字节偏移。行 / 列都是 1 起，offset 是
# 0 起的 UTF-8 字节偏移；语法树节点上的 ``Tree.location`` 也是这个类型。
ParserLocation = namedtuple("ParserLocation", ("line", "column", "offset"))


# ============ 解析错误 ============


class ParserError(Exception):
    """一条解析错误：一次解析可以累积多条（错误恢复时）。"""

    __slots__ = ("code", "line", "column", "message", "token_type",
                 "token_text", "state", "expected", "context")

    def __init__(self, code=0, line=0, column=0, message="",
                 token_type=0, token_text="", state=0, expected=None,
                 context=""):
                 
        Exception.__init__(self, message)
        self.code = code
        self.line = line
        self.column = column
        self.message = message
        # 增强字段（语法错误时才有内容）：
        #   token_type / token_text：实际看到的 Token 类型与词素
        #   state：LR 状态号（LL 家族是栈顶符号编号）
        #   expected：这里期望的 Token 类型列表（最多 PARSER_MAX_EXPECTED 个）
        self.token_type = token_type
        self.token_text = token_text
        self.state = state
        self.expected = list(expected) if expected else []
        # 出错那一行的原文 + 一行 ^ 指示（文本模式才有源文）
        self.context = context

    def __str__(self):
        return "第 %d 行第 %d 列：%s" % (self.line, self.column, self.message)


# ============ 语法树 ============


class Tree(object):
    """语法树节点（``%tree`` 文法）：名字 + 词素 + 位置 + 子节点。

    父节点用列表持有子节点（``children``），整棵树随引用计数释放；要复制
    一棵树用 ``clone()``。``location`` 是覆盖文本的起点（``ParserLocation``；
    叶节点是 Token 的起点，分支节点取第一个子节点的位置），没有位置信息时
    三个字段都是 0。
    """

    __slots__ = ("name", "text", "_location", "children")

    def __init__(self, name="", text="", location=None):
        self.name = name
        self.text = text
        self._location = (ParserLocation(0, 0, 0) if location is None
                          else location)
        self.children = []

    @property
    def location(self):
        """节点覆盖文本的起点（``ParserLocation``）。

        叶节点是 Token 的起点；分支节点取第一个有位置的子节点（按需计算，
        所以先建父节点再填子节点也对）；都没有时三个字段都是 0。
        """
        if self._location.line == 0:
            for child in self.children:
                found = child.location
                if found.line != 0:
                    return found
        return self._location

    @location.setter
    def location(self, value):
        self._location = value

    @property
    def child_count(self):
        """子节点个数。"""
        return len(self.children)

    def child(self, index):
        """取第 index 个子节点；越界返回 ``None``。"""
        if (index < 0) or (index >= len(self.children)):
            return None
        return self.children[index]

    def add_child(self, child):
        """追加一个子节点（``None`` 会被忽略）。"""
        if child is not None:
            self.children.append(child)

    def clone(self):
        """深拷贝整棵子树。"""
        copy = Tree(self.name, self.text, self.location)
        for child in self.children:
            copy.children.append(child.clone())
        return copy

    def to_string(self):
        """取整棵树的缩进文本（每层两个空格）。"""
        lines = []
        _append_tree_text(self, 0, lines)
        return "".join(lines)

    def print(self, stream=None):
        """打印整棵树（缺省写到标准输出）。"""
        target = sys.stdout if stream is None else stream
        target.write(self.to_string())
        target.flush()

    def __repr__(self):
        return "Tree(%r, %r, %d 个子节点)" % (self.name, self.text,
                                              len(self.children))


def _append_tree_text(node, depth, lines):
    """递归拼一棵树的缩进文本。"""
    text = ("  " * depth) + node.name
    if node.text:
        text += "(" + node.text + ")"
    lines.append(text + "\n")
    for child in node.children:
        _append_tree_text(child, depth + 1, lines)


# ============ 字符判定（按 ASCII 语义，和 C 目标的 isalpha / isdigit 对齐）============


def _is_digit(ch):
    """是不是 ASCII 数字（空串返回 False）。"""
    return ("0" <= ch <= "9") if ch else False


def _is_alpha(ch):
    """是不是 ASCII 字母（空串返回 False）。"""
    if not ch:
        return False
    return (("a" <= ch <= "z") or ("A" <= ch <= "Z"))


def _is_alnum(ch):
    """是不是 ASCII 字母或数字（空串返回 False）。"""
    return _is_alpha(ch) or _is_digit(ch)


def _is_word(ch):
    """是不是标识符组成字符（字母 / 数字 / 下划线）。"""
    return _is_alnum(ch) or (ch == "_")


def _is_space(ch):
    """是不是 C 语言的空白字符。"""
    return ch in " \t\n\r\v\f" if ch else False


# 字面量里的 \b 占位符（生成期写成 0x1F）：命中任意一个空白字符。
_BLANK_WILDCARD = "\x1f"


def _lex_rule_hit(rule_text, text, start):
    """固定字面量命中判断（规则里的 \\x1f 是 \\b：命中任意一个空白字符）。"""
    for offset, ch in enumerate(rule_text):
        probe = text[start + offset:start + offset + 1]
        if ch == _BLANK_WILDCARD:
            if not _is_space(probe):
                return False
        elif probe != ch:
            return False
    return True


def _lex_blank_rule_hit(text, start):
    """当前位置能不能开始一个以空白 / \\b 通配开头的固定字面量。"""
    for rule_text, _rule_type, _rule_length, rule_blank, _rule_order \
            in _LEX_RULES:
        if rule_blank and _lex_rule_hit(rule_text, text, start):
            return True
    return False


def _lex_is_skip_char(ch):
    """这个字符在取 Token 前要不要跳过（%space 决定的空白集合）。"""
    return bool(ch) and (ch in _LEX_SKIP_CHARS)


# ============ 词法 / 语法表（生成期算好）============

# ---------- 词法表 ----------
# 固定字面量词法规则：(字面量, Token 类型, 字符数, 首字符是空白/通配, 声明序)，按长度降序。
# 字面量里的 \x1f 是 \b 通配（命中任意一个空白字符）；第 4 项表示
# 该字面量以空白 / 通配开头，跳空白时要先看它能不能命中。
_LEX_RULES = [
    ("123", TOKEN_NUM, 3, False, 0),
    ("+", TOKEN_PLUS, 1, False, 1),
]
# 取 Token 前跳过的空白字符（%space；空串表示一个都不跳过）。
_LEX_SKIP_CHARS = " \t\n\x0b\x0c\r"
# 关键字表：%define / %token 里像标识符的字面量。
_KEYWORDS = {
}
# %token regex 声明的 Token：与固定字面量一起做最长匹配，
# 同长度时字面量优先（关键字不会被正则吃掉）。
_REGEX_RULES = [
]
# %identifier 声明的标识符正则（命中关键字时换成关键字 Token）；
# 没写 %identifier 时是 None，词法器退回内建的 C 风格标识符。
_IDENTIFIER_RE = None
# %commit / %trivia 声明的片段：(正则, 类型名, 是否 skip, 声明序)，
# 与 %token 规则共用一份最长匹配；没写时是空表。
_COMMIT_RES = [
]
COMMIT_ALIASES = {
}

# ---------- 分析表 ----------
# 预测分析表：单元里的产生式编号，-1 表示没有可用产生式。
# 列：k = 1 是 Token 号；k = 0 只有一列；k >= 2 是 _LOOKAHEAD_COLUMN 里的列号。
_LL_TABLE = [
    [-1, -1, -1, 0, -1, -1],
    [-1, -1, -1, -1, 1, 2],
    [-1, -1, -1, 3, -1, -1],
]
_PRODUCTION_IS_LEFT_EMPTY = [
            0, 0, 0, 0]
# FOLLOW 集：每个非终结符的 FOLLOW（Token 号集合），错误恢复用。
_LL_FOLLOW = (
    frozenset((TOKEN_END,)),
    frozenset((TOKEN_END,)),
    frozenset((TOKEN_END,)),
)

# ---------- 语法树表 ----------
# 语法树元数据：右部符号表（终结符用下标，非终结符用
# TERMINAL_COUNT + 下标）。
_TREE_PROD_START = [
            0, 2, 4, 4]
_TREE_PROD_LENGTH = [
            2, 2, 0, 1]
_TREE_PROD_SYMBOLS = [
            3, 7, 4, 6, 6]

# %sync 声明的同步 Token / error 伪终结符。
_SYNC_TOKENS = frozenset(())
_HAS_SYNC_TOKENS = False
_HAS_ERROR_TOKEN = False
_ERROR_TOKEN_ID = 0

# 非终结符名表（%tree 建内部分支节点用）。
_TREE_NONTERM_NAMES = [
    "a",
    "b",
    "s",
]


# ============ 内部辅助（语义结果壳 / 建树）============


class _Holder(object):
    """一次归约的语义结果壳：动作里的 ``$$`` 就是它的 ``value``。"""

    __slots__ = ("value",)

    def __init__(self):
        self.value = None


class _LlFrame(object):
    """LL(1) 语义帧：一个非终结符展开期间的全部语义槽。"""

    __slots__ = ("parent_frame", "parent_value", "values", "names",
                 "result_value", "discarded")

    def __init__(self):
        self.parent_frame = _INVALID_INDEX
        self.parent_value = 0
        self.values = [None] * (_VALUE_SLOTS + 1)
        self.names = [""] * (_VALUE_SLOTS + 1)
        self.result_value = None
        self.discarded = False


# LL(1) 分析栈上的项目类型。
_ITEM_TERMINAL = 0     # 终结符：与 lookahead 比对
_ITEM_NONTERM = 1      # 非终结符：查预测分析表展开
_ITEM_ACTION = 2       # 语义动作：执行后完成语义帧
_ITEM_ACTION_KEEP = 3  # 语义动作：执行后保留语义帧（左递归基线规则）
_ITEM_FORWARD = 4      # 转发语义槽：$n 就是本产生式的结果
_ITEM_LEFT_LOOP = 5    # 左递归尾部：接着展开或收尾
_ITEM_TREE_END = 6     # 语法树：闭合当前节点


def _is_sync_token(token):
    """这是一个同步 Token 吗（``%sync``）。

    没写 %sync 时恒为 False：错误恢复里那些 panic 代码根本不会走到。
    """
    return token in _SYNC_TOKENS


def _token_type_text(type_id):
    """取 Token 类型名（与 C 目标的 ``Parser_TokenName`` 同义）。"""
    name = token_name(type_id)
    return name if name is not None else "UNKNOWN"


def _lex_regex_match(pattern, text, start):
    """用 Python 正则从 ``start`` 起匹配，返回匹配到的字符数（0 = 不匹配）。

    词法器要的是「这个位置能匹配多长就匹配多长」，Python 的 ``re`` 按贪婪语义
    给出的就是最长匹配（``%token regex`` / ``%identifier`` / ``%commit`` 的正则
    都在模块加载时用 `re.compile` 编译好，存在 ``_REGEX_RULES`` 等表里）。
    多条规则之间谁长用谁，长度相同再按声明序——由调用方比较。

    :param pattern: ``re.compile`` 出来的正则；``None`` 表示没声明。
    :param text: 输入文本。
    :param start: 起始下标。
    :return: 匹配到的字符数（0 表示不匹配）。
    """
    if pattern is None:
        return 0
    if isinstance(pattern, tuple) and len(pattern) == 2:
        # --lexer dfa：pattern 是 (转移表, 接受表)，按字节走表。
        trans, accept = pattern
        width = len(_LEX_CLASS_MAP)
        state = 0
        best = 0
        pos = start
        while pos < len(text):
            code = ord(text[pos])
            cls = _LEX_CLASS_MAP[code if code < 256 else 255]
            row = state * width + cls
            if row >= len(trans):
                break
            state = trans[row]
            if state == 0:
                break
            pos += 1
            if state < len(accept) and accept[state]:
                best = pos - start
        return best
    match = pattern.match(text, start)
    if match is None:
        return 0
    return match.end() - start


def _tree_name(symbol_id):
    """非终结符编号 -> 名字（``%tree`` 建内部分支节点用）。"""
    if symbol_id < _NONTERM_COUNT:
        return _TREE_NONTERM_NAMES[symbol_id]
    return "?"


def _make_leaf(token):
    """建一个终结符叶子节点：名字是 Token 类型名，词素是 Token 的显示文本。

    位置取 Token 的起点（行 / 列 / UTF-8 字节偏移）。
    """
    return Tree(_token_type_text(token.type), token_text(token),
                ParserLocation(token.line, token.column, token.offset))


def _make_branch(nodes, name, base, length):
    """把栈上 [base, base + length) 的节点收成一个非终结符节点。

    位置取第一个子节点的位置（节点覆盖文本的起点）。
    """
    node = Tree(name)
    for index in range(length):
        child = nodes[base + index]
        if child is not None:
            node.add_child(child)
    return node


class CalcParser(object):
    """LL(1) 解析器：一次解析的全部状态都在这里。

    同一个解析器实例可以连续解析多次：每次 ``run_text`` / ``run`` /
    ``parse_tree`` 都会先清空上一次的错误表与结果。

    只读查询用 ``errors`` / ``last_error``；最近一次解析的语义结果放在
    ``result``；``%commit`` 收集到的片段在 ``commits``（``ParserCommit``
    列表，按出现顺序）。
    """

    # 分析栈最大深度（`%max_stack_depth`），0 表示不限。
    max_stack_depth = 0
    # 一次解析最多记录多少条错误（`%max_errors`）。
    max_errors = 8
    # 恢复成功后要连续移进多少个真实 Token 才退出错误状态
    # （`%error_recovery_tokens`）。
    error_recovery_tokens = 3
    # 语义动作里 `$1..$n` 的槽位个数。
    value_slots = _VALUE_SLOTS

    def __init__(self):
        # 错误表与最近一次解析的结果
        self._error_formatter = None
        self._errors = []
        self.result = None
        # %commit 收集到的片段（ParserCommit 列表；没有 %commit 时恒为空）
        self.commits = []
        # 输入与 lookahead
        self._input = ""
        self._text_pos = 0
        self._text_mode = True
        self._tokens = ()
        self._token_pos = 0
        self._current = Token()
        # LR(k) / LALR(k)：current 之后的 k-1 个 Token（k = 1 时是空列表）
        self._lookahead = []
        self._line = 1
        self._column = 1
        # 当前输入位置的 UTF-8 字节偏移（0 起；current_location 用）
        self._byte_pos = 0
        self._lexeme = ""
        self._error_status = 0
        # LR 分析栈：状态 / 符号 / 语义值 / 变量名 / 语法树节点
        self._states = []
        self._symbols = []
        self._values = []
        self._names = []
        self._nodes = []
        self._top = 0
        # LL(1)：分析栈 / 语义帧栈 / 根语义值 / 建树路径
        self._ll_stack = []
        self._ll_frames = []
        self._root_result = None
        self._tree_root = None
        self._tree_path = []
    # ---------- 只读查询 ----------

    @property
    def errors(self):
        """本次解析累积的错误（``ParserError`` 列表）。"""
        return self._errors

    @property
    def last_error(self):
        """最近一条错误；没有错误时返回 ``None``。"""
        return self._errors[-1] if self._errors else None

    def set_error_formatter(self, formatter):
        """设置错误提示函数；None 恢复默认，配置跨解析保留。

        :param formatter: 接收 (code, line, column, default_message)，返回字符串。
        """
        if formatter is not None and not callable(formatter):
            raise TypeError("formatter 必须可调用或为 None")
        self._error_formatter = formatter

    def _append_error(self, error):
        """格式化新诊断，保留结构化字段；回调异常传播给调用方。"""
        if self._error_formatter is not None:
            message = self._error_formatter(error.code, error.line,
                                            error.column, error.message)
            if not isinstance(message, str):
                raise TypeError("错误提示函数必须返回字符串")
            error.message = message
        self._errors.append(error)

    def _set_error(self, code, line, column, message):
        """追加一条错误（错误表满时丢弃，与 C 目标的 `PARSER_MAX_ERRORS` 一致）。"""
        if len(self._errors) >= self.max_errors:
            return
        self._append_error(ParserError(code, line, column, message))

    def _set_expected_one_error(self, expected_type):
        """记一条「只期望某一个 Token」的语法错误（例如终结符不匹配）。

        :param expected_type: 期望的 Token 类型。
        """
        if len(self._errors) >= self.max_errors:
            return
        actual = token_name(self._current.type) or "?"
        expected = token_name(expected_type) or "?"
        self._append_error(ParserError(
            STATUS_ERR_EXPECTED, self._current.line, self._current.column,
            "语法错误：期望 %s，实际是 %s" % (expected, actual),
            self._current.type, self._current.text or "", 0, [expected_type],
            self._error_context(self._current.line, self._current.column)))

    def _error_context(self, line, column):
        """拼「出错那一行的原文 + 一行 ^ 指示」；拿不到源文时返回空串。

        :param line: 行号（1 起）。
        :param column: 列号（1 起）。
        """
        if not self._input:
            return ""
        offset = 0
        for _ in range(line - 1):
            end = self._input.find("\n", offset)
            if end < 0:
                return ""
            offset = end + 1
        end = self._input.find("\n", offset)
        if end < 0:
            end = len(self._input)
        text = self._input[offset:end].rstrip("\r")
        caret = max(0, column - 1)
        if caret > len(text):
            caret = len(text)
        return text + "\n" + (" " * caret) + "^"

    def _set_syntax_error(self, row, expected_types):
        """语法错误：带上「期望哪些 Token / 实际是哪个 / 状态号 / 词素」。

        文案五档统一：期望集非空时是「期望 A / B 之一，实际是 C」（只列前 4
        个，其余用「等 N 个」带过；只有一个期望时不写「之一」），期望集为空
        时是 ``_EXPECTED_FALLBACK``。
        :param row: 出错时的行号（LR 是状态号、LL 是栈顶符号编号）。
        :param expected_types: 生成期算好的、这一行期望的 Token 类型列表。
        """
        expected_total = len(expected_types)
        expected = list(expected_types)[:_MAX_EXPECTED]
        listed = min(len(expected), 4)
        names = [token_name(t) or "?" for t in expected[:listed]]
        actual = token_name(self._current.type) or "?"
        if expected_total == 0:
            message = "语法错误：" + _EXPECTED_FALLBACK
        elif expected_total == 1:
            message = "语法错误：期望 %s，实际是 %s" % (names[0], actual)
        else:
            message = "语法错误：期望 " + " / ".join(names)
            if expected_total > listed:
                message += " 等 %d 个" % expected_total
                message += "之一"
            else:
                message += " 之一"
            message += "，实际是 %s" % actual
        if len(self._errors) >= self.max_errors:
            return
        if expected_total:
            code = (STATUS_ERR_UNEXPECTED_EOF
                    if self._current.type == TOKEN_END else STATUS_ERR_EXPECTED)
        else:
            code = STATUS_ERR_SYNTAX
        self._append_error(ParserError(code, self._current.line,
                                        self._current.column, message,
                                        self._current.type,
                                        self._current.text or "",
                                        row, expected,
                                        self._error_context(self._current.line,
                                                            self._current.column)))

    # ---------- 解析入口 ----------

    def _prepare_text(self, text):
        """文本模式：记下输入并读入第一个词法单元。"""
        if text is None:
            text = ""
        elif not isinstance(text, str):
            text = str(text)
        self._input = text
        self._text_pos = 0
        self._text_mode = True
        return self._prepare_common()

    def _prepare_tokens(self, tokens):
        """Token 模式：直接用调用方给的 Token 序列。"""
        self._tokens = tuple(tokens)
        self._token_pos = 0
        self._text_mode = False
        self._input = ""
        self._text_pos = 0
        return self._prepare_common()

    def _prepare_common(self):
        """两种模式共用的复位动作：清错误、清词素、取第一个 lookahead。"""
        self._errors = []
        self.commits = []
        self._lexeme = ""
        self._error_status = 0
        self._line = 1
        self._column = 1
        self._byte_pos = 0
        self._current = Token()
        self.result = None
        if self._advance() != STATUS_OK:
            return STATUS_ERR_LEXER
        return self._fill_lookahead_window()

    def _fill_lookahead_window(self):
        """LR(k) / LALR(k)：把 current 之后的 k-1 个 Token 预先取进窗口。

        窗口头始终是 ``self._current``，所以错误恢复里「不消耗 lookahead」、
        ``yyclearin`` 这些操作都只是挪动窗口。k = 1 时窗口是空的，这里是空操作。
        """
        self._lookahead = [Token() for _ in range(max(0, _LOOKAHEAD_K - 1))]
        if not self._lookahead:
            return STATUS_OK
        head = self._current
        for index in range(len(self._lookahead)):
            status = self._advance()
            if status != STATUS_OK:
                return status
            self._lookahead[index] = self._current
        self._current = head
        return STATUS_OK

    def _advance_window(self):
        """LR(k) / LALR(k)：窗口左移一位（current 前进，末尾补一个新 Token）。"""
        if not self._lookahead:
            return self._advance()
        status = self._advance()
        if status != STATUS_OK:
            return status
        fresh = self._current
        self._current = self._lookahead[0]
        for index in range(len(self._lookahead) - 1):
            self._lookahead[index] = self._lookahead[index + 1]
        self._lookahead[-1] = fresh
        return STATUS_OK

    def _peek_char(self, offset=0):
        """取输入里第 ``_text_pos + offset`` 个字符（越过末尾返回空串）。"""
        index = self._text_pos + offset
        if (index < 0) or (index >= len(self._input)):
            return ""
        return self._input[index]

    def _read_char(self):
        """读一个字符并维护行列号与 UTF-8 字节偏移。"""
        ch = self._input[self._text_pos]
        self._text_pos += 1
        self._byte_pos += 1 if ord(ch) < 0x80 else len(ch.encode("utf-8"))
        if ch == "\n":
            self._line += 1
            self._column = 1
        else:
            self._column += 1
        return ch

    def current_location(self):
        """当前 lookahead 的位置：行 / 列 + UTF-8 字节偏移。

        行 / 列都是 1 起，``offset`` 是 0 起的 UTF-8 字节偏移（Token 数组
        模式由调用方给的 Token 决定）。语义动作里的 ``$line`` / ``$column``
        读的就是这里的值。

        :return: ``ParserLocation(line, column, offset)``。
        """
        return ParserLocation(self._current.line, self._current.column,
                              self._current.offset)

    def _advance(self):
        """取下一个 lookahead：文本模式走词法器，Token 模式按序号取。"""
        if not self._text_mode:
            if self._token_pos < len(self._tokens):
                self._current = self._tokens[self._token_pos]
                self._token_pos += 1
            else:
                self._current = Token(TOKEN_END)
            return STATUS_OK
        status, token = self._lex_next()
        if status != STATUS_OK:
            # 按细分码给一句人话：未闭合字符串 / 认不出来的字符 / 其它
            if status == STATUS_ERR_LEX_UNTERMINATED:
                why = "字符串没有闭合"
            elif status == STATUS_ERR_LEX_CHAR:
                why = "认不出来的字符"
            else:
                why = "词法解析失败"
            self._set_error(
                status if status in (STATUS_ERR_LEX_UNTERMINATED,
                                     STATUS_ERR_LEX_CHAR)
                else STATUS_ERR_LEXER,
                token.line, token.column, why)
            token.type = TOKEN_INVALID
            self._current = token
            return status
        self._current = token
        return STATUS_OK

    def run_text(self, text):
        """解析一段文本。

        语义结果写进 ``self.result``（失败时是 ``None``）。
        :param text: 输入文本。
        :return: ``STATUS_OK`` 表示成功。
        """
        if self._prepare_text(text) != STATUS_OK:
            return STATUS_ERR_LEXER
        return self._run_loop(False)

    def run(self, tokens):
        """解析已经切好的 Token 序列。

        :param tokens: Token 序列（``Token`` 列表）。
        :return: ``STATUS_OK`` 表示成功。
        """
        if self._prepare_tokens(tokens) != STATUS_OK:
            return STATUS_ERR_LEXER
        return self._run_loop(False)

    def parse_tree(self, text):
        """解析文本并构建语法树（只建树，不跑语义动作）。

        :param text: 输入文本。
        :return: 语法树根；失败返回 ``None``（原因在 ``errors`` 里）。
        """
        self._tree_root = None
        if self._prepare_text(text) != STATUS_OK:
            return None
        if self._run_loop(True) != STATUS_OK:
            return None
        return self._tree_root

    def _run_loop(self, tree_mode):
        """本模式的解析主循环（`%tree` 时只建树）。"""
        return self._run_ll_loop(tree_mode)


    # ---------- 词法器 ----------

    def _lex_next(self):
        """取下一个词法单元。

        ``%commit`` 命中的片段不是 Token：吃掉原文（收进容器或丢掉）后继续
        取，直到拿到真正的 Token 或词法错误。

        :return: ``(状态码, Token)``。
        """
        while True:
            status, token = self._lex_next_raw()
            if status != _LEX_COMMIT_CONSUMED:
                return status, token

    def _lex_next_raw(self):
        """取下一个词法单元（单趟；``%commit`` 命中时返回哨兵状态）。

        顺序与 C 目标一致：双引号字符串（内建，或用户自己声明了 STRING 的
        词法规则时跳过）→ %token regex 与固定字面量一起做最长匹配（字面量
        优先）→ 数字 → 标识符（%identifier 的正则或默认的 C 风格标识符）。

        :return: ``(状态码, Token)``；词法错误时状态码是 ``STATUS_ERR_LEXER``。
        """
        while _lex_is_skip_char(self._peek_char()):
            # 空白也可能是 Token（%define NL "\n" / %token SP "\b"）：
            # 命中以空白开头的字面量就停手，交给词法匹配
            if _lex_blank_rule_hit(self._input, self._text_pos):
                break
            self._read_char()
        token = Token(TOKEN_INVALID, "", None, self._line, self._column,
                      self._byte_pos)
        if self._peek_char() == "":
            token.type = TOKEN_END
            return STATUS_OK, token

        # 内建双引号字符串：词法阶段完成反转义，结果就是语义值。
        if self._peek_char() == '"':
            self._lexeme = ""
            self._read_char()
            while (self._peek_char() != "") and (self._peek_char() != '"'):
                ch = self._read_char()
                if ch == "\\":
                    escaped = self._read_char()
                    if escaped == "n":
                        ch = "\n"
                    elif escaped == "r":
                        ch = "\r"
                    elif escaped == "t":
                        ch = "\t"
                    elif escaped == "\\":
                        ch = "\\"
                    elif escaped == '"':
                        ch = '"'
                    else:
                        return STATUS_ERR_LEXER, token
                self._lexeme += ch
            if self._peek_char() != '"':
                # 读到输入末尾还没等到收尾的引号
                return STATUS_ERR_LEX_UNTERMINATED, token
            self._read_char()
            token.type = TOKEN_STRING
            token.text = self._lexeme
            token.value = self._lexeme
            return STATUS_OK, token

        # 固定字面量与 %token regex 一起做最长匹配，字面量优先。
        best_length = 0
        best_type = TOKEN_INVALID
        best_from_regex = False
        best_wildcard = False
        best_text = ""
        best_order = 0
        start = self._text_pos
        for rule_text, rule_type, rule_length, _rule_blank, rule_order \
                in _LEX_RULES:
            if not _lex_rule_hit(rule_text, self._input, start):
                continue
            last = rule_text[-1]
            nxt = self._peek_char(rule_length)
            if _is_word(last) and _is_word(nxt):
                continue
            if rule_length > best_length:
                best_length = rule_length
                best_type = rule_type
                best_from_regex = False
                best_wildcard = _BLANK_WILDCARD in rule_text
                best_text = rule_text
                best_order = rule_order
        # %commit：与 Token 规则共用一份最长匹配；同长度时按声明序，
        # 先声明优先（skip 命中不算 Token，直接丢掉）。
        commit_length = 0
        commit_index = 0
        for index, (pattern, _commit_type, _commit_skip, _commit_order) \
                in enumerate(_COMMIT_RES):
            matched = _lex_regex_match(pattern, self._input, start)
            if matched > commit_length:
                commit_length = matched
                commit_index = index
        if commit_length and (
                (commit_length > best_length) or
                ((commit_length == best_length) and
                 ((best_type == TOKEN_INVALID) or
                  (_COMMIT_RES[commit_index][3] < best_order)))):
            _pattern, commit_type, commit_skip, _order = _COMMIT_RES[commit_index]
            if not commit_skip and (not self.commits or self.commits[-1].offset < token.offset):
                self.commits.append(ParserCommit(
                    token.line, commit_type, self._input[start:start + commit_length],
                    token.column, token.offset))
            for _ in range(commit_length):
                self._read_char()
            return _LEX_COMMIT_CONSUMED, Token(TOKEN_INVALID, "", None,
                                               self._line, self._column)
        if best_type != TOKEN_INVALID:
            for _ in range(best_length):
                self._read_char()
            token.type = best_type
            if best_from_regex or best_wildcard:
                self._lexeme = self._input[start:start + best_length]
                token.text = self._lexeme
            else:
                token.text = best_text
            token.value = token.text
            return STATUS_OK, token

                # 小数点和指数决定 float，后缀 d 决定 double；后缀 u 只用于整数。
        if _is_digit(self._peek_char()) or (
                (self._peek_char() == ".") and _is_digit(self._peek_char(1))):
            start = self._text_pos
            has_dot = False
            has_exponent = False
            suffix = ""
            while _is_digit(self._peek_char()):
                self._read_char()
            if self._peek_char() == ".":
                has_dot = True
                self._read_char()
                while _is_digit(self._peek_char()):
                    self._read_char()
            if self._peek_char() in ("e", "E"):
                has_exponent = True
                self._read_char()
                if self._peek_char() in ("+", "-"):
                    self._read_char()
                if not _is_digit(self._peek_char()):
                    return STATUS_ERR_LEXER, token
                while _is_digit(self._peek_char()):
                    self._read_char()
            if _is_alpha(self._peek_char()):
                suffix = self._read_char()
            if _is_alpha(self._peek_char()):
                return STATUS_ERR_LEXER, token
            self._lexeme = self._input[start:self._text_pos]
            if suffix:
                self._lexeme = self._lexeme[:-1]
            parsed = self._parse_number(self._lexeme, suffix, has_dot,
                                        has_exponent)
            if parsed is None:
                return STATUS_ERR_LEXER, token
            token.type = TOKEN_NUMBER
            token.text = self._lexeme
            token.value = parsed
            return STATUS_OK, token

                # 标识符：没写 %identifier 时的内建 C 风格标识符（写了的话走
        # python_lexer_identifier_dfa.py 那一份，用正则匹配）。
        if _is_alpha(self._peek_char()) or (self._peek_char() == "_"):
            start = self._text_pos
            while _is_word(self._peek_char()):
                self._read_char()
            self._lexeme = self._input[start:self._text_pos]
            token.type = TOKEN_VARIABLE
            token.text = self._lexeme
            token.value = self._lexeme
            return STATUS_OK, token

        # 一条规则都没命中：认不出来的字符（细分码，与 C / C++17 目标一致）
        return STATUS_ERR_LEX_CHAR, token

    def _parse_number(self, text, suffix, has_dot, has_exponent):
        """把数字词素转成 Python 数值（范围与后缀规则和 C 目标一致）。

        :param text: 去掉后缀的数字文本。
        :param suffix: 后缀字符（空串表示没有后缀）。
        :param has_dot: 是否出现小数点。
        :param has_exponent: 是否出现指数部分。
        :return: ``int`` / ``float``；超出范围或不合法时返回 ``None``。
        """
        try:
            if suffix in ("u", "U"):
                if has_dot or has_exponent:
                    return None
                value = int(text, 10)
                if (value < 0) or (value > 0xFFFFFFFF):
                    return None
                return value
            if suffix in ("d", "D"):
                if (not has_dot) and (not has_exponent):
                    return None
                value = float(text)
                if (value != value) or (value in (float("inf"),
                                                  float("-inf"))):
                    return None
                return value
            if suffix != "":
                return None
            if has_dot or has_exponent:
                return float(text)
            value = int(text, 10)
            if (value < -2147483648) or (value > 2147483647):
                return None
            return value
        except ValueError:
            return None

    # ---------- 语义动作 ----------

    def _apply_action(self, production, values, result):
        """执行一个产生式的语义动作（`$n` 读 values，`$$` 写 result.value）。

        :param production: 产生式编号。
        :param values: 右部语义值列表（``$1`` 就是 ``values[0]``）。
        :param result: 语义结果（动作写它的 ``value``）。
        :return: ``STATUS_OK`` 表示成功。
        """
        if production == 0:
            # 语法文件 tests/gram/parse_python.gram 行 8
            result.value = values[2]
            return STATUS_OK
        elif production == 1:
            # 语法文件 tests/gram/parse_python.gram 行 9
            result.value = values[2]
            return STATUS_OK
        elif production == 2:
            # 语法文件 tests/gram/parse_python.gram 行 10
            result.value = 0
            return STATUS_OK
        elif production == 3:
            # 语法文件 tests/gram/parse_python.gram 行 7
            result.value = values[1]
            return STATUS_OK

        return STATUS_ERR_SYNTAX

    # ---------- yyerrok / yyclearin ----------

    def _yy_err_ok(self):
        """`yyerrok`：清掉「正在恢复」状态，后面的语法错误照常上报。"""
        self._error_status = 0

    def _yy_clearin(self):
        """`yyclearin`：丢掉当前 lookahead（下一个 Token 由主循环再取）。"""
        if self._current.type != TOKEN_END:
            self._advance()


    # ---------- LL(1) 分析驱动 ----------

    def _ll_push(self, kind, symbol, frame_index, value_index, seed_frame=None):
        """压入分析栈项目；达到非零深度上限时返回 ``False``。"""
        if 0 < self.max_stack_depth and len(self._ll_stack) >= self.max_stack_depth:
            return False
        self._ll_stack.append((kind, symbol, frame_index, value_index,
                               seed_frame if seed_frame is not None
                               else _INVALID_INDEX))
        return True

    def _ll_pop(self):
        """弹出分析栈项目。"""
        return self._ll_stack.pop()

    def _ll_expand(self, production, frame_index):
        """按产生式展开语义帧（生成期算好的分支各推一条右部）。

        :param production: 产生式编号。
        :param frame_index: 本产生式所属的语义帧下标。
        """
        if production == 0:
            if not self._ll_push(_ITEM_ACTION, 0, frame_index, 0):
                return STATUS_ERR_STACK
            if not self._ll_push(_ITEM_NONTERM, 1, frame_index, 2):
                return STATUS_ERR_STACK
            if not self._ll_push(_ITEM_TERMINAL, TOKEN_NUM, frame_index, 1):
                return STATUS_ERR_STACK
            return STATUS_OK
        if production == 1:
            if not self._ll_push(_ITEM_ACTION, 1, frame_index, 0):
                return STATUS_ERR_STACK
            if not self._ll_push(_ITEM_NONTERM, 0, frame_index, 2):
                return STATUS_ERR_STACK
            if not self._ll_push(_ITEM_TERMINAL, TOKEN_PLUS, frame_index, 1):
                return STATUS_ERR_STACK
            return STATUS_OK
        if production == 2:
            if not self._ll_push(_ITEM_ACTION, 2, frame_index, 0):
                return STATUS_ERR_STACK
            return STATUS_OK
        if production == 3:
            if not self._ll_push(_ITEM_ACTION, 3, frame_index, 0):
                return STATUS_ERR_STACK
            if not self._ll_push(_ITEM_NONTERM, 0, frame_index, 1):
                return STATUS_ERR_STACK
            return STATUS_OK

        return STATUS_ERR_SYNTAX

    def _ll_execute(self, production, frame_index):
        """执行一个产生式的语义动作（`$n` 读 values，`$$` 写 result.value）。"""
        frame = self._ll_frames[frame_index]
        result = _Holder()
        result.value = frame.result_value
        status = self._apply_action(production, frame.values, result)
        if status != STATUS_OK:
            return status
        frame.result_value = result.value
        return STATUS_OK

    def _ll_forward(self, frame, value_index):
        """转发语义槽：把 `$n` 直接当作本产生式的结果值。"""
        frame.result_value = frame.values[value_index]

    def _ll_complete(self, frame_index):
        """完成语义帧：把结果交给父帧，或作为根结果。"""
        # 错误恢复丢掉的帧还留在栈顶（标了 discarded）：先退掉它们，否则后面
        # 的完成动作会看到「自己的帧不在栈顶」而误报栈错误
        while ((len(self._ll_frames) > (frame_index + 1)) and
               self._ll_frames[-1].discarded):
            self._ll_frames.pop()
        if (not self._ll_frames) or (frame_index != (len(self._ll_frames) - 1)):
            return STATUS_ERR_STACK
        frame = self._ll_frames[frame_index]
        if frame.parent_frame == _INVALID_INDEX:
            self._root_result = frame.result_value
        else:
            parent = self._ll_frames[frame.parent_frame]
            parent.values[frame.parent_value] = frame.result_value
        self._ll_frames.pop()
        return STATUS_OK

    def _ll_capture(self, frame_index, value_index):
        """捕获终结符：记下词素，并把 Token 语义值写进槽位。"""
        if value_index >= self.value_slots:
            return STATUS_ERR_STACK
        frame = self._ll_frames[frame_index]
        frame.names[value_index] = self._current.text
        frame.values[value_index] = self._current.value
        return STATUS_OK

    def _ll_table_column(self):
        """取预测分析表的列号。

        LL(0) 恒为 0（不看 lookahead），LL(1) 用 Token 号，LL(k) 按窗口的 k 元组
        直接查生成期算好的字典；找不到对应的 k 元组时返回 -1。
        """
        if _LOOKAHEAD_K == 0:
            return 0
        if _LOOKAHEAD_K == 1:
            return self._current.type
        code = self._current.type
        scale = _TERMINAL_COUNT
        for index in range(1, _LOOKAHEAD_K):
            code += self._lookahead[index - 1].type * scale
            scale *= _TERMINAL_COUNT
        return _LOOKAHEAD_COLUMN_BY_CODE.get(code, -1)

    def _ll_item_takes(self, index, column, head):
        """栈上第 ``index`` 项能不能**取**当前 Token（主循环能接着走）。

        终结符要相等；非终结符看预测表**这一列**上有没有条目（FIRST，或者可空
        非终结符的 FOLLOW——ε 产生式的那些列）。
        """
        item = self._ll_stack[index]
        kind = item[0]
        if kind == _ITEM_TERMINAL:
            return item[1] == head
        if (kind == _ITEM_NONTERM) or (kind == _ITEM_LEFT_LOOP):
            if item[1] >= _NONTERM_COUNT:
                return False
            return (column >= 0) and (_LL_TABLE[item[1]][column] >= 0)
        return False

    def _ll_item_in_follow(self, index, head):
        """栈上第 ``index`` 项是不是「当前 Token 在它的 FOLLOW 里」。

        非可空非终结符的 FOLLOW 不在预测表里：这个 Token 说明**这一层该结束了**，
        恢复时应当放弃这一层（弹掉它），而不是把 Token 丢掉。
        """
        item = self._ll_stack[index]
        kind = item[0]
        if (kind != _ITEM_NONTERM) and (kind != _ITEM_LEFT_LOOP):
            return False
        if (item[1] >= _NONTERM_COUNT) or (head >= _TERMINAL_COUNT):
            return False
        if not _LL_FOLLOW:
            return False
        return head in _LL_FOLLOW[item[1]]

    def _ll_stack_takes(self, column, head):
        """栈顶能不能取当前 Token。"""
        if not self._ll_stack:
            return False
        return self._ll_item_takes(len(self._ll_stack) - 1, column, head)

    def _ll_stack_in_follow(self, head):
        """栈顶那一项是不是「当前 Token 在它的 FOLLOW 里」。"""
        if not self._ll_stack:
            return False
        return self._ll_item_in_follow(len(self._ll_stack) - 1, head)

    def _ll_deeper_takes(self, column, head):
        """栈顶**之下**还有没有哪一项能取当前 Token（FOLLOW 集恢复用）。"""
        index = len(self._ll_stack) - 1
        while index > 0:
            index -= 1
            if self._ll_item_takes(index, column, head):
                return True
        return False

    def _ll_discard_frame(self, frame):
        """丢弃一个语义帧里还活着的语义值，并把它标成「已丢弃」。"""
        if frame.discarded:
            return
        frame.discarded = True

    def _ll_unwind_frames(self):
        """把帧栈顶这些「已丢弃」的帧一起退掉（帧栈是严格 LIFO）。"""
        while self._ll_frames and self._ll_frames[-1].discarded:
            self._ll_frames.pop()

    def _ll_discard_frames_from(self, frame_index):
        """放弃「第 frame_index 个语义帧以及它里面已经展开的内层帧」。

        错误恢复丢掉一个构造时用它：不能只清一项所属的帧，否则内层帧会留在帧栈
        上，后面外层的 complete 会因为「自己的帧不在栈顶」误报栈错误。
        """
        index = frame_index
        while index < len(self._ll_frames):
            self._ll_discard_frame(self._ll_frames[index])
            index += 1
        self._ll_unwind_frames()

    def _ll_discard_top(self):
        """弹掉栈顶一项，并丢弃它对应语义帧里的语义值。"""
        if not self._ll_stack:
            return
        item = self._ll_pop()
        frame_index = item[2]
        # 帧可能已经随着更内层的帧一起退掉了（帧栈是 LIFO，退掉就没得清）：
        # C 目标那边读到的是被清零的帧，这里对应「越界就当没有」。
        if (frame_index == _INVALID_INDEX) or \
                (frame_index >= len(self._ll_frames)):
            return
        self._ll_discard_frame(self._ll_frames[frame_index])
        self._ll_unwind_frames()

    def _ll_synchronize(self, failed_item):
        """LL 的错误恢复（panic mode）：对齐到「栈上某一项能接受当前 Token」。

        每一步按这个顺序试：
          ① 栈顶能取它（预测表这一列有产生式）→ 对齐完成，主循环继续；
          ② 当前 Token 是 %sync 锚点 → 弹栈到能接受它的位置（写了 %sync 才有）；
          ③ 栈顶那一项「该结束了」（当前 Token 在它的 FOLLOW 里），或者栈里更深处
             有项能取它 → **放弃栈顶那一项所属的构造**（连它里面已展开的内层构造
             一起弹掉，这就是 FOLLOW 集恢复）；
          ④ 谁都不认它 → 丢掉这个 Token，接着看下一个。
        弹栈与丢输入共用一份预算（256 步），病态输入也不会把解析拖死。

        :param failed_item: 刚才出错、被主循环弹掉的那一项（先放回栈上再恢复：
            「丢掉它」还是「丢掉 Token 后重试它」由下面几步自己决定）。
        :return: ``STATUS_OK`` 表示已经对齐（主循环继续）。
        """
        if _LOOKAHEAD_K == 0:
            # LL(0)：预测表只有 ε 一列，没有「当前 Token 属于谁」的信息，
            # FOLLOW 恢复无从判起 → 保持「一错即停」
            return STATUS_ERR_SYNTAX
        # 出错的那一项是主循环弹出来的：放回去，让恢复逻辑统一处理
        self._ll_stack.append(failed_item)
        budget = 256
        while budget > 0:
            column = self._ll_table_column()
            head = self._current.type
            # ① 栈顶能取它 → 对齐完成（主循环能接着推进）
            if self._ll_stack_takes(column, head):
                return STATUS_OK
            # ② %sync 锚点：弹栈到能接受它的位置
            if (_HAS_SYNC_TOKENS) and (self._current.type != TOKEN_END) and \
                    (self._current.type in _SYNC_TOKENS):
                while (budget > 0) and self._ll_stack and \
                        (not self._ll_stack_takes(column, head)):
                    self._ll_discard_top()
                    budget -= 1
                return STATUS_OK if self._ll_stack else STATUS_ERR_SYNTAX
            # ③ FOLLOW 集恢复：栈顶那一项「该结束了」，或者更深处有项能取当前
            #    Token → 放弃「栈顶那一项所属的构造」（连同它里面已经展开的内层
            #    构造），把当前 Token 交给外层
            if self._ll_stack and \
                    (self._ll_stack_in_follow(head) or
                     self._ll_deeper_takes(column, head)):
                frame = self._ll_stack[-1][2]
                if frame == _INVALID_INDEX:
                    self._ll_discard_top()
                    budget -= 1
                    continue
                self._ll_discard_frames_from(frame)
                while (budget > 0) and self._ll_stack and \
                        (self._ll_stack[-1][2] >= frame):
                    self._ll_discard_top()
                    budget -= 1
                continue
            # ④ 没人能接受它：丢掉这个 Token
            if self._current.type == TOKEN_END:
                return STATUS_ERR_SYNTAX
            if self._advance_window() != STATUS_OK:
                return STATUS_ERR_LEXER
            budget -= 1
        return STATUS_ERR_SYNTAX

    def _run_ll_loop(self, tree_mode):
        """非递归预测分析主循环（``%tree`` 时只建树、不跑语义动作）。"""
        self._ll_stack = []
        self._ll_frames = []
        self._root_result = None
        if tree_mode:
            self._tree_root = None
            self._tree_path = []
            return self._run_ll_tree_loop()
        if not self._ll_push(_ITEM_NONTERM, _START_ID, _INVALID_INDEX, 0):
            return STATUS_ERR_STACK
        while self._ll_stack:
            item = self._ll_pop()
            kind = item[0]
            if kind == _ITEM_TERMINAL:
                if self._current.type != item[1]:
                    self._set_expected_one_error(item[1])
                    if self._ll_synchronize(item) != STATUS_OK:
                        return STATUS_ERR_SYNTAX
                    continue
                if self._ll_capture(item[2], item[3]) != STATUS_OK:
                    return STATUS_ERR_STACK
                if self._advance_window() != STATUS_OK:
                    return STATUS_ERR_LEXER
                continue
            if kind == _ITEM_NONTERM:
                column = self._ll_table_column()
                if ((self._current.type >= _TERMINAL_COUNT) or
                        (item[1] >= _NONTERM_COUNT) or (column < 0)):
                    self._set_syntax_error(
                        item[1],
                        _EXPECTED[item[1]] if item[1] < _NONTERM_COUNT else [])
                    if self._ll_synchronize(item) != STATUS_OK:
                        return STATUS_ERR_SYNTAX
                    continue
                production = _LL_TABLE[item[1]][column]
                if production < 0:
                    self._set_syntax_error(item[1], _EXPECTED[item[1]])
                    if self._ll_synchronize(item) != STATUS_OK:
                        return STATUS_ERR_SYNTAX
                    continue
                if 0 < self.max_stack_depth and len(self._ll_frames) >= self.max_stack_depth:
                    self._set_error(STATUS_ERR_STACK, self._current.line,
                                    self._current.column, "语义帧栈已满")
                    return STATUS_ERR_STACK
                frame_index = len(self._ll_frames)
                frame = _LlFrame()
                frame.parent_frame = item[2]
                frame.parent_value = item[3]
                if item[4] != _INVALID_INDEX:
                    frame.values[1] = self._ll_frames[item[4]].result_value
                self._ll_frames.append(frame)
                if self._ll_expand(production, frame_index) != STATUS_OK:
                    self._set_error(STATUS_ERR_STACK, self._current.line,
                                    self._current.column, "分析栈已满")
                    return STATUS_ERR_STACK
                continue
            if kind == _ITEM_LEFT_LOOP:
                frame = self._ll_frames[item[2]]
                column = self._ll_table_column()
                if ((self._current.type >= _TERMINAL_COUNT) or
                        (item[1] >= _NONTERM_COUNT) or (column < 0)):
                    self._set_syntax_error(item[1], _EXPECTED[item[1]] if item[1] < _NONTERM_COUNT else [])
                    if self._ll_synchronize(item) != STATUS_OK:
                        return STATUS_ERR_SYNTAX
                    continue
                production = _LL_TABLE[item[1]][column]
                if production < 0:
                    self._set_syntax_error(item[1], _EXPECTED[item[1]] if item[1] < _NONTERM_COUNT else [])
                    if self._ll_synchronize(item) != STATUS_OK:
                        return STATUS_ERR_SYNTAX
                    continue
                if _PRODUCTION_IS_LEFT_EMPTY[production]:
                    if self._ll_complete(item[2]) != STATUS_OK:
                        return STATUS_ERR_STACK
                else:
                    frame.values[1] = frame.result_value
                    if self._ll_expand(production, item[2]) != STATUS_OK:
                        self._set_error(STATUS_ERR_STACK, self._current.line,
                                        self._current.column, "分析栈已满")
                        return STATUS_ERR_STACK
                continue
            # Action / ActionKeep / Forward：先跑动作，再看要不要收尾
            if kind == _ITEM_FORWARD:
                self._ll_forward(self._ll_frames[item[2]], item[3])
            elif self._ll_execute(item[1], item[2]) != STATUS_OK:
                return STATUS_ERR_SYNTAX
            if (kind != _ITEM_ACTION_KEEP) and (
                    self._ll_complete(item[2]) != STATUS_OK):
                return STATUS_ERR_STACK
        if self._current.type != TOKEN_END:
            self._set_error(STATUS_ERR_SYNTAX, self._current.line,
                            self._current.column, "输入尚未完全消费")
            return STATUS_ERR_SYNTAX
        self.result = self._root_result
        return STATUS_OK

    def _run_ll_tree_loop(self):
        """语法树解析主循环（``%tree``）：只按预测表建树，不跑语义动作。"""
        if not self._ll_push(_ITEM_NONTERM, _START_ID, _INVALID_INDEX, 0):
            return STATUS_ERR_STACK
        while self._ll_stack:
            item = self._ll_pop()
            kind = item[0]
            if kind == _ITEM_TERMINAL:
                if self._current.type != item[1]:
                    self._set_expected_one_error(item[1])
                    return STATUS_ERR_SYNTAX
                if not self._tree_path:
                    return STATUS_ERR_SYNTAX
                self._tree_path[-1].add_child(_make_leaf(self._current))
                if self._advance_window() != STATUS_OK:
                    return STATUS_ERR_LEXER
                continue
            if kind == _ITEM_NONTERM:
                column = self._ll_table_column()
                if ((self._current.type >= _TERMINAL_COUNT) or
                        (item[1] >= _NONTERM_COUNT) or (column < 0)):
                    self._set_syntax_error(
                        item[1],
                        _EXPECTED[item[1]] if item[1] < _NONTERM_COUNT else [])
                    return STATUS_ERR_SYNTAX
                production = _LL_TABLE[item[1]][column]
                if production < 0:
                    self._set_syntax_error(item[1], _EXPECTED[item[1]])
                    return STATUS_ERR_SYNTAX
                if 0 < self.max_stack_depth and len(self._tree_path) >= self.max_stack_depth:
                    self._set_error(STATUS_ERR_STACK, self._current.line,
                                    self._current.column, "语法树节点栈已满")
                    return STATUS_ERR_STACK
                node = Tree(_tree_name(item[1]))
                if not self._tree_path:
                    self._tree_root = node
                else:
                    self._tree_path[-1].add_child(node)
                if not self._ll_push(_ITEM_TREE_END, 0, _INVALID_INDEX, 0):
                    self._set_error(STATUS_ERR_STACK, self._current.line,
                                    self._current.column, "分析栈已满")
                    return STATUS_ERR_STACK
                self._tree_path.append(node)
                rhs_start = _TREE_PROD_START[production]
                rhs_length = _TREE_PROD_LENGTH[production]
                for index in range(rhs_length, 0, -1):
                    symbol = _TREE_PROD_SYMBOLS[rhs_start + index - 1]
                    terminal = symbol < _TERMINAL_COUNT
                    symbol_id = symbol if terminal else (symbol -
                                                         _TERMINAL_COUNT)
                    if not self._ll_push(
                            _ITEM_TERMINAL if terminal else _ITEM_NONTERM,
                            symbol_id, _INVALID_INDEX, 0):
                        self._set_error(STATUS_ERR_STACK, self._current.line,
                                        self._current.column, "分析栈已满")
                        return STATUS_ERR_STACK
                continue
            if kind == _ITEM_TREE_END:
                if not self._tree_path:
                    self._set_error(STATUS_ERR_SYNTAX, self._current.line,
                                    self._current.column, "语法树闭合失败")
                    return STATUS_ERR_SYNTAX
                self._tree_path.pop()
                continue
            self._set_error(STATUS_ERR_SYNTAX, self._current.line,
                            self._current.column, "语法树分析出现未知项目")
            return STATUS_ERR_SYNTAX
        if ((self._tree_root is None) or self._tree_path or
                (self._current.type != TOKEN_END)):
            self._set_error(STATUS_ERR_SYNTAX, self._current.line,
                            self._current.column, "输入尚未完全消费")
            return STATUS_ERR_SYNTAX
        return STATUS_OK



/**
 * parser.cpp —— IELR(1) 解析器实现（C++17）
 *
 * 由 HareParse 自动生成，请勿手工修改。
 *
 * 文件布局：
 *   1) 未命名命名空间：生成期算好的分析表 / 词法 DFA / 树与动作辅助函数；
 *   2) Engine::Private ：词法器与分析驱动（Qt 风格 d-pointer）；
 *   3) 公开 API 定义   ：statusName / tokenName / tokenText / Tree / Engine。
 *
 * 内存全部由标准库管理（ParserMemory::String / std::string_view / std::vector /
 * std::unique_ptr），可由 PARSER_MEMORY_NAMESPACE 指定自定义分配器。
 */

#include "app_parser.hpp"

#include <algorithm>
#include <array>
#include <cctype>
#include <cerrno>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <deque>
#include <memory>
#include <map>
#include <regex>
#include <string>
#include <string_view>
#include <unordered_map>
#include <utility>
#include <vector>

namespace app
{

namespace
{
/* ============ 生成期算好的表：词法 DFA / ACTION-GOTO / 预测分析表 ============ */

/// Token 名称表：下标就是 TokenType 的值。
inline constexpr const char *const kTokenNames[][2] =
{
    {"STRING", ""},
    {"NUMBER", ""},
    {"VARIABLE", ""},
    {"NUM", ""},
    {"ID", ""},
    {"NAME", ""},
    {"END", ""},
    {"INVALID", ""}
};

/* ---------- 词法表 ---------- */
/// 固定字面量词法规则（按长度降序；表尾是一个哨兵）。
struct LexRule
{
    const char *text;     ///< 字面量（UTF-8；\b 通配写成 0x1F）
    std::uint32_t length; ///< 字节长度
    TokenType type;       ///< 命中的 Token 类型
    bool blankFirst;      ///< 首字节是空白 / \b：跳空白时先看它
    bool wildcard;        ///< 含 \b 通配：命中后词素按输入抄一份
    int order;            ///< 词法声明序（%commit 同长度比较用）
};

inline constexpr LexRule kLexRules[] =
{
    { "123", 3u, TOKEN_NUM, false, false, 0 },
    { "x", 1u, TOKEN_ID, false, false, 1 },
    { nullptr, 0u, TokenType::TOKEN_END, false, false, 0 }
};

/// 关键字表项。
struct Keyword
{
    const char *text;      ///< 字面量
    TokenType type;        ///< 对应的 Token
    std::size_t length;    ///< 字面量字节数，先比长度再 strcmp
};

/// 关键字表：%define / %token 里像标识符的字面量。
inline constexpr Keyword kKeywords[] =
{
    { "x", TOKEN_ID, sizeof("x") - 1u }
};

/**
 * @brief 关键字查表。
 * @param pText 文本。
 * @return 关键字对应的 Token；不是关键字时返回 TOKEN_INVALID。
 */
inline TokenType keywordType(const char *pText)
{
    if (pText == nullptr)
    {
        return TokenType::TOKEN_INVALID;
    }
    const std::size_t length = std::strlen(pText);
    for (const Keyword &entry : kKeywords)
    {
        if ((entry.length != length) || (std::strcmp(pText, entry.text) != 0))
        {
            continue;
        }
        return entry.type;
    }
    return TokenType::TOKEN_INVALID;
}

/* %token regex / %identifier / %commit 的正则：用标准库 <regex> 在每个
 * 位置各做一次最长匹配（ECMAScript 语法，见 lexRegexMatch）。 */
using LexRegex = std::regex;
/** @brief 选择显式 Unicode 程序，或将 (?i) 转换为标准库选项。
 * @param pattern 正则文本。 @return 已编译规则。
 */
inline LexRegex lexCompileRegex(const char *pattern = "")
{
    bool ignoreCase = false;
    while (std::strncmp(pattern, "(?", 2u) == 0)
    {
        const char *end = pattern + 2u;
        while (*end == 'i') ++end;
        if (end == pattern + 2u || *end != ')') break;
        ignoreCase = true;
        pattern = end + 1u;
    }
    const auto flags = std::regex_constants::ECMAScript |
        (ignoreCase ? std::regex_constants::icase : std::regex_constants::syntax_option_type{});
    return std::regex(pattern, flags);
}
/* %token regex 声明的 Token：与固定字面量一起做最长匹配 */
inline const LexRegex kRegexRes[] =
{
    lexCompileRegex("[A-Za-z_][A-Za-z0-9_]*")
};
inline constexpr TokenType kRegexTypes[] =
{
    TOKEN_NAME
};
/* 每条形如 %token regex 的声明序（%commit 同长度比较用） */
inline constexpr int kRegexOrders[] =
{
    2
};
inline constexpr std::uint32_t kRegexCount = 1u;

/* %commit 声明的片段：与 %token 一起做最长匹配；同长度时按声明序先声明优先。 */
inline const LexRegex kCommitRes[] =
{
    lexCompileRegex("//[^\\n]*")
};
inline constexpr const char *const kCommitTypes[][2] =
{
    {"skip", ""}
};
inline constexpr std::uint8_t kCommitSkips[] =
{
    1u
};
inline constexpr int kCommitOrders[] =
{
    3
};
inline constexpr std::size_t kCommitCount = 1u;

/* %identifier 声明的标识符正则 */
inline const LexRegex kIdentifierRe = lexCompileRegex("[A-Za-z_][A-Za-z0-9_]*");

/**
 * @brief 用 std::regex 从 text[pos] 起匹配，返回匹配到的字节数（0 = 不匹配）。
 *
 * 每条规则按 ECMAScript 的分支顺序及贪婪 / 非贪婪语义匹配；词法器再在
 * 各条规则的结果之间取最长者。`match_continuous` 保证匹配必须从
 * pos 起（std::regex_search 默认是往后找）。
 * @param pattern 正则。
 * @param text 输入文本。
 * @param pos 起始位置。
 * @param limits 有序运行时的可选预算，标准库路径不提供预算保证。
 * @param result 可空的结构化结果输出。
 * @return 匹配到的字节数（0 表示不匹配）。
 */
inline std::uint32_t lexRegexMatch(const LexRegex &pattern,
                                   const ParserMemory::String &text,
                                   std::size_t pos,
                                   const PeRegexLimits *limits = nullptr,
                                   PeRegexResult *result = nullptr)
{
    if (pos > text.size())
    {
        return 0u;
    }
    const std::regex &standard = pattern;
    if (result != nullptr) *result = {};
    (void)limits;
    std::cmatch match;
    const char *const pBegin = text.data() + pos;
    const char *const pEnd = text.data() + text.size();
#if defined(__cpp_exceptions) || defined(_CPPUNWIND)
    try
#endif
    {
        if (!std::regex_search(pBegin, pEnd, match, standard,
                               std::regex_constants::match_continuous)) return 0u;
        if (result != nullptr) {
            result->status = PE_REGEX_MATCH;
            result->byteLength = static_cast<std::size_t>(match.length());
        }
        return static_cast<std::uint32_t>(match.length());
    }
#if defined(__cpp_exceptions) || defined(_CPPUNWIND)
    catch (const std::bad_alloc &) {
        if (result != nullptr) result->status = PE_REGEX_NO_MEMORY;
        return 0u;
    } catch (const std::regex_error &error) {
        if (result != nullptr) result->status =
            (error.code() == std::regex_constants::error_space ||
             error.code() == std::regex_constants::error_stack) ? PE_REGEX_NO_MEMORY : PE_REGEX_LIMIT;
        return 0u;
    }
#endif
}

/**
 * @brief 取最长标识符前缀长度。
 * @param text 输入文本。
 * @param pos 起始位置。
 * @param limits 可选预算。
 * @param result 可空的结构化结果输出。
 * @return 长度（0 表示不是标识符开头）。
 */
inline std::uint32_t identifierLength(const ParserMemory::String &text,
                                      std::size_t pos,
                                   const PeRegexLimits *limits = nullptr,
                                   PeRegexResult *result = nullptr)
{
    return lexRegexMatch(kIdentifierRe, text, pos, limits, result);
}


/* ---------- 分析表 ---------- */
/* ACTION：0 出错，>0 移进到 action-1，<0 归约 -action-1，INT32_MAX 接受；GOTO：0xFFFF 出错。 */
inline constexpr std::int32_t kAction[5][7] =
{
    { 0, 0, 0, 0, 4, 0, 0 },
    { 0, 0, 0, 0, 0, 0, INT32_MAX },
    { 0, 0, 0, 5, 0, 0, -4 },
    { 0, 0, 0, -3, 0, 0, -3 },
    { 0, 0, 0, -2, 0, 0, -2 }
};
/* LR(k) / LALR(k)：第二层 ACTION——按 k 元组展望符建列的归约/接受（编码同第一层）。k = 1 时不用这一层。 */
inline constexpr std::int32_t kReduce[5][1] =
{
    { 0 },
    { 0 },
    { 0 },
    { 0 },
    { 0 }
};
/// 每列的 k 个 Token 号（信息用；运行时按下面的编码查）。
inline constexpr std::uint16_t kLookaheadKeys[1][1] =
{
    { 0u }
};
/// 列编码（升序）与对应的列号，运行时二分查找。
inline constexpr std::int64_t kLookaheadCode[1] =
{
    0
};
inline constexpr std::uint16_t kLookaheadColumn[1] =
{
    0u
};

inline constexpr std::uint16_t kGoto[5][3] =
{
    { 0xFFFFu, 2, 1 },
    { 0xFFFFu, 0xFFFFu, 0xFFFFu },
    { 0xFFFFu, 0xFFFFu, 0xFFFFu },
    { 0xFFFFu, 0xFFFFu, 0xFFFFu },
    { 0xFFFFu, 0xFFFFu, 0xFFFFu }
};
inline constexpr std::uint16_t kProductionLength[] =
{
    1u, 2u, 1u, 1u
};
inline constexpr std::uint16_t kProductionLhs[] =
{
    0u, 1u, 1u, 2u
};





/* ============ 内部常量、Token 语义值钩子与错误表 ============ */

/// 文法里是否写了 error 产生式（写了才能把 error 当伪 Token 移进）。
inline constexpr bool kHasErrorToken = false;
/// error 伪终结符在终结符表里的列号（没写 error 产生式时是 0）。
inline constexpr std::uint16_t kErrorTokenId = 0u;
/// 文法里是否声明了 %sync。
inline constexpr bool kHasSyncTokens = true;

/**
 * @brief 一次归约的语义结果。
 *
 * 语义动作里的 `$$` 翻成 `result.value`（`$n` 翻成 `stack->values[...]`），
 * LR / LL 两条驱动共用这一个壳子。
 */
struct ParseResult
{
    ParserValue_T value{}; ///< `$$`
};

/**
 * @brief 把状态码转成错误码数值（与 C 目标的 PARSER_ERR_* 一一对应）。
 * @param status 状态码。
 * @return 数值形式。
 */
inline std::int32_t failCode(Status status) noexcept
{
    return static_cast<std::int32_t>(status);
}

/**
 * @brief 取 Token 类型名（与 C 目标的 Parser_TokenName 同义，越界时 "UNKNOWN"）。
 * @param type Token 类型。
 * @return 只读名字。
 */
inline ParserMemory::String tokenTypeText(TokenType type)
{
    const char *name = tokenName(type);
    return (name != nullptr) ? ParserMemory::String(name) : ParserMemory::String("UNKNOWN");
}

/**
 * @brief 取 Token 的语义值。
 *
 * 用户定义了 PARSER_USER_TOKEN_VALUE(pToken) 就用用户的；没定义时按文法
 * 选的语义值模型给零值（写了 %union 时词法器已经按 `%token <成员>` 把词素
 * 写进 value，直接读 `pToken->value` 就是语义值）。
 */
inline ParserValue_T tokenValue(const Token &token)
{
#ifdef PARSER_USER_TOKEN_VALUE
    return PARSER_USER_TOKEN_VALUE(&token);
#else
    (void)token;
    return ParserValue_T{};
#endif
}

/**
 * @brief 这是一个同步 Token 吗（`%sync`）。
 *
 * 没写 %sync 时恒为 false：错误恢复里那些 panic 代码仍然编译，但永远不生效。
 */
inline bool isSyncToken(std::uint16_t type) noexcept
{
    switch (type)
    {
        case TOKEN_NUM: return true;
    default: return false;
    }
}

/* ---------- 文法规模（全部来自生成期，运行期只读） ---------- */

/// 终结符个数（含 END）。
inline constexpr std::uint32_t kTerminalCount = 7u;
/// 非终结符个数。
inline constexpr std::uint32_t kNontermCount = 3u;
/// 起始非终结符编号。
inline constexpr std::uint16_t kStartId = 0u;
/// LR 自动机状态个数（LL(1) 模式没有状态机，这里是 0）。
inline constexpr std::uint32_t kStateCount = 5u;
/// ACTION 表里的「接受」标记。
inline constexpr std::int32_t kAcceptAction = INT32_MAX;
/// LR(k) / LALR(k) 的展望符长度 k（其余模式都是 1）。
inline constexpr std::uint32_t kLookaheadK = 1u;
/**
 * @brief 归约层的列数（k > 1 时才有归约层；k = 1 时为 0）。
 *
 * k > 1 时 ACTION 分两层：`kAction` 放移进，`kReduce` 按 k 元组展望符建列。
 * k = 1 时归约都在 `kAction` 里，这一层不查。
 */
inline constexpr std::uint32_t kLookaheadColumnCount = 0u;
/// 无效下标（对应 C 目标的 PARSER_INVALID_INDEX）。
inline constexpr std::uint16_t kInvalidIndex = 0xFFFFu;
/// 无效状态（对应 C 目标的 UINT16_MAX）。
inline constexpr std::uint16_t kInvalidState = 0xFFFFu;
/// 每条错误最多记几个「期望 Token」；期望表按行（LR 状态 / LL 非终结符）排布。
inline constexpr std::uint32_t kMaxExpected = 8u;
inline constexpr std::uint32_t kExpectedRowCount = 5u;
/// 期望集为空时的兜底说明（LL 说「产生式」、LR 说「动作」；五档同文案）。
inline constexpr const char *kExpectedFallback = "该状态下无可用动作";
/// 非终结符名表（%tree 建树用；LR 归约时把编号翻成名字）。
inline constexpr const char *const kTreeNontermNames[] =
{
    "__ielr_start",
    "a",
    "s"
};
/// 每一行「期望哪些 Token」：语法错误时填 Error::expected()。
/// 用 32 位：大文法（上百个 Token）的期望表偏移会超过 16 位范围，
/// 收窄到 uint16 会截断偏移并读越界，这里不能改回 uint16。
inline constexpr std::uint32_t kExpectedStart[6] =
{
    0u, 1u, 2u, 4u, 6u, 8u
};
inline constexpr std::uint32_t kExpectedData[] =
{
    4u, 6u, 3u, 6u, 3u, 6u, 3u, 6u
};

/* ============ 语法树辅助：建叶子 / 建分支 / 深拷贝 / 打印 ============ */

/// 名字为空时的兜底（保证树里不会出现 nullptr）。
[[maybe_unused]] ParserMemory::String symbolOrPlaceholder(const char *name)
{
    return (name != nullptr) ? ParserMemory::String(name) : ParserMemory::String("?");
}

/// 建一个终结符叶子节点：名字是 Token 类型名，词素是 Token 的显示文本。
[[maybe_unused]] ParserMemory::UniquePtr<Tree> makeLeaf(const Token &token)
{
    ParserLocation location;
    location.line = static_cast<int>(token.line);
    location.column = static_cast<int>(token.column);
    location.offset = static_cast<int>(token.offset);
    return ParserMemory::makeUnique<Tree>(symbolOrPlaceholder(tokenName(token.type)),
                                  tokenText(token), location);
}

/// 把栈上 [base, base + length) 的节点收成一个非终结符节点。
[[maybe_unused]] ParserMemory::UniquePtr<Tree> makeBranch(
    ParserMemory::Vector<ParserMemory::UniquePtr<Tree>> &nodes, const char *name,
    std::size_t base, std::size_t length)
{
    ParserMemory::UniquePtr<Tree> node =
        ParserMemory::makeUnique<Tree>(symbolOrPlaceholder(name));
    for (std::size_t index = 0u; index < length; ++index)
    {
        ParserMemory::UniquePtr<Tree> &child = nodes[base + index];
        if (child != nullptr)
        {
            node->addChild(std::move(child));
        }
    }
    return node;
}

/// 深拷贝一棵树。
[[maybe_unused]] ParserMemory::UniquePtr<Tree> cloneTree(const Tree &source)
{
    ParserMemory::UniquePtr<Tree> copy =
        ParserMemory::makeUnique<Tree>(source.name(), source.text(),
                               source.location());
    for (std::size_t index = 0u; index < source.childCount(); ++index)
    {
        const Tree *child = source.child(index);
        if (child != nullptr)
        {
            copy->addChild(cloneTree(*child));
        }
    }
    return copy;
}

/// 非终结符编号 -> 名字（%tree 建内部分支节点用）。
[[maybe_unused]] inline const char *treeTreeName(std::uint16_t id) noexcept
{
    return (id < kNontermCount) ? kTreeNontermNames[id] : nullptr;
}

/// 递归拼一棵树的缩进文本。
[[maybe_unused]] void appendTreeText(const Tree &node, std::size_t depth,
                                     ParserMemory::String &out)
{
    out.append(depth * 2u, ' ');
    out += node.name();
    if (!node.text().empty())
    {
        out += '(';
        out += node.text();
        out += ')';
    }
    out += '\n';
    for (std::size_t index = 0u; index < node.childCount(); ++index)
    {
        const Tree *child = node.child(index);
        if (child != nullptr)
        {
            appendTreeText(*child, depth + 1u, out);
        }
    }
}

}

class Engine::Private
{
public:
    RegexLimits m_regexLimits{}; ///< 当前实例的正则预算。
    RegexMatchResult m_regexResult{}; ///< 最近匹配或本次解析的首个资源失败。

    /** @brief 统一格式化并保存错误，保留结构化诊断字段。 */
    template<class... Extra>
    void appendError(std::int32_t code, std::uint32_t line, std::uint32_t column,
                     ParserMemory::String message, Extra&&... extra)
    {
        if (m_errorFormatter) message = m_errorFormatter(code, line, column, message);
        m_errors.emplace_back(code, line, column, std::move(message),
                              std::forward<Extra>(extra)...);
    }
    ErrorFormatter m_errorFormatter; ///< 调用方提供的错误提示函数。

    /* ---------- 错误表 ---------- */

    /// @return 本次解析累积的错误。
    ParserMemory::Vector<Error> &errors() noexcept { return m_errors; }

    /// @return 最近一条错误；没有错误时返回 nullptr。
    const Error *lastError() const noexcept
    {
        return m_errors.empty() ? nullptr : &m_errors.back();
    }

    /// 追加一条错误（错误表满时丢弃，与 C 目标的 PARSER_MAX_ERRORS 一致）。
    void setError(std::int32_t code, std::uint32_t line, std::uint32_t column,
                  ParserMemory::String message)
    {
        if (m_errors.size() >= kMaxErrors)
        {
            return;
        }
        appendError(code, line, column, std::move(message));
    }

    /// 记一条「期望某个 Token」的语法错误（终结符不匹配时用，文案与 C 目标一致）。
    void setExpectedOneError(std::uint16_t expectedType)
    {
        const char *pExpected =
            tokenName(static_cast<TokenType>(expectedType));
        ParserMemory::String message = "语法错误：期望 ";
        message += (pExpected != nullptr) ? pExpected : "?";
        message += "，实际是 ";
        message += tokenTypeText(m_current.type);
        if (m_errors.size() >= kMaxErrors)
        {
            return;
        }
        appendError(static_cast<std::int32_t>(Status::ErrExpected),
                              m_current.line, m_current.column,
                              std::move(message),
                              static_cast<std::uint32_t>(m_current.type),
                              ParserMemory::String(m_current.text), 0u,
                              ParserMemory::Vector<std::uint32_t>{static_cast<std::uint32_t>(
                                  expectedType)},
                              buildErrorContext(m_current.line,
                                                m_current.column));
    }

    /**
     * @brief 记一条「语法错误」：带上期望集合、实际 Token、状态号与词素。
     *
     * 文案五档统一：
     *   - 期望集非空：「语法错误：期望 A / B 之一，实际是 C」（只列前 4 个，
     *     其余用「等 N 个」带过；只有一个期望时不写「之一」）；
     *   - 期望集为空：「语法错误：<kExpectedFallback>」。
     * @param row 出错时的行（LR 是状态号、LL 是栈顶符号编号）。
     */
    void setSyntaxError(std::uint32_t row)
    {
        ParserMemory::Vector<std::uint32_t> expected;
        std::uint32_t total = 0u;
        if (row < kExpectedRowCount)
        {
            const std::uint32_t begin = kExpectedStart[row];
            const std::uint32_t end = kExpectedStart[row + 1u];
            total = end - begin;
            for (std::uint32_t at = begin;
                 (at < end) && (expected.size() < kMaxExpected); ++at)
            {
                expected.push_back(kExpectedData[at]);
            }
        }
        const char *pActual =
            kTokenNames[static_cast<std::size_t>(m_current.type)][0];
        ParserMemory::String message = "语法错误：";
        if (total == 0u)
        {
            message += kExpectedFallback;
        }
        else
        {
            const std::uint32_t listed =
                (expected.size() > 4u)
                    ? 4u
                    : static_cast<std::uint32_t>(expected.size());
            for (std::uint32_t at = 0u; at < listed; ++at)
            {
                const char *name =
                    kTokenNames[static_cast<std::size_t>(expected[at])][0];
                message += (at == 0u) ? "期望 " : " / ";
                message += (name != nullptr) ? name : "?";
            }
            if (total > 1u)
            {
                if (total > listed)
                {
                    message += " 等 " + ParserMemory::toString(total) + " 个";
                    message += "之一";
                }
                else
                {
                    message += " 之一";
                }
            }
            message += "，实际是 ";
            message += (pActual != nullptr) ? pActual : "?";
        }
        std::int32_t code = static_cast<std::int32_t>(Status::ErrSyntax);
        if (total != 0u)
        {
            code = (m_current.type == TokenType::TOKEN_END)
                       ? static_cast<std::int32_t>(Status::ErrUnexpectedEof)
                       : static_cast<std::int32_t>(Status::ErrExpected);
        }
        if (m_errors.size() >= kMaxErrors)
        {
            return;
        }
        appendError(code, m_current.line, m_current.column, message,
                              static_cast<std::uint32_t>(m_current.type),
                              ParserMemory::String(m_current.text), row,
                              std::move(expected),
                              buildErrorContext(m_current.line,
                                                m_current.column));
    }

    /**
     * @brief 拼「出错那一行原文 + 一行 ^ 指示」（文本模式才有源文）。
     * @param line 行号（1 起）。
     * @param column 列号（1 起）。
     * @return 两行文本；拿不到源文时返回空串。
     */
    ParserMemory::String buildErrorContext(std::uint32_t line,
                                  std::uint32_t column) const
    {
        if (m_input.empty())
        {
            return ParserMemory::String();
        }
        std::size_t start = 0u;
        std::uint32_t current = 1u;
        for (std::size_t index = 0u; index < m_input.size(); ++index)
        {
            if (m_input[index] == '\n')
            {
                ++current;
                if (current == line)
                {
                    start = index + 1u;
                    break;
                }
            }
        }
        if (current != line)
        {
            return ParserMemory::String();
        }
        std::size_t end = m_input.find_first_of("\r\n", start);
        if (end == ParserMemory::String::npos)
        {
            end = m_input.size();
        }
        std::size_t caret = (column > 0u) ? (column - 1u) : 0u;
        if (caret > (end - start))
        {
            caret = end - start;
        }
        return m_input.substr(start, end - start) + "\n" +
               ParserMemory::String(caret, ' ') + "^";
    }

    /// 动作里的 `$token`：当前 lookahead 的文本（空文本返回空串）。
    ParserMemory::String currentTokenText() const
    {
        return ParserMemory::String(m_current.text);
    }

    /// 当前 lookahead 的位置；动作里的 `$line` / `$column` 读它。
    ParserLocation currentLocation() const noexcept
    {
        ParserLocation location;
        location.line = static_cast<int>(m_current.line);
        location.column = static_cast<int>(m_current.column);
        location.offset = static_cast<int>(m_current.offset);
        return location;
    }

    /// 动作里的 `$code`：最近一条错误的码；还没有错误时返回 0。
    std::int32_t lastErrorCode() const noexcept
    {
        const Error *entry = lastError();
        return (entry != nullptr) ? entry->code() : 0;
    }

    /// 动作里的 `$message`：最近一条错误的说明；还没有错误时返回空串。
    ParserMemory::String lastErrorMessage() const
    {
        const Error *entry = lastError();
        return (entry != nullptr) ? entry->message() : ParserMemory::String();
    }

    /* ---------- 解析入口 ---------- */

    /**
     * @brief 文本模式：把输入拷一份（保证 '\0' 结尾）并读入第一个词法单元。
     * @param text 输入文本。
     * @return Status::Ok 表示就绪。
     */
    Status prepareText(std::string_view text)
    {
        m_input.assign(text);
        m_text = m_input.c_str();
        m_textPos = 0u;
        m_textMode = true;
        return prepareCommon();
    }

    /**
     * @brief Token 模式：直接用调用方给的 Token 序列。
     * @param tokens Token 序列（解析期间必须保持有效）。
     * @return Status::Ok 表示就绪。
     */
    Status prepareTokens(const ParserMemory::Vector<Token> &tokens)
    {
        m_tokenArray = tokens.data();
        m_tokenCount = tokens.size();
        m_tokenPos = 0u;
        m_textMode = false;
        m_text = nullptr;
        m_textPos = 0u;
        return prepareCommon();
    }

    /// 两种模式共用的复位动作：清错误、清词素、取第一个 lookahead。
    Status prepareCommon()
    {
        m_errors.clear();
        m_regexResult = {};
        m_commits.clear();
        m_lexeme.clear();
        m_errorStatus = 0;
        m_line = 1u;
        m_column = 1u;
        m_current = Token();
        if (advance() != Status::Ok)
        {
            return Status::ErrLexer;
        }
        return fillLookaheadWindow();
    }

    /**
     * @brief LR(k) / LALR(k)：把 current 之后的 k-1 个 Token 预先取进窗口。
     *
     * 窗口头始终是 m_current，所以错误恢复里「不消耗 lookahead」、`yyclearin`
     * 这些操作都只是挪动窗口。k = 1 时窗口是空的，这个函数是空操作。
     * @return Status::Ok 表示就绪。
     */
    Status fillLookaheadWindow()
    {
        m_lookahead.assign(static_cast<std::size_t>(
                               kLookaheadK > 1u ? kLookaheadK - 1u : 0u),
                           Token());
        if (m_lookahead.empty())
        {
            return Status::Ok;
        }
        const Token head = m_current;
        for (std::size_t index = 0u; index < m_lookahead.size(); ++index)
        {
            if (advance() != Status::Ok)
            {
                return Status::ErrLexer;
            }
            m_lookahead[index] = m_current;
        }
        m_current = head;
        return Status::Ok;
    }

    /**
     * @brief LR(k) / LALR(k)：窗口左移一位（current 前进，末尾补一个新 Token）。
     * @return Status::Ok 表示成功。
     */
    Status advanceWindow()
    {
        if (m_lookahead.empty())
        {
            return advance();
        }
        Token fresh;
        if (advance() != Status::Ok)
        {
            return Status::ErrLexer;
        }
        fresh = m_current;
        m_current = m_lookahead.front();
        for (std::size_t index = 0u; index + 1u < m_lookahead.size(); ++index)
        {
            m_lookahead[index] = m_lookahead[index + 1u];
        }
        m_lookahead.back() = fresh;
        return Status::Ok;
    }

    /**
     * @brief 读一个字符并维护行列号（只在文本模式下用）。
     * @return 读到的字符。
     */
    char readChar()
    {
        const char ch = m_text[m_textPos++];
        if (ch == '\n')
        {
            ++m_line;
            m_column = 1u;
        }
        else
        {
            ++m_column;
        }
        return ch;
    }

    /**
     * @brief 取下一个 lookahead：文本模式走词法器，Token 模式按序号取。
     * @return Status::Ok 表示成功。
     */
    Status advance()
    {
        if (!m_textMode)
        {
            if (m_tokenPos < m_tokenCount)
            {
                m_current = m_tokenArray[m_tokenPos++];
            }
            else
            {
                m_current = Token();
                m_current.type = TokenType::TOKEN_END;
            }
            return Status::Ok;
        }
        Token token;
            const Status status = lexNext(token);
            if (status != Status::Ok)
            {
                // 按细分码给一句人话：未闭合字符串 / 认不出来的字符 / 其它
                const char *why =
                    (status == Status::ErrLexUnterminated)
                        ? "字符串没有闭合"
                        : (status == Status::ErrRegexLimit ? "正则匹配超出资源预算" :
                           status == Status::ErrRegexCancelled ? "正则匹配已取消" :
                           status == Status::ErrRegexMemory ? "正则匹配内存不足" :
                           ((status == Status::ErrLexChar) ? "认不出来的字符" : "词法解析失败"));
                setError(failCode(status == Status::ErrLexUnterminated ||
                                          status == Status::ErrLexChar ||
                                          static_cast<int>(status) <= -30
                                      ? status
                                      : Status::ErrLexer),
                         token.line, token.column, why);
            token.type = TokenType::TOKEN_INVALID;
            m_current = token;
            return status;
        }
        m_current = token;
        return Status::Ok;
    }

    /**
     * @brief 解析文本。
     * @param text 输入文本。
     * @param result 输出语义值；可为 nullptr。
     * @return Status::Ok 表示成功。
     */
    Status runText(std::string_view text, ParserValue_T *result)
    {
        const Status ready = prepareText(text);
        if (ready != Status::Ok)
        {
            return Status::ErrLexer;
        }
        ParserMemory::UniquePtr<Tree> ignoredTree;
        return runLoop(result, &ignoredTree);
    }

    /**
     * @brief 解析 Token 序列。
     * @param tokens Token 序列。
     * @param result 输出语义值；可为 nullptr。
     * @return Status::Ok 表示成功。
     */
    Status runTokens(const ParserMemory::Vector<Token> &tokens, ParserValue_T *result)
    {
        const Status ready = prepareTokens(tokens);
        if (ready != Status::Ok)
        {
            return Status::ErrLexer;
        }
        ParserMemory::UniquePtr<Tree> ignoredTree;
        return runLoop(result, &ignoredTree);
    }

    /**
     * @brief 解析文本并构建语法树（只建树，不跑语义动作）。
     * @param text 输入文本。
     * @return 语法树根；失败返回 nullptr（原因在 errors() 里）。
     */
    ParserMemory::UniquePtr<Tree> parseTree(std::string_view text)
    {
        ParserMemory::UniquePtr<Tree> tree;
        if (prepareText(text) != Status::Ok)
        {
            return tree;
        }
        (void)runLoop(nullptr, &tree, true);
        return tree;
    }

    /* ---------- 引擎状态 ---------- */
    ParserMemory::Vector<Error> m_errors;      ///< 本次解析的错误表
    /// %commit 收集到的片段（按出现顺序；跳过空白后按最长匹配识别）
    ParserMemory::Vector<ParserCommit> m_commits;
    ParserMemory::String m_input;              ///< 文本模式的输入副本
    const char *m_text = nullptr;     ///< m_input.c_str()
    std::size_t m_textPos = 0u;       ///< 文本模式的读写位置
    const Token *m_tokenArray = nullptr; ///< Token 数组（调用方所有）
    std::size_t m_tokenCount = 0u;    ///< Token 个数
    std::size_t m_tokenPos = 0u;      ///< 下一个 Token 下标
    bool m_textMode = true;           ///< true：文本模式；false：Token 模式
    Token m_current;                  ///< 当前 lookahead
    /// LR(k) / LALR(k)：current 之后的 k-1 个 Token（k = 1 时为空）
    ParserMemory::Vector<Token> m_lookahead;
    ParserMemory::String m_lexeme;             ///< 词素缓冲
    std::uint32_t m_line = 1u;        ///< 当前行号
    std::uint32_t m_column = 1u;      ///< 当前列号
    std::int32_t m_errorStatus = 0;   ///< >0 表示正处在错误恢复过程中

    /**
     * @brief 固定字面量命中判断（\b 通配命中任意一个空白字符）。
     * @param rule 词法规则。
     * @param pText 文本起点。
     * @return 命中返回 true。
     */
    static bool lexRuleHit(const LexRule &rule, const char *pText)
    {
        if (!rule.wildcard)
        {
            if (pText[0] != rule.text[0])
            {
                return false;
            }
            return std::strncmp(pText, rule.text, rule.length) == 0;
        }
        for (std::uint32_t index = 0u; index < rule.length; ++index)
        {
            if (rule.text[index] == '\x1f')
            {
                const unsigned char ch =
                    static_cast<unsigned char>(pText[index]);
                if ((ch != ' ') && (ch != '\t') && (ch != '\n') &&
                    (ch != '\v') && (ch != '\f') && (ch != '\r'))
                {
                    return false;
                }
            }
            else if (rule.text[index] != pText[index])
            {
                return false;
            }
        }
        return true;
    }

    /**
     * @brief 这个字符在取 Token 前要不要跳过（%space 决定的空白集合）。
     * @param ch 字符。
     * @return 跳过返回 true。
     */
    static bool isSkipChar(unsigned char ch)
    {
        if (ch == '\0')
        {
            return false;
        }
        return std::strchr("\t ", static_cast<int>(ch)) != nullptr;
    }

    /* ---------- 词法器 ---------- */

    /**
     * @brief 取下一个词法单元。
     *
     * 顺序与 C 目标一致：双引号字符串（内建，或用户自己声明了 STRING 的词法
     * 时跳过）→ %token regex 与固定字面量一起做最长匹配（字面量优先）→ 数字
     * → 标识符（%identifier 的 DFA 或默认的 C 风格标识符）。固定字面量命中时
     * 词素直接指向字面量本身，所以 Token::text() 不会失效。
     * @param token 输出词法单元（失败时也会带上行列号）。
     * @return Status::Ok 表示取到；ErrLexer 表示词法错误。
     */
    Status lexNext(Token &token)
    {
        /* %commit 命中时是「吃掉这段原文（收进容器或丢掉）再继续取 Token」，
         * 不是 Token，所以整段套一个循环。 */
        for (;;)
        {
            token = Token();
        while (isSkipChar(static_cast<unsigned char>(m_text[m_textPos])))
        {
            readChar();
        }
            token.line = m_line;
            token.column = m_column;
            const char *pStart = &m_text[m_textPos];
            token.offset = static_cast<std::uint32_t>(m_textPos);
            if (m_regexResult.status < 0) return static_cast<Status>(m_regexResult.status);
            if (*pStart == '\0')
            {
                token.type = TokenType::TOKEN_END;
                return Status::Ok;
            }

        /* 内建双引号字符串：词法阶段完成反转义，结果写进 m_lexeme。 */
        if (*pStart == '"')
        {
            m_lexeme.clear();
            readChar();
            while ((m_text[m_textPos] != '\0') && (m_text[m_textPos] != '"'))
            {
                char ch = readChar();
                if (ch == '\\')
                {
                    const char escaped = readChar();
                    switch (escaped)
                    {
                    case 'n': ch = '\n'; break;
                    case 'r': ch = '\r'; break;
                    case 't': ch = '\t'; break;
                    case '\\': ch = '\\'; break;
                    case '"': ch = '"'; break;
                    default: return Status::ErrLexer;
                    }
                }
                m_lexeme.push_back(ch);
            }
            if (m_text[m_textPos] != '"')
            {
                /* 读到输入末尾还没等到收尾的引号 */
                return Status::ErrLexUnterminated;
            }
            readChar();
            token.type = TokenType::TOKEN_STRING;
            token.text = m_lexeme;
            token.name = m_lexeme.c_str();

            return Status::Ok;
        }

        /* 固定字面量与 %token regex 一起做最长匹配，字面量优先。 */
        {
            std::uint32_t bestLength = 0u;
            TokenType bestType = TokenType::TOKEN_INVALID;
            bool bestFromRegex = false;
            bool bestWildcard = false;
            const char *pBestText = nullptr;
            int bestOrder = 0;
            for (const LexRule &rule : kLexRules)
            {
                if ((rule.text != nullptr) &&
                    lexRuleHit(rule, pStart))
                {
                    const unsigned char last = static_cast<unsigned char>(
                        rule.text[rule.length - 1u]);
                    const unsigned char next =
                        static_cast<unsigned char>(pStart[rule.length]);
                    if (((std::isalnum(last) != 0) || (last == '_')) &&
                        ((std::isalnum(next) != 0) || (next == '_')))
                    {
                        continue;
                    }
                    if (rule.length > bestLength)
                    {
                        bestLength = rule.length;
                        bestType = rule.type;
                        bestFromRegex = false;
                        bestWildcard = rule.wildcard;
                        pBestText = rule.text;
                        bestOrder = rule.order;
                    }
                }
            }
            for (std::uint32_t regexIndex = 0u; regexIndex < kRegexCount;
                 ++regexIndex)
            {
                const std::uint32_t matched =
                    lexRegexMatch(kRegexRes[regexIndex], m_text, m_textPos, &m_regexLimits, &m_regexResult);
                if (m_regexResult.status < 0) return static_cast<Status>(m_regexResult.status);
                if (matched > bestLength)
                {
                    bestLength = matched;
                    bestType = kRegexTypes[regexIndex];
                    bestFromRegex = true;
                    bestOrder = kRegexOrders[regexIndex];
                }
            }
            /* %commit：与 Token 规则共用一份最长匹配；同长度时按
               声明序，先声明优先（skip 命中不算 Token，直接丢掉）。 */
            std::uint32_t commitLength = 0u;
            std::size_t commitIndex = 0u;
            for (std::size_t index = 0u; index < kCommitCount; ++index)
            {
                const std::uint32_t matched =
                    lexRegexMatch(kCommitRes[index], m_text, m_textPos, &m_regexLimits, &m_regexResult);
                if (m_regexResult.status < 0) return static_cast<Status>(m_regexResult.status);
                if (matched > commitLength)
                {
                    commitLength = matched;
                    commitIndex = index;
                }
            }
            if ((commitLength != 0u) &&
                ((commitLength > bestLength) ||
                 ((commitLength == bestLength) &&
                  ((bestType == TokenType::TOKEN_INVALID) ||
                   (kCommitOrders[commitIndex] < bestOrder)))))
            {
                const std::uint32_t commitLine = m_line;
                const char *const pCommitText = pStart;
                if (kCommitSkips[commitIndex] == 0u &&
                    (m_commits.empty() || m_commits.back().offset < token.offset))
                {
                    m_commits.push_back(
                        ParserCommit{static_cast<int>(commitLine),
                                     kCommitTypes[commitIndex][0],
                                     ParserMemory::String(pCommitText, commitLength),
                                     token.column, token.offset});
                }
                for (std::uint32_t index = 0u; index < commitLength; ++index)
                {
                    readChar();
                }
                continue;
            }
            if (bestType != TokenType::TOKEN_INVALID)
            {
                for (std::uint32_t index = 0u; index < bestLength; ++index)
                {
                    readChar();
                }
                token.type = bestType;
                if (bestFromRegex)
                {
                    m_lexeme.assign(pStart, bestLength);
                    token.text = m_lexeme;
                    token.pName = m_lexeme.c_str();
                }
                else if (bestWildcard)
                {
                    /* \b 通配命中：词素要按输入抄一份，不能直接指字面量 */
                    m_lexeme.assign(pStart, bestLength);
                    token.text = m_lexeme;
                    token.pName = m_lexeme.c_str();
                }
                else
                {
                    token.text = pBestText;
                    token.pName = pBestText;
                }
                return Status::Ok;
            }
        }

                    /* 小数点和指数决定 float，后缀 d 决定 double；后缀 u 只用于整数。 */
        if ((std::isdigit(static_cast<unsigned char>(*pStart)) != 0) ||
            ((*pStart == '.') &&
             (std::isdigit(static_cast<unsigned char>(pStart[1])) != 0)))
        {
            char *pEnd = nullptr;
            bool hasDot = false;
            bool hasExponent = false;
            char suffix = '\0';
            double parsed = 0.0;
            while (std::isdigit(
                       static_cast<unsigned char>(m_text[m_textPos])) != 0)
            {
                readChar();
            }
            if (m_text[m_textPos] == '.')
            {
                hasDot = true;
                readChar();
                while (std::isdigit(
                           static_cast<unsigned char>(m_text[m_textPos])) != 0)
                {
                    readChar();
                }
            }
            if ((m_text[m_textPos] == 'e') || (m_text[m_textPos] == 'E'))
            {
                hasExponent = true;
                readChar();
                if ((m_text[m_textPos] == '+') || (m_text[m_textPos] == '-'))
                {
                    readChar();
                }
                if (std::isdigit(
                        static_cast<unsigned char>(m_text[m_textPos])) == 0)
                {
                    return Status::ErrLexer;
                }
                while (std::isdigit(
                           static_cast<unsigned char>(m_text[m_textPos])) != 0)
                {
                    readChar();
                }
            }
            if (std::isalpha(
                    static_cast<unsigned char>(m_text[m_textPos])) != 0)
            {
                suffix = readChar();
            }
            if (std::isalpha(
                    static_cast<unsigned char>(m_text[m_textPos])) != 0)
            {
                return Status::ErrLexer;
            }
            const std::size_t length =
                static_cast<std::size_t>(&m_text[m_textPos] - pStart);
            m_lexeme.assign(pStart, length);
            if (suffix != '\0')
            {
                m_lexeme.resize(length - 1u);
            }
            errno = 0;
            if ((suffix == 'u') || (suffix == 'U'))
            {
                unsigned long value = 0ul;
                if (hasDot || hasExponent)
                {
                    return Status::ErrLexer;
                }
                value = std::strtoul(m_lexeme.c_str(), &pEnd, 10);
                if ((errno == ERANGE) || (*pEnd != '\0') ||
                    (value > UINT32_MAX))
                {
                    return Status::ErrLexer;
                }
                parsed = static_cast<double>(static_cast<std::uint32_t>(value));
            }
            else if ((suffix == 'd') || (suffix == 'D'))
            {
                if (!hasDot && !hasExponent)
                {
                    return Status::ErrLexer;
                }
                parsed = std::strtod(m_lexeme.c_str(), &pEnd);
                if ((errno == ERANGE) || (*pEnd != '\0') ||
                    (std::isfinite(parsed) == 0))
                {
                    return Status::ErrLexer;
                }
            }
            else if (suffix != '\0')
            {
                return Status::ErrLexer;
            }
            else if (hasDot || hasExponent)
            {
                const float value = std::strtof(m_lexeme.c_str(), &pEnd);
                if ((errno == ERANGE) || (*pEnd != '\0') ||
                    (std::isfinite(value) == 0))
                {
                    return Status::ErrLexer;
                }
                parsed = static_cast<double>(value);
            }
            else
            {
                /* 整数可以到 64 位：`Token::value` 只有 32 位，所以**别拿它当准**，
                 * 前端要用整数的话按词素原文（`token.text`）自己解析（`strtoll`）。 */
                const long long value = std::strtoll(m_lexeme.c_str(), &pEnd, 10);
                if ((errno == ERANGE) || (*pEnd != '\0') ||
                    (value < INT64_MIN) || (value > INT64_MAX))
                {
                    return Status::ErrLexer;
                }
                parsed = static_cast<double>(value);
            }
            token.type = TokenType::TOKEN_NUMBER;
            token.text = m_lexeme;
            token.name = m_lexeme.c_str();
            token.value = static_cast<std::int32_t>(parsed);
            return Status::Ok;
        }

                    const std::uint32_t identLength = identifierLength(m_text, m_textPos, &m_regexLimits, &m_regexResult);
                if (m_regexResult.status < 0) return static_cast<Status>(m_regexResult.status);
        if (identLength > 0u)
        {
            for (std::uint32_t index = 0u; index < identLength; ++index)
            {
                readChar();
            }
            m_lexeme.assign(pStart, identLength);
            const TokenType keyword = keywordType(m_lexeme.c_str());
            token.type = (keyword != TokenType::TOKEN_INVALID)
                             ? keyword
                             : TokenType::TOKEN_VARIABLE;
            token.text = m_lexeme;
            token.pName = m_lexeme.c_str();

            return Status::Ok;
        }

            /* 一条规则都没命中：认不出来的字符（细分码） */
            return Status::ErrLexChar;
        }
    }

    /* ---------- LR 分析驱动 ---------- */

    /// LR 分析栈：状态 / 符号 / 语义值 / 变量名 / （%tree）语法树节点。
    struct LrStack
    {
        ParserMemory::Vector<std::uint16_t> states;
        ParserMemory::Vector<std::uint16_t> symbols;
        ParserMemory::Vector<ParserValue_T> values;
        ParserMemory::Vector<ParserMemory::String> names;
        ParserMemory::Vector<ParserMemory::UniquePtr<Tree>> nodes;
        #ifdef PARSER_USER_REDUCTION_LINE
        ParserMemory::Vector<std::size_t> sourceLines; ///< 按需记录符号起始行。
        #endif
        std::size_t top = 0u; ///< 有效槽位数（栈顶下标 = top - 1）

        /// 清空栈但保留各 vector 的容量，避免每次解析重新分配整组缓冲。
        void reset()
        {
            states.clear();
            symbols.clear();
            values.clear();
            names.clear();
            nodes.clear();
#ifdef PARSER_USER_REDUCTION_LINE
            sourceLines.clear();
#endif
            top = 0u;
        }

        /// 保证第 index 个槽位可用（按需扩容，不预分配整条栈）。
        void grow(std::size_t index)
        {
#ifdef PARSER_USER_REDUCTION_LINE
            // 增量恢复可能只带基础栈字段；补齐位置槽，防止访问越界。
            if (sourceLines.size() < states.size()) sourceLines.resize(states.size());
#endif
            if (index < states.size())
            {
                return;
            }
            const std::size_t size = (index < 256u) ? 256u : (index * 2u);
            states.resize(size);
            symbols.resize(size);
            values.resize(size);
            names.resize(size);
            nodes.resize(size);
#ifdef PARSER_USER_REDUCTION_LINE
            sourceLines.resize(size);
#endif
        }

        /// 入栈；达到非零深度上限时返回 false。
        bool push(std::uint16_t state, std::uint16_t symbol,
                  ParserValue_T value, std::string_view name)
        {
            if (kMaxStackDepth != 0 && top >= kMaxStackDepth)
            {
                return false;
            }
            grow(top);
            states[top] = state;
            symbols[top] = symbol;
            values[top] = std::move(value);
            names[top].assign(name);
            nodes[top].reset();
#ifdef PARSER_USER_REDUCTION_LINE
            sourceLines[top] = 0;
#endif
            ++top;
            return true;
        }

        /// 弹到 newTop：语义值 / 变量名 / 语法树节点全部按 RAII 释放。
        void popTo(std::size_t newTop)
        {
            for (std::size_t index = newTop; index < top; ++index)
            {
                values[index] = ParserValue_T{};
                names[index].clear();
                nodes[index].reset();
            }
            top = newTop;
        }

        /// 丢弃栈顶一个槽位（错误恢复用）。
        void discardTop()
        {
            if (top > 0u)
            {
                popTo(top - 1u);
            }
        }
    };

    /**
     * @brief 执行一个产生式的语义动作。
     *
     * 动作里的 `$n` 由生成器翻成 `stack->values[stack->top - k + n - 1]`，
     * 所以这里必须传**指针**（而不是引用），方便调用方换一个栈来跑动作。
     * （top = 右部长度）。
     * @param production 产生式编号。
     * @param stack 分析栈（语义动作读它的 values / names）。
     * @param result 语义结果（$$ 写它的 value）。
     * @return Status::Ok 表示成功。
     */
    Status applyActionCode(std::uint16_t production, LrStack *stack,
                           ParseResult &result)
    {
        (void)stack;
        switch (production)
        {
        case 0u:
        {
            result.value = ParserValue_T{};
            break;
        }
        case 1u:
        {
#line 15 "tests/gram/parse_cpp17.gram"
            result.value = stack->values[stack->top - 2u + 0u] + stack->values[stack->top - 2u + 1u];
#line 1459 "app_parser.cpp"
            
            break;
        }
        case 2u:
        {
#line 16 "tests/gram/parse_cpp17.gram"
            result.value = stack->values[stack->top - 1u + 0u];
#line 1467 "app_parser.cpp"
            
            break;
        }
        case 3u:
        {
#line 14 "tests/gram/parse_cpp17.gram"
            result.value = stack->values[stack->top - 1u + 0u];
#line 1475 "app_parser.cpp"
            
            break;
        }
        default: return Status::ErrSyntax;
        }
        return Status::Ok;
    }

    /**
     * @brief `yyerrok`：清掉「正在恢复」状态，后面的语法错误照常上报。
     *
     * 只给语义动作用（生成期把动作里的 `yyerrok;` 翻成本调用）。
     */
    void yyErrOk() noexcept
    {
        m_errorStatus = 0;
    }

    /**
     * @brief `yyclearin`：丢掉当前 lookahead（下一个 Token 由主循环再取）。
     */
    void yyClearIn()
    {
        if (m_current.type != TokenType::TOKEN_END)
        {
            (void)advanceWindow();
        }
    }

    /**
     * @brief 把 k 个 Token 的窗口编成一个整数（低位是窗口头）。
     * @param headType 覆盖窗口头的 Token 号；负数表示用 current。
     * @return 打包后的编码（与生成期的列编码一致）。
     */
    std::uint32_t lookaheadCode(std::int32_t headType) const noexcept
    {
        std::uint64_t code = static_cast<std::uint64_t>(
            (headType >= 0) ? headType : static_cast<std::int32_t>(m_current.type));
        std::uint64_t scale = kTerminalCount;
        for (std::size_t index = 1u; index < kLookaheadK; ++index)
        {
            code += static_cast<std::uint64_t>(m_lookahead[index - 1u].type) *
                    scale;
            scale *= kTerminalCount;
        }
        return code;
    }

    /**
     * @brief 二分查找窗口对应的归约列。
     * @param code lookaheadCode 的结果。
     * @return 列号；没有这一列返回 -1。
     */
    std::int32_t findLookaheadColumn(std::uint64_t code) const noexcept
    {
        std::int32_t low = 0;
        std::int32_t high =
            static_cast<std::int32_t>(kLookaheadColumnCount) - 1;
        while (low <= high)
        {
            const std::int32_t mid = low + (high - low) / 2;
            const std::uint64_t midCode =
                static_cast<std::uint64_t>(kLookaheadCode[mid]);
            if (midCode == code)
            {
                return static_cast<std::int32_t>(kLookaheadColumn[mid]);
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

    /**
     * @brief 两层查表：先按 k 元组展望符查归约列，再按窗口首个 Token 查移进。
     *
     * k = 1 时只有一层（与从前完全一致）。
     * @param state 当前状态。
     * @param headType 覆盖窗口头的 Token 号；负数表示用 current。
     * @return ACTION 表项。
     */
    std::int32_t lookupWindowAction(std::uint16_t state,
                                    std::int32_t headType) const noexcept
    {
        const std::uint32_t head = static_cast<std::uint32_t>(
            (headType >= 0) ? headType : static_cast<std::int32_t>(m_current.type));
        if (kLookaheadK <= 1u)
        {
            return kAction[state][head];
        }
        const std::int32_t column = findLookaheadColumn(lookaheadCode(headType));
        if (column >= 0)
        {
            const std::int32_t reduced = kReduce[state][column];
            if (reduced != 0)
            {
                return reduced;
            }
        }
        return kAction[state][head];
    }

    /**
     * @brief 移进：把当前 Token 压栈；%tree 时顺带建一个叶子节点。
     * @param stack 分析栈。
     * @param state 移进目标状态。
     * @param treeMode 是否构建语法树。
     * @return Status::Ok 表示成功。
     */
    Status lrShift(LrStack &stack, std::uint16_t state, bool treeMode)
    {
        if (!stack.push(state, static_cast<std::uint16_t>(m_current.type),
                        tokenValue(m_current), m_current.text))
        {
            return Status::ErrStack;
        }
        #ifdef PARSER_USER_REDUCTION_LINE
        stack.sourceLines[stack.top - 1u] = m_current.line;
        #endif
        if (treeMode)
        {
            stack.nodes[stack.top - 1u] = makeLeaf(m_current);
        }
        if ((!treeMode) && (m_lrIncrementalCache != nullptr))
        {
            lrRecordIncrementalPoint(stack);
        }
        return Status::Ok;
    }

    /// LR 增量友好记录：保存本次移进的 Token，并按间隔保存前缀栈快照。
    void lrRecordIncrementalPoint(const LrStack &stack)
    {
        if (m_lrIncrementalCache == nullptr)
        {
            return;
        }
        IncrementalToken token;
        token.type = m_current.type;
        token.value = tokenValue(m_current);
        token.rawValue = m_current.value;
        token.text.assign(m_current.text.data(), m_current.text.size());
        token.line = m_current.line;
        token.column = m_current.column;
        token.offset = m_current.offset;
        m_lrIncrementalCache->tokens.push_back(std::move(token));
        const std::size_t interval = m_lrIncrementalCache->checkpointInterval;
        const std::size_t tokenIndex = m_lrIncrementalCache->tokens.size();
        if ((interval == 0u) || ((tokenIndex % interval) != 0u))
        {
            return;
        }
        LrStackCheckpoint checkpoint;
        checkpoint.tokenIndex = tokenIndex;
        checkpoint.top = stack.top;
        checkpoint.states.assign(stack.states.begin(),
                                 stack.states.begin() + static_cast<std::ptrdiff_t>(stack.top));
        checkpoint.symbols.assign(stack.symbols.begin(),
                                  stack.symbols.begin() + static_cast<std::ptrdiff_t>(stack.top));
        checkpoint.values.assign(stack.values.begin(),
                                 stack.values.begin() + static_cast<std::ptrdiff_t>(stack.top));
        checkpoint.names.assign(stack.names.begin(),
                                stack.names.begin() + static_cast<std::ptrdiff_t>(stack.top));
        m_lrIncrementalCache->checkpoints.push_back(std::move(checkpoint));
    }

    /**
     * @brief 归约：执行语义动作、弹出右部、按 GOTO 压回结果。
     * @param production 产生式编号。
     * @param treeMode 是否构建语法树（建树时不执行语义动作）。
     * @return Status::Ok 表示成功。
     */
    Status lrReduce(std::uint16_t production, bool treeMode)
    {
        LrStack &stack = m_lrStack;
        const std::uint32_t length = kProductionLength[production];
        const std::uint16_t lhs = kProductionLhs[production];
        ParseResult result;
        ParserMemory::UniquePtr<Tree> node;
        if (length > stack.top)
        {
            return Status::ErrStack;
        }
        const std::size_t base = stack.top - length;
#ifdef PARSER_USER_REDUCTION_LINE
        const std::size_t sourceLine = length && base < stack.sourceLines.size() && stack.sourceLines[base] ? stack.sourceLines[base] : m_current.line;
        PARSER_USER_REDUCTION_LINE(sourceLine);
#endif
        if (treeMode)
        {
            node = makeBranch(stack.nodes, treeTreeName(lhs), base, length);
        }
        else if (applyActionCode(production, &stack, result) != Status::Ok)
        {
            return Status::ErrSyntax;
        }
        stack.popTo(base);
        if (stack.top == 0u)
        {
            setError(failCode(Status::ErrStack), m_current.line, m_current.column,
                     "IELR 归约后栈为空");
            return Status::ErrStack;
        }
        const std::uint16_t state =
            kGoto[stack.states[stack.top - 1u]][lhs];
        if (state == kInvalidState)
        {
            setError(failCode(Status::ErrSyntax), m_current.line,
                     m_current.column, "IELR GOTO 表没有匹配项");
            return Status::ErrSyntax;
        }
        // 归约压回的符号用**统一编号**（终结符个数 + 非终结符编号）：与移进压的
        // Token 号不重叠，%destructor 光看 symbols[top] 就能认出是哪个文法符号
        // （符号号在运行时里只写不读，这次改动零行为变化）
        if (!stack.push(state,
                        static_cast<std::uint16_t>(kTerminalCount + lhs),
                        result.value, std::string_view()))
        {
            return Status::ErrStack;
        }
#ifdef PARSER_USER_REDUCTION_LINE
        stack.sourceLines[stack.top - 1u] = sourceLine;
#endif
        if (treeMode)
        {
            stack.nodes[stack.top - 1u] = std::move(node);
        }
        return Status::Ok;
    }

    /**
     * @brief panic reduce：%sync 恢复时先把栈顶状态上待归约的项做掉。
     *
     * 语法错误常常出现在「归约到一半」的构造里（例如 `1 + + 2` 卡在
     * `expr PLUS . term`），这时栈上没有任何状态能直接移进同步 Token；沿着
     * 归约链做掉待归约的项，才能回到语句边界那种能移进同步 Token 的状态。
     * 空产生式归约不会缩短栈，跳过它以免原地打转。
     * @param state 栈顶状态。
     * @param treeMode 是否构建语法树。
     * @return Status::Ok 表示做掉了一次归约。
     */
    Status lrPanicReduce(std::uint16_t state, bool treeMode)
    {
        if (kLookaheadK > 1u)
        {
            // LR(k)：归约在第二层（按 k 元组展望符建列）。跟 k = 1 一样
            // 「只要这个状态有可归约的项就做掉」，所以扫全部列——错误发生时
            // 窗口恰恰可能不在任何展望符集合里（那正是 LR(k) 提前发现错误的
            // 方式），只查当前窗口那一列会找不到任何可归约的项。
            for (std::uint32_t column = 0u;
                 column < kLookaheadColumnCount; ++column)
            {
                const std::int32_t action = kReduce[state][column];
                if (action >= 0)
                {
                    continue;
                }
                const std::uint16_t production =
                    static_cast<std::uint16_t>(-action - 1);
                const std::uint32_t length = kProductionLength[production];
                if (length == 0u)
                {
                    // 空产生式归约不缩短栈：跳过它接着找别的项，不要直接放弃
                    continue;
                }
                if (length > m_lrStack.top)
                {
                    return Status::ErrSyntax;
                }
                return lrReduce(production, treeMode);
            }
            return Status::ErrSyntax;
        }
        for (std::uint32_t terminal = 0u; terminal < kTerminalCount; ++terminal)
        {
            const std::int32_t action = kAction[state][terminal];
            if (action >= 0)
            {
                continue;
            }
            const std::uint16_t production =
                static_cast<std::uint16_t>(-action - 1);
            const std::uint32_t length = kProductionLength[production];
            if (length == 0u)
            {
                // 空产生式归约不缩短栈：跳过它接着找别的项，不要直接放弃
                continue;
            }
            if (length > m_lrStack.top)
            {
                return Status::ErrSyntax;
            }
            return lrReduce(production, treeMode);
        }
        return Status::ErrSyntax;
    }

    /// 栈顶状态能不能移进某个同步 Token。
    bool lrCanShiftSyncToken(std::uint16_t state) const noexcept
    {
        if (!kHasSyncTokens)
        {
            return false;
        }
        for (std::uint32_t token = 0u; token < kTerminalCount; ++token)
        {
            if (isSyncToken(static_cast<std::uint16_t>(token)) &&
                (kAction[state][token] > 0))
            {
                return true;
            }
        }
        return false;
    }

    /**
     * @brief 语法错误恢复：error 产生式优先，%sync 兜底。
     * @param stack 分析栈。
     * @param treeMode 是否构建语法树。
     * @return Status::Ok 表示找到了恢复点（主循环继续）。
     */
    Status lrRecover(LrStack &stack, bool treeMode)
    {
        // ① 已经在错误状态里：先丢掉当前 lookahead 再试，避免同一处连续刷屏
        if (m_errorStatus > 0)
        {
            while (m_current.type != TokenType::TOKEN_END)
            {
                if (advanceWindow() != Status::Ok)
                {
                    return Status::ErrLexer;
                }
                const std::uint32_t token =
                    static_cast<std::uint32_t>(m_current.type);
                if ((token < kTerminalCount) &&
                    (lookupWindowAction(stack.states[stack.top - 1u], -1) != 0))
                {
                    m_errorStatus = static_cast<std::int32_t>(kErrorRecoveryTokens);
                    return Status::Ok;
                }
            }
            return Status::ErrSyntax;
        }
        // ② error 产生式：弹栈到能移进 error 的状态，把 error 当伪 Token 移进
        //    （不消耗 lookahead，继续用同一个 Token 走主循环）
        if (kHasErrorToken)
        {
            while (stack.top > 0u)
            {
                const std::int32_t action =
                    kAction[stack.states[stack.top - 1u]][kErrorTokenId];
                if (action > 0)
                {
                    ParserValue_T placeholder{};
                    if (!stack.push(static_cast<std::uint16_t>(action - 1u),
                                    kErrorTokenId, placeholder, "error"))
                    {
                        return Status::ErrStack;
                    }
                    m_errorStatus = static_cast<std::int32_t>(kErrorRecoveryTokens);
                    return Status::Ok;
                }
                stack.discardTop();
            }
        }
        // ③ %sync panic mode：弹栈到能移进某个同步 Token 的状态，再丢输入到它。
        //    弹栈之前先做掉栈顶状态上待归约的项（panic reduce），否则「归约到
        //    一半」的错误（例如 `1 + + 2`）找不到任何能移进同步 Token 的状态。
        if (kHasSyncTokens)
        {
            std::uint32_t reduceBudget = 256u;
            while (stack.top > 0u)
            {
                const std::uint16_t state = stack.states[stack.top - 1u];
                if (lrCanShiftSyncToken(state))
                {
                    while ((m_current.type != TokenType::TOKEN_END) &&
                           !isSyncToken(static_cast<std::uint16_t>(m_current.type)))
                    {
                        if (advanceWindow() != Status::Ok)
                        {
                            return Status::ErrLexer;
                        }
                    }
                    if (m_current.type == TokenType::TOKEN_END)
                    {
                        return Status::ErrSyntax;
                    }
                    const std::int32_t action =
                        kAction[state][static_cast<std::uint32_t>(m_current.type)];
                    if (action > 0)
                    {
                        if (lrShift(stack, static_cast<std::uint16_t>(action - 1u),
                                    treeMode) != Status::Ok)
                        {
                            return Status::ErrStack;
                        }
                        if (advanceWindow() != Status::Ok)
                        {
                            return Status::ErrLexer;
                        }
                        m_errorStatus = static_cast<std::int32_t>(kErrorRecoveryTokens);
                        return Status::Ok;
                    }
                }
                else if ((reduceBudget > 0u) &&
                         (lrPanicReduce(state, treeMode) == Status::Ok))
                {
                    --reduceBudget;
                    if (kLookaheadK > 1u)
                    {
                        // LR(k) 的窗口比单 Token 更「挑」：错误常常正好卡在一个
                        // 待归约的项上（窗口不在它的展望符集合里），做掉这个归约
                        // 之后栈顶可能已经能正常走了——那就直接回主循环。
                        if (lookupWindowAction(stack.states[stack.top - 1u],
                                               -1) != 0)
                        {
                            m_errorStatus =
                                static_cast<std::int32_t>(kErrorRecoveryTokens);
                            return Status::Ok;
                        }
                    }
                    continue;
                }
                stack.discardTop();
            }
        }
        return Status::ErrSyntax;
    }

    /**
     * @brief LR 主循环：移进 / 归约 / 接受。
     * @param out 输出语义值；可为 nullptr。
     * @param outTree 输出语法树；treeMode 为 true 时使用。
     * @param treeMode 是否构建语法树。
     * @return Status::Ok 表示成功。
     */
    Status runLoop(ParserValue_T *out, ParserMemory::UniquePtr<Tree> *outTree,
                   bool treeMode = false)
    {
        LrStack &stack = m_lrStack;
        stack.reset();
        ParserValue_T initial{};
        if (!stack.push(0u, kInvalidIndex, initial, std::string_view()))
        {
            return Status::ErrStack;
        }
        const Status status = continueLrLoop(out, outTree, treeMode);
        return status;
    }

    /// 从当前 lookahead 与现有 LR 栈继续主循环。
    Status continueLrLoop(ParserValue_T *out, ParserMemory::UniquePtr<Tree> *outTree,
                          bool treeMode)
    {
        LrStack &stack = m_lrStack;
        for (;;)
        {
            const std::uint16_t state = stack.states[stack.top - 1u];
            const std::uint32_t token = static_cast<std::uint32_t>(m_current.type);
            if ((state >= kStateCount) || (token >= kTerminalCount))
            {
                setError(failCode(Status::ErrSyntax), m_current.line,
                         m_current.column, "IELR 状态或 Token 越界");
                return Status::ErrSyntax;
            }
            const std::int32_t action = lookupWindowAction(state, -1);
            if (action == kAcceptAction)
            {
                if (out != nullptr)
                {
                    *out = stack.values[stack.top - 1u];
                }
                if (outTree != nullptr)
                {
                    *outTree = std::move(stack.nodes[stack.top - 1u]);
                }
                return Status::Ok;
            }
            if (action > 0)
            {
                if (lrShift(stack, static_cast<std::uint16_t>(action - 1), treeMode)
                    != Status::Ok)
                {
                    setError(failCode(Status::ErrStack), m_current.line,
                             m_current.column, "IELR 分析栈已满");
                    return Status::ErrStack;
                }
                if (advanceWindow() != Status::Ok)
                {
                    return Status::ErrLexer;
                }
                // 3 Token 规则：恢复过程中每成功移进一个真实 Token 就递减，
                // 降到 0 就退出错误状态（下一个错误重新上报）
                if (m_errorStatus > 0)
                {
                    --m_errorStatus;
                }
            }
            else if (action < 0)
            {
                if (lrReduce(static_cast<std::uint16_t>(-action - 1), treeMode)
                    != Status::Ok)
                {
                    return Status::ErrSyntax;
                }
            }
            else
            {
                // 已经在错误状态里就不再上报（bison 的 3 Token 规则 / yyerrok
                // 就是用来控制「什么时候重新开始报错」的）
                if (m_errorStatus == 0)
                {
                    setSyntaxError(state);
                    // 错误太多就放弃恢复
                    if (m_errors.size() >= kMaxErrors)
                    {
                        return Status::ErrSyntax;
                    }
                }
                if (lrRecover(stack, treeMode) != Status::Ok)
                {
                    return Status::ErrSyntax;
                }
                continue;
            }
        }
    }

    static bool sameIncrementalToken(const IncrementalToken &left,
                                     const IncrementalToken &right)
    {
        return (left.type == right.type) && (left.text == right.text);
    }

    Token tokenFromIncremental(const IncrementalToken &item)
    {
        Token token;
        token.type = item.type;
        token.value = item.rawValue;
        token.text = item.text;
        token.name = item.text.empty() ? nullptr : item.text.c_str();
        token.pName = item.text.empty() ? nullptr : item.text.c_str();
        token.line = item.line;
        token.column = item.column;
        token.offset = item.offset;
        return token;
    }

    /// 为增量 Token 收集准备文本输入，但不预读 LR(k) lookahead 窗口。
    Status prepareIncrementalLex(std::string_view text)
    {
        m_input.assign(text);
        m_text = m_input.c_str();
        m_textPos = 0u;
        m_tokenArray = nullptr;
        m_tokenCount = 0u;
        m_tokenPos = 0u;
        m_textMode = true;
        m_errors.clear();
        m_commits.clear();
        m_lexeme.clear();
        m_errorStatus = 0;
        m_line = 1u;
        m_column = 1u;
        m_current = Token();
        m_lookahead.clear();
        return Status::Ok;
    }

    Status collectIncrementalTokens(std::string_view text,
                                    ParserMemory::Vector<IncrementalToken> &items)
    {
        items.clear();
        const Status ready = prepareIncrementalLex(text);
        if (ready != Status::Ok)
        {
            return Status::ErrLexer;
        }
        for (;;)
        {
            const Status status = advance();
            if (status != Status::Ok)
            {
                return status;
            }
            if (m_current.type == TokenType::TOKEN_END)
            {
                return Status::Ok;
            }
            IncrementalToken item;
            item.type = m_current.type;
            item.value = tokenValue(m_current);
            item.rawValue = m_current.value;
            item.text.assign(m_current.text.data(), m_current.text.size());
            item.line = m_current.line;
            item.column = m_current.column;
            item.offset = m_current.offset;
            items.push_back(std::move(item));
        }
    }

    std::size_t commonTokenPrefix(const ParserMemory::Vector<IncrementalToken> &oldTokens,
                                  const ParserMemory::Vector<IncrementalToken> &newTokens) const
    {
        const std::size_t limit = std::min(oldTokens.size(), newTokens.size());
        std::size_t index = 0u;
        while ((index < limit) && sameIncrementalToken(oldTokens[index], newTokens[index]))
        {
            ++index;
        }
        return index;
    }

    const LrStackCheckpoint *bestCheckpoint(
        const IncrementalCache &cache, std::size_t commonPrefix) const
    {
        const LrStackCheckpoint *best = nullptr;
        for (const LrStackCheckpoint &checkpoint : cache.checkpoints)
        {
            if (checkpoint.tokenIndex <= commonPrefix)
            {
                best = &checkpoint;
            }
            else
            {
                break;
            }
        }
        return best;
    }

    void restoreCheckpoint(const LrStackCheckpoint &checkpoint)
    {
        LrStack &stack = m_lrStack;
        stack.reset();
        stack.top = checkpoint.top;
        stack.states = checkpoint.states;
        stack.symbols = checkpoint.symbols;
        stack.values = checkpoint.values;
        stack.names = checkpoint.names;
        stack.nodes.resize(checkpoint.top);
    }

    ParserMemory::Vector<Token> replayTokensFrom(
        const ParserMemory::Vector<IncrementalToken> &items, std::size_t start)
    {
        ParserMemory::Vector<Token> tokens;
        tokens.reserve((start < items.size()) ? (items.size() - start) : 0u);
        for (std::size_t index = start; index < items.size(); ++index)
        {
            tokens.push_back(tokenFromIncremental(items[index]));
        }
        return tokens;
    }

    Status parseIncrementalFromCheckpoint(
        const LrStackCheckpoint &checkpoint,
        const ParserMemory::Vector<IncrementalToken> &newTokens,
        const ParserMemory::Vector<ParserCommit> &lexCommits,
        ParserValue_T *out)
    {
        ParserMemory::Vector<Token> replay = replayTokensFrom(newTokens, checkpoint.tokenIndex);
        const Status ready = prepareTokens(replay);
        if (ready != Status::Ok)
        {
            return Status::ErrLexer;
        }
        restoreCheckpoint(checkpoint);
        m_commits = lexCommits;
        const Status status = continueLrLoop(out, nullptr, false);
        return status;
    }

    /// LR 增量友好入口：文本未变时复用结果；文本变化时完整重算并填充 Token / checkpoint 缓存。
    Status runTextIncremental(std::string_view text, ParserValue_T *out,
                              IncrementalCache &cache)
    {
        if (cache.valid && (cache.text.size() == text.size()) &&
            std::equal(cache.text.begin(), cache.text.end(), text.begin()))
        {
            m_errors = cache.errors;
            m_commits = cache.commits;
            if (out != nullptr)
            {
                *out = cache.result;
            }
            return cache.status;
        }
        ParserValue_T value{};
        ParserMemory::Vector<IncrementalToken> newTokens;
        const Status lexStatus = collectIncrementalTokens(text, newTokens);
        const ParserMemory::Vector<Error> lexErrors = m_errors;
        const ParserMemory::Vector<ParserCommit> lexCommits = m_commits;
        if (lexStatus != Status::Ok)
        {
            cache.valid = true;
            cache.text.assign(text.data(), text.size());
            cache.status = lexStatus;
            cache.result = ParserValue_T{};
            cache.errors = lexErrors;
            cache.commits = lexCommits;
            cache.tokens.clear();
            cache.checkpoints.clear();
            if (out != nullptr)
            {
                *out = ParserValue_T{};
            }
            return lexStatus;
        }
        const std::size_t commonPrefix =
            cache.valid ? commonTokenPrefix(cache.tokens, newTokens) : 0u;
        const LrStackCheckpoint *checkpoint =
            cache.valid ? bestCheckpoint(cache, commonPrefix) : nullptr;
        if (checkpoint != nullptr)
        {
            value = ParserValue_T{};
            const Status resumed =
                parseIncrementalFromCheckpoint(*checkpoint, newTokens, lexCommits,
                                               &value);
            if (resumed == Status::Ok)
            {
                const std::size_t checkpointTokenIndex = checkpoint->tokenIndex;
                cache.valid = true;
                cache.text.assign(text.data(), text.size());
                cache.status = resumed;
                cache.result = value;
                cache.errors = m_errors;
                cache.commits = m_commits;
                cache.tokens = std::move(newTokens);
                cache.checkpoints.erase(
                    std::remove_if(cache.checkpoints.begin(),
                                   cache.checkpoints.end(),
                                   [checkpointTokenIndex](const LrStackCheckpoint &item) {
                                       return item.tokenIndex > checkpointTokenIndex;
                                   }),
                    cache.checkpoints.end());
                if (out != nullptr)
                {
                    *out = value;
                }
                return resumed;
            }
        }
        cache.tokens.clear();
        cache.checkpoints.clear();
        struct RecordGuard
        {
            IncrementalCache *&slot;
            ~RecordGuard() { slot = nullptr; }
        } guard{m_lrIncrementalCache};
        m_lrIncrementalCache = &cache;
        ParserMemory::Vector<Token> replay = replayTokensFrom(newTokens, 0u);
        const Status ready = prepareTokens(replay);
        const Status status = (ready == Status::Ok)
                                  ? runLoop(&value, nullptr, false)
                                  : Status::ErrLexer;
        m_commits = lexCommits;
        cache.valid = true;
        cache.text.assign(text.data(), text.size());
        cache.status = status;
        cache.result = value;
        cache.errors = (ready == Status::Ok) ? m_errors : lexErrors;
        cache.commits = m_commits;
        cache.tokens = std::move(newTokens);
        if (out != nullptr)
        {
            *out = value;
        }
        return status;
    }

    /// LR 分析栈（跨次解析复用，避免反复分配）。
    LrStack m_lrStack;
    /// runTextIncremental 期间指向调用方缓存；普通 runText 为 nullptr。
    IncrementalCache *m_lrIncrementalCache = nullptr;


};

/* ============ 公开 API 的定义 ============ */

const char *statusName(Status status) noexcept
{
    switch (status)
    {
    case Status::Ok: return "Ok";
    case Status::ErrStack: return "ErrStack";
    case Status::ErrSyntax: return "ErrSyntax";
    case Status::ErrLexer: return "ErrLexer";
    case Status::ErrDuplicate: return "ErrDuplicate";
    case Status::ErrUndefined: return "ErrUndefined";
    case Status::ErrSystem: return "ErrSystem";
    case Status::ErrRegexLimit: return "ErrRegexLimit";
    case Status::ErrRegexCancelled: return "ErrRegexCancelled";
    case Status::ErrRegexMemory: return "ErrRegexMemory";
    }
    return "Unknown";
}

const char *tokenName(TokenType type) noexcept
{
    const std::uint32_t index = static_cast<std::uint32_t>(type);
    if (index >= kTokenNameCount)
    {
        return nullptr;
    }
    if (kTokenNames[index][1][0] == '\0')
    {
        return kTokenNames[index][0];
    }
    static thread_local ParserMemory::String displayed;
    displayed = ParserMemory::String(kTokenNames[index][0]) + "(" +
                kTokenNames[index][1] + ")";
    return displayed.c_str();
}

ParserMemory::String tokenText(const Token &token)
{
    if (!token.text.empty())
    {
        return ParserMemory::String(token.text);
    }
    const char *name = tokenName(token.type);
    return (name != nullptr) ? ParserMemory::String(name) : ParserMemory::String();
}

Error::Error(std::int32_t code, std::uint32_t line, std::uint32_t column,
             ParserMemory::String message)
    : m_code(code), m_line(line), m_column(column), m_message(std::move(message))
{
}

Error::Error(std::int32_t code, std::uint32_t line, std::uint32_t column,
             ParserMemory::String message, std::uint32_t tokenType,
             ParserMemory::String tokenText, std::uint32_t state,
             ParserMemory::Vector<std::uint32_t> expected, ParserMemory::String context)
    : m_code(code), m_line(line), m_column(column), m_message(std::move(message)),
      m_tokenType(tokenType), m_tokenText(std::move(tokenText)), m_state(state),
      m_expected(std::move(expected)), m_context(std::move(context))
{
}

ParserMemory::String Error::toString() const
{
    return "第 " + ParserMemory::toString(m_line) + " 行第 " +
           ParserMemory::toString(m_column) + " 列：" + m_message;
}

Tree::Tree(ParserMemory::String name, ParserMemory::String text, ParserLocation location)
    : m_name(std::move(name)), m_text(std::move(text)),
      m_location(location)
{
}

const Tree *Tree::child(std::size_t index) const noexcept
{
    return (index < m_children.size()) ? m_children[index].get() : nullptr;
}

Tree *Tree::child(std::size_t index) noexcept
{
    return (index < m_children.size()) ? m_children[index].get() : nullptr;
}

void Tree::addChild(ParserMemory::UniquePtr<Tree> child)
{
    if (child != nullptr)
    {
        m_children.push_back(std::move(child));
    }
}

const ParserLocation &Tree::location() const noexcept
{
    if ((m_location.line == 0) && !m_children.empty())
    {
        // 分支节点：取第一个有位置的子节点（覆盖文本的起点）
        for (const ParserMemory::UniquePtr<Tree> &child : m_children)
        {
            if ((child != nullptr) && (child->location().line != 0))
            {
                return child->location();
            }
        }
    }
    return m_location;
}

ParserMemory::String Tree::toString() const
{
    ParserMemory::String text;
    appendTreeText(*this, 0u, text);
    return text;
}

void Tree::print(std::FILE *stream) const
{
    const ParserMemory::String text = toString();
    std::FILE *target = (stream != nullptr) ? stream : stdout;
    std::fwrite(text.data(), 1u, text.size(), target);
}

Engine::Engine() : d(ParserMemory::makeUnique<Private>())
{
}

Engine::~Engine() = default;

/** @brief 设置当前实例的正则预算。@param limits 新预算。@return 是否完整支持。 */
bool Engine::setRegexLimits(const RegexLimits &limits)
{
    if (!kRegexBudgetSupported) return false;
    d->m_regexLimits = limits;
    return true;
}
/** @brief 返回最近的匹配结果。@return 结构化状态与统计。 */
const RegexMatchResult &Engine::lastRegexResult() const noexcept
{
    return d->m_regexResult;
}

/** @brief 设置当前实例的错误提示函数。
 * @param formatter 空函数恢复默认提示。
 */
void Engine::setErrorFormatter(ErrorFormatter formatter)
{
    d->m_errorFormatter = std::move(formatter);
}

Status Engine::runText(std::string_view text, ParserValue_T *result)
{
    d->m_regexResult = {};
    const Status status = d->runText(text, result);
    return d->m_regexResult.status < 0 ? static_cast<Status>(d->m_regexResult.status) : status;
}

Status Engine::runTextIncremental(std::string_view text, ParserValue_T *result,
                                  IncrementalCache &cache)
{
    d->m_regexResult = {};
    const Status status = d->runTextIncremental(text, result, cache);
    if (d->m_regexResult.status < 0) cache.valid = false;
    return d->m_regexResult.status < 0 ? static_cast<Status>(d->m_regexResult.status) : status;
}

Status Engine::run(const ParserMemory::Vector<Token> &tokens, ParserValue_T *result)
{
    d->m_regexResult = {};
    const Status status = d->runTokens(tokens, result);
    return d->m_regexResult.status < 0 ? static_cast<Status>(d->m_regexResult.status) : status;
}


const ParserMemory::Vector<Error> &Engine::errors() const noexcept
{
    return d->m_errors;
}

const Error *Engine::lastError() const noexcept
{
    return d->lastError();
}

ParserLocation Engine::currentLocation() const noexcept
{
    return d->currentLocation();
}

const ParserMemory::Vector<ParserCommit> &Engine::commits() const noexcept
{
    return d->m_commits;
}



} // namespace app

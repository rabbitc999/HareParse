/**
 * parser.c —— custom 运行时：语义值类型 / 栈 / 内存管理由 %code … %endcode 提供
 * 由 HareParse 自动生成（SLR(1)）
 *
 * 语义值类型 ParserValue_T 由用户在 parser_user.h 中定义（POD 即可），
 * 生成器只按普通 C 表达式翻译语义动作。
 */

#include <ctype.h>
#include <errno.h>
#include <math.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "parser.h"
#include "parser_token.h"

/** @brief 保留本轮首个正则资源失败，避免被恢复流程的通用状态遮蔽。
 *
 * 正则资源错误码与 PARSER_ERR_* 负值一致；结果指针为空时原样返回。
 * @param status 普通解析状态。@return 正则资源错误或原状态。
 */
static int32_t parser_adjust_status(int32_t status)
{
#ifdef PARSER_HAS_REGEX_RUNTIME
    /* 1) 读取最近一次匹配状态，资源失败优先于通用词法/语法状态 */
    const PeRegexResult *result = parser_get_last_regex_result();
    if ((result != NULL) && (result->status < 0)) return (int32_t)result->status;
#endif
    /* 2) 未发生资源失败时保持原有状态码 */
    return status;
}

typedef struct __ParseResult_T
{
    ParserValue_T value;
} ParseResult_T;

/* 分析表定义在 parser_table.c，由链接器解析 */
/** @brief ACTION 表：0 出错、>0 移进到 action-1、<0 归约 -action-1、INT32_MAX 接受。 */
extern const int32_t s_parser_action[3][5];
/** @brief GOTO 表：UINT16_MAX 表示无匹配项。 */
extern const uint16_t s_parser_goto[3][2];
/** @brief 产生式总数；s_ParserProductionLength / s_ParserProductionLhs 分文件定义，
 *         本文件只见 extern 声明，不能用 sizeof 求元素个数。 */
#define PARSER_PRODUCTION_COUNT 2u
/** @brief 每个产生式右部长度。 */
extern const uint16_t s_parser_production_length[];
/** @brief 每个产生式左部非终结符编号。 */
extern const uint16_t s_parser_production_lhs[];
/** @brief 每一行「期望的 Token」的行数（语法错误时填 ParserError_T::expected）。 */
#define PARSER_EXPECTED_ROW_COUNT 3u
/** @brief 每一行期望集合在 s_ParserExpectedData 中的起止下标（长度比行数多 1）。 */
extern const uint32_t s_parser_expected_start[4];
/** @brief 各行期望 Token 编号的紧凑数据。 */
extern const uint32_t s_parser_expected_data[];
/** @brief 期望集为空时的兜底说明（LL 说「产生式」、LR 说「动作」）。 */
#define PARSER_EXPECTED_FALLBACK "该状态下无可用动作"

/* custom 运行时 SLR(1) 专属结构：语义值类型 ParserValue_T 由用户提供。 */

/**
 * @brief SLR(1) 分析栈。
 *
 * 各数组以 PARSER_MAX_STACK_DEPTH 为容量，top 为当前栈深（下一个空槽下标）。
 * symbols[] 使用统一编号：终结符为 Token 号，非终结符为终结符个数 + 编号。
 */
typedef struct __parser_lr_stack_t
{
    uint16_t states[PARSER_MAX_STACK_DEPTH];
    /* 栈上每个槽位的文法符号，用**统一编号**：终结符就是 Token 号
     * （0 .. 5-1），非终结符是 5 + 非终结符
     * 编号。两段不重叠，运行时光看这个数就能认出是哪个文法符号——%destructor
     * 要靠它查「这个槽位绑的是哪个 %union 成员」。 */
    uint16_t symbols[PARSER_MAX_STACK_DEPTH];
    ParserValue_T values[PARSER_MAX_STACK_DEPTH];
    char names[PARSER_MAX_STACK_DEPTH][PARSER_MAX_NAME_LENGTH];
    uint16_t top; /**< 当前栈深（下一个可写槽位）。 */
} parser_lr_stack_t;

/**
 * @brief 解析上下文（模块级单例，不支持重入）。
 *
 * textMode 为 1 时由词法器从 pText 读取，否则从 pTokens / tokenCount 读取；
 * lookahead[] 仅在 PARSER_LOOKAHEAD_K > 1 时启用，长度为 K-1。
 */
typedef struct __parser_ctx_t
{
    const parser_token_t *pTokens;
    uint32_t tokenCount;
    uint32_t tokenPosition;
    const char *p_text;
    uint32_t text_position;
    uint32_t line;
    uint32_t column;
    uint8_t text_mode;
    uint8_t ownsCurrentValue;
    int32_t errorStatus;   /* 错误恢复状态：>0 表示正处在恢复过程中 */
    char lexeme[PARSER_MAX_STRING_LENGTH];
    parser_token_t current;
#if PARSER_LOOKAHEAD_K > 1
    /* LR(k) / LALR(k)：current 之后的 k-1 个 Token（窗口头是 current） */
    parser_token_t lookahead[PARSER_LOOKAHEAD_K - 1u];
#endif
} parser_ctx_t;

/**
 * @brief 固定字面量词法规则。
 *
 * 按 order（词法声明序）参与同长度优先匹配；wildcard / blankFirst 用于
 * 空白与 \b 通配处理。
 */
typedef struct __parser_lex_rule_t
{
    const char *p_text;
    uint32_t length;
    parser_token_type_t type;
    uint8_t blankFirst;   /* 首字节是空白 / \b 通配：跳空白时要先看它能不能命中 */
    uint8_t wildcard;     /* 含 \b 通配：命中后词素按输入抄一份 */
    int32_t order;        /* 词法声明序（%commit 同长度比较用） */
} parser_lex_rule_t;

/* 一次解析里累积的错误（最多 PARSER_MAX_ERRORS 条）：GetLastError 返回最后
 * 一条，GetErrorCount / GetError 用来遍历全部。 */
static parser_error_t s_parser_errors[PARSER_MAX_ERRORS];
static uint32_t s_parser_error_count = 0u;
static parser_ctx_t s_parser_context;
/* %commit 收集到的片段（模块级单例，与 s_ParserErrors 同一套口径：不放
 * ParserCtx_T 里，免得每次解析的 PARSER_MEMSET 把上一批指针冲掉导致泄漏）。 */
static parser_commit_list s_parser_commits;

/**
 * @brief 释放 %commit 容器里的内存并清零（每次解析开始时先调一次）。
 *
 * 先逐项释放片段文本、再释放数组本身；即使 count / capacity 状态不一致，
 * 也不会越界访问 items，并允许重复调用（幂等）。
 * @retval 无。
 */
void parser_free_commits(void)
{
    int32_t index = 0;
    /* 1) 仅在 count 落在 [0, capacity] 内时逐项释放片段文本 */
    if ((s_parser_commits.items != NULL) &&
        (s_parser_commits.count > 0) &&
        (s_parser_commits.count <= s_parser_commits.capacity)) {
        for (index = 0; index < s_parser_commits.count; index++) {
            free(s_parser_commits.items[index].text);
        }
    }
    /* 2) 释放数组并统一清零，避免重复 free / 悬垂指针 */
    free(s_parser_commits.items);
    s_parser_commits.items = NULL;
    s_parser_commits.count = 0;
    s_parser_commits.capacity = 0;
}

/**
 * @brief 取 %commit 容器（只读；调用方不要 free）。
 * @retval 容器（非 NULL）。
 */
const parser_commit_list *parser_get_commits(void)
{
    return &s_parser_commits;
}

/**
 * @brief 追加一条 %commit 片段（文本按 length 拷贝一份，堆分配）。
 * @param pToken 片段起始位置。
 * @param pType 类型名（静态字符串，不拷贝）。
 * @param pText 原文起点。
 * @param length 原文长度（字节）。
 * @retval 状态码；内存不够时返回 PARSER_ERR_STACK。
 */
static int32_t parser_commit_append(const parser_token_t *pToken,
                                   const char *pType, const char *p_text,
                                   uint32_t length)
{
    char *pCopy = NULL;
    parser_commit *pItems = NULL;
    int32_t capacity = 0;
    /* 1) 参数判空与计数/长度溢出检查 */
    if ((pToken == NULL) || (p_text == NULL) ||
        (s_parser_commits.count < 0) ||
        (s_parser_commits.count >= INT32_MAX) ||
        (length >= UINT32_MAX)) {
        return PARSER_ERR_STACK;
    }
    /* 回溯重读的片段已在容器里；额外核对 items 与 count/capacity 的一致性 */
    if ((s_parser_commits.count > 0) &&
        (s_parser_commits.items != NULL) &&
        (s_parser_commits.count <= s_parser_commits.capacity) &&
        (s_parser_commits.items[s_parser_commits.count - 1].offset >= pToken->offset)) {
        return PARSER_OK;
    }
    /* 2) 先拷贝文本并按 length 补 NUL；失败不触碰容器 */
    pCopy = (char *)malloc((size_t)length + 1u);
    if (pCopy == NULL) { return PARSER_ERR_STACK; }
    PARSER_MEMCPY(pCopy, p_text, (size_t)length);
    pCopy[length] = '\0';
    /* 3) 数组扩容：乘法前防 int32 / size_t 溢出，失败时保留原指针 */
    if (s_parser_commits.count >= s_parser_commits.capacity) {
        if ((s_parser_commits.capacity < 0) ||
            (s_parser_commits.capacity > INT32_MAX / 2) ||
            ((size_t)(s_parser_commits.capacity * 2) > SIZE_MAX / sizeof(parser_commit))) {
            free(pCopy);
            return PARSER_ERR_STACK;
        }
        capacity = (s_parser_commits.capacity == 0)
                       ? 8 : (s_parser_commits.capacity * 2);
        pItems = (parser_commit *)realloc(
            s_parser_commits.items, (size_t)capacity * sizeof(parser_commit));
        if (pItems == NULL) {
            free(pCopy);
            return PARSER_ERR_STACK;
        }
        s_parser_commits.items = pItems;
        s_parser_commits.capacity = capacity;
    }
    /* 4) 写入新元素：再次核对槽位在容量内 */
    if ((s_parser_commits.items == NULL) ||
        (s_parser_commits.count >= s_parser_commits.capacity)) {
        free(pCopy);
        return PARSER_ERR_STACK;
    }
    s_parser_commits.items[s_parser_commits.count].line = (int)pToken->line;
    s_parser_commits.items[s_parser_commits.count].column = pToken->column;
    s_parser_commits.items[s_parser_commits.count].offset = pToken->offset;
    s_parser_commits.items[s_parser_commits.count].type = pType;
    s_parser_commits.items[s_parser_commits.count].text = pCopy;
    s_parser_commits.count++;
    return PARSER_OK;
}

/**
 * @brief 清空错误表（每次解析开始时调用）。
 * @retval 无。
 */
static void parser_clear_errors(void)
{
    /* 读取端只访问 [0, count)；count == 0 时 GetLastError 借用 0 号槽位，
       所以只需把 0 号清成全零，不必每次 memset 整张错误表。 */
    PARSER_MEMSET(&s_parser_errors[0], 0, sizeof(s_parser_errors[0]));
    s_parser_error_count = 0u;
#ifdef PARSER_HAS_REGEX_RUNTIME
    parser_reset_regex_result();
#endif
    /* %commit：上一批片段的内存要在这里还掉（谁分配、谁释放） */
    parser_free_commits();
}

/** @brief 当前运行时使用的错误提示函数。 */
static parser_error_formatter s_parser_error_formatter = NULL;
/** @brief 调用方的错误提示上下文。 */
static void *s_parser_error_formatter_data = NULL;

/** @brief 设置运行时的错误提示函数。
 * @param formatter 空指针恢复默认提示。
 * @param userData 调用方持有的上下文。
 */
void parser_set_error_formatter(parser_error_formatter formatter, void *userData)
{
    s_parser_error_formatter = formatter;
    s_parser_error_formatter_data = userData;
}

/**
 * @brief 追加一条错误。
 *
 * 错误表满了就不再记（调用方用 Parser_GetErrorCount() 判满并停止恢复）。
 * @param code 错误码。
 * @param line 行。
 * @param column 列。
 * @param pMessage 说明。
 * @retval 无。
 */
static void parser_set_error(int32_t code, uint32_t line, uint32_t column,
                            const char *pMessage)
{
    parser_error_t *pEntry = NULL;
    if (s_parser_error_count >= (uint32_t)PARSER_MAX_ERRORS)
    {
        return;
    }
    pEntry = &s_parser_errors[s_parser_error_count++];
    pEntry->code = code;
    pEntry->line = line;
    pEntry->column = column;
    /* 消息可能比字段长（例如带「期望 Token」列表的错误），按字段容量
     * 截断：%.*s 让编译期就能看清不会溢出，也避免 -Wformat-truncation。*/
    snprintf(pEntry->message, sizeof(pEntry->message),
             "%.*s", (int)(sizeof(pEntry->message) - 1u),
             (pMessage != NULL) ? pMessage : "解析错误");
    if (s_parser_error_formatter != NULL) {
        char defaultMessage[sizeof(pEntry->message)];
        memcpy(defaultMessage, pEntry->message, sizeof(defaultMessage));
        s_parser_error_formatter(code, line, column, defaultMessage,
            pEntry->message, (uint32_t)sizeof(pEntry->message), s_parser_error_formatter_data);
        pEntry->message[sizeof(pEntry->message) - 1u] = '\0';
    }
    pEntry->tokenType = 0u;
    pEntry->state = 0u;
    pEntry->expectedCount = 0u;
    pEntry->expectedTotal = 0u;
    pEntry->tokenText[0] = '\0';
#ifdef PARSER_ERROR_CONTEXT
    pEntry->context[0] = '\0';
#endif
}

#ifdef PARSER_ERROR_CONTEXT
/**
 * @brief 把出错那一行的原文与 ^ 指示写进错误的 context 字段（文本模式才有源文）。
 * @param pCtx 上下文。
 * @param pEntry 错误记录。
 * @param line 行号。
 * @param column 列号。
 * @retval 无。
 */
static void parser_build_error_context(parser_ctx_t *pCtx, parser_error_t *pEntry,
                                     uint32_t line, uint32_t column)
{
    const char *pLine = NULL;
    uint32_t current = 1u;
    uint32_t index = 0u;
    uint32_t start = 0u;
    uint32_t end = 0u;
    uint32_t lineEnd = 0u;
    uint32_t caret = 0u;
    int precision = 0;
    int width = 0;
    int used = 0;
    if ((pCtx == NULL) || (pEntry == NULL) ||
        (pCtx->text_mode == 0u) || (pCtx->p_text == NULL)) {
        if (pEntry != NULL) { pEntry->context[0] = '\0'; }
        return;
    }
    /* 1) 找到第 line 行的起点 */
    pLine = pCtx->p_text;
    for (index = 0u; pLine[index] != '\0'; index++) {
        if (pLine[index] == '\n') {
            current++;
            if (current == line) { start = index + 1u; break; }
        }
    }
    if (current != line) { pEntry->context[0] = '\0'; return; }
    /* 2) 行的终点（不含换行），空白行也别把 caret 挤出去 */
    end = start;
    while ((pLine[end] != '\0') && (pLine[end] != '\n') && (pLine[end] != '\r')) {
        end++;
    }
    lineEnd = end;
    caret = (column > 0u) ? (column - 1u) : 0u;
    if (caret > end - start) { caret = end - start; }
    /* 3) 太长就截断：保留出错列附近的一段，并把终点夹在真实行尾内，
     *    防止 %.*s 越过字符串结尾读取 */
    if ((end - start) > 60u) {
        uint32_t keep = caret;
        if (keep > 40u) { keep = 40u; }
        start += keep;
        caret -= keep;
        end = start + 60u;
        if (end > lineEnd) { end = lineEnd; }
    }
    /* 4) 写入提示：精度/宽度先转成 int 并夹住上限，used 截断到容量内 */
    precision = ((end - start) <= (uint32_t)INT32_MAX)
                    ? (int)(end - start) : INT32_MAX;
    width = (caret <= (uint32_t)INT32_MAX) ? (int)caret : INT32_MAX;
    used = snprintf(pEntry->context, sizeof(pEntry->context),
                    "%.*s\n%*s^", precision, pLine + start, width, "");
    if ((used < 0) || (used >= (int)sizeof(pEntry->context))) {
        used = (int)sizeof(pEntry->context) - 1;
    }
    pEntry->context[used] = '\0';
}
#endif /* PARSER_ERROR_CONTEXT */

/**
 * @brief 有界追加格式化文本：每次调用后把已用长度夹在 capacity - 1 之内。
 *
 * vsnprintf 的返回值是「如果缓冲区够大将会写入的长度」，可能大于剩余容量，
 * 直接累加会让 sizeof(buf) - used 无符号下溢并越界写；这里统一做饱和截断，
 * 并保证缓冲区始终以 '\0' 结尾。
 * @param pBuffer 目标缓冲区。
 * @param capacity 缓冲区容量（含结尾零）。
 * @param pUsed 输入 / 输出：当前已用长度。
 * @param pFormat 格式串。
 * @retval 无。
 */
static void parser_append_formatted(char *pBuffer, size_t capacity,
                                   size_t *pUsed, const char *pFormat, ...)
{
    va_list args;
    int written = 0;
    if ((pBuffer == NULL) || (pUsed == NULL) || (capacity == 0u) ||
        (pFormat == NULL)) {
        return;
    }
    if (*pUsed >= capacity - 1u) { return; }
    va_start(args, pFormat);
    written = vsnprintf(pBuffer + *pUsed, capacity - *pUsed, pFormat, args);
    va_end(args);
    if (written > 0) {
        size_t added = (size_t)written;
        const size_t room = capacity - 1u - *pUsed;
        if (added > room) { added = room; }
        *pUsed += added;
    }
    pBuffer[*pUsed] = '\0';
}

/**
 * @brief 记一条「只期望某一个 Token」的语法错误（例如终结符不匹配）。
 * @param pCtx 上下文。
 * @param expectedType 期望的 Token 类型。
 * @retval 无。
 */
PARSER_UNUSED static void parser_set_expected_one_error(parser_ctx_t *pCtx, uint32_t expectedType)
{
    char text[160];
    parser_error_t *pEntry = NULL;
    const char *pTokenName = NULL;
    const char *pExpected = NULL;
    if ((pCtx == NULL) || (s_parser_error_count >= (uint32_t)PARSER_MAX_ERRORS)) {
        return;
    }
    pTokenName = parser_token_name(pCtx->current.type);
    pExpected = parser_token_name((parser_token_type_t)expectedType);
    /* 1) 组装说明（有界 snprintf，自动补 NUL） */
    snprintf(text, sizeof(text), "语法错误：期望 %s，实际是 %s",
             (pExpected != NULL) ? pExpected : "?",
             (pTokenName != NULL) ? pTokenName : "?");
    text[sizeof(text) - 1u] = '\0';
    parser_set_error(PARSER_ERR_EXPECTED, pCtx->current.line, pCtx->current.column,
                    text);
    /* 2) 补齐期望集合与出错词素 */
    if ((s_parser_error_count == 0u) ||
        (s_parser_error_count > (uint32_t)PARSER_MAX_ERRORS)) { return; }
    pEntry = &s_parser_errors[s_parser_error_count - 1u];
    pEntry->tokenType = (uint32_t)pCtx->current.type;
#if PARSER_MAX_EXPECTED > 0u
    pEntry->expected[0] = expectedType;
    pEntry->expectedCount = 1u;
    pEntry->expectedTotal = 1u;
#endif
    {
        char lexeme[PARSER_ERROR_TOKEN_TEXT];
        parser_token_text(&pCtx->current, lexeme, sizeof(lexeme));
        snprintf(pEntry->tokenText, sizeof(pEntry->tokenText), "%.*s",
                 (int)(sizeof(pEntry->tokenText) - 1u), lexeme);
        pEntry->tokenText[sizeof(pEntry->tokenText) - 1u] = '\0';
    }
#ifdef PARSER_ERROR_CONTEXT
    parser_build_error_context(pCtx, pEntry, pCtx->current.line,
                             pCtx->current.column);
#endif
}

/**
 * @brief 记一条「语法错误」：填实际 Token、期望集合、状态与词素，并生成说明。
 *
 * 说明五档统一：期望集非空时是「期望 A / B 之一，实际是 C」（只列前 4 个，
 * 其余用「等 N 个」带过；只有一个期望时不写「之一」），期望集为空时是
 * PARSER_EXPECTED_FALLBACK。期望集合由生成期算好，运行时按状态（LL 模式按
 * 栈顶非终结符）从 s_ParserExpected* 表里取。
 * @param pCtx 上下文。
 * @param pStack 分析栈（LR 模式用；LL 模式传 NULL）。
 * @param state 出错时的状态号（LL 模式传栈顶符号编号）。
 * @retval 无。
 */
PARSER_UNUSED static void parser_set_syntax_error(parser_ctx_t *pCtx, uint32_t state)
{
    parser_error_t *pEntry = NULL;
    uint32_t expected[PARSER_MAX_EXPECTED];
    uint32_t expectedCount = 0u;
    uint32_t expectedTotal = 0u;
    uint32_t slot = 0u;
    uint32_t at = 0u;
    char text[160];
    size_t used = 0u;
    const char *pTokenName = NULL;
    if ((pCtx == NULL) || (s_parser_error_count >= (uint32_t)PARSER_MAX_ERRORS)) {
        return;
    }
    /* 1) 取期望集合：先校验起始/结束下标都在数据表范围内 */
    if (state < PARSER_EXPECTED_ROW_COUNT) {
        const uint32_t begin = s_parser_expected_start[state];
        const uint32_t end = s_parser_expected_start[state + 1u];
        /* s_ParserExpectedData 定义在 parser_table.c，本文件只见 extern 声明，
         * 不能对其取 sizeof；起始下标表的末项恰好是数据总长度。 */
        const uint32_t dataCount = s_parser_expected_start[PARSER_EXPECTED_ROW_COUNT];
        if ((begin <= end) && (end <= dataCount)) {
            expectedTotal = end - begin;
            for (at = begin; (at < end) && (slot < PARSER_MAX_EXPECTED); at++) {
                expected[slot++] = s_parser_expected_data[at];
            }
            expectedCount = slot;
        }
    }
    /* 2) 说明：期望 X / Y 之一，实际是 Z；所有拼接都经 Parser_AppendFormatted
     *    饱和截断，used 永不超过 sizeof(text) - 1u */
    pTokenName = parser_token_name(pCtx->current.type);
    if (pTokenName == NULL) { pTokenName = "?"; }
    parser_append_formatted(text, sizeof(text), &used, "语法错误：");
    if (expectedTotal == 0u) {
        parser_append_formatted(text, sizeof(text), &used, "%s",
                               PARSER_EXPECTED_FALLBACK);
    } else {
        /* 消息只列前 4 个期望 Token（其余用「等 N 个」带过） */
        const uint32_t listed = (expectedCount > 4u) ? 4u : expectedCount;
        for (at = 0u; (at < listed) && (used < sizeof(text) - 1u); at++) {
            const char *p_name = parser_token_name((parser_token_type_t)expected[at]);
            parser_append_formatted(text, sizeof(text), &used,
                                   (at == 0u) ? "期望 %s" : " / %s",
                                   (p_name != NULL) ? p_name : "?");
        }
        if ((expectedTotal > 1u) && (used < sizeof(text) - 1u)) {
            if (expectedTotal > listed) {
                parser_append_formatted(text, sizeof(text), &used,
                                       " 等 %u 个", (unsigned)expectedTotal);
                parser_append_formatted(text, sizeof(text), &used, "之一");
            } else {
                parser_append_formatted(text, sizeof(text), &used, " 之一");
            }
        }
        parser_append_formatted(text, sizeof(text), &used, "，实际是 %s",
                               pTokenName);
    }
    /* 3) 码：期望集合可用时细分「意外 Token / 提前 EOF」，否则退回笼统的 -21 */
    {
        int32_t code = PARSER_ERR_SYNTAX;
        if (expectedTotal > 0u) {
            code = (pCtx->current.type == TOKEN_END)
                       ? PARSER_ERR_UNEXPECTED_EOF
                       : PARSER_ERR_EXPECTED;
        }
        parser_set_error(code, pCtx->current.line, pCtx->current.column, text);
    }
    /* 4) 补齐期望集合、词素与行上下文 */
    if ((s_parser_error_count == 0u) ||
        (s_parser_error_count > (uint32_t)PARSER_MAX_ERRORS)) { return; }
    pEntry = &s_parser_errors[s_parser_error_count - 1u];
    pEntry->tokenType = (uint32_t)pCtx->current.type;
    pEntry->state = state;
    pEntry->expectedCount = expectedCount;
    pEntry->expectedTotal = expectedTotal;
    for (at = 0u; (at < expectedCount) && (at < PARSER_MAX_EXPECTED); at++) {
        pEntry->expected[at] = expected[at];
    }
    {
        char lexeme[PARSER_ERROR_TOKEN_TEXT];
        parser_token_text(&pCtx->current, lexeme, sizeof(lexeme));
        snprintf(pEntry->tokenText, sizeof(pEntry->tokenText), "%.*s",
                 (int)(sizeof(pEntry->tokenText) - 1u), lexeme);
        pEntry->tokenText[sizeof(pEntry->tokenText) - 1u] = '\0';
    }
#ifdef PARSER_ERROR_CONTEXT
    parser_build_error_context(pCtx, pEntry, pCtx->current.line,
                             pCtx->current.column);
#endif
}

/**
 * @brief 获取最后一条错误（没有错误时返回一条全零的记录）。
 * @retval 只读错误结构。
 */
const parser_error_t *parser_get_last_error(void)
{
    if (s_parser_error_count == 0u)
    {
        return &s_parser_errors[0];
    }
    return &s_parser_errors[s_parser_error_count - 1u];
}

/**
 * @brief 取本次解析累积的错误条数。
 * @retval 错误条数（0 表示没有错误）。
 */
uint32_t parser_get_error_count(void)
{
    return s_parser_error_count;
}

/**
 * @brief 取第 index 条错误。
 * @param index 下标（0 起）。
 * @retval 只读错误结构；越界返回 NULL。
 */
const parser_error_t *parser_get_error(uint32_t index)
{
    if (index >= s_parser_error_count)
    {
        return NULL;
    }
    return &s_parser_errors[index];
}

/**
 * @brief 取当前 lookahead 的文本（动作里的 $token）。
 *
 * 借用上下文的 lexeme 缓冲，所以只在「同一个 Token 还没被消费掉」的语义动作里
 * 有效——动作跑完就作废，要长期保存请自己拷一份。
 * @param pCtx 上下文。
 * @retval 词素文本（永远不会是 NULL）。
 */
static const char *parser_current_token_text(parser_ctx_t *pCtx)
{
    if (pCtx == NULL) { return ""; }
    parser_token_text(&pCtx->current, pCtx->lexeme, sizeof(pCtx->lexeme));
    /* 注：固定字面量 Token（例如 ";"）的 pName / name 都是空的，这里拿到的是
     * Parser_TokenText 退回的类型名（SEMI）而不是字面量本身——字面量在词法
     * 规则表里，而那张表与这个函数不在同一个编译段落，要拿得单独开个接口。 */
    return pCtx->lexeme;
}

/**
 * @brief 取当前 lookahead 的位置（行 / 列 1 起，offset 是 UTF-8 字节偏移）。
 *
 * 语义动作里的 `$line` / `$column` 读的就是这里的值；没有上下文（还没解析）
 * 时返回 0 / 0 / 0。
 * @retval 位置（值返回）。
 */
parser_location parser_current_location(void)
{
    parser_location location;
    location.line = (int)s_parser_context.current.line;
    location.column = (int)s_parser_context.current.column;
    location.offset = (int)s_parser_context.current.offset;
    return location;
}

/**
 * @brief 读取字符并维护行列号。
 *
 * 到达结尾零时直接返回 '\0' 且不推进 textPosition，避免 textPosition 越过
 * 字符串末尾；pCtx / pText 为空时同样安全返回 '\0'。
 * @param pCtx 上下文。
 * @retval 当前字符；输入结束或参数无效时返回 '\0'。
 */
static char parser_read_char(parser_ctx_t *pCtx)
{
    char ch = '\0';
    if ((pCtx == NULL) || (pCtx->p_text == NULL)) { return '\0'; }
    ch = pCtx->p_text[pCtx->text_position];
    if (ch == '\0') { return '\0'; }
    pCtx->text_position++;
    if (ch == '\n') { pCtx->line++; pCtx->column = 1u; }
    else { pCtx->column++; }
    return ch;
}

/** @brief 固定字面量与通配词法规则表（供词法匹配按声明序查找）。 */
static const parser_lex_rule_t s_parser_lex_rules[] =
{
/* 固定字面量匹配规则：{ 原文, 字节长度, Token, 空白开头, 空白通配, 声明序 }；无规则时用占位行 */
    { "123", 3u, TOKEN_NUM, 0u, 0u, 0 }
};

/**
 * @brief 固定字面量命中判断（\b 通配命中任意一个空白字符）。
 * 规则指针、规则原文与长度先做校验；文本提前遇到 NUL 即判不命中，避免越界读。
 * @param pRule 词法规则，可空。
 * @param pText 文本起点，须以 NUL 结束。
 * @retval 命中返回 1，否则 0。
 */
static int32_t parser_lex_rule_hit(const parser_lex_rule_t *pRule, const char *p_text)
{
    uint32_t index = 0u;
    /* 1) 参数与规则长度校验：空规则不能参与匹配 */
    if ((pRule == NULL) || (p_text == NULL) || (pRule->p_text == NULL) ||
        (pRule->length == 0u) || (p_text[0] == '\0')) {
        return 0;
    }
    /* 2) 普通字面量：首字母快筛后按长度做定长比较 */
    if (pRule->wildcard == 0u) {
        if (p_text[0] != pRule->p_text[0]) {
            return 0;
        }
        return (strncmp(p_text, pRule->p_text, pRule->length) == 0) ? 1 : 0;
    }
    /* 3) \b 通配：逐字节比较，NUL 提前终止以杜绝读越过输入末尾 */
    for (index = 0u; index < pRule->length; index++) {
        const unsigned char ch = (unsigned char)p_text[index];
        if (ch == '\0') {
            return 0;
        }
        if (pRule->p_text[index] == '\x1f') {
            if ((ch != ' ') && (ch != '\t') && (ch != '\n') &&
                (ch != '\v') && (ch != '\f') && (ch != '\r')) {
                return 0;
            }
        } else if (pRule->p_text[index] != (char)ch) {
            return 0;
        }
    }
    return 1;
}

/** @brief 调用 %postlex 用户段对刚取出的单个 Token 做变换。
 * @param token 刚取出的非 TOKEN_END Token。
 * @retval 无。
 */
static int32_t parser_lex_next(parser_ctx_t *pCtx, parser_token_t *pToken)
{
    const char *pStart = NULL;
    uint32_t length = 0u;
    uint32_t index = 0u;
    char *pLexeme = NULL;
    /* 阶段一：参数与输入检查，失败不访问任何下标 */
    if ((pCtx == NULL) || (pToken == NULL) || (pCtx->p_text == NULL) ||
        (pCtx->text_position == UINT32_MAX)) {
        return PARSER_ERR_SYNTAX;
    }
    pLexeme = pCtx->lexeme;
    (void)pLexeme;
    /* 阶段二：%commit 命中时是「吃掉这段原文（收进容器或丢掉）再继续取 Token」，
     * 不是 Token，所以整段套一个循环；Parser_ReadChar 保证下标不越过结尾零。 */
    for (;;) {
    /* 跳空白时先排除 NUL，确保 textPosition 不会越过输入末尾 */
    while ((pCtx->p_text[pCtx->text_position] != '\0') &&
           (isspace((unsigned char)pCtx->p_text[pCtx->text_position]) != 0)) {
        parser_read_char(pCtx);
    }
    /* 阶段三：记录 Token 位置并检查 EOF，EOF 后不再读取文本 */
    PARSER_MEMSET(pToken, 0, sizeof(*pToken));
    pToken->line = pCtx->line;
    pToken->column = pCtx->column;
    pToken->offset = pCtx->text_position;
    if (pCtx->p_text[pCtx->text_position] == '\0') {
        pToken->type = TOKEN_END;
        return PARSER_OK;
    }
    pStart = &pCtx->p_text[pCtx->text_position];

    /* 阶段四：按字面量 / 正则 / 数字 / 串 / 标识符的顺序匹配 */
        /* 1) 双引号字符串在词法阶段完成反转义；反斜杠后必须还有字符才能读取。 */
    if (*pStart == '"') {
        uint32_t outputIndex = 0u;
        parser_read_char(pCtx);
        while ((pCtx->p_text[pCtx->text_position] != '\0') &&
               (pCtx->p_text[pCtx->text_position] != '"')) {
            char ch = parser_read_char(pCtx);
            if (ch == '\\') {
                char escaped;
                /* 输入以反斜杠结尾时直接报未闭合，避免越过 NUL 读取 */
                if (pCtx->p_text[pCtx->text_position] == '\0') {
                    return PARSER_ERR_LEX_UNTERMINATED;
                }
                escaped = parser_read_char(pCtx);
                switch (escaped) {
                    case 'n': ch = '\n'; break;
                    case 'r': ch = '\r'; break;
                    case 't': ch = '\t'; break;
                    case '0': return PARSER_ERR_LEXER;
                    case '\\': ch = '\\'; break;
                    case '"': ch = '"'; break;
                    default: return PARSER_ERR_LEXER;
                }
            }
            /* 2) 反转义结果写入词素缓冲区，至少留一个字节给结尾 NUL */
            if (outputIndex >= sizeof(pCtx->lexeme) - 1u) {
                return PARSER_ERR_LEXER;
            }
            pLexeme[outputIndex++] = ch;
        }
        /* 3) 收尾引号与 NUL 结尾 */
        if (pCtx->p_text[pCtx->text_position] != '"') {
            /* 读到输入末尾还没等到收尾的引号：细分码 PARSER_ERR_LEX_UNTERMINATED */
            return PARSER_ERR_LEX_UNTERMINATED;
        }
        parser_read_char(pCtx);
        pLexeme[outputIndex] = '\0';
        pToken->type = TOKEN_STRING;
        pToken->name = pLexeme;
        return PARSER_OK;
    }

    
        /* 1) 小数点和指数决定 float，后缀 d 决定 double；扫描前先排除 NUL 终点。 */
    if ((isdigit((unsigned char)*pStart) != 0) ||
        ((*pStart == '.') && (isdigit((unsigned char)pStart[1]) != 0))) {
        char *pEnd = NULL;
        uint8_t hasDot = 0u;
        uint8_t hasExponent = 0u;
        char suffix = '\0';
        while ((pCtx->p_text[pCtx->text_position] != '\0') &&
               (isdigit((unsigned char)pCtx->p_text[pCtx->text_position]) != 0)) {
            parser_read_char(pCtx);
        }
        if (pCtx->p_text[pCtx->text_position] == '.') {
            hasDot = 1u;
            parser_read_char(pCtx);
            while ((pCtx->p_text[pCtx->text_position] != '\0') &&
                   (isdigit((unsigned char)pCtx->p_text[pCtx->text_position]) != 0)) {
                parser_read_char(pCtx);
            }
        }
        if ((pCtx->p_text[pCtx->text_position] == 'e') ||
            (pCtx->p_text[pCtx->text_position] == 'E')) {
            hasExponent = 1u;
            parser_read_char(pCtx);
            if ((pCtx->p_text[pCtx->text_position] == '+') ||
                (pCtx->p_text[pCtx->text_position] == '-')) {
                parser_read_char(pCtx);
            }
            if ((pCtx->p_text[pCtx->text_position] == '\0') ||
                (isdigit((unsigned char)pCtx->p_text[pCtx->text_position]) == 0)) {
                return PARSER_ERR_LEXER;
            }
            while ((pCtx->p_text[pCtx->text_position] != '\0') &&
                   (isdigit((unsigned char)pCtx->p_text[pCtx->text_position]) != 0)) {
                parser_read_char(pCtx);
            }
        }
        if ((pCtx->p_text[pCtx->text_position] != '\0') &&
            (isalpha((unsigned char)pCtx->p_text[pCtx->text_position]) != 0)) {
            suffix = parser_read_char(pCtx);
        }
        if ((pCtx->p_text[pCtx->text_position] != '\0') &&
            (isalpha((unsigned char)pCtx->p_text[pCtx->text_position]) != 0)) {
            return PARSER_ERR_LEXER;
        }
        /* 2) 截取词素并检查缓冲区容量，为结尾 NUL 留位置 */
        length = (uint32_t)(&pCtx->p_text[pCtx->text_position] - pStart);
        if (length >= sizeof(pCtx->lexeme)) { return PARSER_ERR_LEXER; }
        PARSER_MEMCPY(pLexeme, pStart, length);
        pLexeme[length] = '\0';
        if ((suffix != '\0') && (length > 0u)) { pLexeme[length - 1u] = '\0'; }
        /* 3) 按后缀选择转换函数，检查 errno、结束符与有限性 */
        errno = 0;
        if ((suffix == 'u') || (suffix == 'U')) {
            unsigned long value = 0ul;
            if ((hasDot != 0u) || (hasExponent != 0u)) {
                return PARSER_ERR_LEXER;
            }
            value = strtoul(pLexeme, &pEnd, 10);
            if ((errno == ERANGE) || (*pEnd != '\0') || (value > UINT32_MAX)) {
                return PARSER_ERR_LEXER;
            }
            pToken->value = (int32_t)((uint32_t)value);
        } else if ((suffix == 'd') || (suffix == 'D')) {
            double value = 0.0;
            if ((hasDot == 0u) && (hasExponent == 0u)) {
                return PARSER_ERR_LEXER;
            }
            value = strtod(pLexeme, &pEnd);
            if ((errno == ERANGE) || (*pEnd != '\0') ||
                (isfinite(value) == 0)) { return PARSER_ERR_LEXER; }
            pToken->value = (int32_t)(value);
        } else if (suffix != '\0') {
            return PARSER_ERR_LEXER;
        } else if ((hasDot != 0u) || (hasExponent != 0u)) {
            float value = strtof(pLexeme, &pEnd);
            if ((errno == ERANGE) || (*pEnd != '\0') ||
                (isfinite(value) == 0)) { return PARSER_ERR_LEXER; }
            pToken->value = (int32_t)(value);
        } else {
            /* 整数可以到 64 位：`Token::value` 只有 32 位，别拿它当准 ——
             * 前端要用整数的话按词素原文（`token.text`）自己解析（`strtoll`）。 */
            long long value = strtoll(pLexeme, &pEnd, 10);
            if ((errno == ERANGE) || (*pEnd != '\0') ||
                (value < INT64_MIN) || (value > INT64_MAX)) {
                return PARSER_ERR_LEXER;
            }
            pToken->value = (int32_t)(value);
        }
        pToken->type = TOKEN_NUMBER;
        pToken->name = pLexeme;
        return PARSER_OK;
    }

        /* 1) 固定规则按最长候选优先，并在关键字末尾检查标识符边界。 */
    {
        const size_t remaining = strlen(pStart);
        for (index = 0u; index < (uint32_t)(sizeof(s_parser_lex_rules) /
                                            sizeof(s_parser_lex_rules[0])); index++) {
            const parser_lex_rule_t *pRule = &s_parser_lex_rules[index];
            /* 规则长度须在 1..剩余输入之间，避免 pRule->length - 1 下溢或读越界 */
            if ((pRule->p_text != NULL) && (pRule->length > 0u) &&
                ((size_t)pRule->length <= remaining) &&
                (parser_lex_rule_hit(pRule, pStart) != 0)) {
                unsigned char last = (unsigned char)pRule->p_text[pRule->length - 1u];
                unsigned char next = (unsigned char)pStart[pRule->length];
                if (((isalnum(last) != 0) || (last == '_')) &&
                    ((isalnum(next) != 0) || (next == '_'))) {
                    continue;
                }
                /* 2) 消费整条字面量，并按是否通配决定词素来源 */
                for (length = 0u; length < pRule->length; length++) {
                    parser_read_char(pCtx);
                }
                pToken->type = pRule->type;
                if (pRule->wildcard != 0u) {
                    /* \b 通配命中：词素要按输入抄一份，不能直接指字面量 */
                    if (pRule->length >= (uint32_t)sizeof(pCtx->lexeme)) {
                        return PARSER_ERR_LEXER;
                    }
                    PARSER_MEMCPY(pLexeme, pStart, pRule->length);
                    pLexeme[pRule->length] = '\0';
                    pToken->p_name = pLexeme;
                } else {
                    pToken->p_name = pRule->p_text;
                }
                return PARSER_OK;
            }
        }
    }

        /* 1) C 风格标识符默认映射到 VARIABLE；逐字节扫描前先排除 NUL。 */
    if ((isalpha((unsigned char)*pStart) != 0) || (*pStart == '_')) {
        while ((pCtx->p_text[pCtx->text_position] != '\0') &&
               ((isalnum((unsigned char)pCtx->p_text[pCtx->text_position]) != 0) ||
                (pCtx->p_text[pCtx->text_position] == '_'))) {
            /* 2) 词素缓冲区至少留一个字节给结尾 NUL */
            if (length >= sizeof(pCtx->lexeme) - 1u) { return PARSER_ERR_LEXER; }
            pLexeme[length++] = parser_read_char(pCtx);
        }
        /* 3) 写 NUL 结尾并填充 Token */
        pLexeme[length] = '\0';
        pToken->type = TOKEN_VARIABLE;
        pToken->p_name = pLexeme;
        return PARSER_OK;
    }

    /* 一条规则都没命中：认不出来的字符（细分码） */
    return PARSER_ERR_LEX_CHAR;
    }
}

/**
 * @brief 前移 Token。
 * @param pCtx 上下文。
 * @retval 状态码。
 */
static int32_t parser_advance(parser_ctx_t *pCtx)
{
    int32_t ret = PARSER_OK;
    if (pCtx == NULL) { return PARSER_ERR_SYNTAX; }
    if (pCtx->text_mode != 0u) {
        ret = parser_lex_next(pCtx, &pCtx->current);
        if (ret != PARSER_OK) {
            /* 按细分码给一句人话：未闭合字符串 / 认不出来的字符 / 其它 */
            const char *pWhy = (ret == PARSER_ERR_LEX_UNTERMINATED)
                                   ? "字符串没有闭合"
                                   : ((ret == PARSER_ERR_LEX_CHAR)
                                          ? "认不出来的字符"
                                          : (ret == PARSER_ERR_REGEX_LIMIT ? "正则匹配超出资源预算" :
                                             ret == PARSER_ERR_REGEX_CANCELLED ? "正则匹配已取消" :
                                             ret == PARSER_ERR_REGEX_MEMORY ? "正则匹配内存不足" : "词法解析失败"));
            parser_set_error(ret, pCtx->current.line, pCtx->current.column,
                            pWhy);
            pCtx->current.type = TOKEN_INVALID;
            return ret;
        }
    } else if ((pCtx->pTokens != NULL) &&
                               (pCtx->tokenPosition < pCtx->tokenCount)) {
        pCtx->current = pCtx->pTokens[pCtx->tokenPosition++];
    } else {
        PARSER_MEMSET(&pCtx->current, 0, sizeof(pCtx->current));
        pCtx->current.type = TOKEN_END;
    }
    return PARSER_OK;
}

/**
 * @brief 判断状态号是否在 ACTION / GOTO 表的行范围内。
 *
 * 表维度取自带长度信息的数组声明，避免只依赖生成期常量。
 * @param state 状态号。
 * @retval 1 表示合法；0 表示越界。
 */
static int parser_lr_state_in_range(uint32_t state)
{
    return (state < (uint32_t)(sizeof(s_parser_action) / sizeof(s_parser_action[0])))
               ? 1 : 0;
}

/**
 * @brief 判断终结符 / Token 编号是否在 ACTION 表的列范围内。
 * @param token Token 类型编号。
 * @retval 1 表示合法；0 表示越界。
 */
static int parser_lr_token_in_range(uint32_t token)
{
    return (token < (uint32_t)(sizeof(s_parser_action[0]) /
                               sizeof(s_parser_action[0][0])))
               ? 1 : 0;
}

/**
 * @brief 判断非终结符编号是否在 GOTO 表的列范围内。
 * @param nonterm 非终结符编号。
 * @retval 1 表示合法；0 表示越界。
 */
static int parser_lr_nonterm_in_range(uint32_t nonterm)
{
    return (nonterm < (uint32_t)(sizeof(s_parser_goto[0]) /
                                 sizeof(s_parser_goto[0][0])))
               ? 1 : 0;
}

/**
 * @brief SLR(1) 分析栈入栈（custom）。
 *
 * 入栈前先检查栈指针与栈深上限；变量名按目标槽位容量有界拷贝并补 '\0'。
 * @param pStack 分析栈。
 * @param state 新状态。
 * @param symbol 文法符号编号。
 * @param value 语义值。
 * @param pName 变量名（可为 NULL）。
 * @retval PARSER_OK 成功；PARSER_ERR_STACK 栈满或参数无效。
 */
static int32_t parser_lr_push(parser_lr_stack_t *pStack, uint16_t state,
                             uint16_t symbol, ParserValue_T value,
                             const char *p_name)
{
    /* 1) 检查栈指针与栈深 */
    if ((pStack == NULL) ||
        (pStack->top >= PARSER_MAX_STACK_DEPTH)) { return PARSER_ERR_STACK; }
    /* 2) 写入状态 / 符号 / 语义值 */
    pStack->states[pStack->top] = state;
    pStack->symbols[pStack->top] = symbol;
    pStack->values[pStack->top] = value;
    /* 3) 有界拷贝变量名，保证 NUL 结尾 */
    if (p_name != NULL) {
        size_t nameLength = strlen(p_name);
        char *pDestination = pStack->names[pStack->top];
        if (nameLength >= sizeof(pStack->names[pStack->top])) {
            nameLength = sizeof(pStack->names[pStack->top]) - 1u;
        }
        memcpy(pDestination, p_name, nameLength);
        pDestination[nameLength] = '\0';
    } else {
        pStack->names[pStack->top][0] = '\0';
    }
    pStack->top++;
    return PARSER_OK;
}

/**
 * @brief 错误恢复时弹掉栈顶一个槽位，并按 §5 清理它的语义值。
 *
 * 语义值的内存归用户所有，所以只调可选的 PARSER_USER_DISCARD_VALUE 钩子；
 * %tree 的树节点由运行时自己释放。
 * @param pStack 分析栈。
 * @retval 无。
 */
PARSER_UNUSED static void parser_lr_discard_top(parser_lr_stack_t *pStack)
{
    if ((pStack == NULL) || (pStack->top == 0u)) { return; }
    pStack->top--;
#ifdef PARSER_USER_DISCARD_VALUE
    PARSER_USER_DISCARD_VALUE(&pStack->values[pStack->top]);
#endif
}

/**
 * @brief yyerrok：清除错误状态，后续语法错误照常上报。
 * @param pCtx 上下文。
 * @retval 无。
 */
PARSER_UNUSED static void parser_lr_yy_err_ok(parser_ctx_t *pCtx)
{
    if (pCtx == NULL) { return; }
    pCtx->errorStatus = 0;
}

#if PARSER_LOOKAHEAD_K > 1
/**
 * @brief LR(k) / LALR(k)：把 current 之后的 k-1 个 Token 预先取进窗口。
 *
 * 窗口头始终是 pCtx->current，所以「不消耗 lookahead」的错误恢复、%sync 的
 * 丢输入循环、yyclearin 都只需要挪动窗口。取到输入末尾之后 Parser_Advance
 * 会给 TOKEN_END，正好就是 ACTION 表用 END 补齐的约定。
 * @param pCtx 上下文。
 * @retval 状态码。
 */
static int32_t parser_fill_lookahead_window(parser_ctx_t *pCtx)
{
    const parser_token_t head = pCtx->current;
    uint32_t index = 0u;
    if (pCtx == NULL) { return PARSER_ERR_SYNTAX; }
    /* 1) 依次预取 k-1 个 Token，下标始终小于 lookahead[K-1] 的容量 */
    for (index = 0u; (index + 1u) < PARSER_LOOKAHEAD_K; index++) {
        if (parser_advance(pCtx) != PARSER_OK) { return parser_adjust_status(PARSER_ERR_LEXER); }
        pCtx->lookahead[index] = pCtx->current;
    }
    /* 2) 恢复窗口头，保持 current 语义不变 */
    pCtx->current = head;
    return PARSER_OK;
}

/**
 * @brief LR(k) / LALR(k)：窗口左移一个 Token（current 前进，末尾补一个新 Token）。
 * @param pCtx 上下文。
 * @retval 状态码。
 */
static int32_t parser_advance_window(parser_ctx_t *pCtx)
{
    parser_token_t fresh;
    uint32_t index = 0u;
    if (pCtx == NULL) { return PARSER_ERR_SYNTAX; }
    /* 1) 先取新 Token 再左移窗口，避免覆盖尚未读取的 lookahead[0] */
    if (parser_advance(pCtx) != PARSER_OK) { return parser_adjust_status(PARSER_ERR_LEXER); }
    fresh = pCtx->current;
    pCtx->current = pCtx->lookahead[0];
    /* 2) lookahead 长度是 K-1，循环与末尾写入都不越界 */
    for (index = 0u; (index + 1u) < (PARSER_LOOKAHEAD_K - 1u); index++) {
        pCtx->lookahead[index] = pCtx->lookahead[index + 1u];
    }
    pCtx->lookahead[PARSER_LOOKAHEAD_K - 2u] = fresh;
    return PARSER_OK;
}

/**
 * @brief 把 k 个 Token 的窗口编成一个整数（低位是窗口头）。
 *
 * Token 号小于终结符个数，所以按 5 进制打包；k ≤ 3、
 * 终结符个数 ≤ 几百时不会溢出 32 位。
 * @param pCtx 上下文。
 * @param headType 覆盖窗口头的 Token 号；负数表示用 current。
 * @retval 打包后的编码。
 */
static uint64_t parser_lookahead_code(const parser_ctx_t *pCtx, int32_t headType)
{
    const uint64_t base = 5u;
    uint64_t code = 0u;
    uint64_t scale = base;
    uint32_t index = 0u;
    if (pCtx == NULL) { return 0u; }
    code = (uint64_t)((headType >= 0) ? headType
                                      : (int32_t)pCtx->current.type);
    if (base == 0u) { return code; }
    /* 1) 按终端个数进制打包；每步先防 token 越界与 uint64 乘加溢出 */
    for (index = 1u; index < PARSER_LOOKAHEAD_K; index++) {
        uint64_t token = (uint64_t)pCtx->lookahead[index - 1u].type;
        uint64_t term = 0u;
        if (token >= base) { token = 0u; }
        if (scale > UINT64_MAX / base) { break; }
        term = token * scale;
        if (code > UINT64_MAX - term) { break; }
        code += term;
        scale *= base;
    }
    return code;
}

/**
 * @brief 二分查找窗口对应的归约列。
 * @param code Parser_LookaheadCode 的结果。
 * @retval 列号；没有这一列返回 -1。
 */
static int32_t parser_find_lookahead_column(uint64_t code)
{
    int32_t low = 0;
    int32_t high = (int32_t)PARSER_LOOKAHEAD_COLUMN_COUNT - 1;
    if (PARSER_LOOKAHEAD_COLUMN_COUNT == 0u) { return -1; }
    /* 1) 二分查找前先检查 mid 在编码表与列号表范围内 */
    while (low <= high) {
        const int32_t mid = low + (high - low) / 2;
        const int64_t midCode = s_parser_lookahead_code[mid];
        const int32_t column = (int32_t)s_parser_lookahead_column[mid];
        if ((mid < 0) || ((uint32_t)mid >= PARSER_LOOKAHEAD_COLUMN_COUNT) ||
            (column < 0) || ((uint32_t)column >= PARSER_LOOKAHEAD_COLUMN_COUNT)) {
            return -1;
        }
        if ((uint64_t)midCode == code) { return column; }
        if ((uint64_t)midCode < code) { low = mid + 1; } else { high = mid - 1; }
    }
    return -1;
}

/**
 * @brief 两层查表：先按 k 元组展望符查归约列，再按窗口首个 Token 查移进。
 * @param pCtx 上下文。
 * @param state 当前状态。
 * @param headType 覆盖窗口头的 Token 号（错误恢复时传 PARSER_TOKEN_ERROR）；
 *        负数表示用 current。
 * @retval ACTION 表项：0 出错、>0 移进、<0 归约、INT32_MAX 接受。
 */
static int32_t parser_lookup_window_action(const parser_ctx_t *pCtx, uint16_t state,
                                         int32_t headType)
{
    const int32_t head = (pCtx == NULL) ? -1
                         : ((headType >= 0) ? headType
                                            : (int32_t)pCtx->current.type);
    int32_t column = -1;
    /* 1) 状态号与窗口头都要先落在分析表维度内 */
    if ((head < 0) || !parser_lr_state_in_range(state) ||
        !parser_lr_token_in_range((uint32_t)head)) { return 0; }
    /* 2) 先查 k 元组归约列，再查窗口头的移进动作 */
    column = parser_find_lookahead_column(parser_lookahead_code(pCtx, headType));
    if ((column >= 0) &&
        ((uint32_t)column < PARSER_LOOKAHEAD_COLUMN_COUNT)) {
        const int32_t reduced = s_parser_reduce[state][column];
        if (reduced != 0) { return reduced; }
    }
    return s_parser_action[state][head];
}
#endif /* PARSER_LOOKAHEAD_K > 1 */

/**
 * @brief yyclearin：丢弃当前 lookahead Token（下一个 Token 由主循环再取）。
 * @param pCtx 上下文。
 * @retval 无。
 */
PARSER_UNUSED static void parser_lr_yy_clear_in(parser_ctx_t *pCtx)
{
    if (pCtx == NULL) { return; }
    if (pCtx->current.type != TOKEN_END)
    {
#if PARSER_LOOKAHEAD_K > 1
        (void)parser_advance_window(pCtx);
#else
        (void)parser_advance(pCtx);
#endif
    }
}

/**
 * @brief 由用户在 %code … %endcode 中提供的 Token 语义值转换钩子。
 * @param pToken 当前 Token。
 * @retval 语义值；未定义 PARSER_USER_TOKEN_VALUE 时返回零值。
 */
static ParserValue_T Parser_UserTokenValue(const parser_token_t *pToken)
{
    ParserValue_T zero;
    if (pToken == NULL) {
        PARSER_MEMSET(&zero, 0, sizeof(zero));
        return zero;
    }
#ifdef PARSER_USER_TOKEN_VALUE
    return PARSER_USER_TOKEN_VALUE(pToken);
#else
    (void)pToken;
    PARSER_MEMSET(&zero, 0, sizeof(zero));
    return zero;
#endif
}

/**
 * @brief 移进：把当前 Token 的语义值压栈（custom）。
 * @param pCtx 上下文。
 * @param pStack 分析栈。
 * @param state 移进目标状态。
 * @retval 状态码。
 */
static int32_t parser_lr_shift(parser_ctx_t *pCtx, parser_lr_stack_t *pStack,
                              uint16_t state)
{
    ParserValue_T value;
    const char *p_name = NULL;
    /* 1) 指针与表下标校验：非法 Token / 目标状态直接拒绝 */
    if ((pCtx == NULL) || (pStack == NULL) ||
        !parser_lr_token_in_range((uint32_t)pCtx->current.type) ||
        !parser_lr_state_in_range(state)) {
        return PARSER_ERR_SYNTAX;
    }
    value = Parser_UserTokenValue(&pCtx->current);
    p_name = (pCtx->current.p_name != NULL) ?
            pCtx->current.p_name : pCtx->current.name;
    if (parser_lr_push(pStack, state, (uint16_t)pCtx->current.type,
                         value, p_name) != PARSER_OK) {
        return PARSER_ERR_STACK;
    }
    return PARSER_OK;
}

/**
 * @brief 归约：执行语义动作、弹出右部、按 GOTO 压回结果（custom）。
 * @param pCtx 上下文。
 * @param stack 分析栈（动作里的 $n 直接读它的槽位）。
 * @param production 产生式编号。
 * @retval 状态码。
 */
static int32_t parser_lr_reduce(parser_ctx_t *pCtx, parser_lr_stack_t *stack,
                               uint16_t production)
{
    uint32_t length = 0u;
    uint16_t lhs = 0u;
    uint32_t base = 0u;
    uint16_t state = 0u;
    ParseResult_T result;

    /* 1) 校验产生式编号、左部非终结符与右部长度都在表/栈范围内；
     *    产生式表分文件定义，本文件只见 extern 声明，用生成期宏取条数 */
    if ((pCtx == NULL) || (stack == NULL) ||
        ((uint32_t)production >= PARSER_PRODUCTION_COUNT)) {
        return PARSER_ERR_SYNTAX;
    }
    length = s_parser_production_length[production];
    lhs = s_parser_production_lhs[production];
    if ((length > PARSER_MAX_STACK_DEPTH) ||
        ((uint32_t)stack->top < length) ||
        !parser_lr_nonterm_in_range(lhs)) {
        return PARSER_ERR_STACK;
    }
    base = (uint32_t)stack->top - length;
    (void)base;
    PARSER_MEMSET(&result, 0, sizeof(result));
    switch (production) {
        case 0u:
        {
            memset(&result.value, 0, sizeof(result.value));
            break;
        }
        case 1u:
        {
#line 6 "tests/gram/parse_c_snake.gram"
            result.value = stack->values[stack->top - 1u + 0u];
#line 1315 "parser.c"
            
            break;
        }
        default: return PARSER_ERR_SYNTAX;
    }
    /* 2) 弹出右部并按 GOTO 表压回左部；先校验栈顶状态 */
    stack->top = (uint16_t)base;
    if (stack->top == 0u) {
        parser_set_error(PARSER_ERR_STACK, pCtx->current.line,
                        pCtx->current.column, "SLR 归约后栈为空");
        return PARSER_ERR_STACK;
    }
    if (!parser_lr_state_in_range(stack->states[stack->top - 1u])) {
        parser_set_error(PARSER_ERR_SYNTAX, pCtx->current.line,
                        pCtx->current.column, "SLR GOTO 表没有匹配项");
        return PARSER_ERR_SYNTAX;
    }
    state = s_parser_goto[stack->states[stack->top - 1u]][lhs];
    if (state == UINT16_MAX) {
        parser_set_error(PARSER_ERR_SYNTAX, pCtx->current.line,
                        pCtx->current.column, "SLR GOTO 表没有匹配项");
        return PARSER_ERR_SYNTAX;
    }
    /* 归约压回的符号用统一编号（非终结符 + 终结符个数），见 ParserLRStack_T */
    if (parser_lr_push(stack, state, (uint16_t)(lhs + 5u),
                      result.value, NULL) != PARSER_OK) {
        return PARSER_ERR_STACK;
    }
    return PARSER_OK;
}

#ifdef PARSER_HAS_SYNC_TOKENS
/**
 * @brief panic reduce：%sync 恢复时先把栈顶状态上待归约的项做掉。
 *
 * 语法错误常常出现在「归约到一半」的构造里（例如 `1 + + 2` 卡在
 * `expr PLUS . term`），这时栈上没有任何状态能直接移进同步 Token；沿着
 * 归约链做掉待归约的项，才能回到语句边界那种能移进同步 Token 的状态。
 * 空产生式归约不会缩短栈，这里跳过它以免原地打转。
 * @param pCtx 上下文。
 * @param pStack 分析栈。
 * @param state 栈顶状态。
 * @retval PARSER_OK 表示做掉了一次归约；其它值表示这个状态没有可归约的项。
 */
static int32_t parser_lr_panic_reduce(parser_ctx_t *pCtx, parser_lr_stack_t *pStack,
                                    uint16_t state
                                    )
{
    const uint32_t productionCount = PARSER_PRODUCTION_COUNT;
    /* 1) 指针与状态号先校验，避免查表越界 */
    if ((pCtx == NULL) || (pStack == NULL) || !parser_lr_state_in_range(state)) {
        return PARSER_ERR_SYNTAX;
    }
#if PARSER_LOOKAHEAD_K > 1
    /* LR(k)：归约动作在第二层（按 k 元组展望符建列）。这里跟 k = 1 一样
     * 「只要这个状态有可归约的项就做掉」，所以扫全部列而不是只查当前窗口
     * 那一列——错误发生时窗口恰恰可能不在任何展望符集合里（那正是 LR(k)
     * 提前发现错误的方式），只查当前列会找不到任何可归约的项。 */
    uint32_t column = 0u;
    for (column = 0u; column < PARSER_LOOKAHEAD_COLUMN_COUNT; column++)
    {
        const int32_t action = s_parser_reduce[state][column];
        uint16_t production = 0u;
        if ((action >= 0) || (action == INT32_MIN)) { continue; }
        production = (uint16_t)(-action - 1);
        if ((uint32_t)production >= productionCount) { continue; }
        if (s_parser_production_length[production] == 0u)
        {
            /* 空产生式归约不缩短栈：跳过它接着找别的项，不要直接放弃 */
            continue;
        }
        if ((s_parser_production_length[production] > PARSER_MAX_STACK_DEPTH) ||
            ((uint32_t)pStack->top < s_parser_production_length[production]))
        {
            return PARSER_ERR_SYNTAX;
        }
        return parser_lr_reduce(pCtx, pStack, production
                               );
    }
    return PARSER_ERR_SYNTAX;
#else
    uint32_t terminal = 0u;
    for (terminal = 0u; terminal < 5u; terminal++)
    {
        const int32_t action = s_parser_action[state][terminal];
        uint16_t production = 0u;
        if ((action >= 0) || (action == INT32_MIN)) { continue; }
        production = (uint16_t)(-action - 1);
        if ((uint32_t)production >= productionCount) { continue; }
        if (s_parser_production_length[production] == 0u)
        {
            /* 空产生式归约不缩短栈：跳过它接着找别的项，不要直接放弃 */
            continue;
        }
        if ((s_parser_production_length[production] > PARSER_MAX_STACK_DEPTH) ||
            ((uint32_t)pStack->top < s_parser_production_length[production]))
        {
            return PARSER_ERR_SYNTAX;
        }
        return parser_lr_reduce(pCtx, pStack, production
                               );
    }
    return PARSER_ERR_SYNTAX;
#endif
}
#endif

/**
 * @brief 语法错误恢复：error 产生式优先，%sync 兜底。
 *
 * 返回 PARSER_OK 表示已经找到一个恢复点（主循环继续），其它值表示无法恢复。
 * @param pCtx 上下文。
 * @param pStack 分析栈。
 * @retval 状态码。
 */
static int32_t parser_lr_recover(parser_ctx_t *pCtx, parser_lr_stack_t *pStack
                                )
{

    /* 0) 指针、栈顶与状态范围校验 */
    if ((pCtx == NULL) || (pStack == NULL) || (pStack->top == 0u) ||
        !parser_lr_state_in_range(pStack->states[pStack->top - 1u])) {
        return PARSER_ERR_SYNTAX;
    }

    /* ① 已经在错误状态里：先丢掉当前 lookahead 再试，避免同一处连续刷屏 */
    if (pCtx->errorStatus > 0)
    {
        while (pCtx->current.type != TOKEN_END)
        {
#if PARSER_LOOKAHEAD_K > 1
            if (parser_advance_window(pCtx) != PARSER_OK) { return parser_adjust_status(PARSER_ERR_LEXER); }
#else
            if (parser_advance(pCtx) != PARSER_OK) { return parser_adjust_status(PARSER_ERR_LEXER); }
#endif
            if ((pStack->top > 0u) &&
                parser_lr_token_in_range((uint32_t)pCtx->current.type) &&
                parser_lr_state_in_range(pStack->states[pStack->top - 1u]))
            {
#if PARSER_LOOKAHEAD_K > 1
                if (parser_lookup_window_action(
                         pCtx, pStack->states[pStack->top - 1u], -1) != 0)
#else
                if (s_parser_action[pStack->states[pStack->top - 1u]]
                                  [pCtx->current.type] != 0)
#endif
                {
                    pCtx->errorStatus = (int32_t)PARSER_ERROR_RECOVERY_TOKENS;
                    return PARSER_OK;
                }
            }
        }
        return PARSER_ERR_SYNTAX;
    }
    /* ② error 产生式：弹栈到能移进 error 的状态，把 error 当伪 Token 移进
     *    （不消耗 lookahead，继续用同一个 Token 走主循环） */
#ifdef PARSER_TOKEN_ERROR
    if (parser_lr_token_in_range((uint32_t)PARSER_TOKEN_ERROR))
    {
        while (pStack->top > 0u)
        {
            const uint16_t topState = pStack->states[pStack->top - 1u];
            int32_t action = 0;
            if (!parser_lr_state_in_range(topState)) { return PARSER_ERR_SYNTAX; }
            /* 只看移进层：这里要的是「能不能把 error 移进」，不看按 k 元组展望符
             * 的归约列（k = 1 时移进与归约本来就在同一层，行为一致） */
            action = s_parser_action[topState][PARSER_TOKEN_ERROR];
            if (action > 0)
            {
                ParserValue_T placeholder;
                const uint16_t target = (uint16_t)(action - 1u);
                if (!parser_lr_state_in_range(target)) { return PARSER_ERR_STACK; }
                PARSER_MEMSET(&placeholder, 0, sizeof(placeholder));
                if (parser_lr_push(pStack, target,
                                  (uint16_t)PARSER_TOKEN_ERROR, placeholder,
                                  "error") != PARSER_OK)
                {
                    return PARSER_ERR_STACK;
                }
                pCtx->errorStatus = (int32_t)PARSER_ERROR_RECOVERY_TOKENS;
                return PARSER_OK;
            }
            parser_lr_discard_top(pStack);
        }
    }
#endif
#ifdef PARSER_HAS_SYNC_TOKENS
    /* ③ %sync panic mode：弹栈到能移进某个同步 Token 的状态，再丢输入到它。
     *    弹栈之前先做掉栈顶状态上待归约的项（panic reduce），否则「归约到
     *    一半」的错误（例如 `1 + + 2`）找不到任何能移进同步 Token 的状态。*/
    {
        uint32_t reduceBudget = 256u;
        while (pStack->top > 0u)
        {
            const uint16_t state = pStack->states[pStack->top - 1u];
            if (!parser_lr_state_in_range(state)) { return PARSER_ERR_SYNTAX; }
            if (parser_lr_can_shift_sync_token(state) != 0u)
            {
                while ((pCtx->current.type != TOKEN_END) &&
                       parser_lr_token_in_range((uint32_t)pCtx->current.type) &&
                       (parser_is_sync_token((uint16_t)pCtx->current.type) == 0u))
                {
#if PARSER_LOOKAHEAD_K > 1
                    if (parser_advance_window(pCtx) != PARSER_OK)
#else
                    if (parser_advance(pCtx) != PARSER_OK)
#endif
                    {
                        return parser_adjust_status(PARSER_ERR_LEXER);
                    }
                }
                if ((pCtx->current.type == TOKEN_END) ||
                    !parser_lr_token_in_range((uint32_t)pCtx->current.type))
                {
                    return PARSER_ERR_SYNTAX;
                }
                {
                    /* 同上：同步 Token 只走移进层（CanShift 判据也是它） */
                    const int32_t action =
                        s_parser_action[state][pCtx->current.type];
                    if (action > 0)
                    {
                        const uint16_t target = (uint16_t)(action - 1u);
                        if (!parser_lr_state_in_range(target)) {
                            return PARSER_ERR_STACK;
                        }
                        if (parser_lr_shift(
                                pCtx, pStack, target
                                    ) != PARSER_OK)
                        {
                            return PARSER_ERR_STACK;
                        }
#if PARSER_LOOKAHEAD_K > 1
                        if (parser_advance_window(pCtx) != PARSER_OK)
#else
                        if (parser_advance(pCtx) != PARSER_OK)
#endif
                        {
                            return parser_adjust_status(PARSER_ERR_LEXER);
                        }
                        pCtx->errorStatus =
                            (int32_t)PARSER_ERROR_RECOVERY_TOKENS;
                        return PARSER_OK;
                    }
                }
            }
            else if ((reduceBudget > 0u) &&
                     (parser_lr_panic_reduce(pCtx, pStack, state
                                           ) == PARSER_OK))
            {
                reduceBudget--;
#if PARSER_LOOKAHEAD_K > 1
                /* LR(k) 的窗口比单 Token 更「挑」：错误常常正好卡在一个待归约
                 * 的项上（窗口不在它的展望符集合里），做掉这个归约之后栈顶
                 * 可能已经能正常走了——那就直接回主循环，别继续弹栈把恢复点
                 * 也弹掉（k = 1 时保持原样）。 */
                if ((pStack->top > 0u) &&
                    parser_lr_state_in_range(pStack->states[pStack->top - 1u]) &&
                    (parser_lookup_window_action(
                         pCtx, pStack->states[pStack->top - 1u], -1) != 0))
                {
                    pCtx->errorStatus = (int32_t)PARSER_ERROR_RECOVERY_TOKENS;
                    return PARSER_OK;
                }
#endif
                continue;
            }
            parser_lr_discard_top(pStack);
        }
    }
#endif
    return PARSER_ERR_SYNTAX;
}

/**
 * @brief SLR(1) 主循环：移进 / 归约 / 接受（custom）。
 * @param pCtx 上下文。
 * @param pOut 输出语义结果。
 * @retval 状态码。
 */
static int32_t parser_parse_loop_lr(parser_ctx_t *pCtx, ParserValue_T *pOut)
{
    parser_lr_stack_t stack;
    ParserValue_T initialValue;
    if ((pCtx == NULL) || (pOut == NULL)) { return PARSER_ERR_SYNTAX; }
    /* 1) 初始化分析栈：只有树节点需要预清零，其余槽位由 Parser_LRPush 逐项写入 */
    stack.top = 0u;
    PARSER_MEMSET(&initialValue, 0, sizeof(initialValue));
    if (parser_lr_push(&stack, 0u, PARSER_INVALID_INDEX, initialValue, NULL)
        != PARSER_OK) {
        return PARSER_ERR_STACK;
    }
    /* 2) 主循环：查 ACTION -> 接受 / 移进 / 归约 / 报错恢复 */
    for (;;) {
        uint16_t state = stack.states[stack.top - 1u];
        int32_t action = 0;
        if ((stack.top == 0u) ||
            !parser_lr_state_in_range(state) ||
            !parser_lr_token_in_range((uint32_t)pCtx->current.type)) {
            parser_set_error(PARSER_ERR_SYNTAX, pCtx->current.line,
                            pCtx->current.column, "SLR 状态或 Token 越界");
            return PARSER_ERR_SYNTAX;
        }
#if PARSER_LOOKAHEAD_K > 1
        /* 两层查表：先按 k 元组展望符查归约列，再按窗口头查移进 */
        action = parser_lookup_window_action(pCtx, state, -1);
#else
        action = s_parser_action[state][pCtx->current.type];
#endif
        if (action == INT32_MAX) {
            *pOut = stack.values[stack.top - 1u];
            return PARSER_OK;
        }
        if (action > 0) {
            if (parser_lr_shift(pCtx, &stack, (uint16_t)(action - 1))
                != PARSER_OK) {
                parser_set_error(PARSER_ERR_STACK, pCtx->current.line,
                                pCtx->current.column, "SLR 分析栈已满");
                return PARSER_ERR_STACK;
            }
#if PARSER_LOOKAHEAD_K > 1
            if (parser_advance_window(pCtx) != PARSER_OK) {
#else
            if (parser_advance(pCtx) != PARSER_OK) {
#endif
                return parser_adjust_status(PARSER_ERR_LEXER);
            }
            /* 3 Token 规则：恢复过程中每成功移进一个真实 Token 就递减，
             * 降到 0 就退出错误状态（下一个错误重新上报） */
            if (pCtx->errorStatus > 0) { pCtx->errorStatus--; }
        } else if ((action < 0) && (action != INT32_MIN)) {
            if (parser_lr_reduce(pCtx, &stack, (uint16_t)(-action - 1))
                != PARSER_OK) {
                return PARSER_ERR_SYNTAX;
            }
        } else {
            /* 已经在错误状态里就不再上报（bison 的 3 Token 规则 / yyerrok 就是
             * 用来控制「什么时候重新开始报错」的） */
            if (pCtx->errorStatus == 0) {
                /* 带上「期望哪些 Token / 实际是哪个 / 状态号 / 词素」 */
                parser_set_syntax_error(pCtx, (uint32_t)state);
                /* 错误太多就放弃恢复（错误表满了之后也没什么可报的了） */
                if (parser_get_error_count() >= (uint32_t)PARSER_MAX_ERRORS) {
                    return PARSER_ERR_SYNTAX;
                }
            }
            if (parser_lr_recover(pCtx, &stack) != PARSER_OK) {
                return PARSER_ERR_SYNTAX;
            }
            continue;
        }
    }
}

/**
 * @brief 解析 Token 数组（SLR / custom）。
 *
 * 使用模块级单例上下文，不支持重入；调用前会清空上一批错误与 %commit 片段。
 * @param pTokens Token 数组（count 为 0 时可为 NULL）。
 * @param count 数量。
 * @param pResult 输出语义结果（仅成功时写入，不得为 NULL）。
 * @retval PARSER_OK 成功；PARSER_ERR_SYNTAX 参数或语法错误；
 *         PARSER_ERR_STACK 栈资源不足；PARSER_ERR_LEXER 词法失败。
 */
int32_t parser_run(const parser_token_t *pTokens, uint32_t count,
                   ParserValue_T *pResult)
{
    parser_ctx_t *pContext = &s_parser_context;
    int32_t status = PARSER_OK;
    if ((pResult == NULL) || ((pTokens == NULL) && (count > 0u))) {
        return PARSER_ERR_SYNTAX;
    }
    /* 1) 重置单例上下文与错误 / commit 状态 */
    PARSER_MEMSET(pContext, 0, sizeof(*pContext));
    parser_clear_errors();
    pContext->pTokens = pTokens;
    pContext->tokenCount = count;
    pContext->line = 1u;
    pContext->column = 1u;
    /* 2) 取首个 Token，并按需填满 LR(k) 展望窗口 */
    if (parser_advance(pContext) != PARSER_OK) { return parser_adjust_status(PARSER_ERR_LEXER); }
#if PARSER_LOOKAHEAD_K > 1
    if (parser_fill_lookahead_window(pContext) != PARSER_OK)
    {
        return parser_adjust_status(PARSER_ERR_LEXER);
    }
#endif
    /* 3) 运行分析循环并归一状态码 */
    status = parser_parse_loop_lr(pContext, pResult);
    return parser_adjust_status(status);
}

/**
 * @brief 解析脚本文本（SLR / custom）。
 *
 * 使用模块级单例上下文，不支持重入；调用前会清空上一批错误与 %commit 片段。
 * @param pText 以 '\0' 结尾的输入文本，不得为 NULL。
 * @param pResult 输出语义结果（仅成功时写入，不得为 NULL）。
 * @retval PARSER_OK 成功；PARSER_ERR_SYNTAX 参数或语法错误；
 *         PARSER_ERR_STACK 栈资源不足；PARSER_ERR_LEXER 词法失败。
 */
int32_t parser_run_text(const char *p_text, ParserValue_T *pResult)
{
    parser_ctx_t *pContext = &s_parser_context;
    int32_t status = PARSER_OK;
    if ((p_text == NULL) || (pResult == NULL)) { return PARSER_ERR_SYNTAX; }
    /* 1) 重置单例上下文与错误 / commit 状态 */
    PARSER_MEMSET(pContext, 0, sizeof(*pContext));
    parser_clear_errors();
    pContext->p_text = p_text;
    pContext->text_mode = 1u;
    pContext->line = 1u;
    pContext->column = 1u;
    /* 2) 取首个 Token，并按需填满 LR(k) 展望窗口 */
    if (parser_advance(pContext) != PARSER_OK) { return parser_adjust_status(PARSER_ERR_LEXER); }
#if PARSER_LOOKAHEAD_K > 1
    if (parser_fill_lookahead_window(pContext) != PARSER_OK)
    {
        return parser_adjust_status(PARSER_ERR_LEXER);
    }
#endif
    /* 3) 运行分析循环并归一状态码 */
    status = parser_parse_loop_lr(pContext, pResult);
    return parser_adjust_status(status);
}


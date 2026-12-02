/**
 * lexer.c —— 词法模式（%mode lex）：把输入文本切成 Token
 * 由 HareParse 自动生成（LEX）
 *
 * 只有词法器与错误记录：没有分析栈、没有分析表，也没有解析循环。语义值类型
 * ParserValue_T 与 Token 取值方式由 %code … %endcode / %union 提供（写了 %token <成员>
 * 时词法器会把词素写进那个成员）。
 */

#include <ctype.h>
#include <errno.h>
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "lexer.h"
#include "parser_token.h"

/** @brief 保留本轮首个正则资源失败，避免被恢复流程的通用状态遮蔽。
 * @param status 普通解析状态。@return 正则资源错误或原状态。
 */
static int32_t Parser_AdjustStatus(int32_t status)
{
#ifdef PARSER_HAS_REGEX_RUNTIME
    const PeRegexResult *result = Parser_GetLastRegexResult();
    if (result->status < 0) return (int32_t)result->status;
#endif
    return status;
}

/* 词法模式的上下文与公开的 ParserLexer_T 是同一个布局：直接给个别名，
   下面生成出来的词法器代码（按 ParserCtx_T 写）原样可用 */
typedef ParserLexer_T ParserCtx_T;

/* 固定字面量的匹配规则表（生成器填     { NULL, 0u, TOKEN_END, 0u, 0u, 0 }） */
typedef struct __ParserLexRule_T
{
    const char *pText;
    uint32_t length;
    ParserTokenType_T type;
    uint8_t blankFirst;   /* 首字节是空白 / \b 通配：跳空白时要先看它能不能命中 */
    uint8_t wildcard;     /* 含 \b 通配：命中后词素按输入抄一份 */
    int32_t order;        /* 词法声明序（%commit 同长度比较用） */
} ParserLexRule_T;

/* 一次词法分析的错误（最多 PARSER_MAX_ERRORS 条）：GetLastError 返回最后
 * 一条，GetErrorCount / GetError 用来遍历全部。 */
static ParserError_T s_ParserErrors[PARSER_MAX_ERRORS];
static uint32_t s_ParserErrorCount = 0u;
/* %commit 收集到的片段：模块级单例（与错误表同一套口径，不放在调用方
 * 提供的 ParserLexer_T 里——那个结构在 Parser_LexInit 之前可能是未初始化
 * 的栈垃圾，放进去会在「初始化时先 free」那一步踩到野指针）。 */
static ParserCommitList s_ParserLexCommits;

/** 
 * @brief 清空错误表（每次 Parser_LexInit 时调用）。 
 * @retval 无。 
 */
static void Parser_ClearErrors(void)
{
    PARSER_MEMSET(s_ParserErrors, 0, sizeof(s_ParserErrors));
    s_ParserErrorCount = 0u;
#ifdef PARSER_HAS_REGEX_RUNTIME
    Parser_ResetRegexResult();
#endif
}

/**
 * @brief 释放 %commit 容器的内存并清零（Parser_LexInit 与公开 API 共用）。
 * @retval 无。
 */
static void Parser_LexResetCommits(void)
{
    int32_t index = 0;
    if (s_ParserLexCommits.items != NULL) {
        for (index = 0; index < s_ParserLexCommits.count; index++) {
            free(s_ParserLexCommits.items[index].text);
        }
        free(s_ParserLexCommits.items);
    }
    s_ParserLexCommits.items = NULL;
    s_ParserLexCommits.count = 0;
    s_ParserLexCommits.capacity = 0;
}

void Parser_LexFreeCommits(ParserLexer_T *pLexer)
{
    (void)pLexer;
    Parser_LexResetCommits();
}

const ParserCommitList *Parser_LexGetCommits(const ParserLexer_T *pLexer)
{
    (void)pLexer;
    return &s_ParserLexCommits;
}

ParserLocation Parser_LexCurrentLocation(const ParserLexer_T *pLexer)
{
    ParserLocation location;
    location.line = (pLexer != NULL) ? (int)pLexer->current.line : 0;
    location.column = (pLexer != NULL) ? (int)pLexer->current.column : 0;
    location.offset = (pLexer != NULL) ? (int)pLexer->current.offset : 0;
    return location;
}

/**
 * @brief 追加一条 %commit 片段（文本按 length 拷贝一份，堆分配）。
 * @param pCtx 上下文。
 * @param pToken 片段起始位置。
 * @param pType 类型名（静态字符串，不拷贝）。
 * @param pText 原文起点。
 * @param length 原文长度（字节）。
 * @retval 状态码；内存不够时返回 PARSER_ERR_LEXER。
 */
static int32_t Parser_CommitAppend(const ParserToken_T *pToken,
                                   const char *pType, const char *pText,
                                   uint32_t length)
{
    char *pCopy = NULL;
    ParserCommit *pItems = NULL;
    int32_t capacity = 0;
    if (s_ParserLexCommits.count > 0 &&
        s_ParserLexCommits.items[s_ParserLexCommits.count - 1].offset >= pToken->offset) {
        return PARSER_OK; /* 回溯重读的片段已在容器里。 */
    }
    pCopy = (char *)malloc((size_t)length + 1u);
    if (pCopy == NULL) { return PARSER_ERR_LEXER; }
    PARSER_MEMCPY(pCopy, pText, length);
    pCopy[length] = '\0';
    if (s_ParserLexCommits.count >= s_ParserLexCommits.capacity) {
        capacity = (s_ParserLexCommits.capacity == 0)
                       ? 8 : (s_ParserLexCommits.capacity * 2);
        pItems = (ParserCommit *)realloc(
            s_ParserLexCommits.items, (size_t)capacity * sizeof(ParserCommit));
        if (pItems == NULL) {
            free(pCopy);
            return PARSER_ERR_LEXER;
        }
        s_ParserLexCommits.items = pItems;
        s_ParserLexCommits.capacity = capacity;
    }
    s_ParserLexCommits.items[s_ParserLexCommits.count].line = (int)pToken->line;
    s_ParserLexCommits.items[s_ParserLexCommits.count].column = pToken->column;
    s_ParserLexCommits.items[s_ParserLexCommits.count].offset = pToken->offset;
    s_ParserLexCommits.items[s_ParserLexCommits.count].type = pType;
    s_ParserLexCommits.items[s_ParserLexCommits.count].text = pCopy;
    s_ParserLexCommits.count++;
    return PARSER_OK;
}

/** @brief 当前运行时使用的错误提示函数。 */
static ParserErrorFormatter s_ParserErrorFormatter = NULL;
/** @brief 调用方的错误提示上下文。 */
static void *s_ParserErrorFormatterData = NULL;

/** @brief 设置运行时的错误提示函数。
 * @param formatter 空指针恢复默认提示。
 * @param userData 调用方持有的上下文。
 */
void Parser_SetErrorFormatter(ParserErrorFormatter formatter, void *userData)
{
    s_ParserErrorFormatter = formatter;
    s_ParserErrorFormatterData = userData;
}

/** 
 * @brief 追加一条错误。 
 * @param code 错误码。 
 * @param line 行。 
 * @param column 列。 
 * @param pMessage 说明。 
 * @retval 无。 
 */
static void Parser_SetError(int32_t code, uint32_t line, uint32_t column,
                            const char *pMessage)
{
    ParserError_T *pEntry = NULL;
    if (s_ParserErrorCount >= (uint32_t)PARSER_MAX_ERRORS)
    {
        return;
    }
    pEntry = &s_ParserErrors[s_ParserErrorCount++];
    pEntry->code = code;
    pEntry->line = line;
    pEntry->column = column;
    snprintf(pEntry->message, sizeof(pEntry->message),
             "%.*s", (int)(sizeof(pEntry->message) - 1u),
             (pMessage != NULL) ? pMessage : "词法错误");
    if (s_ParserErrorFormatter != NULL) {
        char defaultMessage[sizeof(pEntry->message)];
        memcpy(defaultMessage, pEntry->message, sizeof(defaultMessage));
        s_ParserErrorFormatter(code, line, column, defaultMessage,
            pEntry->message, (uint32_t)sizeof(pEntry->message), s_ParserErrorFormatterData);
        pEntry->message[sizeof(pEntry->message) - 1u] = '\0';
    }
    pEntry->tokenType = 0u;
    pEntry->state = 0u;
    pEntry->expectedCount = 0u;
    pEntry->expectedTotal = 0u;
    pEntry->tokenText[0] = '\0';
#ifdef PARSER_ERROR_CONTEXT
    /* 词法模式不生成上下文行（%error_context 在 lex 模式下被忽略） */
    pEntry->context[0] = '\0';
#endif
}

/**
 * @brief 取最近一条词法错误。
 * @retval 只读错误结构。 
 */
const ParserError_T *Parser_GetLastError(void)
{
    if (s_ParserErrorCount == 0u)
    {
        return &s_ParserErrors[0];
    }
    return &s_ParserErrors[s_ParserErrorCount - 1u];
}

/** 
 * @brief 取累积的错误条数。 
 * @retval 错误条数。 
 */
uint32_t Parser_GetErrorCount(void)
{
    return s_ParserErrorCount;
}

/** 
 * @brief 取第 index 条错误。 
 * @param index 下标（0 起）。 
 * @retval 只读错误结构；越界返回 NULL。 
 */
const ParserError_T *Parser_GetError(uint32_t index)
{
    if (index >= s_ParserErrorCount)
    {
        return NULL;
    }
    return &s_ParserErrors[index];
}

/** 
 * @brief 读取字符并维护行列号。 
 * @param pCtx 上下文。 
 * @retval 当前字符。 
 */
static char Parser_ReadChar(ParserCtx_T *pCtx)
{
    char ch = pCtx->pText[pCtx->textPosition++];
    if (ch == '\n') { pCtx->line++; pCtx->column = 1u; }
    else { pCtx->column++; }
    return ch;
}

static const ParserLexRule_T s_ParserLexRules[] =
{
    { NULL, 0u, TOKEN_END, 0u, 0u, 0 }
};

/** 
 * @brief 固定字面量命中判断（\b 通配命中任意一个空白字符）。 
 * @param pRule 词法规则。 
 * @param pText 文本起点。 
 * @retval 命中返回 1，否则 0。 
 */
static int32_t Parser_LexRuleHit(const ParserLexRule_T *pRule, const char *pText)
{
    uint32_t index = 0u;
    if (pRule->wildcard == 0u) {
        if (pText[0] != pRule->pText[0]) {
            return 0;
        }
        return (strncmp(pText, pRule->pText, pRule->length) == 0) ? 1 : 0;
    }
    for (index = 0u; index < pRule->length; index++) {
        if (pRule->pText[index] == '\x1f') {
            const unsigned char ch = (unsigned char)pText[index];
            if ((ch != ' ') && (ch != '\t') && (ch != '\n') &&
                (ch != '\v') && (ch != '\f') && (ch != '\r')) {
                return 0;
            }
        } else if (pRule->pText[index] != pText[index]) {
            return 0;
        }
    }
    return 1;
}

/** 
 * @brief 从脚本文本产生 Token。 
 * @param pCtx 上下文。 
 * @param pToken 输出 Token。 
 * @retval 状态码。 
 */
static int32_t Parser_LexNext(ParserCtx_T *pCtx, ParserToken_T *pToken)
{
    const char *pStart = NULL;
    uint32_t length = 0u;
    uint32_t index = 0u;
    char *pLexeme = pCtx->lexeme;
    (void)pLexeme;
    /* %commit 命中时是「吃掉这段原文（收进容器或丢掉）再继续取 Token」，
     * 不是 Token，所以整段套一个循环。 */
    for (;;) {
    while (isspace((unsigned char)pCtx->pText[pCtx->textPosition]) != 0) {
        Parser_ReadChar(pCtx);
    }
    PARSER_MEMSET(pToken, 0, sizeof(*pToken));
    pToken->line = pCtx->line;
    pToken->column = pCtx->column;
    pToken->offset = pCtx->textPosition;
    pStart = &pCtx->pText[pCtx->textPosition];
    if (*pStart == '\0') { pToken->type = TOKEN_END; return PARSER_OK; }

        /* 双引号字符串在词法阶段完成反转义。 */
    if (*pStart == '"') {
        uint32_t outputIndex = 0u;
        Parser_ReadChar(pCtx);
        while ((pCtx->pText[pCtx->textPosition] != '\0') &&
               (pCtx->pText[pCtx->textPosition] != '"')) {
            char ch = Parser_ReadChar(pCtx);
            if (ch == '\\') {
                char escaped = Parser_ReadChar(pCtx);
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
            if (outputIndex + 1u >= sizeof(pCtx->lexeme)) {
                return PARSER_ERR_LEXER;
            }
            pLexeme[outputIndex++] = ch;
        }
        if (pCtx->pText[pCtx->textPosition] != '"') {
            /* 读到输入末尾还没等到收尾的引号：细分码 PARSER_ERR_LEX_UNTERMINATED */
            return PARSER_ERR_LEX_UNTERMINATED;
        }
        Parser_ReadChar(pCtx);
        pLexeme[outputIndex] = '\0';
        pToken->type = TOKEN_STRING;
        pToken->name = pLexeme;
        return PARSER_OK;
    }

        /* 固定字面量与 %token regex / %commit 的 DFA 一起做最长匹配，字面量优先。 */
    {
        const size_t regexRemaining = strlen(pStart);
        uint32_t bestLength = 0u;
        ParserTokenType_T bestType = TOKEN_INVALID;
        uint8_t bestFromRegex = 0u;
        uint8_t bestWildcard = 0u;
        int32_t bestOrder = 0;
        const char *pBestText = NULL;
        for (index = 0u; index < (uint32_t)(sizeof(s_ParserLexRules) /
                                            sizeof(s_ParserLexRules[0]));
             index++) {
            const ParserLexRule_T *pRule = &s_ParserLexRules[index];
            if ((pRule->pText != NULL) &&
                (Parser_LexRuleHit(pRule, pStart) != 0)) {
                unsigned char last =
                    (unsigned char)pRule->pText[pRule->length - 1u];
                unsigned char next = (unsigned char)pStart[pRule->length];
                if (((isalnum(last) != 0) || (last == '_')) &&
                    ((isalnum(next) != 0) || (next == '_'))) {
                    continue;
                }
                if ((uint32_t)pRule->length > bestLength) {
                    bestLength = (uint32_t)pRule->length;
                    bestType = pRule->type;
                    bestFromRegex = 0u;
                    bestWildcard = pRule->wildcard;
                    pBestText = pRule->pText;
                    bestOrder = pRule->order;
                }
            }
        }
        for (uint32_t regexIndex = 0u;
             regexIndex < PARSER_REGEX_COUNT;
             regexIndex++) {
            uint32_t matched = Parser_LexDfaMatchLength(
                &s_ParserRegexDfas[regexIndex], pStart, regexRemaining);
            if (Parser_GetLastRegexResult()->status < 0) return (int32_t)Parser_GetLastRegexResult()->status;
            if (matched > bestLength) {
                bestLength = matched;
                bestType = s_ParserRegexTypes[regexIndex];
                bestFromRegex = 1u;
                bestOrder = s_ParserRegexOrders[regexIndex];
            }
        }
        {
            uint32_t commitLength = 0u;
            uint32_t commitIndex = 0u;
            for (index = 0u; index < PARSER_COMMIT_COUNT; index++) {
                uint32_t matched = Parser_LexDfaMatchLength(
                    &s_ParserCommitDfas[index], pStart, regexRemaining);
                if (Parser_GetLastRegexResult()->status < 0) return (int32_t)Parser_GetLastRegexResult()->status;
                if (matched > commitLength) {
                    commitLength = matched;
                    commitIndex = index;
                }
            }
            /* %commit：与 Token 规则共用一份最长匹配；同长度时按声明序，
             * 先声明优先（skip 命中不算 Token，直接丢掉）。 */
            if ((commitLength != 0u) &&
                ((commitLength > bestLength) ||
                 ((commitLength == bestLength) &&
                  ((bestType == TOKEN_INVALID) ||
                   (s_ParserCommitOrders[commitIndex] < bestOrder))))) {
                if (s_ParserCommitSkips[commitIndex] == 0u) {
                    if (Parser_CommitAppend(pToken,
                                            s_ParserCommitTypes[commitIndex],
                                            pStart,
                                            commitLength) != PARSER_OK) {
                        return PARSER_ERR_LEXER;
                    }
                }
                for (length = 0u; length < commitLength; length++) {
                    Parser_ReadChar(pCtx);
                }
                continue;
            }
        }
        if (bestType != TOKEN_INVALID) {
            if (bestLength >= sizeof(pCtx->lexeme)) { return PARSER_ERR_LEXER; }
            for (length = 0u; length < bestLength; length++) {
                Parser_ReadChar(pCtx);
            }
            pToken->type = bestType;
            if (bestFromRegex != 0u) {
                PARSER_MEMCPY(pLexeme, pStart, bestLength);
                pLexeme[bestLength] = '\0';
                pToken->pName = pLexeme;
            } else if (bestWildcard != 0u) {
                /* \b 通配命中：词素要按输入抄一份，不能直接指字面量 */
                PARSER_MEMCPY(pLexeme, pStart, bestLength);
                pLexeme[bestLength] = '\0';
                pToken->pName = pLexeme;
            } else {
                pToken->pName = pBestText;
            }
            return PARSER_OK;
        }
    }

        /* 小数点和指数决定 float，后缀 d 决定 double。 */
    if ((isdigit((unsigned char)*pStart) != 0) ||
        ((*pStart == '.') && (isdigit((unsigned char)pStart[1]) != 0))) {
        char *pEnd = NULL;
        uint8_t hasDot = 0u;
        uint8_t hasExponent = 0u;
        char suffix = '\0';
        while (isdigit((unsigned char)pCtx->pText[pCtx->textPosition]) != 0) {
            Parser_ReadChar(pCtx);
        }
        if (pCtx->pText[pCtx->textPosition] == '.') {
            hasDot = 1u;
            Parser_ReadChar(pCtx);
            while (isdigit((unsigned char)pCtx->pText[pCtx->textPosition]) != 0) {
                Parser_ReadChar(pCtx);
            }
        }
        if ((pCtx->pText[pCtx->textPosition] == 'e') ||
            (pCtx->pText[pCtx->textPosition] == 'E')) {
            hasExponent = 1u;
            Parser_ReadChar(pCtx);
            if ((pCtx->pText[pCtx->textPosition] == '+') ||
                (pCtx->pText[pCtx->textPosition] == '-')) {
                Parser_ReadChar(pCtx);
            }
            if (isdigit((unsigned char)pCtx->pText[pCtx->textPosition]) == 0) {
                return PARSER_ERR_LEXER;
            }
            while (isdigit((unsigned char)pCtx->pText[pCtx->textPosition]) != 0) {
                Parser_ReadChar(pCtx);
            }
        }
        if (isalpha((unsigned char)pCtx->pText[pCtx->textPosition]) != 0) {
            suffix = Parser_ReadChar(pCtx);
        }
        if (isalpha((unsigned char)pCtx->pText[pCtx->textPosition]) != 0) {
            return PARSER_ERR_LEXER;
        }
        length = (uint32_t)(&pCtx->pText[pCtx->textPosition] - pStart);
        if (length >= sizeof(pCtx->lexeme)) { return PARSER_ERR_LEXER; }
        PARSER_MEMCPY(pLexeme, pStart, length);
        pLexeme[length] = '\0';
        if (suffix != '\0') { pLexeme[length - 1u] = '\0'; }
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

    
        /* 标识符：用 %identifier 的 DFA 扫描，再查关键字表。 */
    {
        uint32_t identLength = Parser_TokenIdentifierLength(pStart);
        if (Parser_GetLastRegexResult()->status < 0) return (int32_t)Parser_GetLastRegexResult()->status;
        if (identLength > 0u) {
            ParserTokenType_T keyword = TOKEN_INVALID;
            if (identLength >= sizeof(pCtx->lexeme)) { return PARSER_ERR_LEXER; }
            PARSER_MEMCPY(pLexeme, pStart, identLength);
            pLexeme[identLength] = '\0';
            for (length = 0u; length < identLength; length++) {
                Parser_ReadChar(pCtx);
            }
            keyword = Parser_TokenKeyword(pLexeme);
            pToken->type = (keyword != TOKEN_INVALID) ? keyword
                                                      : TOKEN_VARIABLE;
            pToken->pName = pLexeme;
            return PARSER_OK;
        }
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
static int32_t Parser_Advance(ParserCtx_T *pCtx)
{
    int32_t ret = PARSER_OK;
    if (pCtx->textMode != 0u) {
        ret = Parser_LexNext(pCtx, &pCtx->current);
        if (ret != PARSER_OK) {
            /* 按细分码给一句人话：未闭合字符串 / 认不出来的字符 / 其它 */
            const char *pWhy = (ret == PARSER_ERR_LEX_UNTERMINATED)
                                   ? "字符串没有闭合"
                                   : ((ret == PARSER_ERR_LEX_CHAR)
                                          ? "认不出来的字符"
                                          : (ret == PARSER_ERR_REGEX_LIMIT ? "正则匹配超出资源预算" :
                                             ret == PARSER_ERR_REGEX_CANCELLED ? "正则匹配已取消" :
                                             ret == PARSER_ERR_REGEX_MEMORY ? "正则匹配内存不足" : "词法解析失败"));
            Parser_SetError(ret, pCtx->current.line, pCtx->current.column,
                            pWhy);
            pCtx->current.type = TOKEN_INVALID;
            return ret;
        }
    }
    return PARSER_OK;
}

/**
 * @brief 初始化词法器：挂上输入文本、清空错误表。
 * @param pLexer 词法器。 
 * @param pText 输入文本（以 '\0' 结束）。 
 * @retval 无。 
 */
void Parser_LexInit(ParserLexer_T *pLexer, const char *pText)
{
    if (pLexer == NULL)
    {
        return;
    }
    /* 先把上一次的 %commit 内存还掉，再整体清零 */
    Parser_LexResetCommits();
    PARSER_MEMSET(pLexer, 0, sizeof(*pLexer));
    Parser_ClearErrors();
    pLexer->pText = (pText != NULL) ? pText : "";
    pLexer->textMode = 1u;
    pLexer->line = 1u;
    pLexer->column = 1u;
    pLexer->current.type = TOKEN_INVALID;
}

/**
 * @brief 取下一个 Token。
 * @param pLexer 词法器。 
 * @param pToken 输出 Token。 
 * @retval PARSER_OK 或负的错误码。 
 */
int32_t Parser_NextToken(ParserLexer_T *pLexer, ParserToken_T *pToken)
{
    int32_t status = PARSER_OK;
    if ((pLexer == NULL) || (pToken == NULL) || (pLexer->pText == NULL))
    {
        return PARSER_ERR_SYNTAX;
    }
    status = Parser_Advance(pLexer);
    if (status == PARSER_OK)
    {
        *pToken = pLexer->current;
    }
    return Parser_AdjustStatus(status);
}

/**
 * @file parser_token.c
 * @brief Token 名称表与 Token 文本辅助函数。
 *
 * 由 HareParse 自动生成（__MODE_NAME__）；请勿手工修改该文件。
 */

#include <stdio.h>
#include <string.h>

#include "parser_token.h"

/**
 * @brief Token 名称表：下标与 ParserTokenType_T 枚举一一对应。
 *
 * 每行两个字符串（枚举名与展示名），末尾额外补一项 "INVALID" 哨兵。
 */
static const char *const s_ParserTokenNames[][2] =
{
/* Token 名称表：每项 { 枚举名, 保留字段 NULL }，下标与 ParserTokenType_T 一一对应 */
    { "STRING", NULL },
    { "NUMBER", NULL },
    { "VARIABLE", NULL },
    { "NUM", NULL },
    { "ID", NULL },
    { "END", NULL },
    { "INVALID", NULL }
};

/**
 * @brief 取 Token 枚举名（只读静态字符串，不要释放）。
 * @param type Token 类型。
 * @retval 只读名字；类型越界（含负值）返回 NULL。
 */
const char *Parser_TokenName(ParserTokenType_T type)
{
    uint32_t index = 0u;
    /* 1) 先转成无符号再与表长度比较，负枚举值会变成大数并落到越界分支 */
    index = (uint32_t)type;
    if (index >= (uint32_t)(sizeof(s_ParserTokenNames) /
                            sizeof(s_ParserTokenNames[0]))) {
        return NULL;
    }
    return s_ParserTokenNames[index][0];
}

/**
 * @brief 把 Token 的文本写进缓冲区（有界拷贝并保证 NUL 结尾）。
 * @param pToken Token（可为 NULL）。
 * @param pBuffer 输出缓冲区（不得为 NULL）。
 * @param size 缓冲区容量（字节数，须大于 0）。
 * @retval 无。
 */
void Parser_TokenText(const ParserToken_T *pToken, char *pBuffer,
                      uint32_t size)
{
    const char *pName = NULL;
    /* 1) 参数判空并先置空串 */
    if ((pToken == NULL) || (pBuffer == NULL) || (size == 0u)) { return; }
    pBuffer[0] = '\0';
    /* 2) 空串不算「有词素」：固定字面量 Token 的 pName 可能是空的，这时要退回
     *    类型名，否则动作里的 $token 会拿到空串 */
    if ((pToken->pName != NULL) && (pToken->pName[0] != '\0')) {
        snprintf(pBuffer, size, "%s", pToken->pName);
        pBuffer[size - 1u] = '\0';
        return;
    }
    if ((pToken->name != NULL) && (pToken->name[0] != '\0')) {
        snprintf(pBuffer, size, "%s", pToken->name);
        pBuffer[size - 1u] = '\0';
        return;
    }
    /* 3) 退回 Token 枚举名 */
    pName = Parser_TokenName(pToken->type);
    if (pName != NULL) {
        snprintf(pBuffer, size, "%s", pName);
        pBuffer[size - 1u] = '\0';
    }
}

#ifndef PARSER_LEX_DFA_DECLARED
#define PARSER_LEX_DFA_DECLARED

/* ============ 正则 Token 与标识符识别（由 %token regex / %identifier 生成） ============ */
/** @brief 关键字查表。 @param pText 文本。
 *  @retval 关键字对应的 Token；不是关键字时返回 TOKEN_INVALID。 */
ParserTokenType_T Parser_TokenKeyword(const char *pText);
#define PARSER_HAS_REGEX_RUNTIME 1
#ifndef PE_REGEX_LIMITS_H
#define PE_REGEX_LIMITS_H
#include <stddef.h>
#include <stdint.h>

/** @brief 正则匹配状态，负值与生成运行时的错误码一致。 */
typedef enum PeRegexStatus
{
    PE_REGEX_NO_MATCH = 0, /**< 未匹配。 */
    PE_REGEX_MATCH = 1, /**< 匹配成功，允许零宽结果。 */
    PE_REGEX_LIMIT = -30, /**< 达到资源预算。 */
    PE_REGEX_CANCELLED = -31, /**< 调用方取消。 */
    PE_REGEX_NO_MEMORY = -32 /**< 系统内存分配失败。 */
} PeRegexStatus;

/** @brief 取消函数。@param userData 调用方上下文。@return 非零表示取消。 */
typedef int (*PeRegexCancel)(void *userData);

/** @brief 单条规则一次匹配的预算，嵌套前瞻共享计数；零字段使用默认预算。
 * 默认一百万步、64 MiB 工作内存、十万次回退、十万个待处理回溯状态和 64 层前瞻。
 */
typedef struct PeRegexLimits
{
    size_t maxSteps; /**< 指令及反向引用字符比较的总数。 */
    size_t maxMemory; /**< 工作内存字节上限，包含分配头和栈容量。 */
    size_t maxBacktracks; /**< 实际回退次数上限。 */
    size_t maxStates; /**< 同时保留的回溯状态数量上限。 */
    size_t maxLookaheadDepth; /**< 前瞻嵌套层数上限。 */
    PeRegexCancel cancel; /**< 可选取消函数，不得重入、抛出异常或 longjmp。 */
    void *userData; /**< 调用方管理的取消上下文。 */
} PeRegexLimits;

/** @brief 单次匹配结果，失败与零宽匹配通过 status 区分。 */
typedef struct PeRegexResult
{
    PeRegexStatus status; /**< 匹配状态。 */
    size_t byteLength; /**< 成功时的前缀字节数。 */
    size_t steps; /**< 已执行的步数。 */
    size_t peakMemory; /**< 工作内存峰值。 */
    size_t backtracks; /**< 实际回退次数。 */
    size_t peakStates; /**< 同时保留的回溯状态峰值。 */
} PeRegexResult;
#endif

/** @brief 配置单规则匹配预算，跨解析保留。@param pLimits NULL 使用默认。@return 无。 */
void Parser_SetRegexLimits(const PeRegexLimits *pLimits);
/** @brief 最近一次匹配或本轮资源失败。@return 内部只读结果。 */
const PeRegexResult *Parser_GetLastRegexResult(void);
/** @brief 清除结果而保留预算；解析初始化自动调用。@return 无。 */
void Parser_ResetRegexResult(void);
/** @brief DFA 描述：转移表按“状态 × 字符类”展平，附带陷阱状态提前停止条件。 */
typedef struct ParserLexDfa_T
{
    const uint16_t *pTrans;    /**< 展平转移表，长度 stateCount × s_ParserLexClassCount。 */
    const uint8_t *pAccept;    /**< 接受状态标记表，长度 stateCount。 */
    uint16_t stateCount;       /**< 状态总数，用于校验状态下标。 */
    uint16_t startState;       /**< 初始状态（须小于 stateCount）。 */
    uint16_t trapState;        /**< 死状态：转移到它即停止扫描。 */
} ParserLexDfa_T;

/** @brief 从当前位置匹配一条以 NUL 结束的文本，返回最长接受前缀。
 * @param pDfa DFA 或有序程序，可空。@param pText 文本，可空。
 * @retval 匹配到的字节数（0 表示不匹配或参数无效）。 */
uint32_t Parser_LexDfaMatch(const ParserLexDfa_T *pDfa, const char *pText);
/** @brief 用已知长度匹配，使用当前配置并保存结构化结果。
 * @param pDfa 程序，可空。@param pText 输入，可空。@param length 字节数。
 * @return 前缀字节数；资源失败时返回 0，可用 Parser_GetLastRegexResult 查看原因。
 */
uint32_t Parser_LexDfaMatchLength(const ParserLexDfa_T *pDfa, const char *pText, size_t length);
/** @brief 独立的结构化匹配，不修改全局配置或最近结果。
 * @param pDfa 程序。@param pText 输入。@param length 输入字节数。
 * @param pLimits 可空的预算。@return 状态、匹配长度和资源计数。
 */
PeRegexResult Parser_LexDfaMatchEx(const ParserLexDfa_T *pDfa, const char *pText,
                                 size_t length, const PeRegexLimits *pLimits);

/** @brief 字节到字符类的映射表（256 项，下标为无符号字节值）。 */
extern const uint8_t s_ParserLexClassMap[256];
/** @brief 字符类总数，用于转移表下标检查。 */
extern const uint16_t s_ParserLexClassCount;
/** @brief %token regex 规则的条数，也是下列三张表的长度。 */
#define PARSER_REGEX_COUNT 2u
/** @brief %token regex 的 DFA 描述符表。 */
extern const ParserLexDfa_T s_ParserRegexDfas[PARSER_REGEX_COUNT];
/** @brief 与 s_ParserRegexDfas 一一对应的 Token 类型表。 */
extern const ParserTokenType_T s_ParserRegexTypes[PARSER_REGEX_COUNT];
/** @brief 与 s_ParserRegexDfas 一一对应的词法声明序表。 */
extern const int32_t s_ParserRegexOrders[PARSER_REGEX_COUNT];

/** @brief 取最长标识符前缀长度。 @param pText 文本。
 *  @retval 长度（0 表示不是标识符开头）。 */
uint32_t Parser_TokenIdentifierLength(const char *pText);

/** @brief 整串是否是标识符。 @param pText 文本。
 *  @retval 1 是标识符。 */
uint8_t Parser_TokenIsIdentifier(const char *pText);
/** @brief %commit 片段的条数（下标检查上限，不超过 commit 表槽位数）。 */
#define PARSER_COMMIT_COUNT 1u
/** @brief %commit 片段的 DFA 描述符表（无声明时为单槽占位表）。 */
extern const ParserLexDfa_T s_ParserCommitDfas[1];
/** @brief 与 s_ParserCommitDfas 一一对应的片段类型名表。 */
extern const char *const s_ParserCommitTypes[1];
/** @brief 与 s_ParserCommitDfas 一一对应的跳过标志表。 */
extern const uint8_t s_ParserCommitSkips[1];
/** @brief 与 s_ParserCommitDfas 一一对应的词法声明序表。 */
extern const int32_t s_ParserCommitOrders[1];

#endif /* PARSER_LEX_DFA_DECLARED */

/** @brief 关键字查表（文法未声明关键字，恒返回 TOKEN_INVALID）。
 *  @param pText 文本。
 *  @retval 关键字对应的 Token；不是关键字时返回 TOKEN_INVALID。 */
ParserTokenType_T Parser_TokenKeyword(const char *pText)
{
    (void)pText;
    return TOKEN_INVALID;
}

/** @brief 全局正则预算，沿用 C 错误表的运行时配置方式；跨解析保留。 */
static PeRegexLimits s_ParserRegexLimits;
/** @brief 最近匹配结果；资源失败保持到下一次解析初始化。 */
static PeRegexResult s_ParserRegexResult;

/** @brief 设置正则预算（整体按值拷贝，不保留调用方指针）。
 * @param pLimits NULL 恢复默认预算；配置跨解析保留。@return 无。 */
void Parser_SetRegexLimits(const PeRegexLimits *pLimits)
{
    if (pLimits != NULL) s_ParserRegexLimits = *pLimits;
    else memset(&s_ParserRegexLimits, 0, sizeof(s_ParserRegexLimits));
}
/** @brief 读取最近一次匹配或本轮资源失败的结构化结果。
 * @return 内部只读状态与统计，不得释放。
 */
const PeRegexResult *Parser_GetLastRegexResult(void)
{
    return &s_ParserRegexResult;
}
/** @brief 清除上一轮结果，保留预算配置（解析初始化时自动调用）。
 * @return 无。
 */
void Parser_ResetRegexResult(void)
{
    memset(&s_ParserRegexResult, 0, sizeof(s_ParserRegexResult));
}
/** @brief 字符类划分表：共 15 类，'\0' 之外的 256 个字节各归一类；每行 25 项。 */
const uint8_t s_ParserLexClassMap[256] =
{
    0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 1u, 1u, 2u, 2u, 3u, 4u, 4u, 4u, 4u, 4u, 4u, 4u, 4u, 4u, 4u, 4u,
    4u, 4u, 4u, 4u, 4u, 4u, 4u, 5u, 6u, 6u, 6u, 6u, 6u, 6u, 6u, 6u, 6u, 6u, 6u, 6u, 6u, 6u, 6u, 7u, 7u,
    7u, 7u, 7u, 7u, 7u, 7u, 7u, 7u, 8u, 8u, 8u, 8u, 8u, 8u, 8u, 9u, 9u, 9u, 9u, 9u, 9u, 9u, 9u, 9u, 9u,
    9u, 9u, 9u, 9u, 9u, 9u, 9u, 9u, 9u, 9u, 9u, 9u, 9u, 9u, 9u, 9u, 10u, 10u, 10u, 10u, 11u, 12u, 13u, 13u, 13u,
    13u, 13u, 13u, 13u, 13u, 13u, 13u, 13u, 13u, 13u, 13u, 13u, 13u, 13u, 13u, 13u, 13u, 13u, 13u, 13u, 13u, 13u, 13u, 14u, 14u,
    14u, 14u, 14u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u,
    0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u,
    0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 14u, 14u, 14u, 14u, 14u, 14u,
    14u, 14u, 14u, 14u, 14u, 14u, 14u, 14u, 14u, 14u, 14u, 14u, 14u, 14u, 14u, 14u, 14u, 14u, 14u, 14u, 14u, 14u, 14u, 14u, 0u,
    14u, 14u, 14u, 14u, 14u, 14u, 14u, 14u, 14u, 14u, 14u, 14u, 14u, 14u, 14u, 0u, 14u, 14u, 14u, 14u, 0u, 0u, 0u, 0u, 14u,
    14u, 14u, 14u, 0u, 0u, 0u,
};
/** @brief 字符类总数，用于校验转移表下标与展平偏移。 */
const uint16_t s_ParserLexClassCount = 15u;

/** @brief ID：[A-Za-z_][A-Za-z0-9_]*（3 状态 × 15 字符类）。 */
static const uint16_t s_ParserDfaIDTrans[3][15] =
{
    { 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u, 2u, 1u, 2u, 1u, 2u, 1u },
    { 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u },
    { 1u, 1u, 1u, 1u, 1u, 1u, 1u, 2u, 1u, 2u, 1u, 2u, 1u, 2u, 1u }
};
/** @brief ID 的接受状态表（每项 0/1）；每行 25 项。 */
static const uint8_t s_ParserDfaIDAccept[3] =
{
    0u, 0u, 1u,
};

/** @brief NUM：[0-9]+（3 状态 × 15 字符类）。 */
static const uint16_t s_ParserDfaNUMTrans[3][15] =
{
    { 1u, 1u, 1u, 1u, 1u, 1u, 1u, 2u, 1u, 1u, 1u, 1u, 1u, 1u, 1u },
    { 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u },
    { 1u, 1u, 1u, 1u, 1u, 1u, 1u, 2u, 1u, 1u, 1u, 1u, 1u, 1u, 1u }
};
/** @brief NUM 的接受状态表（每项 0/1）；每行 25 项。 */
static const uint8_t s_ParserDfaNUMAccept[3] =
{
    0u, 0u, 1u,
};

/** @brief 标识符：[A-Za-z_][A-Za-z0-9_]*（3 状态 × 15 字符类）。 */
static const uint16_t s_ParserIdentifierDfaTrans[3][15] =
{
    { 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u, 2u, 1u, 2u, 1u, 2u, 1u },
    { 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u },
    { 1u, 1u, 1u, 1u, 1u, 1u, 1u, 2u, 1u, 2u, 1u, 2u, 1u, 2u, 1u }
};
/** @brief 标识符 的接受状态表（每项 0/1）；每行 25 项。 */
static const uint8_t s_ParserIdentifierDfaAccept[3] =
{
    0u, 0u, 1u,
};

/** @brief __commit0__：[ \t\r\n]+（3 状态 × 15 字符类）。 */
static const uint16_t s_ParserDfa__commit0__Trans[3][15] =
{
    { 1u, 2u, 1u, 2u, 1u, 2u, 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u },
    { 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u },
    { 1u, 2u, 1u, 2u, 1u, 2u, 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u }
};
/** @brief __commit0__ 的接受状态表（每项 0/1）；每行 25 项。 */
static const uint8_t s_ParserDfa__commit0__Accept[3] =
{
    0u, 0u, 1u,
};

/** @brief %token regex 声明的 Token DFA 描述符：与固定字面量一起做最长匹配。 */
const ParserLexDfa_T s_ParserRegexDfas[PARSER_REGEX_COUNT] =
{
    { &s_ParserDfaIDTrans[0][0], s_ParserDfaIDAccept, 3u, 0u, 1u },
    { &s_ParserDfaNUMTrans[0][0], s_ParserDfaNUMAccept, 3u, 0u, 1u },
    { &s_ParserDfa__commit0__Trans[0][0], s_ParserDfa__commit0__Accept, 3u, 0u, 1u }
};
/** @brief 每条 %token regex 对应的 Token 类型，下标与 s_ParserRegexDfas 一致。 */
const ParserTokenType_T s_ParserRegexTypes[PARSER_REGEX_COUNT] =
{
    TOKEN_ID, TOKEN_NUM,
};
/** @brief 每条 %token regex 的词法声明序，用于同长度优先级比较。 */
const int32_t s_ParserRegexOrders[PARSER_REGEX_COUNT] =
{
    1, 0,
};

/** @brief %identifier 声明的标识符 DFA 描述符。 */
static const ParserLexDfa_T s_ParserIdentifierDfa =
    { &s_ParserIdentifierDfaTrans[0][0], s_ParserIdentifierDfaAccept, 3u, 0u, 1u };

/** @brief %commit 声明的片段 DFA：与 %token 一起做最长匹配；
 * 同长度时按声明序，先声明优先（skip 命中直接丢掉）。 */
const ParserLexDfa_T s_ParserCommitDfas[1] =
{
    { &s_ParserDfa__commit0__Trans[0][0], s_ParserDfa__commit0__Accept, 3u, 0u, 1u }
};
/** @brief 每条 %commit 片段的类型名，下标与 s_ParserCommitDfas 一致；无声明时仅含 NULL。 */
const char *const s_ParserCommitTypes[1] =
{
    "skip",
};
/** @brief 每条 %commit 片段是否跳过（1 丢掉原文，0 收进容器）。 */
const uint8_t s_ParserCommitSkips[1] =
{
    1u,
};
/** @brief 每条 %commit 片段的词法声明序，用于与 Token 同长度时打破平局。 */
const int32_t s_ParserCommitOrders[1] =
{
    2,
};

/** @brief 用 DFA 执行受预算控制的最长前缀匹配。
 *
 * 所有指针、状态、字符类与展平下标在使用前都做范围检查，任何异常都以
 * PE_REGEX_NO_MATCH / PE_REGEX_LIMIT / PE_REGEX_CANCELLED 返回，不终止进程。
 * @param pDfa DFA 描述符，可空。@param pText 输入文本，可空。@param length 输入字节数。
 * @param pLimits 可空的预算。@return 匹配状态、长度与执行步数。
 */
PeRegexResult Parser_LexDfaMatchEx(const ParserLexDfa_T *pDfa, const char *pText,
                                 size_t length, const PeRegexLimits *pLimits)
{
    PeRegexResult result;
    PeRegexLimits limits;
    size_t at, best = 0;
    uint16_t state;
    int found;
    memset(&result, 0, sizeof(result));
    memset(&limits, 0, sizeof(limits));
    /* 1) 准备预算并校验描述符、起始状态与字符类表 */
    if (pLimits != NULL) limits = *pLimits;
    if (!limits.maxSteps) limits.maxSteps = 1000000u;
    if ((pDfa == NULL) || (pText == NULL) || (pDfa->pTrans == NULL) ||
        (pDfa->pAccept == NULL) || (s_ParserLexClassCount == 0u)) return result;
    state = pDfa->startState;
    if (state >= pDfa->stateCount) return result;
    found = pDfa->pAccept[state] != 0;
    /* 2) 按字符类走 DFA：陷阱状态、越界状态/类或展平溢出均提前停止 */
    for (at = 0; at < length; ++at) {
        uint8_t cls;
        uint32_t row, offset;
        if (limits.cancel != NULL && limits.cancel(limits.userData)) {
            result.status = PE_REGEX_CANCELLED; return result;
        }
        if (result.steps >= limits.maxSteps) {
            result.status = PE_REGEX_LIMIT; return result;
        }
        ++result.steps;
        cls = s_ParserLexClassMap[(unsigned char)pText[at]];
        if (cls >= s_ParserLexClassCount) break;
        row = (uint32_t)state;
        if (row > (UINT32_MAX - (uint32_t)cls) / (uint32_t)s_ParserLexClassCount) break;
        offset = row * (uint32_t)s_ParserLexClassCount + (uint32_t)cls;
        if ((size_t)offset >= (size_t)pDfa->stateCount * (size_t)s_ParserLexClassCount) break;
        state = pDfa->pTrans[offset];
        if ((state >= pDfa->stateCount) || (state == pDfa->trapState)) break;
        if (pDfa->pAccept[state] != 0u) { best = at + 1; found = 1; }
    }
    /* 3) 回填最长接受前缀，长度不会超过输入长度 */
    result.status = found ? PE_REGEX_MATCH : PE_REGEX_NO_MATCH;
    result.byteLength = found ? best : 0;
    return result;
}
/** @brief 使用配置预算匹配并保存结果；长度超出 uint32_t 容量时返回 0。
 * @param pDfa DFA。@param pText 输入。@param length 输入字节数。@return 前缀字节数。
 */
uint32_t Parser_LexDfaMatchLength(const ParserLexDfa_T *pDfa, const char *pText, size_t length)
{
    const PeRegexResult *pResult;
    if (s_ParserRegexResult.status < 0) return 0;
    s_ParserRegexResult = Parser_LexDfaMatchEx(pDfa, pText, length, &s_ParserRegexLimits);
    pResult = &s_ParserRegexResult;
    if ((pResult->status != PE_REGEX_MATCH) ||
        (pResult->byteLength > (size_t)UINT32_MAX)) return 0;
    return (uint32_t)pResult->byteLength;
}
/** @brief 兼容以 NUL 结束的输入。@param pDfa DFA。@param pText 文本。@return 字节数。 */
uint32_t Parser_LexDfaMatch(const ParserLexDfa_T *pDfa, const char *pText)
{
    return pText == NULL ? 0 : Parser_LexDfaMatchLength(pDfa, pText, strlen(pText));
}

/** @brief 取最长标识符前缀长度。 @param pText 文本。
 *  @retval 长度（0 表示不是标识符开头）。 */
uint32_t Parser_TokenIdentifierLength(const char *pText)
{
    if (pText == NULL) { return 0u; }
    return Parser_LexDfaMatch(&s_ParserIdentifierDfa, pText);
}

/** @brief 整串是否是标识符：长度需在输入内且恰好以 NUL 结束。 @param pText 文本。
 *  @retval 1 是标识符。 */
uint8_t Parser_TokenIsIdentifier(const char *pText)
{
    uint32_t length = 0u;
    size_t textLength = 0u;
    if (pText == NULL) { return 0u; }
    length = Parser_TokenIdentifierLength(pText);
    textLength = strlen(pText);
    return ((length > 0u) && ((size_t)length <= textLength) &&
            (pText[length] == '\0')) ? 1u : 0u;
}


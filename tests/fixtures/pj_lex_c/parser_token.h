/**
 * parser_token.h —— Token 枚举、ParserToken_T 与 Token 名称接口（custom）
 * 由 HareParse 自动生成（__MODE_NAME__）
 */

#ifndef PARSER_TOKEN_H
#define PARSER_TOKEN_H

#include <stdint.h>

typedef enum __ParserTokenType_T { TOKEN_STRING, TOKEN_NUMBER, TOKEN_VARIABLE, TOKEN_NUM, TOKEN_ID, TOKEN_END, TOKEN_INVALID } ParserTokenType_T;

typedef struct __ParserToken_T
{
    ParserTokenType_T type;
    int32_t value;
    const char *name;
    const char *pName;
    uint32_t line;
    uint32_t column;
    uint32_t offset;
} ParserToken_T;

/** 
 * @brief 取 Token 枚举名。
 * @param type Token 类型。
 * @retval 只读名字或 NULL。 
 */
const char *Parser_TokenName(ParserTokenType_T type);

/** 
 * @brief 把 Token 的文本写进缓冲区。
 * @param pToken Token。
 * @param pBuffer 输出缓冲区。
 * @param size 容量。
 * @retval 无。 
 */
void Parser_TokenText(const ParserToken_T *pToken, char *pBuffer,
                      uint32_t size);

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
/** DFA 描述：转移表按“状态 × 字符类”展平。 */
typedef struct ParserLexDfa_T
{
    const uint16_t *pTrans;
    const uint8_t *pAccept;
    uint16_t stateCount;
    uint16_t startState;
    uint16_t trapState;
} ParserLexDfa_T;

/** @brief 从当前位置匹配一条正则规则。 @param pDfa DFA 或有序程序。
 *  @param pText 文本。 @retval 匹配到的字节数（0 表示不匹配）。 */
uint32_t Parser_LexDfaMatch(const ParserLexDfa_T *pDfa, const char *pText);
/** @brief 用已知长度匹配，使用当前配置并保存结构化结果。
 * @param pDfa 程序。@param pText 输入。@param length 字节数。@return 前缀字节数。
 */
uint32_t Parser_LexDfaMatchLength(const ParserLexDfa_T *pDfa, const char *pText, size_t length);
/** @brief 独立的结构化匹配，不修改全局配置或最近结果。
 * @param pDfa 程序。@param pText 输入。@param length 输入字节数。
 * @param pLimits 可空的预算。@return 状态、匹配长度和资源计数。
 */
PeRegexResult Parser_LexDfaMatchEx(const ParserLexDfa_T *pDfa, const char *pText,
                                 size_t length, const PeRegexLimits *pLimits);

extern const uint8_t s_ParserLexClassMap[256];
extern const uint16_t s_ParserLexClassCount;
#define PARSER_REGEX_COUNT 2u
extern const ParserLexDfa_T s_ParserRegexDfas[PARSER_REGEX_COUNT];
extern const ParserTokenType_T s_ParserRegexTypes[PARSER_REGEX_COUNT];
extern const int32_t s_ParserRegexOrders[PARSER_REGEX_COUNT];

/** @brief 取最长标识符前缀长度。 @param pText 文本。
 *  @retval 长度（0 表示不是标识符开头）。 */
uint32_t Parser_TokenIdentifierLength(const char *pText);

/** @brief 整串是否是标识符。 @param pText 文本。
 *  @retval 1 是标识符。 */
uint8_t Parser_TokenIsIdentifier(const char *pText);
#define PARSER_COMMIT_COUNT 1u
extern const ParserLexDfa_T s_ParserCommitDfas[1];
extern const char *const s_ParserCommitTypes[1];
extern const uint8_t s_ParserCommitSkips[1];
extern const int32_t s_ParserCommitOrders[1];

#endif /* PARSER_LEX_DFA_DECLARED */

#endif /* PARSER_TOKEN_H */

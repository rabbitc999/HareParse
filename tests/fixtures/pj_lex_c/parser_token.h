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
 * @brief 取 Token 枚举名（只读静态字符串，不要释放）。
 * @param type Token 类型。
 * @retval 只读名字；类型越界返回 NULL。
 */
const char *Parser_TokenName(ParserTokenType_T type);

/**
 * @brief 把 Token 的文本写进缓冲区（有界拷贝并保证 NUL 结尾）。
 *
 * 优先取 pName，其次 name，都为空时退回 Token 枚举名；参数无效时把
 * pBuffer[0] 置为 '\0' 后返回。
 * @param pToken Token（可为 NULL）。
 * @param pBuffer 输出缓冲区（不得为 NULL）。
 * @param size 容量（字节数，须大于 0）。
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

#endif /* PARSER_TOKEN_H */

/**
 * lexer.h —— 词法模式（%mode lex）公开 API：把输入文本切成 Token
 * 由 HareParse 自动生成（LEX）
 *
 * 这份产物只有一个词法器：没有分析栈、没有分析表、也没有解析入口。
 * Token 类型 / ParserToken_T / Parser_TokenName / Parser_TokenText 在
 * parser_token.h 里，这里给的是「喂一段文本，逐个取 Token」的入口。
 *
 * 用法：
 *   ParserLexer_T lexer;
 *   ParserToken_T token;
 *   Parser_LexInit(&lexer, "a + 12");
 *   while ((status = Parser_NextToken(&lexer, &token)) == PARSER_OK) {
 *       if (token.type == TOKEN_END) { break; }
 *       printf("%s\n", Parser_TokenName(token.type));
 *   }
 */

#ifndef LEXER_H
#define LEXER_H

#include <stdint.h>

#include "parser_token.h"

typedef int ParserValue_T;

/** @brief 分析栈最大深度（防止无限归约/移进导致越界）。 */
#ifndef PARSER_MAX_STACK_DEPTH
#define PARSER_MAX_STACK_DEPTH 64u
#endif
/** @brief 栈上变量名槽位的字节容量（含结尾零）。 */
#ifndef PARSER_MAX_NAME_LENGTH
#define PARSER_MAX_NAME_LENGTH 64u
#endif
/** @brief 上下文词素缓冲区容量（含结尾零）。 */
#ifndef PARSER_MAX_STRING_LENGTH
#define PARSER_MAX_STRING_LENGTH 128u
#endif
/** @brief 单次解析最多记录的错误条数。 */
#ifndef PARSER_MAX_ERRORS
#define PARSER_MAX_ERRORS 8u
#endif
/** @brief 错误恢复成功后继续消费的 Token 数（3 Token 规则）。 */
#ifndef PARSER_ERROR_RECOVERY_TOKENS
#define PARSER_ERROR_RECOVERY_TOKENS 3u
#endif
/* LR(k) / LALR(k)：展望符长度 k（其余模式都是 1）。k > 1 时 ACTION 表分两层，
 * 运行时维护一个 k 个 Token 的窗口（current 是窗口头，后面的在 ctx->lookahead
 * 里），PARSER_LOOKAHEAD_COLUMN_COUNT 是归约列的个数。 */
#ifndef PARSER_LOOKAHEAD_K
#define PARSER_LOOKAHEAD_K 1u
#endif
/** @brief LR(k) / LL(k) 第二层归约表的列数。 */
#define PARSER_LOOKAHEAD_COLUMN_COUNT 1u

/* 内存钩子：生成代码里的「清零」与「拷贝」分别走这两个宏，缺省是
 * <string.h> 的 memset / memcpy。想换成自己的实现（无 libc 环境、带统计 /
 * 越界检查的版本、RTOS 专用搬运），在 %code … %endcode 里先 #define 同名宏即可；
 * 编译期 -D 也一样优先（本文件用的是 #ifndef 兜底）。*/
#ifndef PARSER_MEMSET
#include <string.h>
#define PARSER_MEMSET(pDst, value, size) memset((pDst), (value), (size))
#endif
#ifndef PARSER_MEMCPY
#include <string.h>
#define PARSER_MEMCPY(pDst, pSrc, size) memcpy((pDst), (pSrc), (size))
#endif

/** @brief 状态码：解析成功。 */
#define PARSER_OK 0
/** @brief 状态码：分析栈或语义值资源不足。 */
#define PARSER_ERR_STACK -20
/** @brief 状态码：语法错误。 */
#define PARSER_ERR_SYNTAX -21
/** @brief 状态码：词法错误。 */
#define PARSER_ERR_LEXER -22
/** @brief 状态码：重复定义。 */
#define PARSER_ERR_DUPLICATE -23
/** @brief 状态码：未定义符号。 */
#define PARSER_ERR_UNDEFINED -24
/** @brief 状态码：系统/资源错误。 */
#define PARSER_ERR_SYSTEM -25
/* 细分出来的语法/词法码：让调用方能按场景分支，而不用去解析 message */
/** @brief 期望若干 Token，实际是别的。 */
#define PARSER_ERR_EXPECTED -26
/** @brief 提前遇到输入末尾。 */
#define PARSER_ERR_UNEXPECTED_EOF -27
/** @brief 未闭合的字符串 / 注释。 */
#define PARSER_ERR_LEX_UNTERMINATED -28
/** @brief 正则达到资源预算。 */
#define PARSER_ERR_REGEX_LIMIT -30
/** @brief 正则被调用方取消。 */
#define PARSER_ERR_REGEX_CANCELLED -31
/** @brief 正则内存分配失败。 */
#define PARSER_ERR_REGEX_MEMORY -32
/** @brief 认不出来的字符。 */
#define PARSER_ERR_LEX_CHAR -29
/** @brief 每条错误最多记几个「期望 Token」。 */
#ifndef PARSER_MAX_EXPECTED
#define PARSER_MAX_EXPECTED 8u
#endif
/** @brief 出错位置的词素最多存几个字节（含结尾零）。 */
#ifndef PARSER_ERROR_TOKEN_TEXT
#define PARSER_ERROR_TOKEN_TEXT 32u
#endif
/** @brief 一条错误说明最多存几个字节（含结尾零）。 */
#ifndef PARSER_ERROR_MESSAGE_MAX
#define PARSER_ERROR_MESSAGE_MAX 192u
#endif
/* %error_context：让错误记录里带「出错那一行 + ^ 指示」。默认关（费内存）。 */
#ifdef PARSER_ERROR_CONTEXT
/** @brief %error_context 时出错行上下文的缓冲区容量（含结尾零）。 */
#ifndef PARSER_ERROR_CONTEXT_LENGTH
#define PARSER_ERROR_CONTEXT_LENGTH 120u
#endif
#endif
/** @brief 无效下标哨兵（UINT16_MAX）。 */
#define PARSER_INVALID_INDEX UINT16_MAX
/** @brief LL 语义帧槽位个数。 */
#define PARSER_VALUE_SLOTS 4u
/** @brief 标记未引用函数以免产生 -Wunused-function 警告。 */
#if defined(__GNUC__)
#define PARSER_UNUSED __attribute__((unused))
#else
#define PARSER_UNUSED
#endif

/**
 * @brief 一条解析错误记录（只读暴露给调用方）。
 *
 * 由 Parser_GetLastError / Parser_GetError 返回；本次解析内累积，下次解析清空。
 */
typedef struct __ParserError_T
{
    int32_t code;                       /* 错误码（见 PARSER_ERR_*） */
    uint32_t line;                      /* 行号（1 起） */
    uint32_t column;                    /* 列号（1 起） */
    char message[PARSER_ERROR_MESSAGE_MAX]; /* 一句话说明（含「期望…实际是…」） */
    uint32_t tokenType;                 /* 实际看到的 Token 类型 */
    uint32_t state;                     /* LR 状态号；LL 模式下是栈顶符号编号 */
    uint32_t expected[PARSER_MAX_EXPECTED]; /* 该位置期望的 Token 类型 */
    uint32_t expectedCount;             /* expected 里有几个（可能被上限截断） */
    uint32_t expectedTotal;             /* 期望总数（可能多于 expectedCount） */
    char tokenText[PARSER_ERROR_TOKEN_TEXT]; /* 出错位置的词素（截断保存） */
#ifdef PARSER_ERROR_CONTEXT
    /* 出错那一行的原文 + ^ 指示（%error_context / -DPARSER_ERROR_CONTEXT 才有） */
    char context[PARSER_ERROR_CONTEXT_LENGTH];
#endif
} ParserError_T;

/**
 * @brief 自定义错误提示，向 output 写入以零结尾的文案。
 * @param code 错误码。
 * @param line 行号（1 起）。
 * @param column 列号（1 起）。
 * @param message 默认提示；只在调用期间有效。
 * @param output 输出缓冲区，初始内容为默认提示。
 * @param capacity 输出容量（包括结尾零）。
 * @param userData 调用方上下文；不得重入解析器。
 */
typedef void (*ParserErrorFormatter)(int32_t code, uint32_t line, uint32_t column,
    const char *message, char *output, uint32_t capacity, void *userData);
/** @brief 设置错误提示函数，NULL 恢复默认；配置跨解析保留。
 * @param formatter 提示函数。
 * @param userData 调用方上下文，生命周期由调用方管理。
 */
void Parser_SetErrorFormatter(ParserErrorFormatter formatter, void *userData);

/* 位置与片段容器供 Parser_LexGetCommits / Parser_LexCurrentLocation 使用。 */
/**
 * @brief `%commit` 收集到的一条片段：行号 + 类型 + 原文。
 *
 * `type` 指向静态字符串（来自文法，不要 free）；`text` 是堆内存，由
 * `Parser_LexFreeCommits()` 释放。
 */
typedef struct __ParserLexCommit_T
{
    int         line; /**< 片段起始行号（1 起）。 */
    const char *type; /**< `%commit` 的类型名；skip 不进容器。 */
    char       *text; /**< 匹配到的原文（堆分配）。 */
    uint32_t    column; /**< 起始列号（1 起）。 */
    uint32_t    offset; /**< 原始输入的 UTF-8 字节偏移（0 起）。 */
} ParserCommit;

/** @brief `%commit` 容器：一条动态数组。 */
typedef struct __ParserLexCommitList_T
{
    ParserCommit *items;    /**< 元素（堆分配，由 Parser_LexFreeCommits 释放）。 */
    int           count;    /**< 元素个数。 */
    int           capacity; /**< 已分配容量（生成器自用）。 */
} ParserCommitList;

/** @brief 输入里的一个位置：行 / 列（1 起）+ UTF-8 字节偏移（0 起）。 */
typedef struct __ParserLexLocation_T
{
    int line;   /**< 行号（1 起）。 */
    int column; /**< 列号（1 起）。 */
    int offset; /**< UTF-8 字节偏移（0 起）。 */
} ParserLocation;

/**
 * @brief 词法器状态（调用方在栈上分配即可，生命周期内不用释放）。
 *
 * 字段是「生成器自用 + 调用方只读」：调用方只读 `line` / `column` 与最近一次
 * 取出的 Token（回调参数里给），不要在两次 `Parser_NextToken` 之间改它们；
 * 输入文本须在整个词法分析期间保持有效。
 */
typedef struct __ParserLexer_T
{
    const char *pText;      /**< 输入文本（以 '\0' 结束，调用方持有）。 */
    uint32_t textPosition;  /**< 已经消费到的字节位置（生成器自用）。 */
    uint32_t line;          /**< 下一个 Token 的行号（1 起）。 */
    uint32_t column;        /**< 下一个 Token 的列号（1 起）。 */
    uint8_t textMode;       /**< 词法模式恒为 1（没有 Token 数组模式）。 */
    char lexeme[PARSER_MAX_STRING_LENGTH]; /**< 当前词素缓冲区（内部复用，零结尾）。 */
    ParserToken_T current;  /**< 最近一次取出的 Token（只读）。 */
} ParserLexer_T;

/**
 * @brief 初始化词法器：把输入文本挂上去，清空错误表。
 * @param pLexer 词法器（调用方提供存储）；为 NULL 时直接返回。
 * @param pText 输入文本（以 '\0' 结束）；调用方保证它在整个词法分析期间有效，
 *              为 NULL 时按空串处理。
 * @retval 无。
 */
void Parser_LexInit(ParserLexer_T *pLexer, const char *pText);

/**
 * @brief 取下一个 Token。
 *
 * 取到输入末尾时返回 PARSER_OK 且 `pToken->type` 是 TOKEN_END（再调还是
 * TOKEN_END，不会越过结尾继续读）。词法错误返回负的错误码
 * （PARSER_ERR_LEX_CHAR 认不出来的字符 / PARSER_ERR_LEX_UNTERMINATED 字符串没有闭合），
 * 用 Parser_GetLastError() 取说明与行列号；失败时不修改 `*pToken`。
 * @param pLexer 词法器。
 * @param pToken 输出 Token（成功时写入）。
 * @retval PARSER_OK 或负的错误码；参数为空返回 PARSER_ERR_SYNTAX。
 */
int32_t Parser_NextToken(ParserLexer_T *pLexer, ParserToken_T *pToken);

/**
 * @brief 取最近一次词法错误。
 * @retval 只读错误结构（错误表为空时返回内部静态的一条空记录）。
 */
const ParserError_T *Parser_GetLastError(void);

/**
 * @brief 取本次词法分析累积的错误条数。
 * @retval 错误条数；0 表示没有错误。
 */
uint32_t Parser_GetErrorCount(void);

/**
 * @brief 取第 index 条词法错误。
 * @param index 下标（0 起）。
 * @retval 只读错误结构；越界返回 NULL。
 */
const ParserError_T *Parser_GetError(uint32_t index);

/**
 * @brief 取本次词法分析收集到的 `%commit` 片段（按出现顺序）。
 *
 * 返回的是词法器内部的只读容器：不要 free，要清理用
 * `Parser_LexFreeCommits()`；下一次 `Parser_LexInit` 也会自动释放上一次的
 * 内容。文法里没写 `%commit` 时 `count` 恒为 0。
 * @param pLexer 词法器。
 * @retval 只读容器（非 NULL）。
 */
const ParserCommitList *Parser_LexGetCommits(const ParserLexer_T *pLexer);

/**
 * @brief 释放 `Parser_LexGetCommits()` 里那些片段占的内存。
 * @param pLexer 词法器。
 * @retval 无。
 */
void Parser_LexFreeCommits(ParserLexer_T *pLexer);

/**
 * @brief 取当前 lookahead 的位置（行 / 列 1 起，offset 是 UTF-8 字节偏移）。
 * @param pLexer 词法器。
 * @retval 位置（值返回）。
 */
ParserLocation Parser_LexCurrentLocation(const ParserLexer_T *pLexer);

#endif /* LEXER_H */

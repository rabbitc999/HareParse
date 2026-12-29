/**
 * parser.h —— custom 运行时公开 API：Parser_RunText / Parser_Run / Error
 * 由 HareParse 自动生成（SLR(1)）
 */

#ifndef PARSER_H
#define PARSER_H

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
 * @brief `%commit` 收集到的一条片段：行号 + 类型 + 原文。
 *
 * `type` 指向静态字符串（来自文法，**不要 free**）；`text` 是堆内存，由
 * `Parser_FreeCommits()` 统一释放（或在下一次解析开始时自动释放）。
 */
typedef struct __parser_commit_t
{
    int         line; /**< 片段起始行号（1 起）。 */
    const char *type; /**< `%commit` 的类型名；skip 不进容器。 */
    char       *text; /**< 匹配到的原文（堆分配）。 */
    uint32_t    column; /**< 起始列号（1 起）。 */
    uint32_t    offset; /**< 原始输入的 UTF-8 字节偏移（0 起）。 */
} parser_commit;

/** @brief `%commit` 容器：一条动态数组（由 Parser_GetCommits 暴露）。 */
typedef struct __parser_commit_list_t
{
    parser_commit *items;    /**< 元素（堆分配，由 Parser_FreeCommits 释放）。 */
    int           count;    /**< 元素个数。 */
    int           capacity; /**< 已分配容量（生成器自用）。 */
} parser_commit_list;

/** @brief 输入里的一个位置：行 / 列（1 起）+ UTF-8 字节偏移（0 起）。 */
typedef struct __parser_location_t
{
    int line;   /**< 行号（1 起）。 */
    int column; /**< 列号（1 起）。 */
    int offset; /**< UTF-8 字节偏移（0 起）。 */
} parser_location;

/**
 * @brief 一条解析错误记录（只读暴露给调用方）。
 *
 * 由 Parser_GetLastError / Parser_GetError 返回；本次解析内累积，下次解析清空。
 */
typedef struct __parser_error_t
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
} parser_error_t;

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
typedef void (*parser_error_formatter)(int32_t code, uint32_t line, uint32_t column,
    const char *message, char *output, uint32_t capacity, void *userData);
/** @brief 设置错误提示函数，NULL 恢复默认；配置跨解析保留。
 * @param formatter 提示函数（不得重入解析器）；NULL 恢复默认。
 * @param userData 调用方上下文，生命周期由调用方管理。
 * @retval 无。
 */
void parser_set_error_formatter(parser_error_formatter formatter, void *userData);

/**
 * @brief 解析 Token 数组。
 *
 * 使用模块级单例上下文，不支持重入；调用前会清空上一批错误与 %commit 片段。
 * @param pTokens Token 数组；count 为 0 时可为 NULL。
 * @param count 数量。
 * @param pResult 输出语义结果（成功时写入，不得为 NULL）。
 * @retval PARSER_OK 表示成功；PARSER_ERR_SYNTAX 参数或语法错误；
 *         PARSER_ERR_STACK 栈资源不足；PARSER_ERR_LEXER 词法失败。
 */
int32_t parser_run(const parser_token_t *pTokens, uint32_t count,
                   ParserValue_T *pResult);

/**
 * @brief 解析脚本文本。
 *
 * 使用模块级单例上下文，不支持重入；调用前会清空上一批错误与 %commit 片段。
 * @param pText 以 '\0' 结尾的输入文本，不得为 NULL。
 * @param pResult 输出语义结果（成功时写入，不得为 NULL）。
 * @retval PARSER_OK 表示成功；PARSER_ERR_SYNTAX 参数或语法错误；
 *         PARSER_ERR_STACK 栈资源不足；PARSER_ERR_LEXER 词法失败。
 */
int32_t parser_run_text(const char *p_text, ParserValue_T *pResult);

/**
 * @brief 取最近一次错误。
 * @retval 只读错误结构。
 */
const parser_error_t *parser_get_last_error(void);

/**
 * @brief 取最近一次解析累积的错误条数（一次解析可以报多个错）。
 * @retval 错误条数；0 表示没有错误。
 */
uint32_t parser_get_error_count(void);

/**
 * @brief 取第 index 条错误。
 * @param index 下标（0 起）。
 * @retval 只读错误结构；越界返回 NULL。
 */
const parser_error_t *parser_get_error(uint32_t index);

/**
 * @brief 取本次解析收集到的 `%commit` 片段（按出现顺序）。
 *
 * 返回的是解析器内部的只读容器：**不要 free**，要清理用
 * `Parser_FreeCommits()`；下一次 `Parser_RunText` / `Parser_Run` 开始时也会
 * 自动释放上一次的内容。文法里没写 `%commit` 时 `count` 恒为 0。
 * @retval 只读容器（非 NULL）。
 */
const parser_commit_list *parser_get_commits(void);

/**
 * @brief 释放 `Parser_GetCommits()` 里那些片段占的内存。
 *
 * C99 没有 RAII：`ParserCommit::text` 是 `malloc` 出来的，调用方取完内容后
 * 必须调一次（或直接开始下一次解析，内部会先释放再清空）。
 * @retval 无。
 */
void parser_free_commits(void);

/**
 * @brief 取当前 lookahead 的位置（行 / 列 1 起，offset 是 UTF-8 字节偏移）。
 *
 * 语义动作里的 `$line` / `$column` 读的就是这里的值；词法错误时它指向出错
 * 位置，与 `Parser_GetLastError()` 里的行列号一致。
 * @retval 位置（值返回，无所有权问题）。
 */
parser_location parser_current_location(void);

#endif /* PARSER_H */

/**
 * @file parser_token.c
 * @brief Token 名称表与 Token 文本辅助函数。
 *
 * 由 HareParse 自动生成（SLR(1)）；请勿手工修改该文件。
 */

#include <stdio.h>
#include <string.h>

#include "parser_token.h"

/**
 * @brief Token 名称表：下标与 ParserTokenType_T 枚举一一对应。
 *
 * 每行两个字符串（枚举名与展示名），末尾额外补一项 "INVALID" 哨兵。
 */
static const char *const s_parser_token_names[][2] =
{
/* Token 名称表：每项 { 枚举名, 保留字段 NULL }，下标与 ParserTokenType_T 一一对应 */
    { "STRING", NULL },
    { "NUMBER", NULL },
    { "VARIABLE", NULL },
    { "NUM", NULL },
    { "END", NULL },
    { "INVALID", NULL }
};

/**
 * @brief 取 Token 枚举名（只读静态字符串，不要释放）。
 * @param type Token 类型。
 * @retval 只读名字；类型越界（含负值）返回 NULL。
 */
const char *parser_token_name(parser_token_type_t type)
{
    uint32_t index = 0u;
    /* 1) 先转成无符号再与表长度比较，负枚举值会变成大数并落到越界分支 */
    index = (uint32_t)type;
    if (index >= (uint32_t)(sizeof(s_parser_token_names) /
                            sizeof(s_parser_token_names[0]))) {
        return NULL;
    }
    return s_parser_token_names[index][0];
}

/**
 * @brief 把 Token 的文本写进缓冲区（有界拷贝并保证 NUL 结尾）。
 * @param pToken Token（可为 NULL）。
 * @param pBuffer 输出缓冲区（不得为 NULL）。
 * @param size 缓冲区容量（字节数，须大于 0）。
 * @retval 无。
 */
void parser_token_text(const parser_token_t *pToken, char *pBuffer,
                      uint32_t size)
{
    const char *p_name = NULL;
    /* 1) 参数判空并先置空串 */
    if ((pToken == NULL) || (pBuffer == NULL) || (size == 0u)) { return; }
    pBuffer[0] = '\0';
    /* 2) 空串不算「有词素」：固定字面量 Token 的 pName 可能是空的，这时要退回
     *    类型名，否则动作里的 $token 会拿到空串 */
    if ((pToken->p_name != NULL) && (pToken->p_name[0] != '\0')) {
        snprintf(pBuffer, size, "%s", pToken->p_name);
        pBuffer[size - 1u] = '\0';
        return;
    }
    if ((pToken->name != NULL) && (pToken->name[0] != '\0')) {
        snprintf(pBuffer, size, "%s", pToken->name);
        pBuffer[size - 1u] = '\0';
        return;
    }
    /* 3) 退回 Token 枚举名 */
    p_name = parser_token_name(pToken->type);
    if (p_name != NULL) {
        snprintf(pBuffer, size, "%s", p_name);
        pBuffer[size - 1u] = '\0';
    }
}

#ifndef PARSER_LEX_DFA_DECLARED
#define PARSER_LEX_DFA_DECLARED

/* ============ 正则 Token 与标识符识别（由 %token regex / %identifier 生成） ============ */
/** @brief 关键字查表。 @param pText 文本。
 *  @retval 关键字对应的 Token；不是关键字时返回 TOKEN_INVALID。 */
parser_token_type_t parser_token_keyword(const char *p_text);

#endif /* PARSER_LEX_DFA_DECLARED */

/** @brief 关键字查表（文法未声明关键字，恒返回 TOKEN_INVALID）。
 *  @param pText 文本。
 *  @retval 关键字对应的 Token；不是关键字时返回 TOKEN_INVALID。 */
parser_token_type_t parser_token_keyword(const char *p_text)
{
    (void)p_text;
    return TOKEN_INVALID;
}


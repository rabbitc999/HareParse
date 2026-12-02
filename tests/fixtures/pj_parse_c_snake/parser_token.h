/**
 * parser_token.h —— Token 枚举、ParserToken_T 与 Token 名称接口（custom）
 * 由 HareParse 自动生成（SLR(1)）
 */

#ifndef PARSER_TOKEN_H
#define PARSER_TOKEN_H

#include <stdint.h>

typedef enum __parser_token_type_t { TOKEN_STRING, TOKEN_NUMBER, TOKEN_VARIABLE, TOKEN_NUM, TOKEN_END, TOKEN_INVALID } parser_token_type_t;

typedef struct __parser_token_t
{
    parser_token_type_t type;
    int32_t value;
    const char *name;
    const char *p_name;
    uint32_t line;
    uint32_t column;
    uint32_t offset;
} parser_token_t;

/** 
 * @brief 取 Token 枚举名。
 * @param type Token 类型。
 * @retval 只读名字或 NULL。 
 */
const char *parser_token_name(parser_token_type_t type);

/** 
 * @brief 把 Token 的文本写进缓冲区。
 * @param pToken Token。
 * @param pBuffer 输出缓冲区。
 * @param size 容量。
 * @retval 无。 
 */
void parser_token_text(const parser_token_t *pToken, char *pBuffer,
                      uint32_t size);

#ifndef PARSER_LEX_DFA_DECLARED
#define PARSER_LEX_DFA_DECLARED

/* ============ 正则 Token 与标识符识别（由 %token regex / %identifier 生成） ============ */
/** @brief 关键字查表。 @param pText 文本。
 *  @retval 关键字对应的 Token；不是关键字时返回 TOKEN_INVALID。 */
parser_token_type_t parser_token_keyword(const char *p_text);

#endif /* PARSER_LEX_DFA_DECLARED */

#endif /* PARSER_TOKEN_H */

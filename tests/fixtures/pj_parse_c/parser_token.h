/**
 * parser_token.h —— Token 枚举、myToken_T 与 Token 名称接口（custom）
 * 由 HareParse 自动生成（SLR(1)）
 */

#ifndef MY_TOKEN_H
#define MY_TOKEN_H

#include <stdint.h>

#ifndef PARSER_USER_HEADER_INCLUDED
#define PARSER_USER_HEADER_INCLUDED 1
#include "parser_user.h"
#endif

typedef enum __myTokenType_T { TOKEN_STRING, TOKEN_NUMBER, TOKEN_VARIABLE, TOKEN_NUM, TOKEN_PLUS, TOKEN_END, TOKEN_INVALID } myTokenType_T;

typedef struct __myToken_T
{
    myTokenType_T type;
    myValue_T value;
    const char *name;
    const char *pName;
    uint32_t line;
    uint32_t column;
    uint32_t offset;
} myToken_T;

/**
 * @brief 取 Token 枚举名（只读静态字符串，不要释放）。
 * @param type Token 类型。
 * @retval 只读名字；类型越界返回 NULL。
 */
const char *my_TokenName(myTokenType_T type);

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
void my_TokenText(const myToken_T *pToken, char *pBuffer,
                      uint32_t size);

#ifndef MY_LEX_DFA_DECLARED
#define MY_LEX_DFA_DECLARED

/* ============ 正则 Token 与标识符识别（由 %token regex / %identifier 生成） ============ */
/** @brief 关键字查表。 @param pText 文本。
 *  @retval 关键字对应的 Token；不是关键字时返回 TOKEN_INVALID。 */
myTokenType_T my_TokenKeyword(const char *pText);

#endif /* MY_LEX_DFA_DECLARED */

#endif /* MY_TOKEN_H */

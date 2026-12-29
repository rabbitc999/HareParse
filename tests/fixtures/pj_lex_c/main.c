/**
 * main.c —— 词法模式演示：读标准输入，逐个打印 Token 的类型
 * 由 HareParse 自动生成（LEX）
 *
 * 输入从标准输入一直读到 EOF（不是只读一行），一行输入一个 Token：
 *
 *   $ printf 'a + 12' | ./lexer_demo
 *   VARIABLE     "a"          1:1
 *   PLUS         "+"          1:3
 *   NUMBER       "12"         1:5
 *   END          ""           1:7
 *   共 3 个 Token
 *
 * 认不出来的字符 / 字符串没有闭合会在最后打印一行错误说明并返回 1。
 *
 * 本文件只负责包含标准头与 `lexer.h`，演示入口的真正实现由
 * 词法演示入口模板段提供：先读满标准输入，再按
 * 「取 Token → 打印 → 汇总 / 报错」三个阶段执行，并在所有返回路径释放缓冲。
 */

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "lexer.h"

#ifndef PARSER_SKIP_DEMO_MAIN

/**
 * @brief 把标准输入整个读进来（读到 EOF）。
 *
 * 容量按 2 倍增长，扩容前先防 size_t 溢出；realloc 失败时保留原指针并
 * 释放后返回 NULL，不会覆盖原指针造成泄漏。结尾始终补零。
 * @param pLength 输出长度（可为 NULL，仅成功时写入）。
 * @retval 文本（malloc 出来的，调用方释放）；内存不足返回 NULL。
 */
static char *Lexer_DemoReadAll(size_t *pLength)
{
    size_t capacity = 256u;
    size_t length = 0u;
    char *pText = (char *)malloc(capacity);
    int ch = 0;

    if (pText == NULL) { return NULL; }
    /* 阶段一：逐字节读入并在需要时扩容 */
    while ((ch = fgetc(stdin)) != EOF) {
        if ((length >= SIZE_MAX - 1u) || ((length + 1u) >= capacity)) {
            char *pGrown = NULL;
            if (capacity > SIZE_MAX / 2u) {
                free(pText);
                return NULL;
            }
            pGrown = (char *)realloc(pText, capacity * 2u);
            if (pGrown == NULL) {
                /* 保留原 pText，统一在失败路径释放，避免泄漏 */
                free(pText);
                return NULL;
            }
            pText = pGrown;
            capacity *= 2u;
        }
        pText[length] = (char)ch;
        length++;
    }
    /* 阶段二：补零结尾并返回长度 */
    pText[length] = '\0';
    if (pLength != NULL) { *pLength = length; }
    return pText;
}

/**
 * @brief 词法模式演示：读标准输入到 EOF，逐个打印 Token 的类型与词素。
 *
 * 输出一行一个 Token：`<类型>  "<词素>"  <行>:<列>`，最后一行是总数；遇到词法
 * 错误（认不出来的字符 / 字符串没有闭合）打印一行说明并以 1 结束。
 * @retval 0 表示没有词法错误，1 表示有词法错误，2 表示读入失败。
 */
int main(void)
{
    char *pInput = NULL;
    ParserLexer_T lexer;
    ParserToken_T token;
    uint32_t count = 0u;
    int32_t status = PARSER_OK;

    /* 阶段一：读入全部标准输入 */
    pInput = Lexer_DemoReadAll(NULL);
    if (pInput == NULL)
    {
        printf("读取标准输入失败，已退出。\n");
        return 2;
    }
    /* 阶段二：逐个取 Token 并打印类型、词素与位置 */
    Parser_LexInit(&lexer, pInput);
    for (;;)
    {
        char textBuffer[PARSER_MAX_STRING_LENGTH];
        char quoted[PARSER_MAX_STRING_LENGTH + 2u];
        const char *pTypeName = NULL;
        PARSER_MEMSET(&token, 0, sizeof(token));
        status = Parser_NextToken(&lexer, &token);
        if (status != PARSER_OK) { break; }
        textBuffer[0] = '\0';
        Parser_TokenText(&token, textBuffer, (uint32_t)sizeof(textBuffer));
        /* quoted 比 textBuffer 多 2 字节，足以容纳两侧引号与结尾零 */
        snprintf(quoted, sizeof(quoted), "\"%s\"", textBuffer);
        quoted[sizeof(quoted) - 1u] = '\0';
        pTypeName = Parser_TokenName(token.type);
        printf("%-12s %-12s %u:%u\n", (pTypeName != NULL) ? pTypeName : "?",
               quoted, token.line, token.column);
        if (token.type == TOKEN_END) { break; }
        count++;
    }
    /* 阶段三：报告错误或汇总，并释放输入缓冲 */
    if (status != PARSER_OK)
    {
        const ParserError_T *pError = Parser_GetLastError();
        if (pError != NULL) {
            printf("词法错误: code=%d line=%u column=%u message=%s\n",
                   pError->code, pError->line, pError->column, pError->message);
        }
        free(pInput);
        return 1;
    }
    printf("共 %u 个 Token\n", count);
    free(pInput);
    return 0;
}

#endif /* PARSER_SKIP_DEMO_MAIN */


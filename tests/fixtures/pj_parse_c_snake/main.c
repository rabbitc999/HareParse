/**
 * @file main.c
 * @brief custom 运行时演示 main：读标准输入一行后解析。
 *
 * 由 HareParse 自动生成（SLR(1)）；请勿手工修改该文件。
 */

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "parser.h"
#ifndef PARSER_SKIP_DEMO_MAIN

/**
 * @brief 从标准输入读一行（读到换行或 EOF 为止），返回读到的文本。
 *
 * 动态扩容前先防 size_t 溢出；任一内存分配失败时释放已分配缓冲并返回 NULL。
 * @retval 非 NULL 表示读到的文本（不含行尾换行，调用方负责 free），
 *         NULL 表示内存不足。
 */
static char *parser_demo_read_line(void)
{
    size_t capacity = 256u;
    size_t length = 0u;
    char *p_text = (char *)malloc(capacity);

    if (p_text == NULL) {
        return NULL;
    }
    /* 1) 逐字符读取并按 2 倍扩容，扩容乘法先防 size_t 溢出 */
    for (;;) {
        int ch = fgetc(stdin);
        if ((ch == EOF) || (ch == '\n')) {
            break;
        }
        if ((length + 1u) >= capacity) {
            char *pGrown = NULL;
            size_t newCapacity = 0u;
            if (capacity > SIZE_MAX / 2u) {
                free(p_text);
                return NULL;
            }
            newCapacity = capacity * 2u;
            pGrown = (char *)realloc(p_text, newCapacity);
            if (pGrown == NULL) {
                free(p_text);
                return NULL;
            }
            p_text = pGrown;
            capacity = newCapacity;
        }
        p_text[length] = (char)ch;
        length++;
    }
    /* 2) 兼容 CRLF 输入：行尾的 \r 不算输入内容 */
    if ((length > 0u) && (p_text[length - 1u] == '\r')) {
        length--;
    }
    /* 3) 补结尾零（length < capacity 由扩容条件保证） */
    p_text[length] = '\0';
    return p_text;
}

/**
 * @brief 演示程序入口：读一行输入（读到换行或 EOF）后开始解析。
 *
 * 所有错误路径均释放 pInput，不调用 exit / abort；解析失败时打印最后一条错误。
 * @retval 0 表示解析成功，1 表示解析失败，2 表示读取标准输入失败。
 */
int main(void)
{
    char *pInput = NULL;
    ParserValue_T result;
    int32_t status = PARSER_OK;
    const parser_error_t *pError = NULL;

    /* 1) 读取输入 */
    PARSER_MEMSET(&result, 0, sizeof(result));
    pInput = parser_demo_read_line();
    if (pInput == NULL) {
        printf("读取标准输入失败，已退出。\n");
        return 2;
    }
    /* 2) 调用解析器并按需报告错误 */
    printf("解析输入: %s\n", pInput);
    status = parser_run_text(pInput, &result);
    if (status != PARSER_OK) {
        pError = parser_get_last_error();
        printf("解析失败: code=%d line=%u column=%u message=%s\n",
               (pError != NULL) ? pError->code : (int)status,
               (pError != NULL) ? pError->line : 0u,
               (pError != NULL) ? pError->column : 0u,
               (pError != NULL) ? pError->message : "");
        free(pInput);
        return 1;
    }
    /* 3) 输出成功信息、%commit 片段与语法树 */
    printf("解析成功\n");
#ifdef PARSER_USER_DEMO_PRINT_VALUE
    /* %code … %endcode 里定义了打印宏时把语义结果打出来；没定义就只报解析成功 */
    printf("解析结果: ");
    PARSER_USER_DEMO_PRINT_VALUE(&result);
    printf("\n");
#endif

    free(pInput);
    return 0;
}

#endif /* PARSER_SKIP_DEMO_MAIN */


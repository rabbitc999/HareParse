/* parser_table.c —— 预测分析表 / ACTION / GOTO / 产生式表 / 树元数据表
 * 由 HareParse 自动生成（SLR(1)）
 * 注意：请勿手工修改该文件
 */

#include <stdint.h>

#include "parser.h"

/* ACTION：0 出错，>0 移进到 action-1，<0 归约 -action-1，INT32_MAX 接受；GOTO：UINT16_MAX 出错。 */
const int32_t s_myAction[6][6] =
{
    { 0, 0, 0, 4, 0, 0 },
    { 0, 0, 0, 0, 0, INT32_MAX },
    { 0, 0, 0, 0, 5, -4 },
    { 0, 0, 0, 0, -3, -3 },
    { 0, 0, 0, 6, 0, 0 },
    { 0, 0, 0, 0, -2, -2 }
};
const uint16_t s_myGoto[6][3] =
{
    { UINT16_MAX, 2, 1 },
    { UINT16_MAX, UINT16_MAX, UINT16_MAX },
    { UINT16_MAX, UINT16_MAX, UINT16_MAX },
    { UINT16_MAX, UINT16_MAX, UINT16_MAX },
    { UINT16_MAX, UINT16_MAX, UINT16_MAX },
    { UINT16_MAX, UINT16_MAX, UINT16_MAX }
};
const uint16_t s_myProductionLength[] =
{
    1u, 3u, 1u, 1u
};
const uint16_t s_myProductionLhs[] =
{
    0u, 1u, 1u, 2u
};
/* 每一行「期望的 Token」：语法错误时用来填 myError_T::expected
   用 32 位：大文法（上百个 Token）的期望表偏移会超过 16 位范围，
   收窄到 uint16 会截断偏移并读越界，这里不能改回 uint16。 */
const uint32_t s_myExpectedStart[7] =
{
    0u, 1u, 2u, 4u, 6u, 7u, 9u
};
const uint32_t s_myExpectedData[] =
{
    3u, 5u, 4u, 5u, 4u, 5u, 3u, 4u, 5u
};

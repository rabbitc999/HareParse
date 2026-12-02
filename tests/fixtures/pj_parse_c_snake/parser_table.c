/* parser_table.c —— 预测分析表 / ACTION / GOTO / 产生式表 / 树元数据表
 * 由 HareParse 自动生成（SLR(1)）
 * 注意：请勿手工修改该文件
 */

#include <stdint.h>

#include "parser.h"

/* ACTION：0 出错，>0 移进到 action-1，<0 归约 -action-1，INT32_MAX 接受；GOTO：UINT16_MAX 出错。 */
const int32_t s_parser_action[3][5] =
{
    { 0, 0, 0, 3, 0 },
    { 0, 0, 0, 0, INT32_MAX },
    { 0, 0, 0, 0, -2 }
};
const uint16_t s_parser_goto[3][2] =
{
    { UINT16_MAX, 1 },
    { UINT16_MAX, UINT16_MAX },
    { UINT16_MAX, UINT16_MAX }
};
const uint16_t s_parser_production_length[] =
{
    1u, 1u
};
const uint16_t s_parser_production_lhs[] =
{
    0u, 1u
};
/* 每一行「期望的 Token」：语法错误时用来填 ParserError_T::expected
   用 32 位：大文法（上百个 Token）的期望表偏移会超过 16 位范围，
   收窄到 uint16 会截断偏移并读越界，这里不能改回 uint16。 */
const uint32_t s_parser_expected_start[4] =
{
    0u, 1u, 2u, 3u
};
const uint32_t s_parser_expected_data[] =
{
    3u, 4u, 4u
};

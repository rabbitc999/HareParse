/**
 * @file parser_table.c
 * @brief 预测分析表 / ACTION / GOTO / 产生式表 / 树元数据表。
 *
 * 由 HareParse 自动生成（SLR(1)）；请勿手工修改该文件。
 * 表为只读常量，运行时访问前须检查下标范围。
 */

#include <stdint.h>

#include "parser.h"

/**
 * @file
 * @brief C99 LR 分析表（ACTION / GOTO / 产生式长度与左部 / LR(k) 第二层）。
 *
 * 所有表均为只读常量；运行时下标须先做范围检查，不能依赖生成期保证。
 */

/** @brief ACTION 表：0 出错，>0 移进到 action-1，<0 归约 -action-1，INT32_MAX 接受。 */
const int32_t s_parser_action[3][5] =
{
    { 0, 0, 0, 3, 0 },
    { 0, 0, 0, 0, INT32_MAX },
    { 0, 0, 0, 0, -2 }
};
/** @brief GOTO 表：UINT16_MAX 表示没有匹配项。 */
const uint16_t s_parser_goto[3][2] =
{
    { UINT16_MAX, 1 },
    { UINT16_MAX, UINT16_MAX },
    { UINT16_MAX, UINT16_MAX }
};
/** @brief 每个产生式编号对应的右部符号个数。 */
const uint16_t s_parser_production_length[] =
{
    1u, 1u
};
/** @brief 每个产生式编号对应的左部非终结符编号。 */
const uint16_t s_parser_production_lhs[] =
{
    0u, 1u
};
/* 每一行「期望的 Token」：语法错误时用来填 ParserError_T::expected
   用 32 位：大文法（上百个 Token）的期望表偏移会超过 16 位范围，
   收窄到 uint16 会截断偏移并读越界，这里不能改回 uint16。 */
/** @brief 每行期望 Token 在 s_ParserExpectedData 中的起始下标（末项为总长度）。 */
const uint32_t s_parser_expected_start[4] =
{
    0u, 1u, 2u, 3u
};
/** @brief 按行拼接的期望 Token 号；读取时必须先按 s_ParserExpectedStart 做范围检查。 */
const uint32_t s_parser_expected_data[] =
{
    3u, 4u, 4u
};

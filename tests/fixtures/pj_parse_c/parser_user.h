#line 12 "tests/gram/parse_c.gram"
#include <stdio.h>
#line 4 "parser_user.h"

/* 语义值类型：由文法的 %union 生成，成员声明原样来自文法 */
typedef union {
#line 4 "tests/gram/parse_c.gram"

  int ival;
#line 11 "parser_user.h"
} myValue_T;

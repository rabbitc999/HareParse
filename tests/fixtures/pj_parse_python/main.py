# -*- coding: utf-8 -*-
"""main.py —— 演示入口：读标准输入一行后解析（Python，LL(1)）

由 HareParse 自动生成，请勿手工修改。

文法里写了 %main 时，用户正文整段替换内建 demo（外壳不变：docstring、
``import parser`` 与类名别名都还在）。
"""

import sys

import parser


# 解析器类（类名由 %class / --class 指定；缺省是 Parser）。
Parser = parser.CalcParser


def _read_line():
    """从标准输入读一行（读到换行或 EOF 为止，去掉行尾换行）。"""
    line = sys.stdin.readline()
    if line.endswith("\n"):
        line = line[:-1]
    if line.endswith("\r"):
        line = line[:-1]
    return line


def main():
    """演示程序入口：读一行输入（到换行或 EOF）后开始解析。

    :return: 0 表示解析成功，1 表示解析失败。
    """
    input_text = _read_line()
    print("解析输入: " + input_text)
    engine = Parser()
    status = engine.run_text(input_text)
    if status != parser.STATUS_OK:
        error = engine.last_error
        if error is not None:
            print("解析失败: code=%d line=%d column=%d message=%s" % (
                error.code, error.line, error.column, error.message))
        else:
            print("解析失败: " + parser.status_name(status))
        return 1
    print("解析成功")
    # 语义结果不是 None 时顺手打出来（%tree 文法走下面的树，不在这里打）
    if engine.result is not None:
        print("解析结果: %r" % (engine.result,))
    return 0


if __name__ == "__main__":
    sys.exit(main())


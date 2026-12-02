/**
 * main.cpp —— 演示入口：读标准输入一行后解析（C++17，IELR(1)）
 * 由 HareParse 自动生成，请勿手工修改。
 *
 * 文法里写了 %main 时，用户正文整段替换内建 demo main（外壳不变，stdio /
 * string / parser.hpp 都还在；正文前面自动补一行 `using namespace app;`，
 * 所以生成器自己的名字可以直接写）。
 */

#include <cstdio>
#include <cstring>
#include <memory>
#include <string>

#include "app_parser.hpp"

#ifndef PARSER_SKIP_DEMO_MAIN
namespace ParserMemory = app::ParserMemory;

/**
 * @brief 从标准输入读一行（读到换行或 EOF 为止）。
 * @return 读到的文本（不含行尾换行）。
 */
static ParserMemory::String parserDemoReadLine()
{
    ParserMemory::String line;
    for (;;)
    {
        const int ch = std::fgetc(stdin);
        if ((ch == EOF) || (ch == '\n'))
        {
            break;
        }
        line.push_back(static_cast<char>(ch));
    }
    if (!line.empty() && (line.back() == '\r'))
    {
        line.pop_back();
    }
    return line;
}

/**
 * @brief 演示程序入口：读一行输入（到换行或 EOF）后开始解析。
 * @return 0 表示解析成功，1 表示解析失败，2 表示读取标准输入失败。
 */
int main()
{
    using namespace app;
    const ParserMemory::String input = parserDemoReadLine();
    if (std::ferror(stdin) != 0)
    {
        std::printf("读取标准输入失败，已退出。\n");
        return 2;
    }
    std::printf("解析输入: %s\n", input.c_str());
    Engine engine;
    ParserValue_T result{};
    const Status status = engine.runText(input, &result);
    if (status != Status::Ok)
    {
        const Error *error = engine.lastError();
        if (error != nullptr)
        {
            std::printf("解析失败: code=%d line=%u column=%u message=%s\n",
                        error->code(), error->line(), error->column(),
                        error->message().c_str());
        }
        else
        {
            std::printf("解析失败: %s\n", statusName(status));
        }
        return 1;
    }
    std::printf("解析成功\n");
#ifdef PARSER_USER_DEMO_PRINT_VALUE
    /* %code … %endcode 里定义了打印宏时把语义结果打出来；没定义就只报解析成功 */
    std::printf("解析结果: ");
    PARSER_USER_DEMO_PRINT_VALUE(&result);
    std::printf("\n");
#endif
    /* %commit：打印收集到的片段（行号 + 类型 + 原文）与当前位置 */
    {
        const ParserMemory::Vector<ParserCommit> &commits = engine.commits();
        std::printf("commits: %u\n",
                    static_cast<unsigned>(commits.size()));
        for (std::size_t index = 0u; index < commits.size(); ++index)
        {
            const ParserCommit &entry = commits[index];
            std::printf("  [%u] line=%d type=%s text=%s\n",
                        static_cast<unsigned>(index), entry.line,
                        entry.type.c_str(), entry.text.c_str());
        }
        const ParserLocation location = engine.currentLocation();
        std::printf("location: line=%d column=%d offset=%d\n",
                    location.line, location.column,
                    location.offset);
    }
    return 0;
}

#endif /* PARSER_SKIP_DEMO_MAIN */


/* Program.cs —— 演示入口（C#，IELR(1)）
 *
 * 由 HareParse 自动生成，请勿手工修改。
 *
 * 文件名 / 类名按 C# 惯例用 Program（C# 不允许成员名与类名相同，所以入口
 * 类不能叫 Main）。文法里写了 %main 时，用户正文整段替换内建 demo（外壳
 * 不变：注释、using / namespace 与 class Program 的声明都还在；正文就是
 * class Program 的成员，通常写一个 `public static void Main(string[] args)`）。
 */
using System.Text;
using System.Collections.Generic;

namespace Demo;


public class Program
{
    /** 从标准输入读一行（读到换行或 EOF 为止，去掉行尾换行）。 */
    private static string _readLine()
    {
        string line = System.Console.In.ReadLine();
        return (line == null) ? "" : line;
    }

    /** 演示程序入口：读一行输入（到换行或 EOF）后开始解析。 */
    public static void Main(string[] args)
    {
        string inputText = _readLine();
        System.Console.WriteLine("解析输入: " + inputText);
        Parser engine = new Parser();
        int status = engine.runText(inputText);
        if (status != Parser.STATUS_OK)
        {
            Parser.ParserError error = engine.lastError();
            if (error != null)
            {
                System.Console.WriteLine("解析失败: code=" + error.code +
                                         " line=" + error.line + " column=" +
                                         error.column + " message=" +
                                         error.message);
            }
            else
            {
                System.Console.WriteLine("解析失败: " +
                                         Parser.statusName(status));
            }
            System.Environment.Exit(1);
        }
        System.Console.WriteLine("解析成功");

        System.Console.WriteLine("解析结果: " + engine.result());

        System.Environment.Exit(0);
    }

}

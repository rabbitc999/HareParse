// main.go —— 演示入口（Go，LALR(1)）
//
// 由 HareParse 自动生成，请勿手工修改。
//
// 文法里写了 `%main` 时，用户正文整段替换内建 demo（外壳只有文件头注释与
// `package main`；正文要自己写 `import` 与 `func main()`，**不要**再写
// `package main`——外壳已经有了）。
// %package main → module path `main`（写在 go.mod 里）

package main

import (
	"bufio"
	"fmt"
	"os"
	"strings"
)

// sParserDemoReadLine 从标准输入读一行（读到换行或 EOF 为止，去掉行尾换行）。
func sParserDemoReadLine() string {
	reader := bufio.NewReader(os.Stdin)
	line, _ := reader.ReadString('\n')
	return strings.TrimRight(line, "\r\n")
}

// main 演示程序入口：读一行输入（到换行或 EOF）后开始解析。
func main() {
	inputText := sParserDemoReadLine()
	fmt.Println("解析输入: " + inputText)
	engine := NewParser()
	status := engine.RunText(inputText)
	if status != StatusOK {
		if last := engine.LastError(); last != nil {
			fmt.Printf("解析失败: code=%d line=%d column=%d message=%s\n",
				last.Code, last.Line, last.Column, last.Message)
		} else {
			fmt.Println("解析失败: " + StatusName(status))
		}
		os.Exit(1)
	}
	fmt.Println("解析成功")

	fmt.Printf("解析结果: %v\n", engine.Result())

	os.Exit(0)
}


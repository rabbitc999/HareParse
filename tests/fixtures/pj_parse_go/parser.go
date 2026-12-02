// parser.go —— LALR(1) 解析器（Go 产物）
//
// 由 HareParse 自动生成，请勿手工修改。
//
// 目标语言是 Go（只用标准库；词法正则用标准库的 `regexp`，没有第三方依赖）：
//   - 语义动作按 Go 表达式翻译：`$$` 写 `result.value`，`$1` 读
//     `values[0]`（LR 归约）/ `values[1]`（LL 展开），与 C++17 / Python /
//     C# / Rust 目标的展开方式一致；
//   - 语义值类型由 `%value_type` 决定（原样填进产物）、`%union` 会生成一个
//     带成员字段的结构体 `ParserValue`；两者都没写时是 `int64`；
//   - `%code … %endcode` 的正文插在 import 之后（文件级；
//     正文里**不要写 import**，要导入请用 `%import NAME`）；
//   - `%class_body` … `%endbody` 的正文贴成一组 `func (p *Parser) …` 方法
//     （Go 没有 class 这一层）；`%epilogue` 贴到本文件末尾；`%main` 替换
//     main.go 的演示体；
//   - 没有 `%destructor`（Go 的语义值由 GC 回收）；
//   - 词法 / 语法表都是生成期算好的常量，运行时只做查表。
//
// 典型用法：
//
//	engine := NewParser()
//	status := engine.RunText("1+2*3")
//	if status == StatusOK {
//		fmt.Println(engine.Result())
//	} else {
//		fmt.Println(engine.LastError())
//	}
//
// ``%tree`` 文法（只做语法分析并生成具体语法树）：
//
//	if tree := NewParser().ParseTree("1+2*3"); tree != nil {
//		tree.Print()
//	}
// %package main → module path `main`（写在 go.mod 里）

package main

import (
	"fmt"
	"strconv"
	"strings"
)




// ============================================================
// 状态码 / 容量常量（数值与 C / C++17 / Python / C# / Rust 产物一致）
// ============================================================

const (
	StatusOK                 int32 = 0
	StatusErrStack           int32 = -20
	StatusErrSyntax          int32 = -21
	StatusErrLexer           int32 = -22
	StatusErrDuplicate       int32 = -23
	StatusErrUndefined       int32 = -24
	StatusErrSystem          int32 = -25
	StatusErrExpected        int32 = -26
	StatusErrUnexpectedEOF   int32 = -27
	StatusErrLexUnterminated int32 = -28
	StatusErrLexChar         int32 = -29
)

const (
	// sParserMaxStackDepth 分析栈最大深度（`%max_stack_depth`），0 表示不限。
	sParserMaxStackDepth = 0
	// sParserMaxErrors 一次解析最多记录多少条错误（`%max_errors`）。
	sParserMaxErrors = 8
	// sParserErrorRecoveryTokens 恢复成功后要连续移进多少个真实 Token。
	sParserErrorRecoveryTokens int32 = 3
	// sParserValueSlots 语义动作里 `$1..$n` 的槽位个数。
	sParserValueSlots = 6


	sParserMaxExpected  = 8
	sParserInvalidState int32 = 0xFFFF
	sParserInvalidIndex int32 = 0xFFFF
	sParserAcceptAction int32 = 2147483647
)

// sParserTerminalCount Token 个数（含 END）/ 非终结符个数 / 起始非终结符编号。
const sParserTerminalCount = 6
const sParserNontermCount = 3
const sParserStartID int32 = 0
// sParserStateCount LR 自动机状态个数（LL 模式没有状态机，这里是 0）。
const sParserStateCount = 6
// sParserLookaheadK / sParserLookaheadColumnCount：LR(k)、LALR(k) 的展望符长度与归约列数。
const sParserLookaheadK int32 = 1
const sParserLookaheadColumnCount = 0

// LL 分析栈上的项目类型（只有 LL 模式用得上）。
const (
	sItemTerminal   int32 = 0
	sItemNonterm    int32 = 1
	sItemAction     int32 = 2
	sItemActionKeep int32 = 3
	sItemForward    int32 = 4
	sItemLeftLoop   int32 = 5
	sItemTreeEnd    int32 = 6
)

// sParserExpected 每一行「期望的 Token」：语法错误时用来填 Expected。
var sParserExpected = [][]int32{
	{3},
	{5},
	{4, 5},
	{4, 5},
	{3},
	{4, 5},
}

// sParserExpectedFallback 期望集为空时的兜底说明（LL 说「产生式」、LR 说「动作」）。
const sParserExpectedFallback = "该状态下无可用动作"


// sParserLexRulesText 固定字面量词法规则（按长度降序；sParserLexRulesBlank
// 说明该字面量以空白 / \b 通配开头，跳空白时要先看它能不能命中）。
var sParserLexRulesText = []string{
	"123",
	"+",
}
var sParserLexRulesType = []int32{
	3,
	4,
}
var sParserLexRulesLength = []int32{
	3,
	1,
}
var sParserLexRulesBlank = []int32{
	0,
	0,
}
// sParserLexRulesOrder 词法声明序（%commit 与 Token 同长度时比较「谁先声明」）。
var sParserLexRulesOrder = []int32{
	0,
	1,
}
// sParserLexSkipChars 取 Token 前跳过的空白字符（%space；空串表示一个都不跳过）。
var sParserLexSkipChars = " \t\n\u000b\u000c\r"

// ---------- 分析表 ----------
// sParserAction ACTION 表：0 出错，>0 移进到 action-1，<0 归约 -action-1。
var sParserAction = [][]int32{
	{0, 0, 0, 4, 0, 0},
	{0, 0, 0, 0, 0, 2147483647},
	{0, 0, 0, 0, 5, -4},
	{0, 0, 0, 0, -3, -3},
	{0, 0, 0, 6, 0, 0},
	{0, 0, 0, 0, -2, -2},
}

// sParserGoto GOTO 表：sParserInvalidState 出错。
var sParserGoto = [][]int32{
	{65535, 2, 1},
	{65535, 65535, 65535},
	{65535, 65535, 65535},
	{65535, 65535, 65535},
	{65535, 65535, 65535},
	{65535, 65535, 65535},
}

// sParserReduce k = 1：没有第二层（占位让常量始终存在）。
var sParserReduce = [][]int32{}
var sParserLookaheadCode = []int64{}
var sParserLookaheadColumn = []int32{}
var sParserProductionLength = []int32{ 1, 3, 1, 1 }
var sParserProductionLHS = []int32{ 0, 1, 1, 2 }

// sParserSyncTokens %sync 声明的同步 Token；sParserErrorTokenID 是 error 伪终结符。
var sParserSyncTokens = []int32{  }
const sParserHasErrorToken = false
const sParserErrorTokenID int32 = 0

// sParserTreeNontermNames 非终结符名表（%tree 建内部分支节点用）。
var sParserTreeNontermNames = []string{
	"__lalr_start",
	"a",
	"s",
}


// StatusName 取状态码的名字（如 "Ok" / "ErrSyntax"）。
func StatusName(status int32) string {
	switch status {
	case StatusOK:
		return "Ok"
	case StatusErrStack:
		return "ErrStack"
	case StatusErrSyntax:
		return "ErrSyntax"
	case StatusErrLexer:
		return "ErrLexer"
	case StatusErrDuplicate:
		return "ErrDuplicate"
	case StatusErrUndefined:
		return "ErrUndefined"
	case StatusErrSystem:
		return "ErrSystem"
	default:
		return "Unknown"
	}
}

// ============================================================
// 解析错误 / 语法树
// ============================================================

// ParserError 一条解析错误：一次解析可以累积多条（错误恢复时）。
type ParserError struct {
	// Code 错误码（`Status*` 或细分码）。
	Code int32
	// Line 行号（1 起）。
	Line int32
	// Column 列号（1 起）。
	Column int32
	// Message 说明文本。
	Message string
	// TokenKind 实际看到的 Token 类型（语法错误时有内容）。
	TokenKind int32
	// TokenText 实际看到的 Token 词素。
	TokenText string
	// State LR 状态号 / LL 栈顶符号编号。
	State int32
	// Expected 这里期望的 Token 类型列表。
	Expected []int32
}

// Error 实现 error 接口（`fmt.Println(err)` 直接出「第 N 行第 M 列：…」）。
func (e *ParserError) Error() string {
	return e.String()
}

// String 取错误的可读文本。
func (e *ParserError) String() string {
	return fmt.Sprintf("第 %d 行第 %d 列：%s", e.Line, e.Column, e.Message)
}

// ParserCommit `%commit` 收集到的一条片段：行号 + 类型 + 原文。
//
// Type 就是 `%commit` 的类型名（缺省 `"default"`）；跳过 `%commit skip` /
// `%trivia` 的片段不进容器。
type ParserCommit struct {
	// Line 片段起始行号（1 起）。
	Line int32
	// Type `%commit` 的类型名（缺省 "default"；skip 不进容器）。
	Type string
	// Text 匹配到的原文（含字面量本身）。
	Text string
	Column int32 // 起始列号（1 起）。
	Offset int32 // UTF-8 字节偏移（0 起）。
}

// ParserLocation 输入里的一个位置：行 / 列（1 起）+ UTF-8 字节偏移（0 起）。
type ParserLocation struct {
	// Line 行号（1 起）。
	Line int32
	// Column 列号（1 起）。
	Column int32
	// Offset UTF-8 字节偏移（0 起）。
	Offset int32
}

// Tree 语法树节点（`%tree` 文法）：名字 + 词素 + 子节点。
type Tree struct {
	// Name 符号名（终结符 / 非终结符）。
	Name string
	// Text 终结符词素；非终结符是空串。
	Text string
	// Children 子节点。
	Children []*Tree
	// location 节点位置（私有；外面用 Location() 取，会退到第一个子节点）。
	location    ParserLocation
	hasLocation bool
}

// NewTree 建一个节点。
func NewTree(name string, text string) *Tree {
	return &Tree{Name: name, Text: text}
}

// ChildCount 子节点个数。
func (t *Tree) ChildCount() int {
	return len(t.Children)
}

// Child 取第 index 个子节点；越界返回 nil。
func (t *Tree) Child(index int) *Tree {
	if index < 0 || index >= len(t.Children) {
		return nil
	}
	return t.Children[index]
}

// AddChild 追加一个子节点（nil 会被忽略）。
func (t *Tree) AddChild(node *Tree) {
	if node != nil {
		t.Children = append(t.Children, node)
	}
}

// SetLocation 设置节点位置（叶节点创建时由词法器位置填入）。
func (t *Tree) SetLocation(location ParserLocation) {
	t.location = location
	t.hasLocation = true
}

// Location 取节点位置：自己的没有就退到第一个有位置的子节点（覆盖文本的起点）。
func (t *Tree) Location() ParserLocation {
	if t.hasLocation {
		return t.location
	}
	for _, child := range t.Children {
		found := child.Location()
		if found.Line != 0 {
			return found
		}
	}
	return ParserLocation{}
}

// Clone 深拷贝整棵子树。
func (t *Tree) Clone() *Tree {
	copied := NewTree(t.Name, t.Text)
	copied.location = t.location
	copied.hasLocation = t.hasLocation
	for _, child := range t.Children {
		copied.AddChild(child.Clone())
	}
	return copied
}

// String 取整棵树的缩进文本（每层两个空格）。
func (t *Tree) String() string {
	var out strings.Builder
	sParserAppendTree(&out, t, 0)
	return out.String()
}

// Print 打印整棵树（写到标准输出）。
func (t *Tree) Print() {
	fmt.Print(t.String())
}

func sParserAppendTree(out *strings.Builder, node *Tree, depth int) {
	for index := 0; index < depth; index++ {
		out.WriteString("  ")
	}
	out.WriteString(node.Name)
	if node.Text != "" {
		out.WriteString("(")
		out.WriteString(node.Text)
		out.WriteString(")")
	}
	out.WriteString("\n")
	for _, child := range node.Children {
		sParserAppendTree(out, child, depth+1)
	}
}

// sHolder 一次归约的语义结果壳：动作里的 `$$` 就是它的 value 字段。
type sHolder struct {
	value int64
}

// sLLFrame LL 语义帧：一个非终结符展开期间的全部语义槽。
type sLLFrame struct {
	parentFrame int32
	parentValue int32
	values      []int64
	names       []string
	resultValue int64
	discarded   bool
}

// ============================================================
// 解析器
// ============================================================

// ErrorFormatter 接收错误码、行号、列号、默认提示，返回替换文案。
type ErrorFormatter func(code, line, column int32, message string) string

// Parser LALR(1) 解析器：一次解析的全部状态都在这里。
//
// 同一个解析器实例可以连续解析多次：每次 RunText / Run / ParseTree
// 都会先清空上一次的错误表与结果。
type Parser struct {
	errorFormatter ErrorFormatter
	errors      []*ParserError
	resultValue int64

	input    []rune
	// text 原始输入文本：词法正则走标准库的 `regexp`（以**字节**定位），
	// 表里存的是 rune，所以这里再留一份原文给 sParserLexRegexMatch 用。
	text       string
	textPos    int
	textMode   bool
	tokens     []Token
	tokenPos   int
	current    Token
	lookahead  []Token
	line       int32
	column     int32
	bytePos    int
	lexeme     string
	errorState int32
	commits    []ParserCommit

	// LR 分析栈：状态 / 符号 / 语义值 / 变量名 / 语法树节点
	states       []int32
	symbols      []int32
	values       []int64
	names        []string
	nodes        []*Tree
	top          int
	actionValues []int64

	// LL：分析栈 / 语义帧栈 / 根语义值 / 建树路径
	llStack    [][5]int32
	llFrames   []*sLLFrame
	rootResult int64
	treeRoot   *Tree
	treePath   []*Tree
}

// NewParser 建一个解析器（状态在每次解析开始时复位）。
func NewParser() *Parser {
	p := &Parser{
		actionValues: make([]int64, sParserValueSlots+1),

	}
	sParserResetStates(p)
	return p
}

// ---------- 只读查询 ----------

// Errors 本次解析累积的错误。
func (p *Parser) Errors() []*ParserError {
	return p.errors
}

// LastError 最近一条错误；没有错误时返回 nil。
func (p *Parser) LastError() *ParserError {
	if len(p.errors) == 0 {
		return nil
	}
	return p.errors[len(p.errors)-1]
}

// Commits `%commit` 收集到的片段（按出现顺序；没写 %commit 时恒为空）。
func (p *Parser) Commits() []ParserCommit {
	return p.commits
}

// CurrentLocation 当前 lookahead 的位置（行 / 列 1 起，Offset 是 UTF-8 字节偏移）。
//
// 语义动作里的 `$line` / `$column` 读的就是这里的值。
func (p *Parser) CurrentLocation() ParserLocation {
	return ParserLocation{
		Line:   p.current.Line,
		Column: p.current.Column,
		Offset: p.current.Offset,
	}
}

// Result 最近一次解析的语义结果。
func (p *Parser) Result() int64 {
	return p.resultValue
}

// CurrentLine `$line` 用的当前行号。
func (p *Parser) CurrentLine() int32 {
	return p.CurrentLocation().Line
}

// CurrentColumn `$column` 用的当前列号。
func (p *Parser) CurrentColumn() int32 {
	return p.CurrentLocation().Column
}

// CurrentTokenText `$token` 用的当前词素。
func (p *Parser) CurrentTokenText() string {
	return p.current.Text
}

// LastErrorCode `$code` 用的最近一条错误码。
func (p *Parser) LastErrorCode() int32 {
	if last := p.LastError(); last != nil {
		return last.Code
	}
	return 0
}

// LastErrorMessage `$message` 用的最近一条错误说明。
func (p *Parser) LastErrorMessage() string {
	if last := p.LastError(); last != nil {
		return last.Message
	}
	return ""
}

// YyErrOk `yyerrok`：清掉「正在恢复」状态。
func (p *Parser) YyErrOk() {
	p.errorState = 0
}

// YyClearIn `yyclearin`：丢掉当前 lookahead。
func (p *Parser) YyClearIn() {
	if p.current.Type != TOKEN_END {
		p.advance()
	}
}

// ---------- 错误记录 ----------

// SetErrorFormatter 设置错误提示函数；nil 恢复默认，配置跨解析保留。
// formatter 不得重入当前实例；panic 由调用方处理。
func (p *Parser) SetErrorFormatter(formatter ErrorFormatter) {
	p.errorFormatter = formatter
}

func (p *Parser) appendError(item *ParserError) {
	if p.errorFormatter != nil {
		item.Message = p.errorFormatter(item.Code, item.Line, item.Column, item.Message)
	}
	p.errors = append(p.errors, item)
}

func (p *Parser) setError(code int32, line int32, column int32, message string) {
	if len(p.errors) >= sParserMaxErrors {
		return
	}
	p.appendError(&ParserError{
		Code: code, Line: line, Column: column, Message: message,
		TokenKind: TOKEN_INVALID, TokenText: "", State: 0,
	})
}

func (p *Parser) setExpectedOneError(expectedKind int32) {
	if len(p.errors) >= sParserMaxErrors {
		return
	}
	message := fmt.Sprintf("语法错误：期望 %s，实际是 %s",
		TokenName(expectedKind), TokenName(p.current.Type))
	p.appendError(&ParserError{
		Code:      StatusErrExpected,
		Line:      p.current.Line,
		Column:    p.current.Column,
		Message:   message,
		TokenKind: p.current.Type,
		TokenText: p.current.Text,
		State:     0,
		Expected:  []int32{expectedKind},
	})
}

func (p *Parser) setSyntaxError(row int32, expectedKinds []int32) {
	if len(p.errors) >= sParserMaxErrors {
		return
	}
	total := len(expectedKinds)
	count := total
	if count > sParserMaxExpected {
		count = sParserMaxExpected
	}
	expected := make([]int32, count)
	copy(expected, expectedKinds[:count])
	var names strings.Builder
	listed := count
	if listed > 4 {
		listed = 4
	}
	for index := 0; index < listed; index++ {
		if index != 0 {
			names.WriteString(" / ")
		}
		names.WriteString(TokenName(expected[index]))
	}
	actual := TokenName(p.current.Type)
	var message string
	switch {
	case total == 0:
		message = "语法错误：" + sParserExpectedFallback
	case total == 1:
		message = fmt.Sprintf("语法错误：期望 %s，实际是 %s",
			names.String(), actual)
	default:
		suffix := " 之一"
		if total > listed {
			suffix = fmt.Sprintf(" 等 %d 个之一", total)
		}
		message = fmt.Sprintf("语法错误：期望 %s%s，实际是 %s",
			names.String(), suffix, actual)
	}
	code := StatusErrSyntax
	if total > 0 {
		if p.current.Type == TOKEN_END {
			code = StatusErrUnexpectedEOF
		} else {
			code = StatusErrExpected
		}
	}
	p.appendError(&ParserError{
		Code:      code,
		Line:      p.current.Line,
		Column:    p.current.Column,
		Message:   message,
		TokenKind: p.current.Type,
		TokenText: p.current.Text,
		State:     row,
		Expected:  expected,
	})
}

// ---------- 解析入口 ----------

func (p *Parser) prepareText(text string) int32 {
	p.input = []rune(text)
	p.text = text
	p.textPos = 0
	p.textMode = true
	return p.prepareCommon()
}

func (p *Parser) prepareTokens(tokens []Token) int32 {
	p.tokens = tokens
	p.tokenPos = 0
	p.textMode = false
	p.input = nil
	p.text = ""
	p.textPos = 0
	return p.prepareCommon()
}

func (p *Parser) prepareCommon() int32 {
	p.errors = nil
	p.commits = nil
	p.lexeme = ""
	p.errorState = 0
	p.line = 1
	p.column = 1
	p.bytePos = 0
	p.current = NewToken()
	var zero int64
	p.resultValue = zero
	if p.advance() != StatusOK {
		return StatusErrLexer
	}
	return p.fillLookaheadWindow()
}

func (p *Parser) fillLookaheadWindow() int32 {
	p.lookahead = nil
	if sParserLookaheadK <= 1 {
		return StatusOK
	}
	head := p.current
	for index := int32(1); index < sParserLookaheadK; index++ {
		if p.advance() != StatusOK {
			return StatusErrLexer
		}
		p.lookahead = append(p.lookahead, p.current)
	}
	p.current = head
	return StatusOK
}

func (p *Parser) advanceWindow() int32 {
	if sParserLookaheadK <= 1 {
		return p.advance()
	}
	if p.advance() != StatusOK {
		return StatusErrLexer
	}
	fresh := p.current
	p.current = p.lookahead[0]
	for index := 0; index+1 < len(p.lookahead); index++ {
		p.lookahead[index] = p.lookahead[index+1]
	}
	p.lookahead[len(p.lookahead)-1] = fresh
	return StatusOK
}

// peekRune 取输入里第 textPos+offset 个字符；越界返回 -1。
func (p *Parser) peekRune(offset int) int32 {
	index := p.textPos + offset
	if index < 0 || index >= len(p.input) {
		return -1
	}
	return int32(p.input[index])
}

func (p *Parser) readChar() rune {
	ch := p.input[p.textPos]
	p.textPos++
	// UTF-8 字节偏移（与 C99 / 其它四档对齐）
	p.bytePos += len(string(ch))
	if ch == '\n' {
		p.line++
		p.column = 1
	} else {
		p.column++
	}
	return ch
}

func (p *Parser) advance() int32 {
	if !p.textMode {
		if p.tokenPos < len(p.tokens) {
			p.current = p.tokens[p.tokenPos]
			p.tokenPos++
		} else {
			p.current = NewTokenWithKind(TOKEN_END)
		}
		return StatusOK
	}
	item := NewTokenAt(TOKEN_INVALID, "", p.line, p.column)
	status := p.lexNext(&item)
	if status != StatusOK {
		why := "词法解析失败"
		code := StatusErrLexer
		if status == StatusErrLexUnterminated {
			why = "字符串没有闭合"
			code = status
		} else if status == StatusErrLexChar {
			why = "认不出来的字符"
			code = status
		}
		p.setError(code, item.Line, item.Column, why)
		item.Type = TOKEN_INVALID
		p.current = item
		return status
	}
	p.current = item
	return StatusOK
}

// RunText 解析一段文本。语义结果读 Result()。
func (p *Parser) RunText(text string) int32 {
	if p.prepareText(text) != StatusOK {
		return StatusErrLexer
	}
	return p.runLoop(false)
}

// Run 解析已经切好的 Token 序列。
func (p *Parser) Run(tokens []Token) int32 {
	if p.prepareTokens(tokens) != StatusOK {
		return StatusErrLexer
	}
	return p.runLoop(false)
}

// ParseTree 解析文本并构建语法树（只建树，不跑语义动作）。
func (p *Parser) ParseTree(text string) *Tree {
	p.treeRoot = nil
	if p.prepareText(text) != StatusOK {
		return nil
	}
	if p.runLoop(true) != StatusOK {
		return nil
	}
	tree := p.treeRoot
	p.treeRoot = nil
	return tree
}

// runLoop 本模式的解析主循环（`%tree` 时只建树）。
func (p *Parser) runLoop(treeMode bool) int32 {
	return p.runLRLoop(treeMode)
}


func sParserResetStates(p *Parser) {
	p.states = []int32{0}
	p.symbols = []int32{sParserInvalidIndex}
	var zero int64
	p.values = []int64{zero}
	p.names = []string{""}
	p.nodes = []*Tree{nil}
	p.top = 1
}

// lexNext 取下一个词法单元。
//
// 顺序与 C 目标一致：跳过空白（`%space`）→ 双引号字符串 → `%token regex`
// 与固定字面量一起做最长匹配（字面量优先）→ 数字 → 标识符。
func (p *Parser) lexNext(item *Token) int32 {
	// %commit 命中时是「吃掉这段原文（收进容器或丢掉）再继续取 Token」，
	// 不是 Token，所以整段套一个循环。
	for {
		for sParserLexIsSkipChar(p.peekRune(0)) {
			// 空白也可能是 Token（%token NL "\n" / %token SP "\b"）：
			// 命中以空白开头的字面量就停手，交给词法匹配
			if sParserLexBlankRuleHit(p.input, p.textPos) {
				break
			}
			p.readChar()
		}
		// 位置在跳完空白之后再定（与其它目标的列号一致）
		item.Line = p.line
		item.Column = p.column
		item.Offset = int32(p.bytePos)
		if p.peekRune(0) < 0 {
			item.Type = TOKEN_END
			return StatusOK
		}

		// 内建双引号字符串：词法阶段完成反转义，结果就是语义值。
		if p.peekRune(0) == '"' {
			p.lexeme = ""
			p.readChar()
			for p.peekRune(0) >= 0 && p.peekRune(0) != '"' {
				ch := p.readChar()
				if ch == '\\' {
					escaped := p.readChar()
					switch escaped {
					case 'n':
						ch = '\n'
					case 'r':
						ch = '\r'
					case 't':
						ch = '\t'
					case '\\':
						ch = '\\'
					case '"':
						ch = '"'
					default:
						return StatusErrLexer
					}
				}
				p.lexeme += string(ch)
			}
			if p.peekRune(0) != '"' {
				return StatusErrLexUnterminated
			}
			p.readChar()
			item.Type = TOKEN_STRING
			item.Text = p.lexeme
			item.Value = valueFromText(TOKEN_STRING, p.lexeme)
			return StatusOK
		}


		// 固定字面量与 %token regex 一起做最长匹配，字面量优先。
		bestLength := 0
		bestKind := TOKEN_INVALID
		bestFromRegex := false
		bestWildcard := false
		bestText := ""
		bestOrder := int32(0)
		matchStart := p.textPos
		for ruleIndex := 0; ruleIndex < len(sParserLexRulesText); ruleIndex++ {
			ruleText := []rune(sParserLexRulesText[ruleIndex])
			ruleLength := int(sParserLexRulesLength[ruleIndex])
			if len(ruleText) == 0 {
				continue
			}
			if !sParserLexRuleHit(ruleText, p.input, matchStart) {
				continue
			}
			last := ruleText[len(ruleText)-1]
			next := p.peekRune(ruleLength)
			if sParserIsWord(int32(last)) && sParserIsWord(next) {
				continue
			}
			if ruleLength > bestLength {
				bestLength = ruleLength
				bestKind = sParserLexRulesType[ruleIndex]
				bestFromRegex = false
				bestWildcard = sParserLexRulesBlank[ruleIndex] == 1
				bestText = sParserLexRulesText[ruleIndex]
				bestOrder = sParserLexRulesOrder[ruleIndex]
			}
		}
		if bestKind != TOKEN_INVALID {
			for index := 0; index < bestLength; index++ {
				p.readChar()
			}
			item.Type = bestKind
			if bestFromRegex || bestWildcard {
				p.lexeme = string(p.input[matchStart : matchStart+bestLength])
				item.Text = p.lexeme
			} else {
				item.Text = bestText
			}
			item.Value = valueFromText(item.Type, item.Text)
			return StatusOK
		}
		// 没有 %commit 时 bestOrder 用不上，但它记的是「同长度时谁先声明」，
		// 保留计算逻辑（与 %commit 档口径一致），这里显式吃掉免得报未使用。
		_ = bestOrder


		// 小数点和指数决定浮点，后缀 d 决定 double；后缀 u 只用于整数。
		if sParserIsDigit(p.peekRune(0)) ||
			(p.peekRune(0) == '.' && sParserIsDigit(p.peekRune(1))) {
			numberStart := p.textPos
			hasDot := false
			hasExponent := false
			suffix := rune(0)
			for sParserIsDigit(p.peekRune(0)) {
				p.readChar()
			}
			if p.peekRune(0) == '.' {
				hasDot = true
				p.readChar()
				for sParserIsDigit(p.peekRune(0)) {
					p.readChar()
				}
			}
			if p.peekRune(0) == 'e' || p.peekRune(0) == 'E' {
				hasExponent = true
				p.readChar()
				if p.peekRune(0) == '+' || p.peekRune(0) == '-' {
					p.readChar()
				}
				if !sParserIsDigit(p.peekRune(0)) {
					return StatusErrLexer
				}
				for sParserIsDigit(p.peekRune(0)) {
					p.readChar()
				}
			}
			if sParserIsAlpha(p.peekRune(0)) {
				suffix = p.readChar()
			}
			if sParserIsAlpha(p.peekRune(0)) {
				return StatusErrLexer
			}
			lexeme := string(p.input[numberStart:p.textPos])
			if suffix != rune(0) {
				lexeme = lexeme[:len(lexeme)-1]
			}
			var numberLong int64
			var numberDouble float64
			isFloat := false
			ok := false
			switch {
			case suffix == 'u' || suffix == 'U':
				if hasDot || hasExponent {
					return StatusErrLexer
				}
				if value, err := strconv.ParseInt(lexeme, 10, 64); err == nil {
					if value >= 0 && value <= 0xFFFFFFFF {
						numberLong = value
						ok = true
					}
				}
			case suffix == 'd' || suffix == 'D':
				if !hasDot && !hasExponent {
					return StatusErrLexer
				}
				if value, err := strconv.ParseFloat(lexeme, 64); err == nil {
					numberDouble = value
					isFloat = true
					ok = true
				}
			case suffix != rune(0):
				return StatusErrLexer
			case hasDot || hasExponent:
				if value, err := strconv.ParseFloat(lexeme, 64); err == nil {
					numberDouble = value
					isFloat = true
					ok = true
				}
			default:
				if value, err := strconv.ParseInt(lexeme, 10, 64); err == nil {
					if value >= -2147483648 && value <= 2147483647 {
						numberLong = value
						ok = true
					}
				}
			}
			if !ok {
				return StatusErrLexer
			}
			p.lexeme = lexeme
			item.Type = TOKEN_NUMBER
			item.Text = lexeme
			number := float64(numberLong)
			if isFloat {
				number = numberDouble
			}
			item.Value = valueFromNumber(number, isFloat)
			return StatusOK
		}


		// 标识符：没有 %identifier 时的内建 C 风格规则。
		if sParserIsAlpha(p.peekRune(0)) || p.peekRune(0) == '_' {
			identStart := p.textPos
			for sParserIsWord(p.peekRune(0)) {
				p.readChar()
			}
			p.lexeme = string(p.input[identStart:p.textPos])
			item.Type = TOKEN_VARIABLE
			item.Text = p.lexeme
			item.Value = valueFromText(TOKEN_VARIABLE, p.lexeme)
			return StatusOK
		}


		// 一条规则都没命中：认不出来的字符（细分码，与其它目标一致）
		return StatusErrLexChar
	}
}


// applyAction 执行一个产生式的语义动作。
//
//   - production：产生式编号；
//   - values：右部语义值切片（`$1` 就是 values[0]）；
//   - result：语义结果（动作写它的 value 字段）。
func (p *Parser) applyAction(production int32, values []int64, result *sHolder) int32 {
	if production == 0 {
		return StatusOK
	} else if production == 1 {
		// 在 tests/gram/parse_go.gram 的第 8 行
		result.value = values[0] + values[2];
		// 继续 parser.go 的正文
		return StatusOK
	} else if production == 2 {
		// 在 tests/gram/parse_go.gram 的第 9 行
		result.value = values[0];
		// 继续 parser.go 的正文
		return StatusOK
	} else if production == 3 {
		// 在 tests/gram/parse_go.gram 的第 7 行
		result.value = values[0];
		// 继续 parser.go 的正文
		return StatusOK
	}

	return StatusErrSyntax
}
// ---------- LR 分析栈 ----------

func (p *Parser) lrPush(state int32, symbol int32, value int64, name string, node *Tree) int32 {
	if sParserMaxStackDepth != 0 && p.top >= sParserMaxStackDepth {
		return StatusErrStack
	}
	p.states = append(p.states, state)
	p.symbols = append(p.symbols, symbol)
	p.values = append(p.values, value)
	p.names = append(p.names, name)
	p.nodes = append(p.nodes, node)
	p.top = len(p.states)
	return StatusOK
}

func (p *Parser) lrPopTo(newTop int) {
	if newTop >= p.top {
		return
	}
	p.states = p.states[:newTop]
	p.symbols = p.symbols[:newTop]
	p.values = p.values[:newTop]
	p.names = p.names[:newTop]
	p.nodes = p.nodes[:newTop]
	p.top = newTop
}

func (p *Parser) lrDiscardTop() {
	if p.top > 0 {
		p.lrPopTo(p.top - 1)
	}
}

// lrShift 移进：把当前 Token 压栈；`%tree` 时顺带建一个叶子节点。
func (p *Parser) lrShift(state int32, treeMode bool) int32 {
	var node *Tree
	if treeMode {
		node = sParserMakeLeaf(&p.current)
	}
	return p.lrPush(state, p.current.Type, p.current.Value, p.current.Text, node)
}

// lrReduce 归约：执行语义动作、弹出右部、按 GOTO 压回结果。
func (p *Parser) lrReduce(production int32, treeMode bool) int32 {
	length := int(sParserProductionLength[production])
	lhs := sParserProductionLHS[production]
	if length > p.top {
		return StatusErrStack
	}
	base := p.top - length
	var node *Tree
	var zero int64
	resultValue := zero
	if treeMode {
		branch := NewTree(sParserTreeName(lhs), "")
		for index := 0; index < length; index++ {
			if child := p.nodes[base+index]; child != nil {
				branch.AddChild(child)
				p.nodes[base+index] = nil
			}
		}
		node = branch
	} else {
		for index := 0; index < length; index++ {
			p.actionValues[index] = p.values[base+index]
		}
		result := &sHolder{}
		if p.applyAction(production, p.actionValues[:length], result) != StatusOK {
			return StatusErrSyntax
		}
		resultValue = result.value
	}
	p.lrPopTo(base)
	if p.top == 0 {
		p.setError(StatusErrStack, p.current.Line, p.current.Column, "归约后分析栈为空")
		return StatusErrStack
	}
	state := sParserGoto[p.states[p.top-1]][lhs]
	if state == sParserInvalidState {
		p.setError(StatusErrSyntax, p.current.Line, p.current.Column, "GOTO 表没有匹配项")
		return StatusErrSyntax
	}
	return p.lrPush(state, lhs, resultValue, "", node)
}

// lrPanicReduce panic reduce：`%sync` 恢复时先把栈顶状态上待归约的项做掉。
func (p *Parser) lrPanicReduce(state int32, treeMode bool) int32 {
	if sParserLookaheadK > 1 {
		for column := 0; column < int(sParserLookaheadColumnCount); column++ {
			action := sParserReduce[state][column]
			if action >= 0 {
				continue
			}
			production := -action - 1
			length := int(sParserProductionLength[production])
			if length == 0 {
				continue
			}
			if length > p.top {
				return StatusErrSyntax
			}
			return p.lrReduce(production, treeMode)
		}
		return StatusErrSyntax
	}
	for terminal := 0; terminal < int(sParserTerminalCount); terminal++ {
		action := sParserAction[state][terminal]
		if action >= 0 {
			continue
		}
		production := -action - 1
		length := int(sParserProductionLength[production])
		if length == 0 {
			continue
		}
		if length > p.top {
			return StatusErrSyntax
		}
		return p.lrReduce(production, treeMode)
	}
	return StatusErrSyntax
}

func (p *Parser) lookaheadCodeLong(head int32) int64 {
	code := int64(head)
	scale := int64(sParserTerminalCount)
	for index := int32(1); index < sParserLookaheadK; index++ {
		code += int64(p.lookahead[index-1].Type) * scale
		scale *= int64(sParserTerminalCount)
	}
	return code
}

// findLookaheadColumn 二分查找窗口对应的归约列；没有这一列返回 -1。
func (p *Parser) findLookaheadColumn(code int64) int32 {
	if sParserLookaheadColumnCount == 0 {
		return -1
	}
	low := 0
	high := int(sParserLookaheadColumnCount) - 1
	for low <= high {
		mid := low + (high-low)/2
		midCode := sParserLookaheadCode[mid]
		if midCode == code {
			return sParserLookaheadColumn[mid]
		}
		if midCode < code {
			low = mid + 1
		} else {
			if mid == 0 {
				break
			}
			high = mid - 1
		}
	}
	return -1
}

// lookupWindowAction 两层查表：先按 k 元组展望符查归约列，再按窗口首个 Token 查移进。
func (p *Parser) lookupWindowAction(state int32, head int32) int32 {
	if sParserLookaheadK <= 1 {
		return sParserAction[state][head]
	}
	column := p.findLookaheadColumn(p.lookaheadCodeLong(head))
	if column >= 0 {
		if reduced := sParserReduce[state][column]; reduced != 0 {
			return reduced
		}
	}
	return sParserAction[state][head]
}

func (p *Parser) lrCanShiftSyncToken(state int32) bool {
	for _, kind := range sParserSyncTokens {
		if sParserAction[state][kind] > 0 {
			return true
		}
	}
	return false
}

// lrRecover 语法错误恢复：`error` 产生式优先，`%sync` 兜底。
func (p *Parser) lrRecover(treeMode bool) int32 {
	// ① 已经在错误状态里：先丢掉当前 lookahead 再试
	if p.errorState > 0 {
		for p.current.Type != TOKEN_END {
			if p.advanceWindow() != StatusOK {
				return StatusErrLexer
			}
			kind := p.current.Type
			if kind >= 0 && kind < int32(sParserTerminalCount) &&
				p.lookupWindowAction(p.states[p.top-1], kind) != 0 {
				p.errorState = sParserErrorRecoveryTokens
				return StatusOK
			}
		}
		return StatusErrSyntax
	}
	// ② error 产生式：弹栈到能移进 error 的状态
	if sParserHasErrorToken {
		for p.top > 0 {
			action := sParserAction[p.states[p.top-1]][sParserErrorTokenID]
			if action > 0 {
				var zero int64
				if p.lrPush(action-1, sParserErrorTokenID, zero, "error", nil) != StatusOK {
					return StatusErrStack
				}
				p.errorState = sParserErrorRecoveryTokens
				return StatusOK
			}
			p.lrDiscardTop()
		}
	}
	// ③ %sync panic mode：弹栈到能移进某个同步 Token 的状态，再丢输入到它
	if len(sParserSyncTokens) != 0 {
		reduceBudget := 256
		for p.top > 0 {
			state := p.states[p.top-1]
			if p.lrCanShiftSyncToken(state) {
				for p.current.Type != TOKEN_END && !sParserIsSyncToken(p.current.Type) {
					if p.advanceWindow() != StatusOK {
						return StatusErrLexer
					}
				}
				if p.current.Type == TOKEN_END {
					return StatusErrSyntax
				}
				action := sParserAction[state][p.current.Type]
				if action > 0 {
					if p.lrShift(action-1, treeMode) != StatusOK {
						return StatusErrStack
					}
					if p.advanceWindow() != StatusOK {
						return StatusErrLexer
					}
					p.errorState = sParserErrorRecoveryTokens
					return StatusOK
				}
			} else if reduceBudget > 0 && p.lrPanicReduce(state, treeMode) == StatusOK {
				reduceBudget--
				if sParserLookaheadK > 1 {
					if p.lookupWindowAction(p.states[p.top-1], p.current.Type) != 0 {
						p.errorState = sParserErrorRecoveryTokens
						return StatusOK
					}
				}
				continue
			}
			p.lrDiscardTop()
		}
	}
	return StatusErrSyntax
}

// runLRLoop LR 主循环：移进 / 归约 / 接受。
func (p *Parser) runLRLoop(treeMode bool) int32 {
	sParserResetStates(p)
	for {
		state := p.states[p.top-1]
		kind := p.current.Type
		if state >= int32(sParserStateCount) || kind < 0 ||
			kind >= int32(sParserTerminalCount) {
			p.setError(StatusErrSyntax, p.current.Line, p.current.Column, "状态或 Token 越界")
			return StatusErrSyntax
		}
		action := p.lookupWindowAction(state, kind)
		if action == sParserAcceptAction {
			p.resultValue = p.values[p.top-1]
			if treeMode {
				p.treeRoot = p.nodes[p.top-1]
				p.nodes[p.top-1] = nil
			}
			return StatusOK
		}
		if action > 0 {
			if p.lrShift(action-1, treeMode) != StatusOK {
				p.setError(StatusErrStack, p.current.Line, p.current.Column, "分析栈已满")
				return StatusErrStack
			}
			if p.advanceWindow() != StatusOK {
				return StatusErrLexer
			}
			if p.errorState > 0 {
				p.errorState--
			}
			continue
		}
		if action < 0 {
			if p.lrReduce(-action-1, treeMode) != StatusOK {
				return StatusErrSyntax
			}
			continue
		}
		if p.errorState == 0 {
			p.setSyntaxError(state, sParserExpected[state])
			if len(p.errors) >= sParserMaxErrors {
				return StatusErrSyntax
			}
		}
		if p.lrRecover(treeMode) != StatusOK {
			return StatusErrSyntax
		}
	}
}




// ============================================================
// 模块级辅助函数（词法 / 语义值转换 / 关键字表）
// ============================================================

// sParserTreeName 非终结符编号 -> 名字（`%tree` 建内部分支节点用）。
func sParserTreeName(symbolID int32) string {
	if symbolID >= 0 && int(symbolID) < len(sParserTreeNontermNames) {
		return sParserTreeNontermNames[symbolID]
	}
	return "?"
}

// sParserMakeLeaf 建一个终结符叶子节点。
func sParserMakeLeaf(item *Token) *Tree {
	node := NewTree(TokenName(item.Type), item.Text)
	node.SetLocation(ParserLocation{
		Line:   item.Line,
		Column: item.Column,
		Offset: item.Offset,
	})
	return node
}

// sParserIsSyncToken 这个 Token 是不是同步锚点（`%sync`）。
func sParserIsSyncToken(kind int32) bool {
	for _, token := range sParserSyncTokens {
		if token == kind {
			return true
		}
	}
	return false
}

// sParserBlankWildcard 字面量里的 `\b` 占位符（生成期写成 0x1F）：
// 命中任意一个空白字符。
const sParserBlankWildcard rune = '\u001f'

func sParserIsDigit(ch int32) bool {
	return ch >= '0' && ch <= '9'
}

func sParserIsAlpha(ch int32) bool {
	return (ch >= 'a' && ch <= 'z') || (ch >= 'A' && ch <= 'Z')
}

func sParserIsAlnum(ch int32) bool {
	return sParserIsAlpha(ch) || sParserIsDigit(ch)
}

func sParserIsWord(ch int32) bool {
	return sParserIsAlnum(ch) || ch == '_'
}

func sParserIsSpace(ch int32) bool {
	switch ch {
	case ' ', '\t', '\n', '\v', '\f', '\r':
		return true
	}
	return false
}
// sParserLexRuleHit 固定字面量命中判断（规则里的 0x1F 是 `\b`）。
func sParserLexRuleHit(rule []rune, text []rune, start int) bool {
	for offset, ch := range rule {
		code := int32(-1)
		if (start + offset) < len(text) {
			code = int32(text[start+offset])
		}
		if ch == sParserBlankWildcard {
			if !sParserIsSpace(code) {
				return false
			}
		} else if code != int32(ch) {
			return false
		}
	}
	return true
}

// sParserLexBlankRuleHit 当前位置能不能开始一个以空白 / `\b` 通配开头的固定字面量。
func sParserLexBlankRuleHit(text []rune, start int) bool {
	for index := 0; index < len(sParserLexRulesBlank); index++ {
		if sParserLexRulesBlank[index] == 1 &&
			sParserLexRuleHit([]rune(sParserLexRulesText[index]), text, start) {
			return true
		}
	}
	return false
}

// sParserLexIsSkipChar 这个字符在取 Token 前要不要跳过（`%space` 决定的空白集合）。
func sParserLexIsSkipChar(ch int32) bool {
	return ch >= 0 && strings.ContainsRune(sParserLexSkipChars, rune(ch))
}


// valueFromText 把 Token 词素转成语义值（按 %value_type / %union 生成）。
func valueFromText(kind int32, text string) int64 {
	_, _ = kind, text
	var zero int64
	return zero
}

// valueFromNumber 把数字词素转成语义值（按 %value_type / %union 生成）。
func valueFromNumber(number float64, isFloat bool) int64 {
	_ = isFloat
	return int64(number)
}






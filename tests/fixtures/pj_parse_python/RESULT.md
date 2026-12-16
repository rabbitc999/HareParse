# 生成结果

## 生成信息

| 项目 | 值 |
| --- | --- |
| 生成器 | HareParse |
| 源文法 | tests/gram/parse_python.gram |
| 生成模式 | LL(1) |
| 目标语言 | Python |
| %tree | 未启用 |
| %teach | 未启用 |
| %mermaid | 未启用 |
| 优先级指令 | 未使用 |
| %expect | 未使用 |
| %token regex | 未使用 |
| %identifier | 未使用 |

> 目标是 Python：公开接口是一个解析器类 `CalcParser`（用 `%class` /
> `--class` 改名）：解析入口是 `run_text` /
> `run`，错误读 `errors` / `last_error`，语义结果在 `result`
> 里（任意 Python 对象）；产物只有 `parser.py` / `main.py`
> 两个文件，不需要编译。`%code … %endcode` / `%code … %endcode` 的正文
> 插在 `parser.py` 的 import 之后（缩进自动归一化），
> `%epilogue` 贴到模块末尾、`%main` 替换 `main.py` 的演示体；
> `%value_type` / `%union` / `%token <成员>` / `%namespace`
> 这些 C 专属写法**不支持**：语义动作直接写 Python 表达式即可。

## 产物文件

- `parser.py`
- `main.py`
- `RESULT.md`

## 位置信息与 %commit

| 内容 | 位置 | 说明 |
| --- | --- | --- |
| `engine.current_location()` | `parser.py` | 当前 lookahead 的 `{line, column, offset}`（行 / 列 1 起，offset 是 UTF-8 字节偏移） |
| `%commit` | — | 本文法没有声明 `%commit`，容器恒为空 |


## 运行

Python 产物不需要编译，也没有构建步骤：

```sh
python3 main.py                  # 演示程序从标准输入读一行（读到换行或 EOF）
printf '%s\n' '<符合文法的语言>' | python3 main.py
python3 main.py < 输入.txt
```

演示程序打印 `解析输入: ...`，成功时打印 `解析成功`；`result` 不是 `None`
时再多打一行 `解析结果: <repr>`，`%tree` 文法改为打印整棵语法树。

只当解析库用时 `import parser` 即可（`parser.py` 里词法器、分析驱动与公开
API 都齐了）：

```python
import parser

engine = parser.Parser()          # 类名由 %class / --class 指定；缺省 Parser
if engine.run_text("<符合文法的语言>") == parser.STATUS_OK:
    print(engine.result)          # 语义结果（$$）
else:
    print(engine.last_error)      # 失败原因
```
## 运行时与语义值

- 语义值：**任意 Python 对象**。动作里 `$$` 写 `result.value`，`$n` 读
  `values[n-1]`（`$1` 就是 `values[0]`）；没有动作的产生式结果是 `None`。
- 词法器给出的 Token 语义值：字符串 Token 是去掉引号并解好转义的 `str`，
  数字 Token 是 `int` / `float`，标识符与固定字面量是词素文本，EOF 与
  `error` 伪 Token 是 `None`。
- 内存：全部由 Python 自己管，没有分配器 / 释放钩子，也没有析构回调。
- 语法树（`%tree`）：节点是 `Tree`（名字 + 词素 + `children` 列表），
  整棵树随引用计数释放；要复制用 `Tree.clone()`。
- 用户代码：`%code … %endcode` / `%code … %endcode` 的正文插在 `parser.py`
  的 import 之后（缩进按 Python 规则归一化：去掉公共缩进、行首 tab 换成
  4 个空格），`%epilogue` 追加到模块末尾，`%main` 替换 `main.py` 的演示体。
- 演示程序：解析成功且 `result` 不是 `None` 时会多打一行
  `解析结果: <repr>`。
- Python 产物不支持 `%value_type` / `%union` / `%token <成员>` /
  `%namespace`：这些是 C 系列的语义值模型，Python 里写生成器会直接报错
  （不静默忽略）。

## 冲突消解

（无）

## 未消解冲突

（无）

## 正则兼容性与执行引擎

目标：<code>python</code>；请求引擎：<code>std</code>；全部显式规则可配置共享预算：否。

仅分析显式 token/identifier/commit/trivia 正则，不替代目标编译器或原生库的语法检查。

未声明显式正则规则。

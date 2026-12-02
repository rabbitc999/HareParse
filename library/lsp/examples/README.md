# 示例

| 文件 | 用途 |
| --- | --- |
| `sample.gram` | 干净的示例文法：诊断为空，用来演示悬停 / 补全 / 跳转 / 大纲 / 语义高亮 / 格式化；里面有一条 `%token KW_LET include "sample_keywords.csv"` |
| `sample_keywords.csv` | 上面那条 `include` 用的两列别名表：`KW_LET,"let"` 是唯一被导入的行，另外还有表头行、没被 include 的 `KW_IF`、文法里不存在的 `OTHER`（都该被忽略）与第 3 列噪音列 |
| `sample_broken.gram` | 故意写错的文法：演示诊断与快速修复（未知指令、未知 `%mode` 取值、`%sync` 用未声明 Token、未声明的非终结符、隐式 Token 提示、未使用 Token） |
| `client.py` | 最小 LSP 客户端：用真实的 `Content-Length` 帧驱动语言服务器，适合当编辑器接入的参考实现，也当冒烟测试 |

> `%token NAME include "表.csv"` 只给这个 Token **追加字面量别名**、不新建 Token；
> 表的第一列不是被导入的 Token 名（含表头）就整行忽略。悬停到 `KW_LET` 能看到
> 别名来自哪份 CSV，悬停到 `include` 本身有写法与语义说明。

## 跑一遍

语言服务器内嵌在生成器里（`HareParse lsp`），所以先构建生成器再带
`--subcommand lsp` 驱动它：

```text
sh build.sh
python library/lsp/examples/client.py build/bin/HareParse.exe \
    library/lsp/examples/sample.gram --subcommand lsp
python library/lsp/examples/client.py build/bin/HareParse.exe \
    library/lsp/examples/sample_broken.gram --subcommand lsp --expect-errors
```

Linux / macOS 上把 `build/bin/HareParse.exe` 换成 `build/bin/HareParse` 即可
（`client.py` 也会自己补 `.exe`）。

干净示例应当输出 `诊断：0 个 error，0 个 warning` 并以 0 退出；坏例子会列出诊断与
快速修复，加 `--expect-errors` 时「一条 error 都没有」才算失败（退出码 3）。

不想起服务器、只想校验文法的话直接：

```text
build/bin/HareParse lsp --check library/lsp/examples/sample_broken.gram
```

它会按 `文件:行:列: 级别: 消息 [短码]` 打印诊断，有 error 时退出码为 1。

## 接到编辑器

任何支持 LSP 的编辑器只要把文法文件关联到下面这条命令即可（stdio 传输）：

```text
<仓库>/build/bin/HareParse[.exe] lsp --stdio
```

例如 VS Code：直接用仓库里的 `vscode/` 插件（它默认就找内嵌的这份）；用通用 LSP
客户端扩展时：

```json
{
  "languageServerExample.trace.server": "off",
  "languageServerExample.server": "<仓库>/build/bin/HareParse.exe lsp --stdio"
}
```

编辑器需要把语言 id 设成 `gram`；服务器不依赖工作区里的任何文件，全文同步即可。

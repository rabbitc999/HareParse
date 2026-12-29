# 书稿 LaTeX 导出

本书的源稿在 [`doc/book`](../README.md)，采用 Markdown 分章维护。LaTeX 目录用于保存导出所需的 `book.tex`、前导宏与封面源文件；生成后的 `chapters/`、`book.pdf` 与中间文件按仓库约定只在本地保留。

当前版本先交付 Markdown 书稿，不把编译后的 PDF 入库。需要导出时，先按章节顺序把 Markdown 转成 LaTeX，再用支持中文的 XeLaTeX 构建两次以稳定目录和页码。

构建前让 `TMP`、`TEMP`、`TMPDIR` 指向仓库 `tmp/`，避免系统临时目录权限问题。

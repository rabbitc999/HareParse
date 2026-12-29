# project/todo-scan/Makefile —— 生成 + 自验（扫 TODO / FIXME / NOTE，Rust 产物）
#
#   make            生成 Rust 产物到 build/ 并编译
#   make run        扫 samples/app.js 与 samples/util.py
#   make check      跑全部用例：正常用例比 Markdown，错误用例比报错首行
#   make clean      删掉 build/
#
# 目标语言是 Rust（--lang rust）：产物是零外部依赖的 Cargo 工程。
# ENGINE 指向仓库里已经构建好的生成器（默认 ../../build/bin/HareParse）。

ENGINE  ?= ../../build/bin/HareParse
GRAMMAR := todo_scan.gram
GEN_DIR := build
CARGO   ?= cargo

# Windows 上生成 parser_demo.exe，其他平台生成 parser_demo
ifeq ($(OS),Windows_NT)
  BIN := $(GEN_DIR)/target/debug/parser_demo.exe
else
  BIN := $(GEN_DIR)/target/debug/parser_demo
endif

# Windows 上 make 找不到 sh：优先用 Git Bash / MSYS2 的 bash 跑 check.sh
ifeq ($(OS),Windows_NT)
  SH ?= $(firstword $(wildcard C:/PROGRA~1/Git/bin/bash.exe) \
                    $(wildcard C:/PROGRA~2/Git/bin/bash.exe) \
                    $(wildcard C:/msys64/usr/bin/bash.exe) sh)
else
  SH ?= sh
endif

.PHONY: all generate run check clean

all: generate

generate:
	mkdir -p $(GEN_DIR)
	cp -f "$(ENGINE)" "$(GEN_DIR)/HareParse.exe"
	"$(GEN_DIR)/HareParse.exe" --grammar-file $(GRAMMAR) --out-dir $(GEN_DIR) --lang rust
	$(CARGO) build --manifest-path $(GEN_DIR)/Cargo.toml

run: generate
	$(BIN) samples/app.js samples/util.py

check: generate
	$(SH) check.sh

clean:
	rm -rf $(GEN_DIR)

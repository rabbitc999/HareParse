# project/pl0-ir/Makefile —— 生成 + 编译 + 自验（PL/0 → 三元式 / 四元式，Rust）
#
#   make            生成 Rust 产物并编译出 build/target/debug/parser_demo（三元式）
#   make generate   只生成（调仓库里的 HareParse，不改生成器）
#   make run        用 samples/if_while.pl0 跑一遍
#   make check      逐个样例跑，与 expected/*.triples 及 expected-error/*.txt 比对，
#                   同时用四元式产物跑一遍全部样例
#   make quads      另一份文法：build-quads/target/debug/parser_demo（四元式）
#   make run-quads  同上，四元式产物
#   make clean      删掉 build/ 与 build-quads/
#
# ENGINE 指向仓库里已经构建好的生成器（默认 ../../build/bin/HareParse，
# 在 Git Bash / MSYS2 下会自动补 .exe；也可以传 ENGINE=.../HareParse.exe）。
# 本工程只针对 Rust 产物（--lang rust），不改生成器本身。
# 仓库根的 HareParse.exe 带低完整性标签，写不进 project/ 下的普通目录，
# 所以先复制到本工程 build/ 里再调用（新文件继承普通标签，且 build/ 被忽略）。

ENGINE       ?= ../../build/bin/HareParse
GRAMMAR      := pl0.gram
QUAD_GRAMMAR := pl0_quads.gram
GEN_DIR      := build
QUAD_DIR     := build-quads

ifeq ($(OS),Windows_NT)
  BIN_EXT := .exe
  # 沙箱下 Rust 进程不能写系统临时目录，cargo 一律用工作区 tmp。
  export TMP  := $(abspath ../../tmp)
  export TEMP := $(abspath ../../tmp)
else
  BIN_EXT :=
endif

DEMO      := $(GEN_DIR)/target/debug/parser_demo$(BIN_EXT)
QUAD_DEMO := $(QUAD_DIR)/target/debug/parser_demo$(BIN_EXT)

# Windows 上 make 找不到 sh：优先用 Git Bash / MSYS2 的 bash 跑 check.sh
ifeq ($(OS),Windows_NT)
  SH ?= $(firstword $(wildcard C:/PROGRA~1/Git/bin/bash.exe) \
                    $(wildcard C:/PROGRA~2/Git/bin/bash.exe) \
                    $(wildcard C:/msys64/usr/bin/bash.exe) sh)
else
  SH ?= sh
endif

.PHONY: all generate build quads run run-quads check clean

all: build

generate:
	mkdir -p $(GEN_DIR)
	cp -f "$(ENGINE)" "$(GEN_DIR)/HareParse$(BIN_EXT)"
	"$(GEN_DIR)/HareParse$(BIN_EXT)" --grammar-file $(GRAMMAR) --out-dir $(GEN_DIR) --lang rust

build: generate
	cargo build --manifest-path $(GEN_DIR)/Cargo.toml

quads:
	mkdir -p $(QUAD_DIR)
	cp -f "$(ENGINE)" "$(QUAD_DIR)/HareParse$(BIN_EXT)"
	"$(QUAD_DIR)/HareParse$(BIN_EXT)" --grammar-file $(QUAD_GRAMMAR) --out-dir $(QUAD_DIR) --lang rust
	cargo build --manifest-path $(QUAD_DIR)/Cargo.toml

run: build
	$(DEMO) samples/if_while.pl0

run-quads: quads
	$(QUAD_DEMO) samples/if_while.pl0

check: build quads
	DEMO="$(DEMO)" QUAD_DEMO="$(QUAD_DEMO)" $(SH) check.sh

clean:
	rm -rf $(GEN_DIR) $(QUAD_DIR)

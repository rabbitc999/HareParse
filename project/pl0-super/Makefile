# project/pl0-super/Makefile —— 生成 + 编译 + 自验（PL/0 超集 → 目标机汇编，Rust）
#
#   make            生成 Rust LALR(1) 前端并编译出 build/target/debug/parser_demo(.exe)
#   make grammar    只生成（调仓库里的 HareParse，--lang rust，不改生成器）
#   make lib        编译独立 Rust 工程（手写 LL(1) 前端 + 共享后端）
#   make run        跑 samples/array_sum.p0s 看输出
#   make stats      跑 samples/array_sum.p0s 并打印各趟简化次数
#   make asm        打印 samples/struct_ref.p0s 的目标机汇编
#   make check      逐个样例跑：正常样例比输出，错误样例比报错，再校验技术报告里的 Mermaid 图
#   make clean      删掉 build/
#
# 两套前端并存，共用同一套 Rust 后端（简化 / 代码生成 / 目标机）：
#   生成的那份（build/，来自 lalr1/pl0-super.gram，%tree + CST 遍历）——正式入口；
#   手写的那份（Cargo.toml + src/ + ll1/，递归下降预测分析）——参考实现。
# 仓库根的 HareParse.exe 带低完整性标签，写不进 project/ 下的普通目录，
# 所以先复制到本工程 build/ 里再调用（新文件继承普通标签，且 build/ 被忽略）。

ENGINE  ?= ../../build/bin/HareParse
GRAMMAR := lalr1/pl0-super.gram
GEN_DIR := build
LIB_DIR := build/lib-target
DIAG_DIR := build/diagrams-target

ifeq ($(OS),Windows_NT)
  BIN_EXT := .exe
  ENGINE_FILE := $(if $(wildcard $(ENGINE)),$(ENGINE),$(ENGINE).exe)
else
  BIN_EXT :=
  ENGINE_FILE := $(ENGINE)
endif

# 沙箱下 Rust 进程不能写系统临时目录，cargo 一律用工作区 tmp。
export TMP  := $(abspath ../../tmp)
export TEMP := $(abspath ../../tmp)

DEMO     := $(GEN_DIR)/target/debug/parser_demo$(BIN_EXT)
LIB_DEMO := $(LIB_DIR)/debug/pl0-super$(BIN_EXT)

# Windows 上 make 找不到 sh：优先用 Git Bash / MSYS2 的 bash 跑 check.sh
ifeq ($(OS),Windows_NT)
  SH ?= $(firstword $(wildcard C:/PROGRA~1/Git/bin/bash.exe) \
                    $(wildcard C:/PROGRA~2/Git/bin/bash.exe) \
                    $(wildcard C:/msys64/usr/bin/bash.exe) sh)
else
  SH ?= sh
endif

.PHONY: all grammar build lib run stats asm check clean

all: build

grammar:
	mkdir -p $(GEN_DIR)
	cp -f "$(ENGINE_FILE)" "$(GEN_DIR)/HareParse$(BIN_EXT)"
	"$(GEN_DIR)/HareParse$(BIN_EXT)" --grammar-file $(GRAMMAR) --out-dir $(GEN_DIR) --lang rust

build: grammar
	cargo build --manifest-path $(GEN_DIR)/Cargo.toml

lib:
	cargo build --manifest-path Cargo.toml --target-dir $(LIB_DIR)

run: build
	$(DEMO) samples/array_sum.p0s

stats: build
	$(DEMO) --stats samples/array_sum.p0s

asm: build
	$(DEMO) --asm samples/struct_ref.p0s

check: build
	DEMO="$(DEMO)" $(SH) check.sh
	cargo run --manifest-path tools/gen_diagrams/Cargo.toml --target-dir $(DIAG_DIR) -- --check

clean:
	rm -rf $(GEN_DIR)

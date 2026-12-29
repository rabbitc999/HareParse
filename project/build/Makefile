# project/build/Makefile —— PL/0 → 三元式（Rust，零外部依赖）
#
# 本目录的 src/ 与 Cargo.toml 由仓库生成器对 ../pl0-ir/pl0.gram 执行
# --lang rust 生成，入口语义与旧版一致：接受一个 PL/0 源文件参数，成功打印
# 三元式，出错按既有格式报错并返回非零退出码。
#
#   make            在 build/ 内复制一份 HareParse.exe 并调用生成 + cargo build
#   make generate   只重新生成 Rust 产物
#   make run        用 ../pl0-ir/samples/if_while.pl0 跑一遍
#   make check      用 ../pl0-ir 的样例与期望输出做全量校验
#   make clean      删除 cargo 编译产物

ENGINE  ?= ../../build/bin/HareParse.exe
GRAMMAR := ../pl0-ir/pl0.gram

ifeq ($(OS),Windows_NT)
  BIN_EXT := .exe
  # 沙箱下 Rust 进程不能写系统临时目录，cargo 一律用工作区 tmp。
  export TMP  := $(abspath ../../tmp)
  export TEMP := $(abspath ../../tmp)
else
  BIN_EXT :=
endif

TARGET := target/debug/parser_demo$(BIN_EXT)

ifeq ($(OS),Windows_NT)
  SH ?= $(firstword $(wildcard C:/PROGRA~1/Git/bin/bash.exe) \
                    $(wildcard C:/PROGRA~2/Git/bin/bash.exe) \
                    $(wildcard C:/msys64/usr/bin/bash.exe) sh)
else
  SH ?= sh
endif

.PHONY: all generate build run check clean

all: build

generate:
	cp -f "$(ENGINE)" "HareParse$(BIN_EXT)"
	"./HareParse$(BIN_EXT)" --grammar-file $(GRAMMAR) --out-dir . --lang rust

build: generate
	cargo build --manifest-path Cargo.toml

run: build
	$(TARGET) ../pl0-ir/samples/if_while.pl0

check: build
	DEMO="$(TARGET)" QUAD_DEMO="__none__" \
	SAMPLES="../pl0-ir/samples" EXPECTED="../pl0-ir/expected" \
	ERROR_SAMPLES="../pl0-ir/samples-error" EXPECTED_ERROR="../pl0-ir/expected-error" \
	$(SH) ../pl0-ir/check.sh

clean:
	rm -rf target

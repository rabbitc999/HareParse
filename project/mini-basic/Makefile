# project/mini-basic/Makefile —— 生成 + 编译 + 自验（Mini-BASIC → 栈式字节码）
#
#   make            生成 Rust 产物并编译出 build/parser_demo(.exe)
#   make generate   只生成（调仓库里的 HareParse，不改生成器）
#   make run        跑 samples/while.bas 看输出
#   make check      逐个样例跑：正常样例比 stdout，错误样例比报错首行
#   make dump       带 MINI_BASIC_DUMP=1 跑 samples/nested.bas（打印字节码）
#   make clean      删掉 build/
#
# ENGINE 指向仓库里已经构建好的生成器（默认 ../../build/bin/HareParse，
# 在 Git Bash / MSYS2 下会自动补 .exe；也可以传 ENGINE=.../HareParse.exe）。
# 本工程只针对 Rust 产物（--lang rust），不改生成器本身。

ENGINE  ?= ../../build/bin/HareParse
GRAMMAR := mini_basic.gram
GEN_DIR := build

ifeq ($(OS),Windows_NT)
  DEMO := $(GEN_DIR)/target/debug/parser_demo.exe
  ENGINE_FILE := $(if $(wildcard $(ENGINE)),$(ENGINE),$(ENGINE).exe)
else
  DEMO := $(GEN_DIR)/target/debug/parser_demo
  ENGINE_FILE := $(ENGINE)
endif

# Windows 上 cargo 需要把 TMP / TEMP 指到工作区内的可写目录
ifndef TMP
  ifeq ($(OS),Windows_NT)
    TMP := $(shell cygpath -w "$(abspath ../../tmp)" 2>/dev/null)
  else
    TMP := $(abspath ../../tmp)
  endif
endif
ifndef TEMP
  TEMP := $(TMP)
endif
export TMP
export TEMP

# Windows 上 make 找不到 sh：优先用 Git Bash / MSYS2 的 bash 跑 check.sh
ifeq ($(OS),Windows_NT)
  SH ?= $(firstword $(wildcard C:/PROGRA~1/Git/bin/bash.exe) \
                    $(wildcard C:/PROGRA~2/Git/bin/bash.exe) \
                    $(wildcard C:/msys64/usr/bin/bash.exe) sh)
else
  SH ?= sh
endif

.PHONY: all generate build run check dump clean

all: build

generate:
	mkdir -p $(GEN_DIR)
	cp -f "$(ENGINE_FILE)" "$(GEN_DIR)/HareParse.exe"
	"$(GEN_DIR)/HareParse.exe" --grammar-file $(GRAMMAR) --out-dir $(GEN_DIR) --lang rust

build: generate
	cargo build --manifest-path $(GEN_DIR)/Cargo.toml

run: build
	$(DEMO) samples/while.bas

check: build
	DEMO="$(DEMO)" $(SH) check.sh

dump: build
	MINI_BASIC_DUMP=1 $(DEMO) samples/nested.bas

clean:
	rm -rf $(GEN_DIR)

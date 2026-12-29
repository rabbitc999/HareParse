# project/protocol-dsl/Makefile —— 生成 + 编译 + 自验（二进制协议 DSL，Rust 实现）
#
#   make            生成 Rust 解析器、编译协议编译器并生成 telemetry 多目标产物
#   make generate   只生成解析器与 telemetry 多目标产物（--lang rust）
#   make native     构建原生 Rust DSL 编译器（build/protocol-dsl-rust(.exe)）
#   make run        用编译器处理 examples/telemetry.pdl 并打印产物路径
#   make check      全量校验：产物生成、native 编解码、三档 codec 往返与诊断
#   make clean      删除 build/
#
# 生成器只使用 HareParse 的 --lang rust 目标；templates/ 里的 Python / C++17 /
# C99 / Rust / Markdown / Mermaid 模板是 DSL 产物骨架，保持原样。

ENGINE  ?= ../../build/bin/HareParse
CARGO   ?= cargo
RUSTC   ?= rustc
CARGO_FLAGS ?=
GRAMMAR := protocol.gram
SYNTAX_GRAMMAR := protocol_syntax.gram

BUILD_DIR := build
GENERATED_DIR := $(BUILD_DIR)/generated
RUST_PARSER_DIR := $(BUILD_DIR)/native-rust-parser

ifeq ($(OS),Windows_NT)
  EXE := .exe
  ENGINE_FILE := $(if $(wildcard $(ENGINE)),$(ENGINE),$(ENGINE).exe)
  GENERATED_BIN := $(BUILD_DIR)/target/debug/parser_demo.exe
  NATIVE_BIN := $(RUST_PARSER_DIR)/target/debug/parser_demo.exe
else
  EXE :=
  ENGINE_FILE := $(ENGINE)
  GENERATED_BIN := $(BUILD_DIR)/target/debug/parser_demo
  NATIVE_BIN := $(RUST_PARSER_DIR)/target/debug/parser_demo
endif

CLI := $(BUILD_DIR)/protocol-dsl$(EXE)
RUST_NATIVE := $(BUILD_DIR)/protocol-dsl-rust$(EXE)
CHECK_BIN := $(BUILD_DIR)/check_protocol_dsl$(EXE)

# Windows 沙箱下 cargo 需要把 TMP / TEMP 指到工作区内的可写目录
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

.PHONY: all generate native native-rust run check clean

all: generate

generate:
	mkdir -p $(BUILD_DIR)
	cp -f "$(ENGINE_FILE)" "$(BUILD_DIR)/HareParse.exe"
	"$(BUILD_DIR)/HareParse.exe" --grammar-file $(GRAMMAR) --out-dir $(BUILD_DIR) --lang rust
	$(CARGO) build $(CARGO_FLAGS) --manifest-path $(BUILD_DIR)/Cargo.toml
	cp -f "$(GENERATED_BIN)" "$(CLI)"
	"$(CLI)" examples/telemetry.pdl --out-dir $(GENERATED_DIR) --target all

native: native-rust

native-rust:
	mkdir -p $(RUST_PARSER_DIR)
	cp -f "$(ENGINE_FILE)" "$(RUST_PARSER_DIR)/HareParse.exe"
	"$(RUST_PARSER_DIR)/HareParse.exe" --grammar-file $(SYNTAX_GRAMMAR) --out-dir $(RUST_PARSER_DIR) --lang rust
	cp -f native/rust/main.rs "$(RUST_PARSER_DIR)/src/main.rs"
	mkdir -p "$(RUST_PARSER_DIR)/templates"
	cp -f templates/rust_module.rs.tmpl "$(RUST_PARSER_DIR)/templates/rust_module.rs.tmpl"
	$(CARGO) build $(CARGO_FLAGS) --manifest-path $(RUST_PARSER_DIR)/Cargo.toml
	cp -f "$(NATIVE_BIN)" "$(RUST_NATIVE)"

run: generate
	"$(CLI)" examples/telemetry.pdl --out-dir $(GENERATED_DIR) --target all

check: generate native
	$(RUSTC) --edition=2021 tests/check.rs -o "$(CHECK_BIN)"
	$(CHECK_BIN)

clean:
	rm -rf "$(BUILD_DIR)"

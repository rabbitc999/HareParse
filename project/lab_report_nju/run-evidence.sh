#!/bin/sh
# project/lab_report_nju/run-evidence.sh —— 用 Rust 证据程序复现实验报告主要证据
#
# 用法：sh project/lab_report_nju/run-evidence.sh
# 等价于直接运行 tools/evidence 这个 Rust 程序，生成物位于 tmp/nju_lab/。

set -eu

HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
export TMP="$ROOT/tmp"
export TEMP="$ROOT/tmp"
mkdir -p "$TMP"

cargo run --quiet --manifest-path "$HERE/tools/evidence/Cargo.toml"

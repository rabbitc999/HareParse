#!/bin/sh
# ci/run.sh - 仓库门禁（GitHub Actions 与本地都用这一个脚本）。
#
# Rust 版的门禁就是 cargo 三件事：编译、测试、（可选）clippy。
# 不再有 CMake / Make / VS Code 打包步骤——扩展的内嵌二进制由发布流程单独做。
#
#   sh ci/run.sh              编译 + 全量测试
#   sh ci/run.sh --lint       上面两项 + clippy
#
# 需要：cargo（rustup 装的稳定版即可）、python3（tools/ 下的生成脚本会用，
# 但门禁本身不跑它们）。

set -eu

root=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd -P)/..
cd "$root" || exit 1

lint=0
for arg in "$@"; do
    case "$arg" in
    --lint) lint=1 ;;
    -h | --help)
        echo "用法：sh ci/run.sh [--lint]"
        exit 0
        ;;
    *)
        echo "未知参数：$arg" >&2
        exit 2
        ;;
    esac
done

echo "== cargo build --release =="
cargo build --release

echo "== cargo test =="
cargo test

if [ "$lint" = 1 ]; then
    echo "== cargo clippy =="
    cargo clippy --all-targets
fi

echo "门禁通过。"

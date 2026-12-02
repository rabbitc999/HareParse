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

# 语言服务器内嵌在生成器里，所以这一段的冒烟测试要真的把 `HareParse lsp` 拉起来：
# 单元测试覆盖模型与协议分派，这里覆盖「进程 + Content-Length 帧 + 退出码」。
#
# Windows 上 `python3` 常常只是个「去商店装 Python」的转发器，退出码不一定非零，
# 所以这里真的执行一段代码来判断解释器可用，而不是 `command -v`。
python=""
for candidate in python3 python; do
    if "$candidate" -c "import sys" >/dev/null 2>&1; then
        python="$candidate"
        break
    fi
done

if [ -n "$python" ]; then
    echo "== HareParse lsp 冒烟（$python）=="
    bin=target/release/HareParse
    [ -f "$bin.exe" ] && bin="$bin.exe"
    "$python" library/lsp/examples/client.py "$bin" library/lsp/examples/sample.gram \
        --subcommand lsp
    "$python" library/lsp/examples/client.py "$bin" library/lsp/examples/sample_broken.gram \
        --subcommand lsp --expect-errors
else
    echo "== HareParse lsp 冒烟：跳过（找不到能用的 python3 / python）=="
fi

if [ "$lint" = 1 ]; then
    echo "== cargo clippy =="
    cargo clippy --all-targets
fi

echo "门禁通过。"

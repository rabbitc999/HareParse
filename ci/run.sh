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

# Windows 运行器上 Python 的 stdout 默认可能是 cp1252，打印中文诊断会触发
# UnicodeEncodeError；统一按 UTF-8 输出，保证本地与 CI 行为一致。
if [ -z "${PYTHONIOENCODING:-}" ]; then
    PYTHONIOENCODING=utf-8
    export PYTHONIOENCODING
fi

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

# VS Code 扩展侧的四条回归（清单、语言服务与生成预览、扩展集成、增量工作流与
# 安全重命名）。它们在 v1.5.0 之前那版门禁里是独立步骤，换 Rust 时代只留下了 lsp
# 冒烟，这几条就漏掉了——插件与内嵌编译器是本仓库的对外门面，不能只靠手工跑。
# 它们只依赖 node 与生成器（编译器由 `src/serverLocator` 在 build/bin 与
# target/release 里自己找），没有平台专用假设。
node_bin=""
if command -v node >/dev/null 2>&1; then
    node_bin=node
fi

if [ -n "$node_bin" ]; then
    echo "== VS Code 扩展清单 =="
    "$node_bin" vscode/tools/check-manifest.js
    echo "== VS Code 语言服务与生成预览 =="
    "$node_bin" vscode/test/smoke.js
    echo "== VS Code 扩展集成 =="
    "$node_bin" vscode/test/extension-smoke.js
    echo "== VS Code 增量工作流、引用与安全重命名 =="
    "$node_bin" vscode/test/p0.js
else
    echo "== VS Code 扩展回归：跳过（找不到 node）=="
fi

if [ "$lint" = 1 ]; then
    echo "== cargo clippy =="
    cargo clippy --all-targets
fi

echo "门禁通过。"

#!/bin/sh
# build.sh - 仓库根目录的构建入口（Rust 版）。
#
# 只做一件事：调 cargo 编译，再把可执行文件复制到 build/bin/。
# vscode 扩展（vscode/tools/embed-compiler.js）、发布脚本与手工冒烟都从
# build/bin/ 取二进制，所以这一步必须落在固定位置。
#
#   sh build.sh                release 构建（默认）
#   sh build.sh debug          debug 构建
#   sh build.sh release -- <参数>  额外参数原样交给 cargo build
#
# 交叉编译 / 自定义 target 目录时直接自己调 cargo，本脚本不代管。

set -eu

root=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd -P) || exit 2

usage() {
    cat <<'EOF'
用法：
  sh build.sh                      release 构建，产物复制到 build/bin/
  sh build.sh debug                debug 构建，产物同样复制到 build/bin/
  sh build.sh <profile> -- <参数>  追加参数原样交给 cargo build

产物：
  build/bin/HareParse         Linux / macOS
  build/bin/HareParse.exe     Windows
EOF
}

profile=release
while [ $# -gt 0 ]; do
    case "$1" in
    -h | --help)
        usage
        exit 0
        ;;
    release | debug)
        profile=$1
        shift
        ;;
    --)
        shift
        break
        ;;
    *)
        echo "未知参数：$1（用 --help 查看用法）" >&2
        exit 2
        ;;
    esac
done

if ! command -v cargo >/dev/null 2>&1; then
    echo "找不到 cargo，请先安装 Rust 工具链（https://rustup.rs）。" >&2
    exit 1
fi

cargo_args=
if [ "$profile" = "release" ]; then
    cargo_args=--release
fi

echo "== cargo build（$profile）=="
# shellcheck disable=SC2086 # cargo_args 只会是单个 --release，故意不加引号
cargo build --manifest-path "$root/Cargo.toml" $cargo_args "$@"

bin="$root/target/$profile/HareParse"
if [ -f "$bin.exe" ]; then
    bin="$bin.exe"
elif [ ! -f "$bin" ]; then
    echo "构建结束但找不到可执行文件：$bin" >&2
    exit 1
fi

mkdir -p "$root/build/bin"
cp -f "$bin" "$root/build/bin/"
echo "== 产物：${bin#"$root"/} → build/bin/$(basename "$bin") =="

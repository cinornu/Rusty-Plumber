#!/bin/sh
set -eu

usage() {
    echo "사용법: sh scripts/build.sh test|release"
    echo "자가 검사 제외 릴리스: RP_NO_SELF_TEST=1 sh scripts/build.sh release"
}

if [ "$#" -ne 1 ]; then
    usage >&2
    exit 2
fi
case "$1" in
    test|release) ;;
    -h|--help) usage; exit 0 ;;
    *) usage >&2; exit 2 ;;
esac

cd "$(dirname "$0")/.."
if [ -x .local-tools/cargo/bin/cargo ]; then
    export CARGO_HOME="$PWD/.local-tools/cargo"
    export RUSTUP_HOME="$PWD/.local-tools/rustup"
    export PATH="$CARGO_HOME/bin:$PATH"
fi
export QMAKE="${QMAKE:-qmake6}"

if [ "$1" = test ]; then
    exec cargo build --locked --bins --tests
fi

target=${CARGO_BUILD_TARGET:-$(rustc -vV | sed -n 's/^host: //p')}
case "$target" in
    x86_64-unknown-linux-gnu|x86_64-pc-windows-msvc) ;;
    *) echo "지원하지 않는 릴리스 빌드 대상입니다. $target" >&2; exit 2 ;;
esac
set -- --locked --release
if [ "${RP_NO_SELF_TEST:-}" = 1 ]; then
    set -- "$@" --no-default-features
fi
exec cargo build "$@"

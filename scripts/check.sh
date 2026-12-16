#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
if [ -x .local-tools/cargo/bin/cargo ]; then
    export CARGO_HOME="$PWD/.local-tools/cargo"
    export RUSTUP_HOME="$PWD/.local-tools/rustup"
    export PATH="$CARGO_HOME/bin:$PATH"
fi
export QMAKE="${QMAKE:-qmake6}"
case "${1:-check}" in
    run) shift; exec cargo run --locked -- "$@" ;;
    sftp) exec cargo test --locked local_sftp -- --ignored ;;
    openssh) exec cargo test --locked local_openssh -- --ignored ;;
    fish) exec cargo test --locked local_fish -- --ignored ;;
    loopback) exec cargo test --locked local_ssh -- --ignored ;;
    check) ;;
    *) echo "Usage: sh scripts/check.sh [check|loopback|sftp|openssh|fish|run [--cpu]]" >&2; exit 2 ;;
esac
cargo fmt --check
cargo test --locked
QT_QPA_PLATFORM=offscreen cargo run --locked -- --self-test

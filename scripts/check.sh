#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
if [ -x .local-tools/cargo/bin/cargo ]; then
    export CARGO_HOME="$PWD/.local-tools/cargo"
    export RUSTUP_HOME="$PWD/.local-tools/rustup"
    export PATH="$CARGO_HOME/bin:$PATH"
fi
export QMAKE="${QMAKE:-qmake6}"

run_ignored_test() {
    test_name=$1
    output=$(cargo test --locked --bin rusty-plumber "$test_name" -- --ignored --exact --format pretty) || {
        status=$?
        printf '%s\n' "$output"
        exit "$status"
    }
    printf '%s\n' "$output"
    if ! printf '%s\n' "$output" | grep -Fxq "test $test_name ... ok" ||
       ! printf '%s\n' "$output" | grep -q '^test result: ok\. 1 passed; 0 failed;'; then
        echo "통합 검사 한 건의 성공을 확인하지 못했습니다. $test_name" >&2
        exit 1
    fi
    exit 0
}

case "${1:-check}" in
    run) shift; exec cargo run --locked -- "$@" ;;
    sftp) run_ignored_test "files::local_sftp" ;;
    openssh) run_ignored_test "ssh::openssh::local_openssh" ;;
    fish) run_ignored_test "monitor::local_fish" ;;
    loopback) run_ignored_test "session::tests::local_ssh" ;;
    check) ;;
    *) echo "Usage: sh scripts/check.sh [check|loopback|sftp|openssh|fish|run [--cpu]]" >&2; exit 2 ;;
esac
cargo fmt --check
cargo test --locked
QT_QPA_PLATFORM=offscreen cargo run --locked -- --self-test

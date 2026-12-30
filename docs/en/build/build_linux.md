<p align="center">
  <strong>English</strong> · <a href="../../kr/build/build_linux.md">한국어</a>
</p>

# Building on Linux (x86-64 GNU/Linux)

Exact Rust dependency versions are pinned in [Cargo.lock](../../../Cargo.lock).

## Prerequisites

- **Target**: `x86_64-unknown-linux-gnu` (glibc; musl/Alpine is not supported)
- **Rust**: Stable toolchain supporting **Edition 2024** (`rustfmt` component recommended)
- **C++ / Linker**: GCC or Clang + `lld`
- **Qt**: **Qt 6.12.1** development libraries (`Core`, `Gui`, `Widgets`, `OpenGL`, `OpenGLWidgets`, `qmake6`)
- **Optional (integration tests)**: `openssh`, `fish`
- **Optional (notices / source archive)**: Python 3.10+ (standard library only)

### Example Setup (Arch / CachyOS)

```sh
sudo pacman -S --needed base-devel qt6-base lld rustup
rustup toolchain install stable --component rustfmt
```

If `qmake6` is installed in a non-default location, set `QMAKE=/path/to/qmake6` before running the scripts.

## Build & Verify

```sh
sh scripts/build.sh release   # target/release/rusty-plumber
sh scripts/build.sh test      # target/debug/rusty-plumber + test binaries
sh scripts/check.sh           # rustfmt + Rust unit tests + Qt offscreen self-test
```

Verify the release binary directly:

```sh
target/release/rusty-plumber --verify-install
QT_QPA_PLATFORM=offscreen target/release/rusty-plumber --self-test
```

### Optional Integration Tests

Requires `openssh` and `fish`:

```sh
sh scripts/check.sh loopback
sh scripts/check.sh sftp
sh scripts/check.sh openssh
sh scripts/check.sh fish
```

## Third-Party Notices & Source Archive

Requires Python 3.10+ and Cargo:

```sh
python3 scripts/notices.py --check    # verify Cargo.lock against assets/licenses/rust-notices.txt
python3 scripts/notices.py            # regenerate bundled Cargo notices after dependency updates
python3 scripts/notices.py --archive  # create offline source tarball with vendored Cargo crates
```

## GitHub Actions Workflows

- [linux.yml](../../../.github/workflows/linux.yml): Linux x86-64 build, verification tests, and `.tar.gz` packaging
- [release.yml](../../../.github/workflows/release.yml): manual release (`workflow_dispatch`) — builds Linux/Windows archives, `.sha256` checksums, and signed update manifest

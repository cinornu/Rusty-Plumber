<p align="center">
  <strong>English</strong> · <a href="../../kr/build/build_windows.md">한국어</a>
</p>

# Building on Windows (x86-64 MSVC)

Exact Rust dependency versions are pinned in [Cargo.lock](../../../Cargo.lock).

## Prerequisites

- **Target**: `x86_64-pc-windows-msvc`
- **Compiler & SDK**: Visual Studio Build Tools 2022 (MSVC v143 x64 + Windows SDK, with `rc.exe` on `PATH`)
- **Rust**: Rustup with `stable-x86_64-pc-windows-msvc` (Edition 2024)
- **Shell**: PowerShell 7 (`pwsh`)
- **Qt 6.12.1**:
  - For **dynamic builds**: Qt 6.12.1 MSVC 2022 64-bit desktop kit (`qmake.exe` + `windeployqt.exe`)
  - For **static 0-DLL builds** (`/MT` default, `/MD` fallback): CMake, Ninja, and Python 3 (built once via `scripts/Test-StaticQt.ps1`)

Run all commands below in **x64 Native Tools Command Prompt for VS 2022** (CMD). In PowerShell 7, replace `set "QMAKE=..."` with `$env:QMAKE = "..."`.

## Dynamic Qt 6.12.1 Portable ZIP Build

```bat
set "QMAKE=C:\Qt\6.12.1\msvc2022_64\bin\qmake.exe"
pwsh -NoProfile -File scripts\build-windows.ps1 release
```

For debug/test builds:

```bat
pwsh -NoProfile -File scripts\build-windows.ps1 test
```

## Static Qt 6.12.1 + `/MT` 0-DLL Portable ZIP Build

The default Windows release uses a static Qt 6.12.1 kit linked with static CRT (`/MT`), producing a standalone `rusty-plumber.exe` with no VC++ or Qt DLL runtime requirements.

1. Build the static Qt 6.12.1 kit once:

```bat
pwsh -NoProfile -File scripts\Test-StaticQt.ps1 -BuildQt -MinimalQt -StaticCrt -AcceptQtLicense -BuildOnly
```

2. Build and package Rusty Plumber as a Portable ZIP:

```bat
pwsh -NoProfile -File scripts\Invoke-WindowsBuild.ps1 release -StaticQt -StaticCrt
```

> To build with dynamic CRT (`/MD` fallback, requires VC++ runtime), omit `-StaticCrt`.

## Third-Party Notices & Source Archive

Requires Python 3.10+ and Cargo:

```bat
python scripts\notices.py --check    :: verify Cargo.lock against assets\licenses\rust-notices.txt
python scripts\notices.py            :: regenerate bundled Cargo notices after dependency updates
python scripts\notices.py --archive  :: create offline source tarball with vendored Cargo crates
```

## GitHub Actions Workflows

- [qt-static-cache.yml](../../../.github/workflows/qt-static-cache.yml): builds and maintains the weekly Windows static Qt 6.12.1 kit cache (`/MT` default, `/MD` fallback)
- [windows.yml](../../../.github/workflows/windows.yml): manual Windows x64 verification build (`static` / `dynamic`)
- [release.yml](../../../.github/workflows/release.yml): manual release (`workflow_dispatch`) — Windows/Linux archives, `.sha256` checksums, and signed update manifest

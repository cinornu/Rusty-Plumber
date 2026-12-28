<p align="center">
  <strong>English</strong> · <a href="docs/README.ko.md">한국어</a>
</p>

<p align="center">
  <img src="assets/rusty-plumber.png" alt="Rusty Plumber" width="112" />
</p>

<h1 align="center">Rusty Plumber</h1>

<p align="center">
  A lightweight SSH · SFTP client built with Rust and Qt 6 Widgets.<br />
  Clear input &amp; transfer targets across multiple servers, with full output preserved even after disconnect.
</p>

<p align="center">
  <a href="https://github.com/cinornu/Rusty-Plumber/releases"><img src="https://img.shields.io/badge/download-v0.1.1-e86a17?style=flat&labelColor=2b2d30" alt="download v0.1.1" /></a>
  <a href="https://github.com/cinornu/Rusty-Plumber/releases"><img src="https://img.shields.io/badge/Windows-x64-4f5259?style=flat&labelColor=2b2d30" alt="Windows x64" /></a>
  <a href="https://github.com/cinornu/Rusty-Plumber/releases"><img src="https://img.shields.io/badge/Linux-x86--64-4f5259?style=flat&labelColor=2b2d30" alt="Linux x86-64" /></a>
  <br />
  <img src="https://img.shields.io/badge/Rust-Edition%202024-4f5259?style=flat&labelColor=2b2d30" alt="Rust Edition 2024" />
  <img src="https://img.shields.io/badge/Qt-6.12.1-4f5259?style=flat&labelColor=2b2d30" alt="Qt 6.12.1" />
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0--only-4f5259?style=flat&labelColor=2b2d30" alt="license GPL-3.0-only" /></a>
</p>

<p align="center">
  <a href="docs/README.ko.md">한국어 문서</a> ·
  <a href="docs/AI_API.md">AI API · MCP</a> ·
  <a href="docs/THIRD_PARTY.md">Third-Party Notices</a> ·
  <a href="docs/ICON.md">Icon Notes</a> ·
  <a href="LICENSE">GPL-3.0-only</a>
</p>

---

## Key Features

- **Multi-Session · Split Panes · Detached Windows**: Move tabs across split panes and standalone windows while keeping SSH connections and scrollback intact, with strict input-target isolation.
- **Safe SSH · SFTP**: Rust core (`russh` + `russh-sftp` + `alacritty_terminal`) with pre-auth host key verification, password & private-key sign-in, multiline paste target preview, and a dedicated SFTP panel supporting multi-file and recursive folder drag-and-drop.
- **Post-Disconnect Output & Search**: Disconnected tabs remain readable with in-session search, keyword highlighting, manual UTF-8 export, optional continuous logging, and encrypted recent-output recovery.
- **Encrypted Credential Vault**: Opt-in Argon2id + AES-256-GCM encryption (`accounts.rpv`) with manual, idle, and screen-lock protection.
- **Lightweight Rendering & Built-In Fonts**: CPU software rendering (`QWidget` + `QPainter`) with a 60 FPS cap by default, optional OpenGL acceleration with automatic CPU fallback, and built-in `Yeomil Mono`, `Pretendard Variable`, and `Nerd Fonts Symbols Only`.
- **Read-Only AI · MCP Sharing (Off by Default)**: Only explicitly user-approved, one-time terminal output snapshots are exposed via the local API or `rusty-plumber --mcp` bridge.

---

## Download & Run

Download the release archive and its `.sha256` checksum from [GitHub Releases](https://github.com/cinornu/Rusty-Plumber/releases).

| Platform | Archive | Runtime Requirements |
|---|---|---|
| **Windows x64** | `rusty-plumber-<version>-windows-x64-portable.zip` | **None** (default `/MT` static Qt 6.12.1 + static CRT 0-DLL build; `/MD` fallback requires VC++ runtime) |
| **Linux x86-64** | `rusty-plumber-<version>-linux-x64.tar.gz` | glibc, Qt 6.12.1 (Qt 6.10+ `Core`, `Gui`, `Widgets`, `OpenGL`, `OpenGLWidgets`) |

### Verify Checksums

```sh
# Linux
sha256sum -c rusty-plumber-v0.1.1-linux-x64.tar.gz.sha256
```

```powershell
# Windows (PowerShell)
Get-FileHash .\rusty-plumber-v0.1.1-windows-x64-portable.zip -Algorithm SHA256
Get-Content .\rusty-plumber-v0.1.1-windows-x64-portable.zip.sha256
```

### Portable Data Layout

Extract the archive and run `rusty-plumber.exe` (Windows) or `./rusty-plumber` (Linux).

- Settings and data are stored beside the executable under `userdata/` (`userdata/settings.toml`, `userdata/data/`, and `userdata/logs/` only when continuous logging is enabled).
- Pass `--data-dir <path>` to use a custom data directory.
- Do not place the portable folder inside read-only locations such as Windows `Program Files`; the app intentionally does not fall back to `AppData`.

---

## Build from Source

Exact Rust dependency versions are pinned in [Cargo.lock](Cargo.lock). You need a Rust toolchain (Edition 2024), a C++ compiler, and Qt 6.12.1 development libraries.

### Linux (x86-64 GNU/Linux)

Example prerequisites on Arch / CachyOS:

```sh
sudo pacman -S --needed base-devel qt6-base lld rustup
rustup toolchain install stable --component rustfmt
```

Build and test:

```sh
sh scripts/build.sh release   # target/release/rusty-plumber
sh scripts/build.sh test      # target/debug/rusty-plumber + test binaries
sh scripts/check.sh           # rustfmt + Rust unit tests + Qt offscreen self-test
```

Optional integration tests (requires `openssh`, `fish`):

```sh
sh scripts/check.sh loopback
sh scripts/check.sh sftp
sh scripts/check.sh openssh
sh scripts/check.sh fish
```

### Windows (x86-64 MSVC)

Prerequisites: Visual Studio Build Tools 2022 (MSVC v143 x64 + Windows SDK), Rustup (`stable-x86_64-pc-windows-msvc`), PowerShell 7, and Qt 6.12.1 MSVC 2022 64-bit kit (plus CMake, Ninja, Python 3 for static Qt builds).

Run in **x64 Native Tools Command Prompt for VS 2022** (CMD; in PowerShell 7, replace `set "QMAKE=..."` with `$env:QMAKE = "..."`):

```bat
:: Dynamic Qt 6.12.1 Portable ZIP build
set "QMAKE=C:\Qt\6.12.1\msvc2022_64\bin\qmake.exe"
pwsh -NoProfile -File scripts\build-windows.ps1 release

:: Static Qt 6.12.1 + /MT 0-DLL Portable ZIP build (one-time kit build, then package)
pwsh -NoProfile -File scripts\Test-StaticQt.ps1 -BuildQt -MinimalQt -StaticCrt -AcceptQtLicense -BuildOnly
pwsh -NoProfile -File scripts\Invoke-WindowsBuild.ps1 release -StaticQt -StaticCrt
```

### Third-Party Notices & Source Archive

Requires Python 3.10+ standard library and Cargo:

```sh
python3 scripts/notices.py --check    # verify Cargo.lock against assets/licenses/rust-notices.txt
python3 scripts/notices.py            # regenerate bundled Cargo notices after dependency updates
python3 scripts/notices.py --archive  # create offline source tarball with vendored Cargo crates
```

### GitHub Actions Workflows

- [qt-static-cache.yml](.github/workflows/qt-static-cache.yml): builds and maintains the weekly Windows static Qt 6.12.1 kit cache (`/MT` default, `/MD` fallback)
- [windows.yml](.github/workflows/windows.yml): manual Windows x64 verification build (`static` / `dynamic`)
- [linux.yml](.github/workflows/linux.yml): Linux x86-64 build, test, and packaging
- [release.yml](.github/workflows/release.yml): manual release (`workflow_dispatch`) — Windows/Linux archives, `.sha256` checksums, and signed update manifest

---

## Documentation

| Document | Description |
|---|---|
| [docs/README.ko.md](docs/README.ko.md) | Korean README (한국어 안내) |
| [docs/AI_API.md](docs/AI_API.md) | Read-only terminal output API & MCP (`--mcp`) protocol guide |
| [docs/THIRD_PARTY.md](docs/THIRD_PARTY.md) | Rust crates, Qt 6.12.1, bundled fonts, and third-party license notices |
| [docs/ICON.md](docs/ICON.md) | Application icon provenance and generation notes |

> A dedicated user tutorial will be added separately.

---

## License

Rusty Plumber source code is licensed under the **[GNU General Public License v3.0 only (GPL-3.0-only)](LICENSE)**.

- **Third-Party Notices**: Full dependency notices and license texts are available in [docs/THIRD_PARTY.md](docs/THIRD_PARTY.md) and inside the app under **Help → About Rusty Plumber → Licenses**.
- **Qt 6.12.1 Corresponding Source (GPL-3.0-only §6(d))**: The exact Qt 6.12.1 corresponding source archives (`qtbase-everywhere-src-6.12.1.tar.xz`, `qttranslations-everywhere-src-6.12.1.tar.xz`, `qt-static-build-info.txt`) used for static Windows builds are permanently hosted in this repository at **[`qt-6.12.1-sources`](https://github.com/cinornu/Rusty-Plumber/releases/tag/qt-6.12.1-sources)**.
- **Separate Licenses for Bundled Fonts**: The unmodified font files bundled as separate works — `Yeomil Mono 1.1.2` ([SIL OFL 1.1](assets/licenses/YeomilMono-OFL.txt)), `Pretendard Variable 1.3.9` ([SIL OFL 1.1](assets/licenses/Pretendard-OFL.txt)), and `Nerd Fonts Symbols Only 3.5.1` ([MIT & upstream icon licenses](assets/licenses/NerdFontsSymbolsOnly.txt)) — remain governed by their own respective licenses.

<p align="center">
  <strong>English</strong> · <a href="docs/README.ko.md">한국어</a>
</p>

<p align="center">
  <a href="https://github.com/cinornu/Rusty-Plumber/releases"><img src="https://img.shields.io/badge/download-v0.1.5-e86a17?style=flat&labelColor=2b2d30" alt="download v0.1.5" /></a>
  <a href="https://github.com/cinornu/Rusty-Plumber/releases"><img src="https://img.shields.io/badge/Windows-x64-4f5259?style=flat&labelColor=2b2d30" alt="Windows x64" /></a>
  <a href="https://github.com/cinornu/Rusty-Plumber/releases"><img src="https://img.shields.io/badge/Linux-x86--64-4f5259?style=flat&labelColor=2b2d30" alt="Linux x86-64" /></a>
  <br />
  <img src="https://img.shields.io/badge/Rust-Edition%202024-4f5259?style=flat&labelColor=2b2d30" alt="Rust Edition 2024" />
  <img src="https://img.shields.io/badge/Qt-6.12.1-4f5259?style=flat&labelColor=2b2d30" alt="Qt 6.12.1" />
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0--only-4f5259?style=flat&labelColor=2b2d30" alt="license GPL-3.0-only" /></a>
</p>

<p align="center">
  <img src="assets/rusty-plumber.png" alt="Rusty Plumber" width="112" />
</p>

<h1 align="center">Rusty Plumber</h1>

<p align="center">
  A lightweight, practical SSH client built with Rust and russh.
</p>

<p align="center">
  <a href="docs/en/AI_API.md">AI API · MCP</a> ·
  <a href="docs/THIRD_PARTY.md">Third-Party Notices</a> ·
  <a href="LICENSE">GPL-3.0-only</a>
</p>

---

## About Rusty Plumber

This project started from thinking, *"I wish there were a feature like this… I wish this bug didn't exist…"*<br />
I wrote the specification and designed the interface myself, and completed the code implementation with the help of AI (Codex, Antigravity, Qwen4).<br />
Rather than AI slop, I hope this helps smooth out real inconveniences and makes things a little more convenient for everyone.

I am a hardware engineer with only modest software knowledge, so I do not understand every aspect of programming completely. I plan to keep using it myself to fix bugs and rough edges, and if you have suggestions or improvements, please feel free to open an Issue.

---

## Key Features

<p align="center">
  <img src="assets/screenshot.png" alt="Rusty Plumber Screenshot" width="840" />
</p>

- **Multi-Session**: Detach session tabs into standalone windows or split panes while keeping connections stable across detach and reattach.
- **Rust-Based Libraries**: Minimizes memory leaks through safe memory management and maintains a modern, secure SSH + SFTP environment powered by `russh`.
- **Encrypted Personal Vault**: Supports automatic sign-in for remembered sessions. Credentials are stored safely with Argon2id + HKDF-SHA-512 + AES-256-GCM (256-bit quantum-resistant symmetric encryption) and can only be unlocked with your master password.
- **Session History Search & Preservation**: Search session text line by line, preserve output after disconnect, or record real-time continuous logs.
- **Lightweight Rendering**: Choose power-saving CPU software rendering (30–60 FPS) or OpenGL hardware rendering (up to 120 FPS) to fit your environment.
- **Read-Only MCP Sharing**: Includes a built-in MCP server so you can share session output read-only with local LLMs or model APIs. Provided under the name [AI API](docs/en/AI_API.md) (OFF by default).
- **Security**: Displays random-length decoy characters while typing so your password length cannot be guessed.
- **Cute ASCII Art Support**: Customize the home screen with your own ANSI/ASCII art.
- **Double-click the Home tab for a hidden surprise...**

---

## Download

Download the archive for your operating system from [GitHub Releases](https://github.com/cinornu/Rusty-Plumber/releases).
If file verification is needed, also download the corresponding `.sha256` file.

| Platform | Archive | Runtime Requirements |
|---|---|---|
| **Windows x64** | `rusty-plumber-<version>-windows-x64-portable.zip` | None |
| **Linux x86-64** | `rusty-plumber-<version>-linux-x64.tar.gz` | glibc, Qt 6.12.1 |

### Verify Checksums

```sh
# Linux
sha256sum -c rusty-plumber-v0.1.5-linux-x64.tar.gz.sha256
```

```powershell
# Windows (PowerShell)
Get-FileHash .\rusty-plumber-v0.1.5-windows-x64-portable.zip -Algorithm SHA256
Get-Content .\rusty-plumber-v0.1.5-windows-x64-portable.zip.sha256
```

---

## Run

Run `rusty-plumber.exe` (Windows) or `./rusty-plumber` (Linux).

- Settings and user data are stored in the `userdata` folder.
- To change the user data directory, run with `--data-dir <path>`.

---

## Build from Source

Rust dependency versions are pinned in [Cargo.lock](Cargo.lock).
You need a Rust toolchain (Edition 2024 support), a C++ compiler, and Qt 6.12.1 development tools.

For details, see [build_linux.md](docs/en/build/build_linux.md) and [build_windows.md](docs/en/build/build_windows.md) under `docs/en/build`.

---

## License

Rusty Plumber source code is licensed under the **[GNU General Public License v3.0 only (GPL-3.0-only)](LICENSE)**.

- **Third-Party Notices**: Full dependency notices and license texts are available in [docs/THIRD_PARTY.md](docs/THIRD_PARTY.md) and inside the app under **Help → About Rusty Plumber → Licenses**.
- **Qt 6.12.1 Corresponding Source (GPL-3.0-only §6(d))**: The exact Qt 6.12.1 corresponding source archives (`qtbase-everywhere-src-6.12.1.tar.xz`, `qttranslations-everywhere-src-6.12.1.tar.xz`, `qt-static-build-info.txt`) used for static Windows builds are permanently hosted in this repository at **[`qt-6.12.1-sources`](https://github.com/cinornu/Rusty-Plumber/releases/tag/qt-6.12.1-sources)**.
- **Separate Licenses for Bundled Fonts**: Bundled font files remain separate works governed by their own respective licenses — unmodified `Yeomil Mono 1.1.2` ([SIL OFL 1.1](assets/licenses/YeomilMono-OFL.txt)), `RP Sans` (a renamed SIL OFL 1.1 subset derived from `Pretendard Variable 1.3.9`, [SIL OFL 1.1](assets/licenses/Pretendard-OFL.txt)), and unmodified `Nerd Fonts Symbols Only 3.5.1` ([MIT & upstream icon licenses](assets/licenses/NerdFontsSymbolsOnly.txt)).

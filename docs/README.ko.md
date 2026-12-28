<p align="center">
  <a href="../README.md">English</a> · <strong>한국어</strong>
</p>

<p align="center">
  <img src="../assets/rusty-plumber.png" alt="Rusty Plumber" width="112" />
</p>

<h1 align="center">Rusty Plumber</h1>

<p align="center">
  여러 서버를 동시에 관리할 때 입력과 파일 전송의 대상이 명확하고,<br />
  연결이 끊겨도 기존 출력을 그대로 확인할 수 있는 경량 SSH · SFTP 클라이언트
</p>

<p align="center">
  <a href="https://github.com/cinornu/Rusty-Plumber/releases"><img src="https://img.shields.io/badge/download-v0.1.1-e86a17?style=flat&labelColor=2b2d30" alt="download v0.1.1" /></a>
  <a href="https://github.com/cinornu/Rusty-Plumber/releases"><img src="https://img.shields.io/badge/Windows-x64-4f5259?style=flat&labelColor=2b2d30" alt="Windows x64" /></a>
  <a href="https://github.com/cinornu/Rusty-Plumber/releases"><img src="https://img.shields.io/badge/Linux-x86--64-4f5259?style=flat&labelColor=2b2d30" alt="Linux x86-64" /></a>
  <br />
  <img src="https://img.shields.io/badge/Rust-Edition%202024-4f5259?style=flat&labelColor=2b2d30" alt="Rust Edition 2024" />
  <img src="https://img.shields.io/badge/Qt-6.12.1-4f5259?style=flat&labelColor=2b2d30" alt="Qt 6.12.1" />
  <a href="../LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0--only-4f5259?style=flat&labelColor=2b2d30" alt="license GPL-3.0-only" /></a>
</p>

<p align="center">
  <a href="../README.md">English</a> ·
  <a href="AI_API.md">AI API · MCP 안내</a> ·
  <a href="THIRD_PARTY.md">제3자 고지</a> ·
  <a href="ICON.md">아이콘 출처</a> ·
  <a href="../LICENSE">GPL-3.0-only</a>
</p>

---

## 주요 기능

- **다중 세션 · 분할 · 독립 창**: 탭, 좌우·상하 화면 분할, 독립 창 분리/복귀 시에도 SSH 연결과 출력 기록을 유지하고 입력 대상을 엄격히 분리합니다.
- **안전한 SSH · SFTP**: Rust 코어(`russh` + `russh-sftp` + `alacritty_terminal`) 기반의 호스트 키 사전 검증, 비밀번호·개인 키 인증, 여러 줄 붙여넣기 대상 미리보기, 다중 파일 및 폴더 단위 드래그 앤 드롭을 지원하는 별도 채널 SFTP 파일 패널을 제공합니다.
- **종료 후 기록 보존 및 검색**: 연결이 끊긴 탭을 읽기 전용으로 유지하며 세션 내 검색, 키워드 강조, UTF-8 수동 저장, 선택적 지속 로그와 암호화된 최근 출력 복구를 지원합니다.
- **암호화 계정 저장소**: 명시적 동의 시에만 Argon2id + AES-256-GCM으로 자격 증명을 `accounts.rpv`에 암호화 저장하며, 수동·유휴·화면 잠금을 지원합니다.
- **경량 렌더링 및 글꼴 내장**: 기본 CPU 소프트웨어 렌더링(`QWidget` + `QPainter`, 내부 60 FPS 상한)과 선택적 OpenGL 가속(실패 시 CPU 자동 복귀), `Yeomil Mono`·`Pretendard Variable`·`Nerd Fonts Symbols Only` 글꼴 내장을 제공합니다.
- **읽기 전용 AI · MCP 공유 (기본 OFF)**: 사용자가 명시적으로 활성화하고 세션별로 일회성 승인한 셸 출력 사본만 로컬 API 또는 `rusty-plumber --mcp` 브리지로 안전하게 제공합니다.

---

## 다운로드 및 실행

[GitHub Releases](https://github.com/cinornu/Rusty-Plumber/releases)에서 운영체제에 맞는 배포 아카이브와 `.sha256` 파일을 내려받습니다.

| 플랫폼 | 파일명 | 런타임 요구 사항 |
|---|---|---|
| **Windows x64** | `rusty-plumber-<버전>-windows-x64-portable.zip` | **없음** (기본 `/MT` 정적 Qt 6.12.1 + 정적 CRT 0-DLL 기준; `/MD` 폴백 빌드 시 VC++ 런타임 필요) |
| **Linux x86-64** | `rusty-plumber-<버전>-linux-x64.tar.gz` | glibc, Qt 6.12.1 (Qt 6.10 이상 `Core`, `Gui`, `Widgets`, `OpenGL`, `OpenGLWidgets`) |

### 체크섬 확인

```sh
# Linux
sha256sum -c rusty-plumber-v0.1.1-linux-x64.tar.gz.sha256
```

```powershell
# Windows (PowerShell)
Get-FileHash .\rusty-plumber-v0.1.1-windows-x64-portable.zip -Algorithm SHA256
Get-Content .\rusty-plumber-v0.1.1-windows-x64-portable.zip.sha256
```

### 포터블 데이터 구조

압축을 푼 폴더에서 `rusty-plumber.exe`(Windows) 또는 `./rusty-plumber`(Linux)를 바로 실행합니다.

- 설정과 데이터는 실행 파일 옆 `userdata/` 폴더에 저장됩니다(`userdata/settings.toml`, `userdata/data/`, 지속 로그 활성 시 `userdata/logs/`).
- 다른 데이터 경로를 쓰려면 `--data-dir <경로>` 옵션을 지정합니다.
- Windows의 `Program Files` 같은 읽기 전용 폴더에서는 `AppData`로 우회하지 않으므로 쓰기 가능한 일반 폴더에서 실행하세요.

---

## 직접 빌드하기

정확한 Rust 의존성 버전은 [Cargo.lock](../Cargo.lock)에 고정되어 있습니다. Rust 툴체인(Edition 2024 지원), C++ 컴파일러, Qt 6.12.1 개발 모듈이 필요합니다.

### Linux (x86-64 GNU/Linux)

Arch / CachyOS 기준 의존성 설치 예시:

```sh
sudo pacman -S --needed base-devel qt6-base lld rustup
rustup toolchain install stable --component rustfmt
```

빌드 및 검사:

```sh
sh scripts/build.sh release   # target/release/rusty-plumber
sh scripts/build.sh test      # target/debug/rusty-plumber + 테스트 바이너리
sh scripts/check.sh           # rustfmt + Rust 단위 테스트 + Qt offscreen 자체 검사
```

선택적 통합 검사(`openssh`, `fish` 패키지 필요):

```sh
sh scripts/check.sh loopback
sh scripts/check.sh sftp
sh scripts/check.sh openssh
sh scripts/check.sh fish
```

### Windows (x86-64 MSVC)

필수 도구: Visual Studio Build Tools 2022(MSVC v143 x64 + Windows SDK), Rustup(`stable-x86_64-pc-windows-msvc`), PowerShell 7, Qt 6.12.1 MSVC 2022 64비트 키트(또는 정적 Qt 6.12.1 빌드용 CMake·Ninja·Python 3).

**x64 Native Tools Command Prompt for VS 2022**(CMD)에서 실행합니다. (PowerShell 7에서 실행할 때는 `set "QMAKE=..."` 대신 `$env:QMAKE = "..."`을 사용합니다.)

```bat
:: 동적 Qt 6.12.1 Portable ZIP 빌드
set "QMAKE=C:\Qt\6.12.1\msvc2022_64\bin\qmake.exe"
pwsh -NoProfile -File scripts\build-windows.ps1 release

:: 정적 Qt 6.12.1 + /MT 0-DLL Portable ZIP 빌드 (최초 1회 키트 빌드 후 패키징)
pwsh -NoProfile -File scripts\Test-StaticQt.ps1 -BuildQt -MinimalQt -StaticCrt -AcceptQtLicense -BuildOnly
pwsh -NoProfile -File scripts\Invoke-WindowsBuild.ps1 release -StaticQt -StaticCrt
```

### 제3자 고지 검증 및 소스 아카이브

Python 3.10 이상 표준 라이브러리와 Cargo가 필요합니다.

```sh
python3 scripts/notices.py --check    # Cargo.lock과 assets/licenses/rust-notices.txt 대조
python3 scripts/notices.py            # 의존성 변경 후 내장 고지 갱신
python3 scripts/notices.py --archive  # 오프라인 Cargo 포함 소스 묶음 생성
```

### GitHub Actions 워크플로

- [qt-static-cache.yml](../.github/workflows/qt-static-cache.yml): Windows 정적 Qt 6.12.1 키트(`/MT` 기본, `/MD` 폴백) 빌드 및 주간 캐시 유지
- [windows.yml](../.github/workflows/windows.yml): Windows x64 수동 검증 빌드 (`static` / `dynamic`)
- [linux.yml](../.github/workflows/linux.yml): Linux x86-64 빌드·검사·패키징
- [release.yml](../.github/workflows/release.yml): 수동 릴리스(`workflow_dispatch`) 전용 — Windows/Linux 아카이브, `.sha256`, 서명 매니페스트 생성 및 게시

---

## 문서

| 문서 | 내용 |
|---|---|
| [README.md](../README.md) | English README |
| [docs/AI_API.md](AI_API.md) | 읽기 전용 셸 출력 API 및 MCP(`--mcp`) 프로토콜·연동 안내 |
| [docs/THIRD_PARTY.md](THIRD_PARTY.md) | Rust 크레이트, Qt 6.12.1, 내장 글꼴 및 제3자 라이선스 고지 |
| [docs/ICON.md](ICON.md) | 애플리케이션 아이콘 출처 및 제작·변환 기록 |

> 상세 사용법 튜토리얼 문서는 추후 별도로 추가할 예정입니다.

---

## 라이선스

Rusty Plumber 소스 코드는 **[GNU General Public License v3.0 only (GPL-3.0-only)](../LICENSE)**로 배포됩니다.

- **제3자 구성 요소 고지**: 전체 의존성 목록과 라이선스 전문은 [docs/THIRD_PARTY.md](THIRD_PARTY.md)와 앱 내 **도움말 → Rusty Plumber 정보 → 라이선스**에서 확인할 수 있습니다.
- **Qt 6.12.1 대응 소스 (GPL-3.0-only §6(d))**: Windows 정적 링크 빌드에 사용한 Qt 6.12.1 대응 소스(`qtbase-everywhere-src-6.12.1.tar.xz`, `qttranslations-everywhere-src-6.12.1.tar.xz`, `qt-static-build-info.txt`)는 동일 저장소의 영구 릴리스 **[`qt-6.12.1-sources`](https://github.com/cinornu/Rusty-Plumber/releases/tag/qt-6.12.1-sources)**에서 상시 제공합니다.
- **내장 글꼴의 별도 라이선스**: 앱에 수정 없이 함께 번들되는 `Yeomil Mono 1.1.2`([SIL OFL 1.1](../assets/licenses/YeomilMono-OFL.txt)), `Pretendard Variable 1.3.9`([SIL OFL 1.1](../assets/licenses/Pretendard-OFL.txt)), `Nerd Fonts Symbols Only 3.5.1`([MIT 및 상류 아이콘 라이선스](../assets/licenses/NerdFontsSymbolsOnly.txt))는 별도의 저작물이며, 각 글꼴의 원본 라이선스 조건이 적용됩니다.

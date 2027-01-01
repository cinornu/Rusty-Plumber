<p align="center">
  <a href="../README.md">English</a> · <strong>한국어</strong>
</p>

<p align="center">
  <a href="https://github.com/cinornu/Rusty-Plumber/releases"><img src="https://img.shields.io/badge/download-v0.1.5-e86a17?style=flat&labelColor=2b2d30" alt="download v0.1.5" /></a>
  <a href="https://github.com/cinornu/Rusty-Plumber/releases"><img src="https://img.shields.io/badge/Windows-x64-4f5259?style=flat&labelColor=2b2d30" alt="Windows x64" /></a>
  <a href="https://github.com/cinornu/Rusty-Plumber/releases"><img src="https://img.shields.io/badge/Linux-x86--64-4f5259?style=flat&labelColor=2b2d30" alt="Linux x86-64" /></a>
  <br />
  <img src="https://img.shields.io/badge/Rust-Edition%202024-4f5259?style=flat&labelColor=2b2d30" alt="Rust Edition 2024" />
  <img src="https://img.shields.io/badge/Qt-6.12.1-4f5259?style=flat&labelColor=2b2d30" alt="Qt 6.12.1" />
  <a href="../LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0--only-4f5259?style=flat&labelColor=2b2d30" alt="license GPL-3.0-only" /></a>
</p>

<p align="center">
  <img src="../assets/rusty-plumber.png" alt="Rusty Plumber" width="112" />
</p>

<h1 align="center">Rusty Plumber</h1>

<p align="center">
  Rust와 russh로 구성된 가볍고 실용적인 SSH 클라이언트
</p>

<p align="center">
  <a href="kr/AI_API.md">AI API · MCP 안내</a> ·
  <a href="THIRD_PARTY.md">제3자 고지</a> ·
  <a href="../LICENSE">GPL-3.0-only</a>
</p>

---

## Rusty Plumber에 대해

이런 기능이 있었으면 더 좋았을텐데... 이런 버그가 없었다면 더 좋았을텐데... 라는 생각으로 고민하다가 시작하게 된 프로젝트입니다.<br />
본 프로젝트는 제가 사양서를 작성하고 디자인을 설계했으며, 코드 작성은 AI(Codex, Antigravity, Qwen4)의 도움을 받아 완성하게 되었습니다.<br />
AI 슬롭이 아닌, 불편한 것들을 개선하여 모두가 조금이나마 더 편리해질 수 있는 세상이 되었으면 좋겠네요.

안타깝게도 저는 소프트웨어에 대한 지식이 약간밖에 없는 하드웨어 엔지니어이기에 프로그래밍에 대해 완벽히 이해하진 못했습니다. 직접 사용하며 버그와 불편한 점들을 개선해나갈 생각이지만, 혹시나 건의 사항이 있으시다면 Issues를 이용해주세요.

---

## 주요 기능

<p align="center">
  <img src="../assets/screenshot.png" alt="Rusty Plumber 스크린샷" width="840" />
</p>

- **다중 세션**: 각 세션 탭을 독립된 창으로 분리하거나 화면 분할하여 사용할 수 있으며, 탭을 창으로 분리/복귀할 때도 안정적으로 연결을 유지합니다.
- **Rust 기반 라이브러리**: 안전한 메모리 관리를 통해 누수를 최소화하고, 현대화된 `russh`를 통해 더욱 안전한 SSH + SFTP 환경을 유지할 수 있습니다.
- **암호화된 개인 저장소**: 기억된 세션에 대한 자동 로그인을 지원합니다. 자격 증명은 Argon2id + HKDF-SHA-512 + AES-256-GCM(256비트 양자 내성 대칭키 암호화)으로 안전하게 보관되며, 마스터 비밀번호로만 해제 가능합니다.
- **세션 기록 검색 및 보존**: 세션의 텍스트를 라인 단위로 검색하거나 연결 종료 후 로그 보존, 혹은 실시간 로그 기록도 가능합니다.
- **가벼운 렌더링 환경**: 절전을 위해 CPU를 통한 S/W 렌더링(30-60 FPS) 혹은 OpenGL을 통한 H/W 렌더링(최대 120 FPS)을 선택하여 원하는 환경으로 사용 가능합니다.
- **읽기 전용 MCP 공유**: 자체적으로 MCP 서버를 지원하며, 로컬 LLM이나 각 모델이 제공하는 API를 통해 세션의 내용을 읽기 전용으로 공유 가능합니다. 해당 기능은 [AI API](kr/AI_API.md)라는 이름으로 제공됩니다. (기본 OFF)
- **보안**: 비밀번호 길이를 추측할 수 없도록 랜덤한 길이의 가짜 문자가 출력됩니다.
- **귀여운 아스키 아트 지정 가능**
- **홈 탭을 더블 클릭 시 숨겨진 기능이...**

---

## 다운로드

[GitHub Releases](https://github.com/cinornu/Rusty-Plumber/releases)에서 사용하는 운영체제에 맞는 압축 파일을 다운로드합니다.
파일 검증이 필요할 경우 `.sha256`을 추가로 다운로드받아 사용합니다.

| 플랫폼 | 파일명 | 런타임 요구 사항 |
|---|---|---|
| **Windows x64** | `rusty-plumber-<버전>-windows-x64-portable.zip` | 없음 |
| **Linux x86-64** | `rusty-plumber-<버전>-linux-x64.tar.gz` | glibc, Qt 6.12.1 |

### 체크섬 확인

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

## 실행

`rusty-plumber.exe`(Windows) 혹은 `./rusty-plumber`(Linux)를 실행합니다.

- 설정 및 유저 데이터는 `userdata` 폴더에 저장됩니다.
- 유저 데이터 경로를 변경하려면 `--data-dir <경로>` 옵션으로 실행합니다.

---

## 빌드하기

Rust 의존성 버전은 [Cargo.lock](../Cargo.lock)에 정리되어 있습니다.
Rust 툴체인(Edition 2024 지원), C++ 컴파일러와 Qt 6.12.1 개발 도구가 필요합니다.

자세한 내용은 `docs/kr/build`의 [build_linux.md](kr/build/build_linux.md), [build_windows.md](kr/build/build_windows.md)를 참고해주세요.

---

## 라이선스

Rusty Plumber 소스 코드는 **[GNU General Public License v3.0 only (GPL-3.0-only)](../LICENSE)**로 배포됩니다.

- **제3자 구성 요소 고지**: 전체 의존성 목록과 라이선스 전문은 [docs/THIRD_PARTY.md](THIRD_PARTY.md)와 앱 내 **도움말 → Rusty Plumber 정보 → 라이선스**에서 확인할 수 있습니다.
- **Qt 6.12.1 대응 소스 (GPL-3.0-only §6(d))**: Windows 정적 링크 빌드에 사용한 Qt 6.12.1 대응 소스(`qtbase-everywhere-src-6.12.1.tar.xz`, `qttranslations-everywhere-src-6.12.1.tar.xz`, `qt-static-build-info.txt`)는 동일 저장소의 영구 릴리스 **[`qt-6.12.1-sources`](https://github.com/cinornu/Rusty-Plumber/releases/tag/qt-6.12.1-sources)**에서 상시 제공합니다.
- **내장 글꼴의 별도 라이선스**: 앱에 함께 번들되는 글꼴 파일은 별도의 저작물이며 각 글꼴의 라이선스 조건이 적용됩니다 — 무수정 원본 `Yeomil Mono 1.1.2`([SIL OFL 1.1](../assets/licenses/YeomilMono-OFL.txt)), `Pretendard Variable 1.3.9`에서 UI용 서브셋을 생성해 개명한 파생본 `RP Sans`([SIL OFL 1.1](../assets/licenses/Pretendard-OFL.txt)), 무수정 원본 `Nerd Fonts Symbols Only 3.5.1`([MIT 및 상류 아이콘 라이선스](../assets/licenses/NerdFontsSymbolsOnly.txt)).

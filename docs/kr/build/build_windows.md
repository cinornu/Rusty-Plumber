<p align="center">
  <a href="../../en/build/build_windows.md">English</a> · <strong>한국어</strong>
</p>

# Windows 빌드 가이드 (x86-64 MSVC)

정확한 Rust 의존성 버전은 [Cargo.lock](../../../Cargo.lock)에 고정되어 있습니다.

## 사전 준비

- **대상 플랫폼**: `x86_64-pc-windows-msvc`
- **컴파일러 및 SDK**: Visual Studio Build Tools 2022 (MSVC v143 x64 + Windows SDK, `PATH`에 `rc.exe` 포함)
- **Rust**: Rustup `stable-x86_64-pc-windows-msvc` (Edition 2024 지원)
- **셸**: PowerShell 7 (`pwsh`)
- **Qt 6.12.1**:
  - **동적 빌드**: Qt 6.12.1 MSVC 2022 64비트 데스크톱 키트 (`qmake.exe`, `windeployqt.exe`)
  - **정적 0-DLL 빌드** (`/MT` 기본, `/MD` 폴백): CMake, Ninja, Python 3 (`scripts/Test-StaticQt.ps1`으로 최초 1회 키트 빌드)

아래 명령은 **x64 Native Tools Command Prompt for VS 2022**(CMD)에서 실행합니다. PowerShell 7에서는 `set "QMAKE=..."` 대신 `$env:QMAKE = "..."`을 사용합니다.

## 동적 Qt 6.12.1 Portable ZIP 빌드

```bat
set "QMAKE=C:\Qt\6.12.1\msvc2022_64\bin\qmake.exe"
pwsh -NoProfile -File scripts\build-windows.ps1 release
```

디버그/테스트 빌드:

```bat
pwsh -NoProfile -File scripts\build-windows.ps1 test
```

## 정적 Qt 6.12.1 + `/MT` 0-DLL Portable ZIP 빌드

기본 Windows 배포판은 정적 Qt 6.12.1과 정적 CRT(`/MT`)를 링크해 별도의 Qt·VC++ 런타임 DLL 없이 단일 `rusty-plumber.exe`로 실행됩니다.

1. 정적 Qt 6.12.1 키트 최초 1회 빌드:

```bat
pwsh -NoProfile -File scripts\Test-StaticQt.ps1 -BuildQt -MinimalQt -StaticCrt -AcceptQtLicense -BuildOnly
```

2. Rusty Plumber 빌드 및 Portable ZIP 패키징:

```bat
pwsh -NoProfile -File scripts\Invoke-WindowsBuild.ps1 release -StaticQt -StaticCrt
```

> 동적 CRT(`/MD` 폴백, VC++ 런타임 필요)로 빌드하려면 `-StaticCrt` 옵션을 생략합니다.

## 제3자 고지 검증 및 소스 아카이브

Python 3.10 이상 표준 라이브러리와 Cargo가 필요합니다.

```bat
python scripts\notices.py --check    :: Cargo.lock과 assets\licenses\rust-notices.txt 대조
python scripts\notices.py            :: 의존성 변경 후 내장 고지 갱신
python scripts\notices.py --archive  :: 오프라인 Cargo 포함 소스 묶음 생성
```

## GitHub Actions 워크플로

- [qt-static-cache.yml](../../../.github/workflows/qt-static-cache.yml): Windows 정적 Qt 6.12.1 키트(`/MT` 기본, `/MD` 폴백) 빌드 및 주간 캐시 유지
- [windows.yml](../../../.github/workflows/windows.yml): Windows x64 수동 검증 빌드 (`static` / `dynamic`)
- [release.yml](../../../.github/workflows/release.yml): 수동 릴리스(`workflow_dispatch`) — Windows/Linux 아카이브, `.sha256` 체크섬, 서명 매니페스트 생성 및 게시

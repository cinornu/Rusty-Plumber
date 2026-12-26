# Rusty Plumber

Windows x64용 다중 탭 SSH·SFTP 클라이언트 개발판이다. Rust와 Qt 6 Widgets를 한 실행 파일로 빌드한다. 현재 Linux에서 자동 검사를 수행했으며 Windows 인수 시험은 남아 있다.

[사용법](USAGE.md) · [AI API·MCP 연동 안내](AI_API.md) · [GPL-3.0-only](LICENSE) · [제3자 고지](THIRD_PARTY.md) · [아이콘 출처](assets/ICON.md)

## 테스트용 빌드와 릴리스 빌드

현재 Linux 개발 환경에서는 프로젝트 루트에서 [빌드 스크립트](scripts/build.sh)에 모드를 하나 지정한다. 두 모드는 `Cargo.lock`을 유지하고 별도 디렉터리에 컴파일한다. 앱과 테스트를 자동 실행하지 않는다.

| 명령 | 컴파일 대상 | Linux 기본 실행 파일 |
|---|---|---|
| `sh scripts/build.sh test` | 개발용 앱과 Rust 테스트 바이너리 | `target/debug/rusty-plumber` |
| `sh scripts/build.sh release` | 최적화된 배포용 앱 | `target/release/rusty-plumber` |

빌드 후 Rust 테스트와 Qt 자체 검사는 `sh scripts/check.sh`로 실행한다. 릴리스 앱의 Qt 자체 검사만 실행하려면 `QT_QPA_PLATFORM=offscreen target/release/rusty-plumber --self-test`를 사용한다. MCP stdio 브리지로 실행할 때는 `rusty-plumber --mcp`를 사용하며, 환경 변수 `RP_AI_ENDPOINT`, `RP_AI_PAIRING_CODE`, `RP_AI_DESTINATION` 설정이 필요하다(자세한 내용은 [사용법](USAGE.md#ai용-읽기-전용-셸-출력-api-및-mcp-연동) 참고). 설치판, Portable ZIP 및 Qt 런타임 패키징은 별도 작업이다.

두 스크립트 모두 프로젝트의 `.local-tools/`에 설치한 Cargo를 우선하고 `QMAKE` 기본값은 `qmake6`이다. 의존성이 캐시돼 있으면 명령 앞에 `CARGO_NET_OFFLINE=true`를 붙일 수 있다. 릴리스 모드는 `CARGO_BUILD_TARGET` 또는 Rust 호스트가 Linux x64 GNU나 Windows x64 MSVC인지 확인한다. Cargo 출력 경로나 빌드 타깃을 지정했다면 실행 파일 위치가 표와 다를 수 있다.

## Windows x64 빌드

[Windows 빌드 스크립트](scripts/build-windows.ps1)는 `x86_64-pc-windows-msvc`를 대상으로 한다. Windows 로컬 빌드와 GitHub Actions는 Linux 개발 환경과 같은 Qt 6.12.1을 사용한다. 빌드 스크립트가 qmake의 버전을 먼저 확인한다. 이전 Qt 6.10.3에서 Windows 테스트 빌드가 성공했으며 6.12.1의 Windows 실기 검증은 남아 있다.

1. [Visual Studio Build Tools 2022](https://visualstudio.microsoft.com/downloads/)에서 C++ 데스크톱 개발, MSVC v143 x64와 Windows SDK를 설치한다. SDK의 rc.exe로 실행 파일에 아이콘을 삽입한다.
2. [Rustup](https://rustup.rs/)과 [PowerShell 7](https://learn.microsoft.com/powershell/scripting/install/installing-powershell-on-windows)을 설치한다.
3. [Qt 설치 관리자](https://www.qt.io/download-qt-installer-oss)에서 Qt 6.12.1 MSVC 2022 64비트 키트를 설치한다. Core, Gui, Widgets, OpenGL, OpenGLWidgets와 qmake, moc, rcc, windeployqt, qwindows 및 qoffscreen(빌드 중 자체 검사 전용, 릴리스 ZIP 미포함) 플러그인이 필요하다. Qt 번역의 `qtbase_ko.qm`이 설치돼 있으면 스크립트가 `translations/`에 복사한다. 누락 시 Qt 대체 대화상자의 일부 문구가 영어로 나올 수 있어 경고한다.
4. **x64 Native Tools Command Prompt for VS 2022**에서 프로젝트 루트로 이동한다. 아래 QMAKE 경로는 설치 위치에 맞추고 빌드 모드 하나를 선택한다.

```bat
rustup toolchain install stable-x86_64-pc-windows-msvc --profile minimal
set "RUSTUP_TOOLCHAIN=stable-x86_64-pc-windows-msvc"
set "QMAKE=C:\Qt\6.12.1\msvc2022_64\bin\qmake.exe"
pwsh -NoProfile -File scripts\build-windows.ps1 test
pwsh -NoProfile -File scripts\build-windows.ps1 release
```

| 모드 | 실행하는 검사 | 결과 |
|---|---|---|
| test | Rust 기본 테스트, 패키지 Qt 자체 검사, `--verify-install`, Portable ZIP 구조 검증 | `target/rusty-plumber-windows-x64-test.zip` |
| release | 최적화 빌드, 패키지 Qt 자체 검사, `--verify-install`, Portable ZIP 구조 검증 | `target/rusty-plumber-windows-x64-release.zip` |

두 모드 모두 [windeployqt](https://doc.qt.io/qt-6/windows-deployment.html)로 Qt 런타임을 수집하며, 불필요한 번들 용량을 줄이기 위해 `--no-opengl-sw`, `--no-system-d3d-compiler`, `--no-system-dxc-compiler`, `--skip-plugin-types generic,iconengines,networkinformation,tls`, `--exclude-plugins qgif,qico,qsvg` 옵션을 적용한다. Rusty Plumber는 기본 CPU Raster(`QWidget`+`QPainter`)와 선택적 하드웨어 OpenGL(`QOpenGLWidget`, 실패 시 CPU 자동 복귀)만 사용하며 비동기 UI 작업은 `Qt6Core`의 `QThreadPool`/`QPromise`를 사용하므로 소프트웨어 OpenGL(`opengl32sw.dll`), Direct3D/DXC 셰이더 컴파일러(`d3dcompiler_47.dll`, `dxcompiler.dll`, `dxil.dll`), 미사용·테스트 전용 Qt 모듈(`Qt6Network.dll`, `Qt6Svg.dll`, `Qt6Concurrent.dll`, `qoffscreen.dll`)의 유입을 패키징 검증 단계에서 차단한다(실제 절감 용량은 Windows 실기 재측정 필요). 패키지 사본에서 Qt 개발 폴더를 PATH에서 제외하고 임시 `qoffscreen.dll`로 offscreen 자체 검사를 통과한 뒤 `qoffscreen.dll`을 제거하고 `--verify-install` 버전·로드 확인까지 마쳐야 Portable ZIP을 만든다. ZIP은 자동 업데이트 검증기 규칙(`/` 경로 구분자, `userdata/`·`.update-*` 제외, 필수 Qt DLL 5종·`qwindows.dll`·고지 파일 포함)에 맞춰 직접 생성·검증한다. 수신 PC에는 [Microsoft Visual C++ x64 런타임](https://learn.microsoft.com/cpp/windows/latest-supported-vc-redist)이 필요하다. 압축을 풀고 `rusty-plumber.exe`를 실행한다. 설정과 데이터는 실행 파일 옆 `userdata/` 폴더에 Portable 전용으로 저장된다(`userdata/settings.toml`, `userdata/data/`, 지속 로그를 켠 경우에만 `userdata/logs/`). 다른 경로를 쓰려면 `--data-dir <경로>`를 지정한다. Windows의 `Program Files` 같은 읽기 전용 폴더에서는 쓰기가 실패하며 AppData로 자동 우회하지 않으므로 쓰기 가능한 일반 폴더에 두고 실행해야 한다. 단일 EXE 실행 시에도 실행 파일 옆 `userdata/`를 사용하며, 다른 PC로 옮길 때는 `userdata/` 폴더를 함께 복사하면 마스터 비밀번호로 계정을 복호화해 쓸 수 있다.

Windows에서 자동화된 개발자 셸 초기화·빌드·결과 보고서 기록까지 한 번에 실행하려면 [scripts/Invoke-WindowsBuild.ps1](scripts/Invoke-WindowsBuild.ps1)을 사용할 수 있다(`pwsh -NoProfile -File scripts\Invoke-WindowsBuild.ps1 release -SingleExe`). `RP_UPDATE_MANIFEST_URL`과 `RP_UPDATE_PUBKEY_HEX`를 둘 중 하나만 설정한 상태에서는 오구성을 막기 위해 빌드가 즉시 중단된다.

패키지 Qt 자체 검사에서 실패하면 콘솔이나 빌드 보고서의 `Packaged Qt self-test failed` 메시지를 확인한다. `UI check failed at N`은 빌드한 커밋의 [ui/checks.h](ui/checks.h) N행을 가리킨다. `no UI check location reported`는 해당 줄 번호를 얻지 못했다는 뜻이다. 이 경우 종료 코드만으로 실패한 검사 항목을 단정할 수 없다.

최초 글꼴 저장 검사에서 실패하면 `First font:` 뒤에 설정 완료 여부(`complete`), 예상 글꼴(`expected`), 다시 읽은 글꼴(`actual`)이 표시된다. 이름은 진단용으로 길이와 표시 문자를 제한한다.

실행용 ZIP과 EXE에 포함하는 Markdown은 사용자 안내서 `USAGE.md`, 제3자 고지 `THIRD_PARTY.md`, 타 AI 연동 매뉴얼 `AI_API.md` 세 개다. 라이선스 원문도 함께 배포한다. 빌드 설명과 아이콘 출처는 공개 소스 묶음에서 확인할 수 있다.

### 단일 EXE 추가 생성

기본 명령은 ZIP만 만든다. 같은 개발자 셸에서 아래 명령 중 하나를 선택하면 ZIP과 같은 이름의 EXE도 만든다. Qt와 Rust 앱 컴파일은 기존 빌드를 공유한다.

```bat
pwsh -NoProfile -File scripts\build-windows.ps1 test -SingleExe
pwsh -NoProfile -File scripts\build-windows.ps1 release -SingleExe
```

- 결과는 `target/rusty-plumber-windows-x64-test.exe` 또는 `target/rusty-plumber-windows-x64-release.exe`다. ZIP과 EXE를 각각 독립적으로 전달할 수 있다.
- EXE 빌드에는 [.NET Framework 4.8 이상](https://learn.microsoft.com/dotnet/framework/install/on-windows-and-server)과 `%SystemRoot%\Microsoft.NET\Framework64\v4.0.30319\csc.exe`가 필요하다. [실행기](scripts/windows-launcher.cs)에 패키지 ZIP과 파일별 SHA-256 목록을 리소스로 포함한다. 실행할 PC에는 .NET Framework와 기존 MSVC x64 런타임이 필요하다.
- 빌드 시 사용자 캐시와 분리된 임시 폴더에서 EXE를 두 번 실행해 첫 압축 해제(`extract`)와 다음 실행의 캐시 재사용(`reuse`) 및 `--verify-install`(필수 Qt DLL 로드·버전 일치·`userdata/` 미생성)을 확인한다. 패키지 Qt UI 자체 검사(`--self-test`)는 ZIP 생성 직전 `stage` 사본에서 임시 `qoffscreen.dll`로 별도 통과시킨 뒤 `qoffscreen.dll`을 제거한다. 이전 EXE가 남아 있어도 이번 실행의 성공 여부와 `Created` 경로를 확인한다.
- `pwsh -NoProfile -File scripts\test-windows-launcher.ps1`로 합성 패키지의 캐시 복구, 경로 이탈 차단, 이전 캐시 정리와 최신·잠금·변경·링크 폴더 보존을 검사한다. Windows 실기에서는 Qt가 없는 일반 사용자 계정에서 새 EXE를 두 번 실행하고 `--cpu`, 한글 경로, 동시 실행, 설정 유지와 손상 복구를 확인한다. [저장 위치와 정리 방법](USAGE.md#직접-빌드한-앱-실행)을 참고한다.
- [Clear-WindowsCache.ps1](scripts/Clear-WindowsCache.ps1)은 재빌드 없이 기존 SingleExe 캐시를 검사한다. Windows 빌드와 같은 순서·줄바꿈(CRLF)으로 파일별 SHA-256 목록을 재구성한다. 폴더명과 목록 해시가 다르면 정리하지 않는다. 자동 실행하지 않으며 기본값은 미리보기다.

### Windows 정적 Qt 링크 시험 (배포용 아님)

기본 빌드와 SingleExe를 변경하지 않고 실제 앱과 CXX-Qt 0.10의 링크를 시험한다. **x64 Native Tools Command Prompt for VS 2022**에서 프로젝트 루트를 열고 위의 Rust MSVC·PowerShell 7 및 [Qt Windows 빌드 도구](https://doc.qt.io/qt-6/windows-building.html)(스크립트 기준 CMake 3.22 이상, Ninja 1.10 이상, Python 3)를 준비한다. Qt는 정적으로 링크하되 MSVC 런타임은 Rust 기본값인 동적 CRT(/MD)를 유지한다.

[Qt 6.12.1 qtbase 소스 ZIP](https://download.qt.io/archive/qt/6.12/6.12.1/submodules/qtbase-everywhere-src-6.12.1.zip)은 먼저 압축을 풀어 둔다. 기존 Qt 설치 관리자의 동적 키트와 다음 세 폴더를 구분한다.

| 경로 | 용도 |
|---|---|
| C:\Qt\rp-static-6.12.1 | 소스 루트. 바로 아래에 configure.bat, .cmake.conf, src\corelib가 있어야 한다. |
| C:\Qt\rp-static-build | CMake 설정과 Ninja 중간 산출물 전용 |
| C:\Qt\rp-static-msvc2022_64 | 설치된 정적 Qt 전용. 소스 폴더가 아니다. |

최초 실행 시 아래 명령으로 소스와 도구를 확인하고 Qt 구성·빌드·설치 후 앱 링크와 자체 검사까지 진행한다. 기존 환경 변수 `QMAKE`가 동적 Qt를 가리켜도 이 모드는 위의 전용 설치본을 쓴다. 빌드·설치 폴더는 스크립트가 만들도록 두고 소스 폴더에 직접 빌드하지 않는다.

```bat
pwsh -NoProfile -File scripts\Test-StaticQt.ps1 -BuildQt
```

- Qt 오픈소스 사용 조건을 읽고 동의한 경우에만 진행한다. 무인 구성 시 이미 약관에 동의했다면 `-AcceptQtLicense`를 추가해 Qt에 `-confirm-license`를 전달할 수 있다.
- 같은 명령을 다시 실행하면 완료된 설치본은 재사용하고, 구성이 끝난 빌드는 중단 지점부터 다시 시도한다. 출처가 다른 폴더, 링크, 호환되지 않는 CMake 캐시는 거부한다. 충돌 시 해당 전용 폴더의 내용을 먼저 확인하고 필요하면 별도 위치에 보관한다. 소스와 기존 동적 키트는 건드리지 않는다.
- 직접 설치한 정적 키트가 있으면 `-BuildQt` 대신 다음 명령으로 앱만 시험한다. `-Qmake`와 `-BuildQt`를 함께 지정하지 않는다.

```bat
pwsh -NoProfile -File scripts\Test-StaticQt.ps1 -Qmake C:\Qt\rp-static-msvc2022_64\bin\qmake.exe
```

- qmake의 MSVC 릴리스 링크 목록으로 Windows·offscreen 플랫폼 플러그인과 시스템 라이브러리를 연결한다. `target/static-qt/` 아래에서 별도 빌드하며 windeployqt·ZIP·압축 해제 런처를 사용하지 않는다. 링크 입력, dumpbin 직접 의존 DLL, 검사한 EXE 경로와 바이트 수를 확인한다.
- Qt DLL 직접 의존이 없고 `--verify-install` 및 offscreen `--self-test`가 성공해야 통과한다. MSVC 런타임·시스템 DLL은 별도다. 깨끗한 Windows에서의 실제 창·입력·GPU, 실행 전후 AppData 변화, 업데이트 및 [대응 소스·고지](THIRD_PARTY.md#qt)는 별도 검증한다. 시험 EXE를 기존 앱에 덮어쓰거나 배포하지 않는다.
- PowerShell 7에서 `pwsh -NoProfile -File scripts/Test-StaticQt.ps1 -CheckParser`로 링크 목록, DLL 판정, 소스 버전과 빌드 폴더 보호 조건을 합성 시험한다. Windows 빌드를 대신하지 않는다.

#### Windows 정적 Qt 로컬 패키징 (`-StaticQt`, `-StaticCrt`)

`-BuildQt -MinimalQt`로 설치한 최소 정적 Qt 키트(`/MT` 권장: `C:\Qt\rp-static-min-mt-msvc2022_64`, `/MD` 폴백: `C:\Qt\rp-static-min-msvc2022_64`, `-no-feature-timezone`)가 준비된 Windows 환경에서는 기존 동적 빌드·`-SingleExe`를 건드리지 않고 0-DLL 정적 Portable ZIP을 만들 수 있다(`-StaticQt`와 `-SingleExe`는 상호 배타).

```powershell
pwsh -NoProfile -File scripts\Test-StaticQt.ps1 -CheckParser
pwsh -NoProfile -File scripts\build-windows.ps1 -CheckParser
# /MT 정적 CRT 키트 준비(1회) 및 0-DLL 완전 무의존 빌드
pwsh -NoProfile -File scripts\Test-StaticQt.ps1 -BuildQt -MinimalQt -StaticCrt -AcceptQtLicense -BuildOnly
pwsh -NoProfile -File scripts\Invoke-WindowsBuild.ps1 release -StaticQt -StaticCrt
pwsh -NoProfile -File scripts\Invoke-WindowsBuild.ps1 test -StaticQt -StaticCrt
# /MD 폴백 빌드 (기존 /MD 정적 키트 사용 시)
pwsh -NoProfile -File scripts\Invoke-WindowsBuild.ps1 release -StaticQt
```

- 출력물은 `target/rusty-plumber-windows-x64-static-release.zip` 또는 `target/rusty-plumber-windows-x64-static-test.zip`이며, `release` 모드는 별도 지정이 없으면 `CARGO_PROFILE_RELEASE_OPT_LEVEL=z`를 기본 적용한다.
- `-StaticCrt`(`/MT`)를 지정하면 Qt `-static-runtime` + Rust `-C target-feature=+crt-static` + `build.rs` `cc.static_crt(true)`를 일관 적용하며, `qconfig.pri`/`probe.pro`의 `static_runtime` 일치 여부와 `dumpbin`에서 Qt DLL 및 `VCRUNTIME140*`·`MSVCP140*` 0건을 강제 검증한다.
- 정적 ZIP은 Qt DLL 0개·`qt.conf` 미포함·`Qt-static.txt`와 번들 6종 고지(`Qt-static-thirdparty.txt`) 포함을 강제 검증한다. `qoffscreen` 플러그인(약 31.6 KiB)은 정적 바이너리에 유지되어 릴리스 EXE 그대로 `--self-test`를 통과한다.
- `qtbase_ko.qm`은 `RP_QT_TRANSLATIONS_DIR`, 정적 Qt 번역 경로, 기본 설치 경로(`C:\Qt\6.12.1\msvc2022_64\translations`) 순으로 자동 탐색한다. `-Mode release -StaticQt`에서는 누락 시 빌드 전 스크립트에서 실패하며, 컴파일 단계에도 `RP_REQUIRE_QT_I18N=1`을 이중 방어선으로 전달한다(예외적으로 `-AllowMissingQtTranslations`로만 우회 가능, `test` 모드에서는 경고 후 진행).
- 정적 빌드를 외부에 공개 배포할 때는 [THIRD_PARTY.md](THIRD_PARTY.md#qt)의 GPL-3.0-only 제6조(d) 대응 소스 체크리스트(`qtbase-everywhere-src-6.12.1.tar.xz` 등)를 함께 제공해야 한다.

#### 정적 EXE 용량 분석 (선택)

기존 EXE는 실행하지 않고 PowerShell 7에서 검사한다. `-Exe`에는 실제 파일 경로를 지정한다. 같은 링크에서 생성된 MSVC MAP이 있을 때만 `-Map`을 추가한다.

```powershell
pwsh -NoProfile -File scripts/Measure-StaticQt.ps1 -CheckParser
./scripts/Measure-StaticQt.ps1 -Exe .\rusty-plumber.exe | ConvertTo-Json -Depth 5
./scripts/Measure-StaticQt.ps1 -Exe .\rusty-plumber.exe -Map .\rusty-plumber.map | ConvertTo-Json -Depth 5
```

Windows에서 동일한 정적 Qt 키트로 Cargo 릴리스 최적화 수준만 바꿔 비교하려면 다음 명령을 사용한다. 기존 전용 키트를 재사용하거나 준비하는 명령이며, 별도 키트는 `-BuildQt` 대신 `-Qmake`로 지정한다.

```powershell
pwsh -NoProfile -File scripts/Test-StaticQt.ps1 -BuildQt -MeasureSize
```

- 측정할 때만 `3`, `s`, `z` 세 빌드를 수행한다. 대상마다 Cargo 중간 파일이 생기므로 여유 공간을 확보한다. `target/static-qt/<실행 ID>/opt-3`, `opt-s`, `opt-z` 아래 EXE, MAP, `footprint.json`을 비교한다. MAP에는 로컬 경로와 심볼이 포함될 수 있어 공개 배포하지 않는다.
- `FileBytes`는 실제 파일 크기, `RawBytes`는 각 섹션의 파일상 크기이며 메모리 사용량이 아니다. `ModuleEstimatedBytes`는 심볼 간격 기반 추정치의 합으로, 정렬·공유 코드·이름 없는 데이터에 영향을 받는다. 모듈 추정치나 내장 리소스를 섹션 크기에 다시 더하지 않는다. MAP과 EXE가 같은 빌드인지 사용자가 확인해야 한다.
- `MapStatus`가 `ok`인 경우만 모듈 추정치를 비교한다. `unavailable`은 MAP 누락·분석 실패로, PE 크기만 기록하고 다음 빌드를 진행한다. EXE 분석 또는 자체 검사 실패는 중단한다.
- DLL 의존성 검사·설치 확인·Qt 자체 검사와 `BENCH` 결과를 대조한다. 동일 소스와 도구로 한 번에 한 조건만 바꾼다. Qt 자체의 크기 최적화는 별도 빌드·설치 경로에서 같은 Qt 구성에 `-DFEATURE_optimize_size=ON`을 CMake 인수로 추가해 키트를 만든 뒤, 동일 Cargo 수준끼리 비교한다. 기존 키트는 덮어쓰지 않는다. 실행 전후 캐시 증가량과 실제 GPU 동작은 따로 확인한다.

### GitHub Actions에서 빌드 및 정식 릴리스 게시

- **정적 Qt 6.12.1 캐시 준비 ([.github/workflows/qt-static-cache.yml](.github/workflows/qt-static-cache.yml))**: **Actions → Qt Static Cache (Windows x64) → Run workflow**에서 `crt_mode`(`mt` 기본 / `md` 폴백)를 선택해 최소 정적 Qt 6.12.1 키트(`qtbase_ko.qm`·`qt-static-build-info.txt` 포함)를 `actions/cache`에 빌드·보관한다. 공식 `qtbase-everywhere-src-6.12.1.tar.xz`는 고정 SHA-256 검증 후 추출하며, 주 1회 스케줄(`cron`)로 캐시 히트를 갱신해 7일 만료를 방지한다(히트 시 재빌드 없이 수 초 만에 종료).
- **수동 검증 빌드 ([.github/workflows/windows.yml](.github/workflows/windows.yml))**: **Actions → Windows x64 → Run workflow**에서 `mode`(`test`/`release`), `qt_mode`(`static` 기본/`dynamic` 폴백), `crt_mode`(`mt` 기본/`md` 폴백)를 선택해 실행한다. `static` 모드는 캐시된 정적 Qt 키트로 0-DLL Portable ZIP을 빌드하며 캐시 미스 시 즉시 실패해 `qt-static-cache.yml` 선실행을 안내한다. `test` 모드에서는 `RP_REQUIRE_MANIFEST_INTEROP=1`로 매니페스트 상호운용 검사를 강제한다.
- **GitHub Releases 자동 패키징·서명 ([.github/workflows/release.yml](.github/workflows/release.yml))**: 태그 푸시 자동 게시 없이 **Actions → Release → Run workflow**(`workflow_dispatch`) 단일 명시 경로로만 실행하며 태그별 `concurrency`로 동시 실행을 직렬화한다(`prepare` → `test-windows`·`build-windows` 병렬 → `publish` 또는 `preview-unsigned`).
  - `stable` 채널은 `vX.Y.Z`, `beta` 채널은 `vX.Y.Z-beta.N` 태그 형식을 강제하고 기준 버전(`X.Y.Z`)과 `Cargo.toml` 버전 일치, 오프라인 소스 묶음(`rusty-plumber-<태그>-source.tar.gz`), 공식 Qt 6.12.1 GPL-3.0-only §6(d) 대응 소스(`qtbase-everywhere-src-6.12.1.tar.xz`, `qttranslations-everywhere-src-6.12.1.tar.xz`, 고정 SHA-256 검증)와 `qt-static-build-info.txt`, Windows 정적 0-DLL 테스트 통과 및 **Portable ZIP 단일 배포 (`rusty-plumber-<태그>-windows-x64-portable.zip`)**, `SHA256SUMS.txt` 생성을 자동 수행한다. 구 C# 단일 EXE 런처(`-SingleExe`)는 릴리스 산출물에서 제외되었으며, 워크플로의 모든 GitHub Actions는 전체 커밋 SHA로 고정한다.
  - 업데이트 서명 활성화를 위해 저장소 **Variables**에 `RP_UPDATE_PUBKEY_HEX`(Ed25519 공개 키 64자리 16진수, 선택적으로 `RP_UPDATE_MANIFEST_URL`, 베타 채널 사용 시 별도의 롤링 HTTPS 피드 주소 `RP_UPDATE_BETA_MANIFEST_URL`)를 등록하고, 보호된 GitHub **Environment**(`release-signing`, 필수 승인자 및 기본 브랜치 제한 필수)의 **Secrets**에 `RP_UPDATE_SIGNING_KEY_PEM`(Ed25519 개인 키 PEM)을 등록한다. 서명 릴리스는 보호된 기본 브랜치(`default_branch`)에서만 실행할 수 있으며, 개인 키는 Windows 컴파일 잡에 전달하지 않고 `publish` 잡에서만 기본 브랜치의 `scripts/release-manifest.py`(`sparse-checkout-cone-mode: false`)로 매니페스트 생성·서명·검증과 공개 키 일치 확인에 사용한다.
  - `beta` 채널은 항상 `vX.Y.Z-beta.N` 태그·`prerelease: true`·`--prerelease --latest=false`를 강제하고 `stable` URL이나 고정 버전 태그 URL이 아닌 별도의 롤링 HTTPS 피드(`RP_UPDATE_BETA_MANIFEST_URL`)를 요구한다. `publish`는 GitHub Release에 베타 자산을 게시한 뒤 요약(Step Summary)에 매니페스트·서명의 SHA-256을 출력하므로, 운영자는 두 파일을 외부 롤링 베타 피드 호스트에 업로드한 뒤 `curl`과 `scripts/release-manifest.py verify`로 재조회 검증해야 다음 베타 버전을 클라이언트가 발견할 수 있다.
  - 게시 직전 GitHub API의 HTTP 상태를 엄격히 구분(404만 미존재로 허용, 403·5xx·통신 오류는 중단)해 기존 릴리스 중복 여부와 원격 태그가 가리키는 실제 커밋을 다시 검증한다(저장소 태그 보호 규칙으로 `v*.*.*` 생성·이동·삭제 제한 필수).
  - GitHub Release 등록(초안 포함)은 서명된 릴리스(`publish`)에서만 수행한다. 공개 키가 없는 `workflow_dispatch`(`draft: true`) 실행은 권한이 읽기 전용인 `preview-unsigned` 잡으로 분기해 GitHub Release를 만들지 않고 Actions 아티팩트(`release-unsigned-preview-<태그>`)만 업로드한다.

별도 루프백 검사는 위 개발자 명령 창에서 Qt bin 폴더를 PATH에 추가한 후 `cargo test --locked --target x86_64-pc-windows-msvc local_ssh -- --ignored`로 실행한다. 일회성 키와 임시 포트를 사용한다. 실제 Windows 드롭과 한글 IME는 기본 플랫폼에서 별도로 시험한다.

### GitHub Releases 업데이트 빌드 설정 및 매니페스트 생성

업데이트 확인 기능을 활성화하려면 컴파일 시 아래 환경 변수를 지정한다. `RP_UPDATE_MANIFEST_URL` 또는 `RP_UPDATE_PUBKEY_HEX` 중 하나라도 비어 있으면 개발 빌드로 동작해 **미설정 (개발 빌드)**로 표시되고 네트워크 조회를 수행하지 않는다.

| 환경 변수 | 설명 |
|---|---|
| `RP_UPDATE_MANIFEST_URL` | `release-manifest.json`의 HTTPS URL (예: `https://github.com/cinornu/Rusty-Plumber/releases/latest/download/release-manifest.json`) |
| `RP_UPDATE_PUBKEY_HEX` | Ed25519 공개 키 32바이트(64자리 16진수) |
| `RP_UPDATE_CHANNEL` | 선택 사항. 배포 채널명(기본값: `stable`, 매니페스트의 `--channel`과 일치해야 함) |

릴리스 매니페스트 생성, 서명, 검증과 공개 키 16진수 변환에는 [scripts/release-manifest.py](scripts/release-manifest.py)를 사용한다. 서명·검증·공개 키 추출은 `openssl` 명령을 사용하며, 런타임 매니페스트 조회와 패키지 내려받기는 시스템의 `curl`(Windows는 `%SystemRoot%\System32\curl.exe`, Linux는 `curl`)을 사용한다.

```sh
python3 scripts/release-manifest.py pubkey-hex --pubkey release-pub.pem
python3 scripts/release-manifest.py generate \
  --version 1.2.3 \
  --channel stable \
  --expires-days 90 \
  --notes-file RELEASE_NOTES.md \
  --package windows:x86_64:portable-zip:target/rusty-plumber-windows-x64-release.zip \
  --out release-manifest.json
python3 scripts/release-manifest.py sign \
  --manifest release-manifest.json \
  --key release-priv.pem \
  --out release-manifest.json.sig
python3 scripts/release-manifest.py verify \
  --manifest release-manifest.json \
  --sig release-manifest.json.sig \
  --pubkey release-pub.pem
```

- `--channel` 기본값은 `stable`이며, `--expires-days`(기본값 `90`) 대신 `--expires-at`으로 만료 시각을 직접 지정할 수 있다.
- 개인 키 유출이나 키 교체/철회가 필요하면 새 Ed25519 키 쌍으로 교체해 재빌드·재배포해야 하며, 구버전 바이너리에 내장된 공개 키로는 새 서명을 검증할 수 없다.
- 자동 교체는 기본 `<앱 폴더>/userdata` 경로를 사용하는 Windows Portable ZIP만 지원하며, 사용자 지정 `--data-dir`, Windows 단일 EXE, 별도 설치판(Installer), Linux에서는 알림과 수동 다운로드 안내만 제공한다.
- Windows Portable ZIP 교체 직후 헬퍼는 `verifying` 저널 상태에서 `rusty-plumber.exe --verify-install`로 새 실행 파일의 기본 로드와 정확한 버전 일치(15초 제한)를 확인한 뒤, 성공 시에만 `pending_boot`로 전환하고 실패 시 `rollback_required`로 전환해 즉시 롤백 및 `failed-version.json` 격리를 수행한다. 정상 GUI 창 표시 이후에야 백업과 저널을 정리한다.
- 교체 도중 중단된 업데이트를 복구할 때 새 실행 파일이 기동하지 못하면 독립 복구 스크립트 `userdata/data/update/recover-update.ps1`를 실행해 `rollback_required` 영속화, 백업 원본 SHA-256 검증·복원, 실패 버전 격리를 함께 수행하고, 정상 기동이 가능하면 `rusty-plumber --recover-update`(Windows는 `rusty-plumber.exe --recover-update`가 내장 복구 스크립트를 직접 실행)를 실행한다. 미복구 저널이 남아 있으면 새 업데이트 확인과 적용이 차단된다.

## 현재 개발 환경에서 빠른 검사

공통 화면은 Qt Fusion과 [팔레트 및 도구 아이콘](ui/theme.h), [Qt 스타일시트](assets/workspace.qss)를 사용한다. 스타일시트는 Qt 리소스로 포함되므로 변경 후 다시 빌드한다. `--self-test`에서 패널 크기 조절과 분할선의 드래그 영역을 확인하고, 100% 배율에서는 가로·세로 경계선의 색과 두께도 검사한다.

탭의 연결 상태 점검과 세션 정보는 시스템의 ICMP `ping`을 사용한다. Windows에서는 시스템 디렉터리의 `PING.EXE`, Linux에서는 `/usr/bin/ping` 또는 `/bin/ping`을 사용한다. Arch 계열에서 누락됐다면 `sudo pacman -S --needed iputils`로 설치한다. 기본 검사는 합성 응답을 사용한다. 실제 루프백 측정은 빌드 후 `QT_QPA_PLATFORM=offscreen RP_TEST_PING=1 target/debug/rusty-plumber --self-test`로 확인한다. Windows에서는 `set RP_TEST_PING=1` 후 `rusty-plumber.exe --self-test`를 실행한다. ICMP가 허용된 환경이 필요하다.

CachyOS x86_64 GNU/Linux, glibc, Qt 6.12.1, GCC 16.2.1, LLD, Rust 1.100.1에서 확인했다. Arch 계열에서 별도 설치가 필요하면 `sudo pacman -S --needed base-devel qt6-base lld rustup` 후 `rustup toolchain install stable --component rustfmt`를 사용한다. C++ 정리에는 선택적으로 clang 패키지의 clang-format을 쓴다.

```sh
sh scripts/check.sh
sh scripts/check.sh loopback
sh scripts/check.sh sftp
sh scripts/check.sh openssh
sh scripts/check.sh fish
sh scripts/check.sh run
sh scripts/check.sh run --cpu
```

첫 명령은 Rust 포맷, 단위 검사, Qt offscreen 검사를 한 번에 수행한다. 이 작업 폴더에 설치한 `.local-tools/`가 있으면 해당 Rustup과 Cargo를 사용한다. 다른 복사본에서는 시스템 PATH의 도구를 사용한다. 최초 의존성 다운로드 후에는 `CARGO_NET_OFFLINE=true sh scripts/check.sh`로 재검사할 수 있다. Qt 라이브러리 확인은 `ldd target/debug/rusty-plumber`로 수행한다. Linux 정식 이식 검수는 별도로 진행한다.

네 가지 통합 검사 모드는 각각 해당 바이너리의 테스트 이름 전체를 지정해 한 건만 실행한다. 지정한 테스트의 성공과 통과 건수 1을 모두 확인한다. 0건이거나 다른 이름이 실행되면 실패한다. 테스트 이름을 변경할 때는 `cargo test --locked --bin rusty-plumber -- --ignored --list` 결과를 [검사 스크립트](scripts/check.sh)와 대조한다.

`loopback`은 임시 포트에서 합성 SSH 서버와 통신한다. `sftp`는 Linux에서 OpenSSH의 sftp-server를 임시 디렉터리와 로컬 소켓 쌍으로 실행한다. Arch 계열은 `sudo pacman -S --needed openssh`로 설치할 수 있다. sshd 서비스 시작이나 실계정은 필요 없다. 소켓이 제한된 셸에서는 통합 검사를 실행할 수 없다.

`openssh`는 일반 사용자로 실행한다. 로컬 `/usr/bin/sshd -i`를 소켓 쌍에만 연결하고 임시 키와 임시 SFTP 디렉터리로 승인, 목록, 받기, 보내기를 검사한다. 시스템 SSH 설정과 사용자 인증 파일을 수정하지 않는다. 저장소 상위 디렉터리의 쓰기 권한이 넓으면 OpenSSH가 임시 키 파일을 거절할 수 있다. `fish`는 Linux에서 fish의 사용자 설정을 읽지 않고 상태 명령을 검증한다. Arch 계열에서는 `sudo pacman -S --needed openssh fish`로 두 검사 도구를 설치할 수 있다.

### 화면 분할 검사

- Qt 6 Widgets의 `QSplitter`와 기존 세션 위젯을 사용한다. 추가 의존성은 없다. [분할 사용법](USAGE.md#터미널-나란히-보기)에 따라 같은 창에서 두 탭을 분할한다.
- `sh scripts/check.sh`에서 좌우·상하 분할, 비율 변경, 포커스와 전송 표시, 세 번째 영역 추가·종료, 해제와 창 이동을 검사한다. 같은 창의 변경 두 건이 한 번에 처리되고 숨긴 탭의 프레임 요청 수는 늘지 않는지 확인한다.
- Windows 실기에서는 두 시험 서버를 사용해 셸 PID·작업 경로·출력, 전송과 붙여넣기 대상을 확인한다. 프레임 수는 기본 상한에서 60초 동안 창 단위로 측정한다. 각 영역의 갱신 횟수를 합산하면 같은 프레임을 중복 집계할 수 있다.

### 파일 패널과 기록 회귀 검사

- `CARGO_NET_OFFLINE=true sh scripts/check.sh`로 Rust 기본 검사와 Qt offscreen 검사를 실행한다. 접속 기록의 호스트·포트별 아이콘과 시각, 파일 패널 제목 표시줄의 위아래 여백, 실행 비트가 없는 `.sh`의 아이콘, 9pt 목록과 2배율 아이콘, 경로를 편집한 상태에서 새로고침과 Esc 복원, 한영 전환을 확인한다. 추가 배율 검사는 `QT_QPA_PLATFORM=offscreen QT_SCALE_FACTOR=1.5 target/debug/rusty-plumber --self-test`로 실행한다.
- 같은 Qt 검사에서 세션 탭의 `[입력한 호스트:포트]` 표시가 분리·복귀 후 유지되는지 확인한다. 파일 도구 모음은 아이콘 5개의 순서, 아이콘 전용 표시, 한영 도움말과 SFTP 실패 시 다시 연결 전환을 검사한다. 아이콘은 [기존 Qt 그리기 코드](ui/theme.h)로 만들며 추가 패키지가 필요 없다.
- `sh scripts/check.sh sftp`는 임시 홈에서 한글·공백 상대 경로와 절대 경로, 실행 권한 비트, 일반 파일·없는 폴더·링크 진입 거부, 경로 실패 후 목록 버전 보존과 파일 왕복을 검사한다. 접근 금지 폴더 검사는 로컬 계정에서 실제로 폴더 열기가 거부될 때 실행한다.
- 수동으로는 서로 다른 두 서버에서 경로 편집 후 탭을 바꿨다 돌아오고, 전송 중 다른 탭에서 탐색해 원래 전송의 서버와 경로가 유지되는지 확인한다. 좁은 창에서 도구 모음 끝의 펼침 메뉴와 진행 표시도 확인한다.
- 원격 파일 메뉴는 일반 파일과 빈 폴더 삭제, 파일·폴더 이름 변경, 파일 다운로드를 지원한다. `sh scripts/check.sh sftp`는 삭제와 이름 변경, 비어 있지 않은 폴더·심볼릭 링크·이름 충돌 거부를 검사한다. Qt 검사에서 세션 닫기 문구와 창 테두리 예외, ASCII 아트와 기록 설정도 확인한다.

## 번역과 아이콘

기본 언어는 한국어다. 영어 원문은 Qt UI 코드에 있고 한국어 카탈로그 [ko.ts](i18n/ko.ts)와 컴파일된 [ko.qm](i18n/ko.qm)을 함께 관리한다. Qt의 QTranslator와 Qt Linguist를 사용하며 앱 번역과 PNG는 [app.qrc](assets/app.qrc)를 통해 내장한다. Qt 표준 대화상자 번역은 배포본의 Qt translations 폴더에 `qtbase_ko.qm`도 포함한다. 운영체제가 제공하는 파일 선택기 등은 시스템 언어를 따를 수 있다.

1. 새 UI 문구는 `UiText::tr`로 표시하고 기존 창에서 유지할 항목은 `QT_TRANSLATE_NOOP`와 `Captions`로 등록한다. Rust가 반환하는 고정 메시지는 [core.h](i18n/core.h)에 같은 영어 원문을 추가한다. 호스트명, 경로, 사용자 데이터는 번역 키에서 분리한다.
2. 카탈로그 갱신에는 Qt 6.12.1의 Linguist, lupdate, lcheck, lrelease를 사용했다. Arch 계열은 `sudo pacman -S --needed qt6-tools qt6-translations`로 설치한다. 저장소에 .qm이 포함되므로 일반 빌드에는 번역 도구가 필요 없다.
3. 새 언어를 추가할 때는 `ko.ts`를 Qt Linguist에서 해당 언어 코드의 TS 파일로 저장하고 대상 언어와 번역을 바꾼다. [scripts/translations.sh](scripts/translations.sh)를 `sh scripts/translations.sh`로 실행해 추출·검사·컴파일한다. 내용이 같은 .ts와 .qm은 수정 시각을 유지해 불필요한 재빌드를 피한다. 미완료 문구가 나오면 번역 후 다시 실행한다. 새 .qm을 app.qrc의 `i18n/<언어 코드>.qm`으로 등록하면 언어 목록에 자동으로 포함된다.
4. [아이콘 원본과 생성 기록](assets/ICON.md)을 참고한다. Windows MSVC 빌드는 [app.rc](assets/app.rc)의 ICO를 실행 파일에 넣는다. Linux 데스크톱 메뉴에 설치할 때는 실행 파일을 PATH에 두고 [desktop 항목](assets/rusty-plumber.desktop)을 applications 폴더에, [PNG](assets/rusty-plumber.png)를 icons/hicolor/256x256/apps 폴더에 256픽셀로 변환해 배치한다. 개발 빌드 자체는 사용자 데스크톱 설정을 바꾸지 않는다.

## 세션 검색과 렌더링 확인

`sh scripts/check.sh`에서 기록의 탭 격리, 줄바꿈 복원, 숨김 문자 제외, 대소문자와 특수문자 처리, 종료 후 검색 창과 설정 항목을 검사한다. 수동 확인 시 두 탭에서 서로 다른 합성 로그를 출력하고 **보기 → 세션 검색**으로 선택한 탭의 결과만 나오는지 확인한다. 설정 창의 CPU 복귀 사유, OpenGL 장치 이름과 FPS 상한은 실제 가속 환경에서도 대조한다.

## SSH 로그인 검사

호스트 키 검증 후 계정명과 비밀번호 또는 개인 키로 인증한다. `russh`의 `key-encryption` 기능을 사용한다. 개인 키 파일 읽기와 암호 해제는 Rust 작업 스레드에서 수행한다. 키 형식, 암호 또는 서버 승인 오류가 발생하면 다른 방식으로 자동 재시도하지 않는다.

- Qt offscreen 검사는 계정·암호 위치 유지, SSH 키 영역 펼치기와 접기, 파일명 표시, 여러 줄 입력·붙여넣기, 눈 버튼의 표시와 숨김, 가린 본문 복사 차단과 키 암호 초기화를 확인한다.
- 터미널 붙여넣기 자체 검사는 CRLF·LF·CR 및 혼합 줄바꿈을 미리보기 전에 LF로 통일하고, 일반 전송과 bracketed paste에서 원래 빈 줄·마지막 개행을 보존하는지 검사한다.
- 네이티브 Wayland에서 `--self-test`를 실행하면 합성 확인창이 닫힌 뒤 포커스가 늦게 돌아올 때 한 번만 처리하고, 입력 대상을 전환하면 취소하는지 검사한다. 이 검사는 클립보드를 읽거나 SSH로 전송하지 않는다. offscreen 검사와 구분한다.
- `loopback`은 합성 서버에서 비밀번호와 개인 키 본문을 시험한다. `openssh`는 현재 로컬 계정명과 임시로 만든 암호화된 Ed25519 키 및 임시 `authorized_keys`로 잘못된 키 암호와 정상 로그인, SFTP를 검사한다.
- Windows에서는 키 파일 선택 창에서 한글과 공백이 들어간 경로를 시험한다. 시험용 키를 붙여넣고 전환·취소·재접속한 뒤 이전 비밀값이 다시 사용되지 않는지 확인한다.

### 창 이동과 저장 안정성 검사

- Qt offscreen 검사에서 마지막 탭을 일반 창과 분리 창으로 이동하고 빈 원본만 사라지는지 확인한다. 이동 뒤 기본 창의 X는 전체 종료를 한 번 확인해야 한다. 원격 경로에 포커스가 있을 때 연결 종료 직후 S·Enter가 터미널로 넘어가지 않는지도 검사한다. `RP_TEST_PING=1`은 주소를 지웠다가 같은 주소 또는 다른 루프백 주소로 바꾼 뒤 새 측정값을 확인한다.
- [저장 처리](src/storage.rs)는 호스트 키와 계정 파일에 적용한다. Linux는 파일과 [상위 디렉터리를 동기화](https://man7.org/linux/man-pages/man2/fsync.2.html)한다. Windows는 기존 의존성 windows-sys 0.61.2의 [MoveFileExW](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-movefileexw)를 WRITE_THROUGH로 호출한다. 삭제 시 같은 디렉터리의 임시 이름으로 먼저 이동한 뒤 제거한다. 그 사이 강제 종료되면 앱이 읽지 않는 임시 파일이 남을 수 있다.
- `cargo test --locked`는 임시 폴더에서 한글 경로, 생성 충돌, 교체와 삭제, 주소 정리 실패 후 지문 철회, 계정 기록 실패 시 재잠금을 확인한다. 실제 전원 차단 내구성은 별도 시험이 필요하다. Windows 실기에서는 테스트 전용 설정 폴더에서 계정 삭제·초기화와 지문 철회 후 재시작해 확인한다.

### 접속 오류와 빈 세션 그림 검사

- `sh scripts/check.sh`에서 실패 원인 유지, 취소 구분, 세션 안의 한국어 오류 표시, 대화상자 상단의 드래그 가능 영역과 입력 위젯 제외, ANSI 색상 검증과 점자 렌더링을 검사한다. `sh scripts/check.sh loopback`은 개인 키 인증 거부와 호스트 키 불일치가 이전 기록과 저장 파일에 한 번씩 남고 합성 비밀값이 포함되지 않는지 확인한다.
- `RP_TEST_ART`에 UTF-8 그림 경로를 지정하고 `--self-test`를 실행하면 [불러오기](ui/dialogs.h)와 [화면 표시](ui/art.h)를 검사한다. 선택적으로 `RP_TEST_ART_PREVIEW`에 아직 없는 파일 경로를 주면 미리보기 PNG도 저장한다. 각 변은 최대 4,096픽셀이다.
- [Fastfetch 로고 형식](https://github.com/fastfetch-cli/fastfetch/wiki/Logo-options)의 색상 자리표시자와 ANSI SGR 색상 코드를 [설정 검증기](src/settings.rs)에서 처리한다. 외부 명령을 호출하지 않는다. 그림 원본은 포함하지 않는다.

### 설정과 세션 보호 검사

- `sh scripts/check.sh`에서 설정 다섯 탭과 휠 차단, 프레임 제한 표시와 숫자 값, 기존 설정 호환성, ASCII와 투명 PNG 전환 및 `>_` 위치를 검사한다. [빈 화면 설정](USAGE.md#빈-세션-화면)의 이미지는 Qt 이미지 리더로 읽고 256×256 안에 맞춘 PNG를 Base64로 저장한다. 별도 의존성은 없다. Windows 배포본에서도 JPEG 플러그인과 PNG·BMP 로드를 확인한다.
- `memory_warning_mib`의 기본값은 1024다. 셀과 행 크기, 화면과 스크롤, 재접속 기록을 합산한 예상값을 쓴다. 모의 복원을 거절한 뒤 다음 실행에서 원래 배치가 열리는지 확인한다. 이전 기록은 UTF-8 경계에서 페이지를 나누며, 모든 페이지를 이었을 때 원본과 같은지 검사한다.
- [russh-sftp 4의 목록 조회](https://docs.rs/russh-sftp/4.0.0/src/russh_sftp/client/session.rs.html)는 결과를 모아 반환한다. 목록을 수신하는 동안 바이트 수와 전체 시간을 제한하고, 반환된 항목 수를 검사한다. 모의 서버로 무응답·계속되는 응답·10,001개 항목을 시험한다. `sh scripts/check.sh sftp`에서는 4 MiB보다 큰 파일을 로컬 OpenSSH SFTP 서버와 왕복한다.
- Windows 한글 입력기에서 [조합 확정](https://doc.qt.io/qt-6/qinputmethod.html#commit) 뒤 Tab과 붙여넣기 순서, 포커스 이동 시 미확정 글자 취소를 확인한다. `RP_TEST_GL=1` 자체 검사는 GPU 실패 후 같은 설정을 재적용해도 재시도하지 않는지, 끄고 다시 켜면 같은 세션으로 화면을 그리는지 확인한다.

### 작업 공간 복구 검사

[사용법](USAGE.md#작업-공간-복구)에 따라 임시 설정 폴더와 합성 주소만 사용한다. `settings.toml`의 `workspace_mode`는 0 꺼짐, 1 비정상 종료 시에만, 2 시작 시 확인, 3 정상 종료 후 자동 복원이다. [Qt 배치 처리](ui/recovery.h)에서 연속 변경을 모으고 30초마다 누락된 변경을 확인한다. [Rust 저장소](src/recovery.rs)는 `data/recovery/current.json`과 `previous.json`을 관리한다. 버전과 SHA-256은 파일 손상 확인용이다. 주소와 배치는 암호화되지 않는다.

- `sh scripts/check.sh`로 기존 설정의 기본값, 손상된 최신 파일과 이전 세대, 동시 쓰기 방지, 분리 창과 분할 탭의 복원, 복구 보류와 개별 닫기, 서버 기록 해제 시 배치 정리를 확인한다. `sh scripts/check.sh loopback`에서 복원한 탭을 수동 재접속하여 호스트 키 승인 전 인증이 중단되는지 확인한다.
- Windows 실기에서는 분리 창을 두 번째 모니터로 옮긴 뒤 기본 창의 X로 종료하고 모니터를 제거한다. 정상 재실행과 시험 VM의 강제 종료를 구분해 복원 시각, 탭 수, 화면 범위, 재접속 전 네트워크 동작을 확인한다. 파일 쓰기 실패와 전원 차단 시험은 별도로 진행한다.

### 암호화된 최근 출력 복구 검사

[사용법](USAGE.md#최근-터미널-출력-복구)에 따라 합성 출력과 임시 설정 폴더로 검사한다. `recover_output`은 기본 false다. 서버 기록과 배치 복구가 모두 켜져 있어야 활성화된다. 추가 의존성은 없다.

- [계정 저장소](src/vault.rs)의 암호화된 본문 안에 별도의 무작위 256비트 키를 넣는다. 이전 계정 배열도 읽을 수 있다. 출력 복구를 켜면 구버전의 계정 파일 읽기와 호환되지 않을 수 있다. [출력 저장](src/recovery.rs)은 [RustCrypto AES-GCM](https://docs.rs/aes-gcm/0.11.1/aes_gcm/)을 사용한다. 저장할 때마다 새 96비트 nonce를 쓰고 탭 식별자·호스트·포트를 인증한다. 일반 설정과 배치 JSON에 본문과 키를 넣지 않는다.
- `cargo test --locked`에서 비활성 기본값, 한글 경계, 보이지 않는 문자 제외, 다른 탭의 파일 대입·변조 거부, 잠금 후 대기 작업 무효화, 키 변경·재시작, 변경 없는 주기와 닫힌 탭 정리를 검사한다. `sh scripts/check.sh loopback`에서는 합성 SSH 서버의 한글 응답을 암호화한 뒤 복원 탭에서 검색과 수동 파일 저장을 확인한다.
- `sh scripts/check.sh`의 Qt 모의 검사에서는 같은 서버 두 탭의 분할과 분리 창 한 개를 복원하고 잠금 그룹의 수, 잠금 해제, 재잠금, 일반 탭 격리와 설정 해제를 확인한다. Windows에서 시작 로그인 취소, 실제 화면 잠금, 수동·유휴 잠금, 비정상 종료와 디스크 쓰기 실패를 별도 확인한다.

### 접속 프로필 검사

[프로필 사용법](USAGE.md#접속-프로필과-별칭)에 따라 합성 주소와 별칭을 사용한다. 기존 `sessions.sqlite3`는 최초 실행 시 `sites` 테이블에 빈 별칭 열을 추가한다. 이름과 포트의 기존 키를 유지한다. `settings.toml`의 `record_history`는 기본값이 `true`다.

- `sh scripts/check.sh`에서 이전 DB 읽기와 재시작, 포트별 별칭 분리, 접속 기록 삭제 뒤 즐겨찾기 보존, 설정 변경, 새 즐겨찾기 등록과 두 줄 표시, 전체 삭제 시 기본 취소를 검사한다. 합성 세션으로 기록을 껐다 켜도 이미 열린 연결은 소급해서 기록하지 않는지 확인한다.
- 실기에서는 기록 저장을 끈 뒤 시험 서버 접속과 재접속, 앱 재시작을 거쳐 기존 시각이 그대로인지 확인한다. 기록 저장을 다시 켜면 다음 성공한 접속부터 갱신되어야 한다. 계정 선택과 호스트 키 확인은 계속 적용한다.

### 호스트 키 관리 검사

- [사용 절차](USAGE.md#호스트-키-조회와-재등록)에 따라 새 주소를 저장할 때만 `hosts/<해시>.json`을 작성한다. 지문은 기존 파일에 그대로 보관하며 [신뢰 검증](src/trust.rs)은 주소 메타데이터를 신뢰 근거로 사용하지 않는다. 이전 키는 이력·즐겨찾기 또는 직접 조회로 확인할 수 있다.
- `sh scripts/check.sh`로 주소와 포트 구분, 이전 버전 자료, 주소와 해시 불일치, 삭제 직전 지문 재검사, Qt 조회 및 삭제 취소·확정을 검사한다. `sh scripts/check.sh loopback`은 임시 서버 키를 교체해 인증 중단, 명시적 삭제와 재승인, 저장 계정의 자동 전송 차단을 확인한다. 로그인 대기 중 키가 삭제된 경우도 포함한다.

### 저장 계정 검사

[사용법](USAGE.md#마스터-비밀번호와-저장-계정)에 따라 가짜 계정만 사용한다. 일반 설정에는 비밀번호를 기록하지 않으며, 접속 이력과 별도인 `accounts.rpv`에 로그인 정보를 암호화한다. [Rust 구현](src/vault.rs)은 Argon2id와 AES-256-GCM을 사용한다. [RFC 9106 제4절](https://www.rfc-editor.org/rfc/rfc9106.html#section-4)의 두 번째 권장 구성으로 메모리 64 MiB, 반복 3회, 레인 4개를 사용한다. 마스터 비밀번호 설정·변경 시 새 16바이트 salt를 생성하고 저장할 때마다 새 12바이트 nonce를 생성한다. 파일 형식과 고정 매개변수를 인증하며, 변경 내용을 임시 파일에 암호화한 뒤 교체한다.

- `sh scripts/check.sh`로 잘못된 마스터 비밀번호, 변경·삭제, 변조와 동시 쓰기 거부, 서버 키·포트별 격리, 다중 계정 선택과 잠금을 검사한다. 기본 배율 Qt 자체 검사에서는 마스터 비밀번호 생성, 시작 로그인과 취소, 잠금과 초기화 확인을 임시 폴더에서 진행한다.
- `sh scripts/check.sh loopback`은 호스트 키 검증 뒤 비밀번호를 저장하고 재접속할 때 사용한다. 키 불일치로 거부한 시도에는 저장된 정보를 사용하지 않는지 확인한다.
- Windows 빌드는 SDK의 Wtsapi32를 링크한다. [세션 알림 등록](https://learn.microsoft.com/en-us/windows/win32/api/wtsapi32/nf-wtsapi32-wtsregistersessionnotification) 후 [화면 잠금 이벤트](https://learn.microsoft.com/en-us/windows/win32/termserv/wm-wtssession-change)를 처리한다. test와 release에서 계정 관리 창을 열고 Windows를 잠근 후 돌아와 재인증과 열린 셸 유지를 확인한다. 설정에서 1분으로 바꿔 입력 없이 서버 출력만 있을 때도 잠기는지 검사한다.

## 전용 창과 파일 전송 확인

기본 Qt 검사에는 세션·접속 기록·프로그램 정보 탭의 가로·세로 휠 전환 차단, 전용 창 분리·복귀, 마지막 탭의 창 재사용, 종료 후 Enter로 탭을 닫을 때 기본 창 유지와 분리 창만 닫기, 업로드 확인과 취소, 세션이 없을 때 GPU 상태 표시가 포함된다. 실제 GPU와 창 관리자가 있는 Linux 데스크톱에서는 빌드 후 `RP_TEST_GL=1 target/debug/rusty-plumber --self-test`로 터미널의 첫 프레임과 창 이동 전후의 장치 이름을 확인한다. Windows에서는 명령 프롬프트에서 `set RP_TEST_GL=1`을 실행하고 `rusty-plumber.exe --self-test`로 확인한다. 이 추가 검사는 실제 GPU를 사용할 수 있어야 하며 offscreen 모드에서는 실행하지 않는다.

GPU 가속은 두 운영체제 모두 Qt의 `QOpenGLWidget`과 `QPainter`를 사용한다. GPU 검사에서는 첫 탭을 추가하고 모의 로그인 창을 닫은 뒤 메인 창 핸들과 최소화 가능 상태를 확인한다. Windows 기본 플랫폼에서는 네이티브 창의 활성 여부와 최소화 스타일도 확인한다. 실제 SSH 연결은 만들지 않는다.

Windows의 열기·폴더 선택·로그 저장에는 Windows SDK의 공통 파일 대화상자를 사용한다. 탐색기 영역은 OS의 표시 언어를 따르고 앱이 지정한 제목과 로그 경고는 앱 언어를 따른다. 자동 검사에서는 Qt 대체 창으로 파일명, 파일 형식과 경고의 순서를 확인한다. Windows 수동 검사에서는 고정한 즐겨찾기와 드라이브, 한글 경로, 파일명과 경고 위치, 기존 로그 덮어쓰기 차단과 취소를 확인한다.

추가 UI 회귀 확인:
- **홈** 탭을 더블클릭해 RAINBOW MODE를 켰다 끈다. 기존 탭, 새 탭, 분리 창에서 기본색 글자만 바뀌고 ANSI 색상, 경고 강조, 선택 영역, 대체 화면과 복사 원문은 유지되는지 확인한다.
- **설정 → 성능**과 **설정 → 조작**의 한국어·영어 탭 이름을 확인한다. **Rogue 모드**를 저장하고 재시작해 숫자 키패드 1~9가 순서대로 `b j n h . l y k u`로 입력되는지 NumLock 양쪽에서 시험한다. 일반 숫자열과 독립 방향키, 모드를 끈 뒤의 입력을 비교한다.
- 격리한 설정에서 마스터 비밀번호가 없을 때와 잠금 해제 후에는 자물쇠와 구분선이 없어야 한다. 잠그면 연결 상태 왼쪽에 표시되고, 클릭 후 취소·오입력에는 잠금이 유지되며 올바른 입력에만 해제되어야 한다.

터미널 입력 검사는 합성 한글 선택 복사, 다른 출력이 추가된 뒤 선택 유지, Ctrl+Shift+C/V 및 Shift+Insert 처리, 여러 줄 미리 보기 취소를 포함한다. 실제 Windows에서 일반 키보드와 숫자 키패드, 한영 IME, Ctrl+C, 사용자 변경 단축키를 각각 확인한다. 분리 창의 탭을 드래그해 취소하고 원래 창에 다시 붙이는 동안 내용 노출과 포커스를 확인한다.

Windows 수동 검사에서는 GPU 가속을 켠 상태로 앱을 시작하고 첫 세션의 호스트를 입력한다. 접속 시도 중 메인 창이 사라지지 않고 인증 창을 닫은 뒤 최소화와 복원이 되는지 확인한다. 로그인 성공·취소·실패와 CPU 모드에서도 반복한다.

수동 검사에서는 두 탭 중 하나를 바탕화면으로 분리하고, 원래 창으로 끌어 넣은 뒤 세션과 전송 상태를 비교한다. 마지막 탭을 뗐다가 **원래 창으로**를 눌러 빈 창이 남지 않는지 확인한다. 한글과 공백이 포함된 파일을 원격 루트와 일반 폴더로 각각 끌어 놓고 확인창의 경로와 취소 결과를 확인한다. 원격 일반 파일을 탐색기로 끌어 내릴 때는 임시 다운로드 완료 전과 후에 각각 마우스 버튼을 놓아 본다. 같은 파일을 다시 끌기, 취소, 탭 전환, 임시 사본 정리와 왕복 SHA-256 일치를 확인한다.

### Windows 입력과 4K 화면 검사

- Windows에서는 [공통 글꼴 설정](ui/theme.h)으로 메뉴·탭·목록과 터미널에 [Qt의 NoSubpixelAntialias](https://doc.qt.io/qt-6/qfont.html#StyleStrategy-enum) 및 PreferNoHinting을 요청한다. 앱 밖의 ClearType 설정은 바꾸지 않는다. Windows 빌드의 자체 검사는 글꼴 속성을 확인한다. 실제 화면에서 어두운 바탕의 밝은 한글 세로획에 붉거나 푸른 테두리가 남는지 원본 배율로 확인한다.

- test와 release에서 **설정**의 복사 키를 지우고 Ctrl+Shift+C를 다시 입력한다. 적용 후 터미널에서 합성 문자열을 선택하고 복사한 뒤 외부 편집기에서 결과를 확인한다. Ctrl+C의 원격 전달, 복사 키 변경, 다른 앱의 전역 단축키 충돌 경고도 확인한다. Qt 합성 키 검사는 물리 키의 Windows 메시지 도착 여부를 판정할 수 없다.
- [DPI 매니페스트](assets/app.manifest)는 MSVC 링크 단계에서 실행 파일에 포함한다. Windows 4K 화면의 100%·150%·200%에서 메뉴, 탭, 파일 목록, 설정, 터미널 글자의 번짐과 잘림을 확인한다. 서로 다른 배율의 모니터 사이로 창을 옮기고 GPU 설정을 바꿔 반복한다. 화면 해상도, 배율, 렌더러와 앱 모드를 함께 기록한다.

## UI와 터미널 글꼴

UI에는 [Pretendard Variable 1.3.9](assets/Pretendard/PretendardVariable.ttf)를 Qt 리소스로 압축해 넣는다. 기본 크기는 11pt, 파일 목록은 9pt다. [OFL 원문](assets/licenses/Pretendard-OFL.txt)은 프로그램 정보와 Windows ZIP에도 포함한다. 터미널에는 기본 고정폭 글꼴 다음에 대체 글꼴을 지정할 수 있고, 별도 설치 없이 `eza`·`starship` 등의 아이콘을 표시할 수 있도록 [Nerd Fonts Symbols Only 3.5.1](assets/NerdFonts/SymbolsNerdFontMono-Regular.ttf)을 마지막 자동 보조 글꼴로 내장한다([고지](assets/licenses/NerdFontsSymbolsOnly.txt)). 설정의 `fallback_font`가 비어 있거나 설치되지 않았으면 사용자 지정 대체 글꼴을 건너뛰고 내장 심볼 글꼴과 Qt 자동 대체를 사용한다. 기존 설정 파일에서 이 항목은 생략할 수 있다.

터미널 기본 고정폭 글꼴은 배포본에 내장하지 않는다. 최초 설정 1회에 한해 시스템에 D2Coding이 설치되어 있으면 자동 선택해 설정에 저장하며, 미설치 환경이나 이후 저장 글꼴이 없을 때는 운영체제 기본 고정폭 글꼴(Windows `Cascadia Mono`/`Consolas` 등)을 사용한다. 배포 파일, 검증 해시, 고지 사항은 [THIRD_PARTY.md](THIRD_PARTY.md)에 기록했다.

## 의존성 관리

정확한 버전은 [Cargo.lock](Cargo.lock)에 고정했다. Qt는 동적 연결한다. 주요 채택 구성과 출처는 다음과 같다.

| 구성 | 개발판 버전과 라이선스 | 용도 |
|---|---|---|
| [KDAB CXX-Qt](https://github.com/KDAB/cxx-qt), [CXX](https://github.com/dtolnay/cxx) | 0.10.0, 1.0.206 · MIT 또는 Apache-2.0 | Qt 빌드와 타입 경계 |
| [Qt](https://doc.qt.io/qt-6/licensing.html) | 6.12.1 사용 · 모듈별 LGPL/GPL 또는 상용 조건 검토 | 창, 입력, 렌더링, `Qt6Core` `QThreadPool` 백그라운드 작업 |
| [russh-sftp](https://github.com/AspectUnk/russh-sftp) | 4.0.0 · Apache-2.0 | 별도 SSH 채널에서 원격 파일 조회와 전송 |
| [rusqlite](https://github.com/rusqlite/rusqlite) | 0.44.0 · MIT | 접속 기록과 즐겨찾기. bundled 기능으로 SQLite 빌드 |
| [russh](https://github.com/warp-tech/russh), [ring](https://github.com/briansmith/ring) | 0.66.1 · Apache-2.0, 0.17.14 · Apache-2.0 및 ISC | SSH, ring 백엔드 하나 |
| [alacritty_terminal](https://github.com/alacritty/alacritty) | 0.26.0 · Apache-2.0 | VT 해석과 격자 |
| [Tokio](https://github.com/tokio-rs/tokio) | 1.54.2 · MIT | 비동기 작업 |
| [serde](https://serde.rs/), [serde_json](https://github.com/serde-rs/json), [toml](https://github.com/toml-rs/toml) | 1.0.230, 1.0.157, 1.2.3 · MIT 또는 Apache-2.0 | 설정 직렬화 |
| [sha2](https://github.com/RustCrypto/hashes), [tempfile](https://github.com/Stebalien/tempfile), [zeroize](https://github.com/RustCrypto/utils), [rand](https://github.com/rust-random/rand) | 0.10.9, 3.27.0, 1.9.2, 0.10.5 · MIT 또는 Apache-2.0 | 대상 식별, 안전한 파일 생성, 인증 버퍼 정리, 전송 임시 이름과 시험 키 |

`cargo tree --locked -e features`로 엔진과 백엔드를, `cargo metadata --locked --format-version 1`로 전이 의존성과 라이선스를 대조한다. 배포 전에 [RustSec](https://rustsec.org/) 공지와 Qt 보안 공지를 확인한다. 자동 검사가 필요하면 별도 도구를 `cargo install cargo-audit --locked`로 설치한 뒤 `cargo audit`를 실행한다. 변경 시 잠금 파일 차이를 검토하고 같은 검사와 Windows 실기 시험을 반복한다.

## 라이선스와 소스 묶음

프로젝트에는 [GNU GPL 3.0 전용](LICENSE)을 적용한다. 제3자 구성 요소별 출처와 이용 조건은 [제3자 고지](THIRD_PARTY.md)에서 확인한다. 고지 생성에는 Python 3.10 이상 표준 라이브러리와 Cargo가 필요하다. Arch 계열에서는 `sudo pacman -S --needed python`으로 Python을 설치할 수 있다.

- 의존성 변경 후 `python3 scripts/notices.py`로 내장 고지를 갱신하고 앱을 다시 빌드한다.
- `python3 scripts/notices.py --check`로 잠금 파일의 의존성과 고지를 대조한다.
- `python3 scripts/notices.py --archive`로 프로젝트와 Cargo 의존성 소스를 `target/rusty-plumber-source.tar.gz`에 묶는다. 압축을 풀고 `rusty-plumber` 폴더에서 `cargo build --release --offline --locked`로 빌드한다. Rust, C++ 도구와 Qt 개발 환경은 별도로 준비한다.

이 묶음에는 Qt 소스와 런타임이 없다. 바이너리 배포 전에는 실제 사용한 Qt 버전, 모듈, 플러그인의 원본과 고지 및 재배포 조건을 별도로 확인한다.

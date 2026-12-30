<p align="center">
  <a href="../../en/build/build_linux.md">English</a> · <strong>한국어</strong>
</p>

# Linux 빌드 가이드 (x86-64 GNU/Linux)

정확한 Rust 의존성 버전은 [Cargo.lock](../../../Cargo.lock)에 고정되어 있습니다.

## 사전 준비

- **대상 플랫폼**: `x86_64-unknown-linux-gnu` (glibc 기준, musl/Alpine 미지원)
- **Rust**: **Edition 2024**를 지원하는 안정화(stable) 툴체인 (`rustfmt` 컴포넌트 권장)
- **C++ / 링커**: GCC 또는 Clang, `lld`
- **Qt**: **Qt 6.12.1** 개발 모듈 (`Core`, `Gui`, `Widgets`, `OpenGL`, `OpenGLWidgets`, `qmake6`)
- **선택 (통합 검사)**: `openssh`, `fish`
- **선택 (제3자 고지 검증 · 소스 아카이브)**: Python 3.10 이상 (표준 라이브러리만 사용)

### Arch / CachyOS 의존성 설치 예시

```sh
sudo pacman -S --needed base-devel qt6-base lld rustup
rustup toolchain install stable --component rustfmt
```

`qmake6`가 기본 경로에 없다면 실행 전 `QMAKE=/path/to/qmake6` 환경 변수를 지정합니다.

## 빌드 및 검사

```sh
sh scripts/build.sh release   # target/release/rusty-plumber
sh scripts/build.sh test      # target/debug/rusty-plumber + 테스트 바이너리
sh scripts/check.sh           # rustfmt + Rust 단위 테스트 + Qt offscreen 자체 검사
```

릴리스 바이너리 직접 확인:

```sh
target/release/rusty-plumber --verify-install
QT_QPA_PLATFORM=offscreen target/release/rusty-plumber --self-test
```

### 선택적 통합 검사

`openssh`, `fish` 패키지가 필요합니다.

```sh
sh scripts/check.sh loopback
sh scripts/check.sh sftp
sh scripts/check.sh openssh
sh scripts/check.sh fish
```

## 제3자 고지 검증 및 소스 아카이브

Python 3.10 이상 표준 라이브러리와 Cargo가 필요합니다.

```sh
python3 scripts/notices.py --check    # Cargo.lock과 assets/licenses/rust-notices.txt 대조
python3 scripts/notices.py            # 의존성 변경 후 내장 고지 갱신
python3 scripts/notices.py --archive  # 오프라인 Cargo 포함 소스 묶음 생성
```

## GitHub Actions 워크플로

- [linux.yml](../../../.github/workflows/linux.yml): Linux x86-64 빌드·검사·`.tar.gz` 패키징
- [release.yml](../../../.github/workflows/release.yml): 수동 릴리스(`workflow_dispatch`) — Windows/Linux 아카이브, `.sha256` 체크섬, 서명 매니페스트 생성 및 게시

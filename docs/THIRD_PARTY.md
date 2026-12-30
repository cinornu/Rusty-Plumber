# 제3자 구성 요소와 라이선스

Rusty Plumber의 [GPL-3.0-only 원문](../LICENSE)과 아래 구성 요소의 고지는 앱의 **도움말 → Rusty Plumber 정보**에서 확인할 수 있다.

## Rust와 네이티브 의존성

[Cargo 의존성 고지](../assets/licenses/rust-notices.txt)에 빌드 및 플랫폼별 의존성을 포함한 266개 패키지의 버전, 저장소, 라이선스와 중복을 제거한 156개 고지를 수록했다. 별도 원문 파일이 없는 Apache-2.0 패키지에는 [표준 원문](../assets/licenses/Apache-2.0.txt)을 사용했다. 갱신과 소스 묶음 생성 방법은 소스 저장소의 `README.md`에 있다.

SSH 개인 키 해석과 인증은 [russh 0.66.1](https://github.com/warp-tech/russh)과 그 의존성을 이용한다. 접속 이력과 즐겨찾기는 [rusqlite](https://github.com/rusqlite/rusqlite)의 bundled 기능으로 [SQLite](https://sqlite.org/copyright.html)를 포함한다.

저장 계정 암호화에는 RustCrypto의 [argon2 0.6.0](https://github.com/RustCrypto/password-hashes/tree/master/argon2), [aes-gcm 0.11.1](https://github.com/RustCrypto/AEADs/tree/master/aes-gcm), 키 분리(HKDF-SHA-512)에는 [ring 0.17.14](https://github.com/briansmith/ring), 운영체제 난수에는 [getrandom 0.4.4](https://github.com/rust-random/getrandom)을 사용한다. 각 패키지의 라이선스 원문과 출처는 위 Cargo 의존성 고지에 포함한다.

## Qt

Linux 배포판 및 기본 동적 개발 빌드는 Qt 6의 Core, Gui, Widgets, OpenGL, OpenGLWidgets를 동적으로 연결한다. [Qt 라이선스 안내](https://doc.qt.io/qt-6/licensing.html), [Qt 소스](https://download.qt.io/archive/qt/)와 [LGPL 3.0 원문](../assets/licenses/LGPL-3.0-only.txt)을 참고한다.

Windows 정적 링크 빌드(`-StaticQt`)는 Qt 6.12.1(`qtbase`)의 Core, Gui, Widgets, OpenGL, OpenGLWidgets, Windows·offscreen 플랫폼 플러그인 및 JPEG 이미지 포맷 플러그인(`QJpegPlugin`)을 [GPL-3.0-only](../LICENSE)로 연결한다([Qt 정적 링크 고지](../assets/licenses/Qt-static.txt)). 해당 정적 키트에 함께 링크되는 Qt 6.12.1 번들 제3자 라이브러리 6종의 공식 라이선스 원문은 [Qt 정적 제3자 고지](../assets/licenses/Qt-static-thirdparty.txt)와 정적 빌드의 **도움말 → Rusty Plumber 정보 → Qt 6** 탭에 수록한다.

- **HarfBuzz-NG 15.1.0** — MIT
- **FreeType 2 2.15.0** — FTL OR GPL-2.0-only (내장 zlib·BDF·PCF: Zlib, MIT, MIT-open-group)
- **PCRE2 10.49** — BSD-3-Clause with PCRE2 Binary-Like Packages Exception (SLJIT: BSD-2-Clause)
- **libjpeg-turbo 3.2.1** — IJG AND BSD-3-Clause
- **libpng 1.6.59** — Libpng AND libpng-2.0
- **zlib 1.4** — Zlib

정적 빌드를 외부에 공개 배포할 때는 GPL-3.0-only 제6조(d)에 따라 동일한 GitHub 저장소에서 앱 소스(각 릴리스 태그 소스 아카이브)와 실제 빌드에 사용한 Qt 대응 소스(`qtbase-everywhere-src-6.12.1.tar.xz`, `qttranslations-everywhere-src-6.12.1.tar.xz`, `qt-static-build-info.txt`)를 고정 릴리스([`qt-6.12.1-sources`](https://github.com/cinornu/Rusty-Plumber/releases/tag/qt-6.12.1-sources))로 상시 호스팅하며 각 배포 아카이브의 `.sha256` 체크섬을 함께 제공한다. 상류 링크만으로 대응 소스 제공을 대체하지 않는다.

## 내장 글꼴 (별도 저작물 · 별도 라이선스)

아래 세 글꼴은 Qt 리소스(`assets/app.qrc`)로 함께 번들되는 **별도의 저작물**이며, Rusty Plumber 코드의 `GPL-3.0-only`가 아니라 각 글꼴의 고유 라이선스 조건이 적용된다. `Yeomil Mono 1.1.2`와 `Nerd Fonts Symbols Only 3.5.1`은 원본 무수정 파일이며, UI용 `RP Sans`는 `Pretendard Variable 1.3.9`에서 정적 서브셋을 생성해 SIL OFL 1.1 조건 3에 따라 개명한 파생본이다. 각 글꼴의 원본 저작권 고지와 라이선스 고지 문서를 앱 정보와 배포 파일에 포함한다.

### Yeomil Mono 1.1.2 (터미널 기본 고정폭 글꼴)

- 제작자 Taehoon Kwon의 [공식 릴리스 v1.1.2](https://github.com/taevel02/yeomil-mono/releases/tag/v1.1.2) (`YeomilMono-TTF.zip`, SHA-256 `5b5d9cab36e601ecdc3b62e4e6b898a29286c4248c11dcb2294636a520047e94`)에서 `YeomilMono-Regular.ttf`·`YeomilMono-Bold.ttf`를 수정 없이 프로젝트(`assets/YeomilMono/`)에 포함했다.
  - `YeomilMono-Regular.ttf` SHA-256: `a43f95013a8c976cba4b9c999f438d75b8ea7630f7b9bc7db159bb6eef0bfd9e`
  - `YeomilMono-Bold.ttf` SHA-256: `00a4d22873f3d79a246de634beda33c5ece548e2b6897bce719c461298a59483`
- 영문([Geist Mono](https://github.com/vercel/geist-font), SIL OFL 1.1)과 한글([Pretendard](https://github.com/orioncactus/pretendard), SIL OFL 1.1)의 2:1 메트릭을 정렬한 터미널용 통합 고정폭 글꼴이다.
- Copyright (c) 2026 Taehoon Kwon. 예약 글꼴 이름은 `Yeomil Mono`다. [v1.1.2의 SIL Open Font License 1.1](https://github.com/taevel02/yeomil-mono/blob/v1.1.2/LICENSE)에 따라 글꼴 파일 단독 판매가 금지되며, [저작권 고지와 라이선스 전문](../assets/licenses/YeomilMono-OFL.txt)을 프로그램 정보와 배포 파일에 포함한다. 글꼴에는 이 라이선스를 유지한다.
- 설정에서 D2Coding이나 운영체제에 설치된 다른 고정폭 글꼴로 자유롭게 변경할 수 있다.

### RP Sans (Pretendard Variable 1.3.9 기반 UI 서브셋 파생본)

- 제작자 Kil Hyung-jin의 [공식 릴리스 v1.3.9](https://github.com/orioncactus/pretendard/releases/tag/v1.3.9) [PretendardVariable.ttf 원본](https://github.com/orioncactus/pretendard/blob/v1.3.9/packages/pretendard/dist/public/variable/PretendardVariable.ttf)(SHA-256 `3090ccde0442bb347aa7685d9ba8b17436a60682df6e8f92a9a670de14056e22`)에서 UI에 사용하는 Regular(400)·Bold(700) 정적 굵기와 KS X 1001 한글 2,350자·UI 문자·ASCII/기호를 추출해 프로젝트(`assets/RPSans/`)에 포함했다.
  - `RPSans-Regular.ttf` SHA-256: `ff5e89b7e6c76d0261ca0ad646e24c6789ccbc4af47b7e38bcfb04a781d7a205`
  - `RPSans-Bold.ttf` SHA-256: `bc591b4d860c873379dc86b323fbabc1980fac0a2c251c09050ce71247429f26`
- Copyright (c) 2021, Kil Hyung-jin. 원본의 예약 글꼴 이름(Reserved Font Name)은 `Pretendard`이며, [SIL Open Font License 1.1](https://github.com/orioncactus/pretendard/blob/v1.3.9/LICENSE) 제3조에 따라 수정 파생본의 글꼴 이름을 `RP Sans`로 변경했다. 글꼴 파일 단독 판매가 금지되며 [원본 저작권 고지와 라이선스 전문](../assets/licenses/Pretendard-OFL.txt)을 프로그램 정보와 배포 파일에 포함한다. 파생 글꼴에도 SIL OFL 1.1 라이선스를 유지한다.

### Nerd Fonts Symbols Only 3.5.1

- [Nerd Fonts 공식 릴리스 v3.5.1](https://github.com/ryanoasis/nerd-fonts/releases/tag/v3.5.1)의 `NerdFontsSymbolsOnly.tar.xz`에서 `SymbolsNerdFontMono-Regular.ttf`를 수정 없이 프로젝트(`assets/NerdFonts/SymbolsNerdFontMono-Regular.ttf`)에 포함했다. SHA-256은 `fe471e538392f51910faab985fa8e192a39dd3426125edd15b71b3680df0e749`이다.
- 터미널 출력에서 Nerd Font 아이콘(PUA 글리프)을 별도 폰트 설치 없이 표시하기 위한 자동 보조 글꼴로만 사용한다.
- Nerd Fonts 프로젝트는 MIT 라이선스이며, 포함된 상류 아이콘 세트에는 MIT, Apache-2.0, SIL OFL 1.1, CC BY 4.0, The Unlicense가 함께 적용된다. MIT 전문과 상류 아이콘 세트 라이선스 참조 목록은 [고지 파일](../assets/licenses/NerdFontsSymbolsOnly.txt)(Apache-2.0 전문은 [Apache-2.0.txt](../assets/licenses/Apache-2.0.txt))과 앱의 프로그램 정보, 배포 파일에 포함한다.

라이브러리의 버전과 빌드 방법은 소스 저장소의 `README.md`를 참고한다. 배포 전 전이 의존성과 Qt 재배포 고지는 별도로 확인한다.

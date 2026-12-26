# 제3자 구성 요소와 라이선스

Rusty Plumber의 [GPL-3.0-only 원문](LICENSE)과 아래 구성 요소의 고지는 앱의 **도움말 → Rusty Plumber 정보**에서 확인할 수 있다. [아이콘 출처](assets/ICON.md)는 별도 문서에 기록했다.

## Rust와 네이티브 의존성

[Cargo 의존성 고지](assets/licenses/rust-notices.txt)에 빌드 및 플랫폼별 의존성을 포함한 266개 패키지의 버전, 저장소, 라이선스와 중복을 제거한 156개 고지를 수록했다. 별도 원문 파일이 없는 Apache-2.0 패키지에는 [표준 원문](assets/licenses/Apache-2.0.txt)을 사용했다. 갱신과 소스 묶음 생성 방법은 [빌드 안내](README.md)에 있다.

SSH 개인 키 해석과 인증은 [russh 0.66.1](https://github.com/warp-tech/russh)과 그 의존성을 이용한다. 접속 이력과 즐겨찾기는 [rusqlite](https://github.com/rusqlite/rusqlite)의 bundled 기능으로 [SQLite](https://sqlite.org/copyright.html)를 포함한다.

저장 계정 암호화에는 RustCrypto의 [argon2 0.6.0](https://github.com/RustCrypto/password-hashes/tree/master/argon2), [aes-gcm 0.11.1](https://github.com/RustCrypto/AEADs/tree/master/aes-gcm), 운영체제 난수에는 [getrandom 0.4.4](https://github.com/rust-random/getrandom)을 사용한다. 세 패키지의 라이선스는 MIT 또는 Apache-2.0이며 원문과 출처는 위 Cargo 의존성 고지에 포함한다.

## Qt

기본 개발판은 Qt 6의 Core, Gui, Widgets, OpenGL, OpenGLWidgets를 동적으로 연결한다. [Qt 라이선스 안내](https://doc.qt.io/qt-6/licensing.html), [Qt 소스](https://download.qt.io/archive/qt/)와 [LGPL 3.0 원문](assets/licenses/LGPL-3.0-only.txt)을 참고한다.

Windows 정적 링크 빌드(`-StaticQt`)는 Qt 6.12.1(`qtbase`)의 Core, Gui, Widgets, OpenGL, OpenGLWidgets, Windows·offscreen 플랫폼 플러그인 및 JPEG 이미지 포맷 플러그인(`QJpegPlugin`)을 [GPL-3.0-only](LICENSE)로 연결한다([Qt 정적 링크 고지](assets/licenses/Qt-static.txt)). 해당 정적 키트에 함께 링크되는 Qt 6.12.1 번들 제3자 라이브러리 6종의 공식 라이선스 원문은 [Qt 정적 제3자 고지](assets/licenses/Qt-static-thirdparty.txt)와 정적 빌드의 **도움말 → Rusty Plumber 정보 → Qt 6** 탭에 수록한다.

- **HarfBuzz-NG 15.1.0** — MIT
- **FreeType 2 2.15.0** — FTL OR GPL-2.0-only (내장 zlib·BDF·PCF: Zlib, MIT, MIT-open-group)
- **PCRE2 10.49** — BSD-3-Clause with PCRE2 Binary-Like Packages Exception (SLJIT: BSD-2-Clause)
- **libjpeg-turbo 3.2.1** — IJG AND BSD-3-Clause
- **libpng 1.6.59** — Libpng AND libpng-2.0
- **zlib 1.4** — Zlib

정적 빌드를 외부에 공개 배포할 때는 GPL-3.0-only 제6조(d)에 따라 앱의 오프라인 소스 묶음(`rusty-plumber-<태그>-source.tar.gz`)과 함께 실제 빌드에 사용한 Qt 대응 소스(`qtbase-everywhere-src-6.12.1.tar.xz`, `qtbase_ko.qm` 내장 시 `qttranslations-everywhere-src-6.12.1.tar.xz`), 정적 Qt 구성·빌드 메타데이터(`qt-static-build-info.txt`) 및 `SHA256SUMS.txt`를 동일한 배포 위치(GitHub Releases, `.github/workflows/release.yml` 자동 첨부)에서 제공한다. 상류 링크만으로 대응 소스 제공을 대체하지 않는다.

## 터미널 고정폭 글꼴

터미널 기본 고정폭 글꼴은 배포본에 내장하지 않는다. 최초 설정 1회에 한해 시스템에 D2Coding이 설치되어 있으면 자동 선택해 설정에 저장하며, 미설치 환경이나 이후 저장 글꼴이 없을 때는 운영체제 기본 고정폭 글꼴(Windows `Cascadia Mono`/`Consolas` 등)을 사용한다. D2Coding을 별도로 설치해 사용하려면 [NAVER D2Coding 릴리스](https://github.com/naver/d2-coding-font/releases)를 참고한다.

## Pretendard Variable 1.3.9

- 제작자 Kil Hyung-jin의 [공식 릴리스 v1.3.9](https://github.com/orioncactus/pretendard/releases/tag/v1.3.9)에서 [배포용 TTF 원본](https://github.com/orioncactus/pretendard/blob/v1.3.9/packages/pretendard/dist/public/variable/PretendardVariable.ttf)을 수정 없이 [프로젝트에 포함](assets/Pretendard/PretendardVariable.ttf)했다. SHA-256은 `3090ccde0442bb347aa7685d9ba8b17436a60682df6e8f92a9a670de14056e22`이다.
- Copyright (c) 2021, Kil Hyung-jin. 예약 글꼴 이름은 Pretendard다. [v1.3.9의 SIL Open Font License 1.1](https://github.com/orioncactus/pretendard/blob/v1.3.9/LICENSE)에 따라 [저작권 고지와 라이선스 전문](assets/licenses/Pretendard-OFL.txt)을 프로그램 정보와 배포 파일에 포함한다. 글꼴에는 이 라이선스를 유지한다.
- UI에 쓰는 가변 글꼴은 굵기를 조절할 수 있다. 숫자 고정폭 기능은 영문자와 기호의 폭까지 통일하지 않는다. [고정폭 관련 개발자 답변](https://github.com/orioncactus/pretendard/discussions/44)도 참고할 수 있다.

## Nerd Fonts Symbols Only 3.5.1

- [Nerd Fonts 공식 릴리스 v3.5.1](https://github.com/ryanoasis/nerd-fonts/releases/tag/v3.5.1)의 `NerdFontsSymbolsOnly.tar.xz`에서 `SymbolsNerdFontMono-Regular.ttf`를 수정 없이 [프로젝트에 포함](assets/NerdFonts/SymbolsNerdFontMono-Regular.ttf)했다. SHA-256은 `fe471e538392f51910faab985fa8e192a39dd3426125edd15b71b3680df0e749`이다.
- 터미널 출력에서 Nerd Font 아이콘(PUA 글리프)을 별도 폰트 설치 없이 표시하기 위한 자동 보조 글꼴로만 사용한다.
- Nerd Fonts 프로젝트는 MIT 라이선스이며, 포함된 상류 아이콘 세트는 MIT, Apache-2.0, SIL OFL 1.1, CC BY 4.0, The Unlicense가 함께 적용된다. 전문과 상류 아이콘 세트 목록은 [고지 파일](assets/licenses/NerdFontsSymbolsOnly.txt)과 앱의 프로그램 정보, 배포 파일에 포함한다.

라이브러리의 버전과 라이선스는 [README](README.md)의 의존성 관리 절을 참고한다. 배포 전 전이 의존성과 Qt 재배포 고지는 별도로 확인한다.

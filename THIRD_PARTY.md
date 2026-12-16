# 제3자 구성 요소와 라이선스

Rusty Plumber의 [GPL-3.0-only 원문](LICENSE)과 아래 구성 요소의 고지는 앱의 **도움말 → Rusty Plumber 정보**에서 확인할 수 있다. [아이콘 출처](assets/ICON.md)는 별도 문서에 기록했다.

## Rust와 네이티브 의존성

[Cargo 의존성 고지](assets/licenses/rust-notices.txt)에 빌드 및 플랫폼별 의존성을 포함한 266개 패키지의 버전, 저장소, 라이선스와 중복을 제거한 156개 고지를 수록했다. 별도 원문 파일이 없는 Apache-2.0 패키지에는 [표준 원문](assets/licenses/Apache-2.0.txt)을 사용했다. 갱신과 소스 묶음 생성 방법은 [빌드 안내](README.md)에 있다.

SSH 개인 키 해석과 인증은 [russh 0.66.1](https://github.com/warp-tech/russh)과 그 의존성을 이용한다. 접속 이력과 즐겨찾기는 [rusqlite](https://github.com/rusqlite/rusqlite)의 bundled 기능으로 [SQLite](https://sqlite.org/copyright.html)를 포함한다.

저장 계정 암호화에는 RustCrypto의 [argon2 0.6.0](https://github.com/RustCrypto/password-hashes/tree/master/argon2), [aes-gcm 0.11.1](https://github.com/RustCrypto/AEADs/tree/master/aes-gcm), 운영체제 난수에는 [getrandom 0.4.4](https://github.com/rust-random/getrandom)을 사용한다. 세 패키지의 라이선스는 MIT 또는 Apache-2.0이며 원문과 출처는 위 Cargo 의존성 고지에 포함한다.

## Qt

개발판은 Qt 6의 Core, Gui, Widgets, Concurrent, OpenGL, OpenGLWidgets를 동적으로 연결한다. [Qt 라이선스 안내](https://doc.qt.io/qt-6/licensing.html), [Qt 소스](https://download.qt.io/archive/qt/)와 [LGPL 3.0 원문](assets/licenses/LGPL-3.0-only.txt)을 참고한다. 실제 배포할 Qt 라이브러리와 플러그인에 맞춰 고지와 소스 제공 범위를 검토한다.

## D2Coding 1.4.0

- 제작 및 배포는 NAVER Corporation이다. [공식 발표](https://d2.naver.com/news/7193556)와 [릴리스 VER1.4.0](https://github.com/naver/d2-coding-font/releases/tag/VER1.4.0)에서 출처를 확인할 수 있다.
- 원본 압축 파일은 `D2Coding-Ver1.4.0-20261003.zip`이다. 다운로드 후 공식 GitHub 릴리스의 SHA-256 값 `17e2da5e2879006eb725b87943f7988736ef8b6c9f8b84bc8e3bdbcb8dd46744`와 일치함을 확인했다.
- 일반판 `D2Coding/D2Coding-Ver1.4.0-20261003.ttc`의 파일명만 바꿔 [D2Coding.ttc](assets/D2Coding/D2Coding.ttc)에 두었다. Regular와 Bold가 들어 있다. 리거처 버전은 포함하지 않았다.
- [SIL Open Font License 1.1과 저작권 고지 전문](assets/D2Coding/OFL.txt)을 앱의 도움말에서 열 수 있다. 소프트웨어와 함께 상업적으로 배포할 수 있으며, 글꼴 단독 판매는 허용되지 않는다. 배포본에도 원문과 저작권 고지를 유지한다.

## Pretendard Variable 1.3.9

- 제작자 Kil Hyung-jin의 [공식 릴리스 v1.3.9](https://github.com/orioncactus/pretendard/releases/tag/v1.3.9)에서 [배포용 TTF 원본](https://github.com/orioncactus/pretendard/blob/v1.3.9/packages/pretendard/dist/public/variable/PretendardVariable.ttf)을 수정 없이 [프로젝트에 포함](assets/Pretendard/PretendardVariable.ttf)했다. SHA-256은 `3090ccde0442bb347aa7685d9ba8b17436a60682df6e8f92a9a670de14056e22`이다.
- Copyright (c) 2021, Kil Hyung-jin. 예약 글꼴 이름은 Pretendard다. [v1.3.9의 SIL Open Font License 1.1](https://github.com/orioncactus/pretendard/blob/v1.3.9/LICENSE)에 따라 [저작권 고지와 라이선스 전문](assets/licenses/Pretendard-OFL.txt)을 프로그램 정보와 배포 파일에 포함한다. 글꼴에는 이 라이선스를 유지한다.
- UI에 쓰는 가변 글꼴은 굵기를 조절할 수 있다. 숫자 고정폭 기능은 영문자와 기호의 폭까지 통일하지 않는다. [고정폭 관련 개발자 답변](https://github.com/orioncactus/pretendard/discussions/44)도 참고할 수 있다.

라이브러리의 버전과 라이선스는 [README](README.md)의 의존성 관리 절을 참고한다. 배포 전 전이 의존성과 Qt 재배포 고지는 별도로 확인한다.

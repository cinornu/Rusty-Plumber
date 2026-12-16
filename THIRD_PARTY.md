# 제3자 구성 요소와 라이선스

Rusty Plumber의 [GPL-3.0-only 원문](LICENSE)과 아래 구성 요소의 고지는 앱의 **도움말 → Rusty Plumber 정보**에서 확인할 수 있다. [아이콘 출처](assets/ICON.md)는 별도 문서에 기록했다.

## Rust와 네이티브 의존성

[Cargo 의존성 고지](assets/licenses/rust-notices.txt)에 빌드 및 플랫폼별 의존성을 포함한 266개 패키지의 버전, 저장소, 라이선스와 중복을 제거한 156개 고지를 수록했다. 별도 원문 파일이 없는 Apache-2.0 패키지에는 [표준 원문](assets/licenses/Apache-2.0.txt)을 사용했다. 갱신과 소스 묶음 생성 방법은 [빌드 안내](README.md)에 있다.

SSH 개인 키 해석과 인증은 [russh 0.66.1](https://github.com/warp-tech/russh)과 그 의존성을 이용한다. 접속 이력과 즐겨찾기는 [rusqlite](https://github.com/rusqlite/rusqlite)의 bundled 기능으로 [SQLite](https://sqlite.org/copyright.html)를 포함한다.

## Qt

개발판은 Qt 6의 Core, Gui, Widgets, Concurrent, OpenGL, OpenGLWidgets를 동적으로 연결한다. [Qt 라이선스 안내](https://doc.qt.io/qt-6/licensing.html), [Qt 소스](https://download.qt.io/archive/qt/)와 [LGPL 3.0 원문](assets/licenses/LGPL-3.0-only.txt)을 참고한다. 실제 배포할 Qt 라이브러리와 플러그인에 맞춰 고지와 소스 제공 범위를 검토한다.

## D2Coding 1.4.0

- 제작 및 배포는 NAVER Corporation이다. [공식 발표](https://d2.naver.com/news/7193556)와 [릴리스 VER1.4.0](https://github.com/naver/d2-coding-font/releases/tag/VER1.4.0)에서 출처를 확인할 수 있다.
- 원본 압축 파일은 `D2Coding-Ver1.4.0-20261003.zip`이다. 다운로드 후 공식 GitHub 릴리스의 SHA-256 값 `17e2da5e2879006eb725b87943f7988736ef8b6c9f8b84bc8e3bdbcb8dd46744`와 일치함을 확인했다.
- 일반판 `D2Coding/D2Coding-Ver1.4.0-20261003.ttc`의 파일명만 바꿔 [D2Coding.ttc](assets/D2Coding/D2Coding.ttc)에 두었다. Regular와 Bold가 들어 있다. 리거처 버전은 포함하지 않았다.
- [SIL Open Font License 1.1과 저작권 고지 전문](assets/D2Coding/OFL.txt)을 앱의 도움말에서 열 수 있다. 소프트웨어와 함께 상업적으로 배포할 수 있으며, 글꼴 단독 판매는 허용되지 않는다. 배포본에도 원문과 저작권 고지를 유지한다.

[공식 Pretendard](https://github.com/orioncactus/pretendard)는 [개발자 답변](https://github.com/orioncactus/pretendard/issues/74)과 배포 목록에서 터미널용 고정폭 판을 확인하지 못해 포함하지 않았다. [해당 라이선스](https://github.com/orioncactus/pretendard/blob/main/LICENSE)도 SIL OFL 1.1이다.

라이브러리의 버전과 라이선스는 [README](README.md)의 의존성 관리 절을 참고한다. 배포 전 전이 의존성과 Qt 재배포 고지는 별도로 확인한다.

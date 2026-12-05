# YT Music Overlay

**YouTube Music 원본 웹 창(Google 로그인 · 홈 추천 · 믹스 · 재생목록 100% 유지)**을 그대로 쓰면서, 오버레이 위젯의 WebView2/OpenGL을 완전히 제거해 메모리와 GPU 부하를 최소화한 초경량 Windows 데스크톱 송출 오버레이 앱입니다.

## 아키텍처
- **오버레이 위젯 (WebView 0개, OpenGL 0개 — 호스트 Private RAM 약 15 MB)**:
  - 순수 Windows 네이티브 **Direct2D + DirectWrite + `UpdateLayeredWindow`** (소프트웨어 32비트 프리멀티플라이드 알파)
  - DWM 그림자 없는 진짜 픽셀 단위 투명 배경 (`완전 투명` 기본 / `반투명 다크` / `반투명 라이트` / `기본 카드`)
  - 둥근 앨범 아트, 60fps 자동 마퀴 제목, 벡터 아이콘(이전/재생·일시정지/다음/음소거), 마우스 드래그·휠(±5%) 볼륨 바, 클릭/드래그 시크 진행률 바
- **YouTube Music 웹 창 (단일 다이어트 WebView2 1개)**:
  - `https://music.youtube.com` 원본 그대로 로드 — Google 로그인·쿠키 영구 저장(`%LOCALAPPDATA%\YTMusicOverlay\webview2`)
  - 창을 닫아 숨기면 **`MemoryUsageLevel::Low`** 모드 + V8 힙 상한(`192 MB`)으로 자동 전환해 메모리를 즉시 비우면서 백그라운드 음악 재생 유지
  - 우클릭 → **YT Music 열기** (또는 앨범 아트 더블클릭 / 시스템 트레이 클릭) 시 `Normal` 모드로 즉시 열림

## 주요 기능
- **미로그인 자동 유도 & 자동 이동**: 앱 시작 시 로그인이 안 되어 있으면 YT Music 창을 열어 바로 Google 로그인 페이지로 이동하고, 로그인 완료 시 자동으로 `music.youtube.com`을 1회 새로고침해 개인화 홈·추천을 즉시 로드합니다.
- **버튼 외 입력 투과 (선택적 클릭 투과)**: 우클릭 메뉴 또는 시스템 트레이에서 `버튼 외 입력 투과`를 켜면, 재생 버튼·볼륨 바·진행률 시크 바를 제외한 모든 영역(앨범 아트, 제목, 배경)의 마우스 입력이 뒤의 게임/작업창으로 100% 투과됩니다.
- **우클릭 & 시스템 트레이 메뉴**: YT Music 열기/숨기기, 곡 제어, 항상 위에 표시, 위치 잠금, 버튼 외 입력 투과, 배경 스타일 4종, 오버레이 크기 3종, 위치 초기화, 새로고침, 종료.

## 빌드 & 실행 (Windows)
- Windows 10/11 (WebView2 런타임 기본 포함)
- Rust toolchain (`x86_64-pc-windows-msvc`)

```powershell
cargo build --release
.\target\release\yt-music-overlay.exe
```

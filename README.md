# Audly
<p align="center">
  <img src="main.png" width="700">
</p>
클로드 딸깍으로 만든 가벼운 오디오 편집 프로그램

## 기능

- 여러 파일을 빠르게 자르고 합치기
- 소리 겹쳐서 섞기
- 효과 36가지와 영상·게임용 프리셋
- 무음 정리, 음량 자동으로 맞추기
- 프로그램, 스피커, 마이크 녹음
- MP3, WAV, OGG, M4A, FLAC, OPUS 저장
- Windows 탐색기 우클릭 메뉴 지원

## 설치

[최신 버전 다운로드](https://github.com/onliys/audly/releases/latest)

Windows 10 / 11 (64-bit) 지원

## 직접 빌드하기

### 요구 사항

- Node.js 24 이상
- Rust (stable, MSVC)
- Visual Studio Build Tools
  - C++를 사용한 데스크톱 개발
  - Windows 10/11 SDK

### 빌드

```bash
# 의존성 설치 및 FFmpeg 다운로드
npm install

# 앱 및 설치 파일 빌드
npm run build
```

빌드 결과물은 `dist/` 폴더에 생성됩니다.

개발 모드로 실행하려면:

```bash
npm run build:native
npm run dev
```

## 라이선스

[ISC License](LICENSE) © 2026 Onliy

Audly는 FFmpeg를 함께 배포합니다.

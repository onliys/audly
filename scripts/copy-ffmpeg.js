// npm install 후 자동 실행: ffmpeg-static 패키지가 받은 ffmpeg.exe를
// src-tauri/bin/ 으로 복사 (앱과 함께 설치되는 파일)
'use strict';
const fs = require('fs');
const path = require('path');

const out = path.join(__dirname, '..', 'src-tauri', 'bin');
fs.mkdirSync(out, { recursive: true });
const src = require('ffmpeg-static');
if (!src || !fs.existsSync(src)) {
  console.warn(`[copy-ffmpeg] ffmpeg.exe를 찾지 못했습니다: ${src}`);
} else {
  fs.copyFileSync(src, path.join(out, 'ffmpeg.exe'));
  console.log('[copy-ffmpeg] ffmpeg.exe → src-tauri/bin/');
}
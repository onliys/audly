// GitHub에 올릴 폴더 만들기: 배포/소스코드 (저장소에 올릴 것), 배포/릴리즈 (Releases에 올릴 설치 파일)
// 실행: node scripts/release.js  (npm run build의 마지막에 자동으로 실행됨)
'use strict';
const fs = require('fs');
const path = require('path');

const ROOT = path.join(__dirname, '..');
const pkg = require('../package.json');
const OUT = path.join(ROOT, '배포');
const SRC = path.join(OUT, '소스코드');
const REL = path.join(OUT, '릴리즈');
const LIST = path.join(OUT, '.files.json'); // 지난번에 넣은 파일들: 없어진 파일만 골라 지우려고 적어 둠

const ITEMS = ['.gitignore', 'LICENSE', 'README.md', 'main.png', 'package.json', 'package-lock.json', 'installer', 'locales', 'native', 'scripts', 'src', 'src-tauri'];
const SKIP = ['installer/target', 'installer/gen', 'native/out', 'src-tauri/target', 'src-tauri/gen', 'src-tauri/bin']; // .gitignore와 같게

const files = [];
const walk = (rel) => {
  if (SKIP.includes(rel)) return;
  const f = path.join(ROOT, rel);
  if (fs.statSync(f).isDirectory()) for (const n of fs.readdirSync(f)) walk(`${rel}/${n}`);
  else if (!/\.log$|^Thumbs\.db$|^\.DS_Store$/.test(path.basename(f))) files.push(rel);
};
ITEMS.forEach(walk);

// 소스코드: 바뀐 것을 덮어쓰고, 우리가 넣었다가 없어진 파일만 지움 (.git이나 직접 넣은 파일은 그대로)
const old = fs.existsSync(LIST) ? JSON.parse(fs.readFileSync(LIST, 'utf8')) : [];
for (const f of old) if (!files.includes(f)) fs.rmSync(path.join(SRC, f), { force: true });
for (const f of files) {
  const to = path.join(SRC, f);
  fs.mkdirSync(path.dirname(to), { recursive: true });
  fs.copyFileSync(path.join(ROOT, f), to);
}
fs.writeFileSync(LIST, JSON.stringify(files));

// 릴리즈: 이번 버전의 설치 파일과, GitHub에 적을 내용
const name = `Audly-Setup-${pkg.version}.exe`;
fs.mkdirSync(REL, { recursive: true });
for (const f of fs.readdirSync(REL)) if (/^Audly-Setup-.*\.exe$/.test(f) && f !== name) fs.rmSync(path.join(REL, f));
fs.copyFileSync(path.join(ROOT, 'dist', name), path.join(REL, name));
fs.writeFileSync(path.join(REL, '릴리즈 내용.txt'), `태그: v${pkg.version}\r\n제목: Audly ${pkg.version}\r\n설명: 한국어, 영어 지원\r\n`);
console.log(`배포 폴더: 소스코드 파일 ${files.length}개, 릴리즈 ${name}`);
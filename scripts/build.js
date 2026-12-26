// '빌드하기.bat'이 실행하는 스크립트: 준비물 확인 → 필요하면 npm install → 전체 빌드
'use strict';
const { spawnSync } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');

const ROOT = path.join(__dirname, '..');
const pkg = require('../package.json');

// Rust가 PATH에 없으면 설치 폴더에서 찾아 추가
const cargoBin = [process.env.CARGO_HOME, path.join(os.homedir(), '.cargo')]
  .filter(Boolean).map((d) => path.join(d, 'bin')).find((d) => fs.existsSync(path.join(d, 'cargo.exe')));
const env = { ...process.env };
if (cargoBin) {
  const key = Object.keys(env).find((k) => k.toLowerCase() === 'path') || 'Path';
  env[key] = `${cargoBin};${env[key] || ''}`;
}

const run = (cmd) => spawnSync(cmd, { cwd: ROOT, env, stdio: 'inherit', shell: true }).status === 0;
const fail = (msg) => { console.error(`\n[실패] ${msg}`); process.exit(1); };

if (Number(process.versions.node.split('.')[0]) < 24) fail(`Node.js 24 이상이 필요합니다 (지금 ${process.version}). https://nodejs.org/`);
if (spawnSync('cargo --version', { env, shell: true }).status !== 0) fail('Rust가 없습니다. https://rustup.rs/ 에서 설치해 주세요.');

const t0 = Date.now();
console.log(`Audly ${pkg.version} 빌드를 시작합니다. 몇 분 걸립니다.\n`);

const ready = ['node_modules/@tauri-apps/cli', 'src-tauri/bin/ffmpeg.exe']
  .every((p) => fs.existsSync(path.join(ROOT, p)));
if (!ready && !run('npm install')) fail('npm install이 실패했습니다. 위 오류를 확인해 주세요.');
if (!run('npm run build')) fail('빌드가 실패했습니다. 위 오류를 확인해 주세요.');

console.log(`\n[성공] 배포\\릴리즈\\Audly-Setup-${pkg.version}.exe (${Math.round((Date.now() - t0) / 1000)}초)`);

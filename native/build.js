'use strict';
// Windows 11 우클릭 메뉴 확장 빌드: AudlyShell.dll + audly-shell.msix + audly.cer → native/out
// 필요: Visual Studio Build Tools(C++), Windows SDK (makeappx, signtool)
const { execFileSync } = require('child_process');
const fs = require('fs');
const path = require('path');
const pkg = require('../package.json');
const { png } = require('../scripts/make-icon.js');

const HERE = __dirname;
const OUT = path.join(HERE, 'out');
const STAGE = path.join(OUT, 'pkg');
const CLSID = '5E1B7C42-9A63-4F0D-8C7E-2D94B6A1F358';

// 메뉴가 뜰 확장자: 설정 화면에서 쓰는 목록(src/backend/shell.js)을 그대로 읽음
const shellJs = fs.readFileSync(path.join(HERE, '..', 'src', 'backend', 'shell.js'), 'utf8');
const EXTS = [...shellJs.match(/AUDIO_EXTS = \[([^\]]+)\]/)[1].matchAll(/'(\w+)'/g)].map((m) => m[1]);

function findVcvars() {
  const vswhere = path.join(process.env['ProgramFiles(x86)'], 'Microsoft Visual Studio', 'Installer', 'vswhere.exe');
  const dirs = execFileSync(vswhere, ['-all', '-products', '*', '-requires', 'Microsoft.VisualStudio.Component.VC.Tools.x86.x64', '-property', 'installationPath'])
    .toString().split(/\r?\n/).filter(Boolean);
  for (const d of dirs) {
    const f = path.join(d, 'VC', 'Auxiliary', 'Build', 'vcvars64.bat');
    if (fs.existsSync(f)) return f;
  }
  throw new Error('MSVC(vcvars64.bat)를 찾지 못했습니다.');
}

function sdkTool(name) {
  const bin = path.join(process.env['ProgramFiles(x86)'], 'Windows Kits', '10', 'bin');
  for (const v of fs.readdirSync(bin).filter((x) => /^10\./.test(x)).sort().reverse()) {
    const f = path.join(bin, v, 'x64', name);
    if (fs.existsSync(f)) return f;
  }
  throw new Error(`${name}를 찾지 못했습니다. Windows SDK를 설치해 주세요.`);
}

// 서명 인증서. Trimly를 만들 때 쓴 인증서가 있으면 같이 씀
//  → Trimly 메뉴를 켜 둔 PC에는 이미 신뢰하도록 등록돼 있어, 관리자 확인 없이 메뉴가 바로 붙음
// 공개 인증서(audly.cer)는 앱과 함께 배포 → 처음 보는 PC에서는 설정 화면에서 한 번 등록(관리자 확인)
function ensureCert() {
  const script = `
$ErrorActionPreference = 'Stop'
$all = @(Get-ChildItem Cert:\\CurrentUser\\My | Where-Object { $_.HasPrivateKey -and $_.NotAfter -gt (Get-Date) })
$c = @($all | Where-Object { $_.Subject -eq 'CN=Audly' }) + @($all | Where-Object { $_.Subject -eq 'CN=Trimly' }) | Select-Object -First 1
if (-not $c) {
  $c = New-SelfSignedCertificate -Type Custom -Subject 'CN=Audly' -KeyUsage DigitalSignature -FriendlyName 'Audly shell menu' \`
    -CertStoreLocation Cert:\\CurrentUser\\My -TextExtension @('2.5.29.37={text}1.3.6.1.5.5.7.3.3','2.5.29.19={text}') -NotAfter (Get-Date).AddYears(20)
}
[IO.File]::WriteAllBytes('${path.join(OUT, 'audly.cer').replace(/'/g, "''")}', $c.RawData)
$c.Subject
$c.Thumbprint`;
  const out = execFileSync('powershell.exe', ['-NoProfile', '-NonInteractive', '-Command', script], { windowsHide: true })
    .toString().trim().split(/\r?\n/);
  return { subject: out[out.length - 2], thumb: out[out.length - 1] };
}

function main() {
  fs.rmSync(OUT, { recursive: true, force: true });
  fs.mkdirSync(path.join(STAGE, 'Assets'), { recursive: true });

  // 1) DLL
  const dll = path.join(OUT, 'AudlyShell.dll');
  const cl = [
    'cl', '/nologo', '/O2', '/EHsc', '/LD', '/MT', '/utf-8', '/std:c++17', '/DUNICODE', '/D_UNICODE',
    `"${path.join(HERE, 'AudlyShell.cpp')}"`, `/Fo"${OUT}\\\\"`, `/Fe"${dll}"`,
    '/link', `/DEF:"${path.join(HERE, 'AudlyShell.def')}"`, 'shlwapi.lib', 'ole32.lib', 'shell32.lib', 'advapi32.lib',
  ].join(' ');
  execFileSync('cmd.exe', ['/d', '/s', '/c', `"call "${findVcvars()}" >nul 2>nul && ${cl}"`], { stdio: 'inherit', windowsVerbatimArguments: true, windowsHide: true });
  for (const f of fs.readdirSync(OUT)) if (/\.(obj|exp|lib)$/.test(f)) fs.rmSync(path.join(OUT, f));

  // 2) 패키지 (만든이 이름은 인증서의 이름과 같아야 함)
  const cert = ensureCert();
  const version = `${pkg.version.split('.').concat(['0', '0', '0']).slice(0, 3).join('.')}.0`;
  const items = EXTS.map((e) =>
    `            <desktop5:ItemType Type=".${e}"><desktop5:Verb Id="AudlyEdit" Clsid="${CLSID}" /></desktop5:ItemType>`).join('\n');
  const manifest = fs.readFileSync(path.join(HERE, 'AppxManifest.xml'), 'utf8')
    .replace(/<!--.*?-->\r?\n/, '').replace('{{VERSION}}', version).replace('{{PUBLISHER}}', cert.subject).replace('{{ITEM_TYPES}}', items);
  fs.writeFileSync(path.join(STAGE, 'AppxManifest.xml'), manifest);
  for (const [name, size] of [['StoreLogo', 50], ['Square150x150Logo', 150], ['Square44x44Logo', 44]]) {
    fs.writeFileSync(path.join(STAGE, 'Assets', `${name}.png`), png(size));
  }
  const msix = path.join(OUT, 'audly-shell.msix');
  execFileSync(sdkTool('makeappx.exe'), ['pack', '/o', '/nv', '/d', STAGE, '/p', msix], { stdio: ['ignore', 'ignore', 'inherit'], windowsHide: true });
  fs.rmSync(STAGE, { recursive: true, force: true });

  // 3) 서명
  execFileSync(sdkTool('signtool.exe'), ['sign', '/q', '/fd', 'SHA256', '/s', 'My', '/sha1', cert.thumb, msix], { stdio: 'inherit', windowsHide: true });
  console.log(`우클릭 메뉴 빌드 완료 (${cert.subject}) → ${OUT}`);
}

main();

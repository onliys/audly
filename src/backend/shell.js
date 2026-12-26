'use strict';
// 파일 탐색기 우클릭 메뉴
//  1) "Audly로 편집"
//     - Windows 11: 새 메뉴에 바로 표시 (audly-shell.msix + AudlyShell.dll, native/ 참고)
//     - 쓸 수 없으면: 레지스트리 메뉴 ('더 많은 옵션 표시' 안에 나타남)
//  2) "연결 프로그램 → Audly"
// 레지스트리는 HKCU만 쓰므로 관리자 권한이 필요 없음
(() => {
  const H = TB.host;
  const { path, fs, exec } = H;
  const { t } = TB.i18n;

  const AUDIO_EXTS = ['mp3', 'wav', 'flac', 'ogg', 'oga', 'opus', 'm4a', 'aac', 'wma', 'aif', 'aiff', 'ac3', 'amr', 'caf', 'ape', 'wv', 'mka', 'mp2'];
  const VIDEO_EXTS = ['mp4', 'mkv', 'mov', 'avi', 'webm', 'm4v', 'wmv', 'flv', 'ts', 'mts', 'm2ts', '3gp', 'mpg', 'mpeg'];
  const PROGID = 'Audly.Audio';
  const VERB = 'Audly';
  const ROOT = 'HKEY_CURRENT_USER\\Software\\Classes';
  const APP_KEY = 'HKEY_CURRENT_USER\\Software\\Audly'; // AudlyShell.dll이 읽어 가는 메뉴 이름
  const PKG = 'Audly.ShellMenu';
  const [MSIX, DLL, CER] = ['audly-shell.msix', 'AudlyShell.dll', 'audly.cer'];

  // ---------- 레지스트리 ----------
  const getCommand = () => `"${H.env.exePath}" "%1"`;
  const str = (s) => `"${s.replace(/\\/g, '\\\\').replace(/"/g, '\\"')}"`;

  /** classic: 예전 메뉴에도 "Audly로 편집"을 넣을지 (새 메뉴를 쓰면 겹치지 않게 뺌) */
  function buildReg(enable, classic) {
    const out = ['Windows Registry Editor Version 5.00', ''];
    const key = (k, values = []) => {
      out.push(`[${k}]`);
      for (const [name, val] of values) out.push(`${name === '' ? '@' : str(name)}=${val}`);
      out.push('');
    };
    const icon = str(`"${H.env.exePath}",0`);
    if (enable) {
      key(APP_KEY, [['MenuTitle', str(t('shellmenu.edit'))]]);
      key(`${ROOT}\\${PROGID}`, [['', str(t('shellmenu.progid'))]]);
      key(`${ROOT}\\${PROGID}\\Application`, [['ApplicationName', str('Audly')], ['ApplicationIcon', icon]]);
      key(`${ROOT}\\${PROGID}\\shell\\open`, [['FriendlyAppName', str('Audly')], ['MultiSelectModel', str('Player')]]);
      key(`${ROOT}\\${PROGID}\\shell\\open\\command`, [['', str(getCommand())]]);
    } else {
      out.push(`[-${APP_KEY}]`, '', `[-${ROOT}\\${PROGID}]`, '');
    }
    for (const ext of AUDIO_EXTS) {
      const verb = `${ROOT}\\SystemFileAssociations\\.${ext}\\shell\\${VERB}`;
      if (enable && classic) {
        // MultiSelectModel=Player: 여러 파일을 골라도 한 번에 열 수 있게
        key(verb, [['', str(t('shellmenu.edit'))], ['Icon', icon], ['MultiSelectModel', str('Player')]]);
        key(`${verb}\\command`, [['', str(getCommand())]]);
      } else {
        out.push(`[-${verb}]`, '');
      }
      key(`${ROOT}\\.${ext}\\OpenWithProgids`, [[PROGID, enable ? 'hex(0):' : '-']]);
    }
    return out.join('\r\n');
  }

  async function applyReg(enable, classic) {
    const file = path.join(H.env.tmpdir, `audly-shell-${H.env.pid}.reg`);
    await fs.writeText(file, `\ufeff${buildReg(enable, classic)}`, true);
    const r = await exec('reg', ['import', file]);
    await fs.rm(file);
    if (!r.ok) throw new Error(r.stderr.trim() || t('shellmenu.regFail'));
  }

  // ---------- Windows 11 새 메뉴 ----------
  // 패키지는 자체 서명 인증서(audly.cer)로 서명됨. Windows가 받아들이려면 그 인증서가
  // '로컬 컴퓨터\신뢰할 수 있는 사람'에 있어야 해서, 처음 보는 PC에서는 관리자 확인이 한 번 필요함
  const psq = (s) => `'${String(s).replace(/'/g, "''")}'`;
  const ps = (script) => exec('powershell.exe', ['-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-Command',
    `$ProgressPreference='SilentlyContinue'; $ErrorActionPreference='Stop'; ${script}`]);
  const yes = async (cond) => { const r = await ps(`if (${cond}) { 'yes' }`); return r.ok && r.stdout.trim() === 'yes'; };
  const appFile = (f) => path.join(H.env.exeDir, f);
  const markerFile = () => path.join(H.env.userData, 'shell-menu.json');

  let supportedCache = null;
  async function supported() {
    if (supportedCache == null) {
      supportedCache = H.env.packaged && H.env.osBuild >= 22000
        && (await Promise.all([MSIX, DLL, CER].map((f) => fs.exists(appFile(f))))).every(Boolean);
    }
    return supportedCache;
  }

  let thumb = null;
  async function trusted() {
    if (!thumb) {
      const hash = new Uint8Array(await crypto.subtle.digest('SHA-1', await fs.readBytes(appFile(CER))));
      thumb = [...hash].map((b) => b.toString(16).padStart(2, '0')).join('').toUpperCase();
    }
    return yes(`Test-Path ${psq(`Cert:\\LocalMachine\\TrustedPeople\\${thumb}`)}`);
  }

  /** 관리자 확인(UAC) 창이 한 번 뜸 — 사용자가 설정에서 직접 눌렀을 때만 부름 */
  async function trust() {
    const inner = `Import-Certificate -FilePath ${psq(appFile(CER))} -CertStoreLocation Cert:\\LocalMachine\\TrustedPeople | Out-Null`;
    let bin = ''; // PowerShell -EncodedCommand = UTF-16LE base64
    for (const c of inner) { const n = c.charCodeAt(0); bin += String.fromCharCode(n & 0xff, n >> 8); }
    await ps(`$p = Start-Process powershell.exe -Verb RunAs -Wait -PassThru -WindowStyle Hidden -ArgumentList '-NoProfile','-NonInteractive','-EncodedCommand','${btoa(bin)}'; exit $p.ExitCode`);
    if (!(await trusted())) throw new Error(t('shellmenu.adminFail'));
  }

  // 패키지가 바뀌었는지 판단할 값: 설치 폴더 + msix 크기/수정 시각
  async function stamp() {
    const st = await fs.stat(appFile(MSIX));
    return st && `${H.env.exeDir}|${st.size}|${st.mtimeMs}`;
  }
  async function readMarker() {
    try {
      const m = JSON.parse(await fs.readText(markerFile()));
      return m.stamp === (await stamp()) ? m : null;
    } catch { return null; }
  }
  const removePkg = () => ps(`Get-AppxPackage -Name ${psq(PKG)} | Remove-AppxPackage`);

  async function addPkg() {
    await removePkg();
    const r = await ps(`Add-AppxPackage -Path ${psq(appFile(MSIX))} -ExternalLocation ${psq(H.env.exeDir)}`);
    // 실패도 기록해서, 같은 패키지로 실행할 때마다 다시 시도하지 않게 함
    await fs.writeText(markerFile(), JSON.stringify({ stamp: await stamp(), failed: !r.ok }));
    if (!r.ok) throw new Error(r.stderr.trim() || t('shellmenu.pkgFail'));
  }

  // ---------- 밖에서 쓰는 기능 ----------
  /** 메뉴 켜기 → { modern: 새 메뉴에 바로 표시되는지 } */
  async function enable() {
    let modern = false;
    if (await supported() && await trusted()) {
      try { await addPkg(); modern = true; } catch { /* 예전 메뉴로 */ }
    }
    await applyReg(true, !modern);
    return { modern };
  }

  /** 설정의 '더 많은 옵션 표시 없이 바로 보이기' 버튼 */
  async function enableModern() {
    if (!(await supported())) throw new Error(t('shellmenu.unsupported'));
    if (!(await trusted())) await trust();
    await addPkg();
    await applyReg(true, false);
  }

  async function disable() {
    if (await supported()) await removePkg();
    await fs.rm(markerFile());
    await applyReg(false, false);
  }

  /** current: 지금 이 exe와 패키지로 제대로 등록돼 있는지 */
  async function status() {
    const sup = await supported();
    const r = await exec('reg', ['query', `HKCU\\Software\\Classes\\${PROGID}\\shell\\open\\command`, '/ve']);
    const out = { enabled: r.ok, current: r.ok && r.stdout.includes(getCommand()), modern: false, supported: sup };
    if (!r.ok || !sup) return out;
    const m = await readMarker();
    if (m) {
      out.modern = !m.failed && await yes(`Get-AppxPackage -Name ${psq(PKG)}`);
      if (!out.modern && !m.failed) out.current = false;
    } else if (await trusted()) out.current = false; // 새 메뉴를 쓸 수 있는데 아직 등록하지 않음
    return out;
  }

  TB.shellMenu = {
    AUDIO_EXTS,
    VIDEO_EXTS,
    enable,
    enableModern,
    disable,
    status,
    /** 언어를 바꿨을 때 메뉴 이름만 다시 씀 */
    async relabel() { const s = await status(); if (s.enabled) await applyReg(true, !s.modern); },
  };
})();

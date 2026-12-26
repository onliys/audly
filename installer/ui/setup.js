'use strict';
// Audly 설치 / 제거 화면
const T = window.__TAURI__;
const invoke = T.core.invoke;
const win = T.window.getCurrentWindow();
const $ = (id) => document.getElementById(id);

const STR = {
  ko: {
    titleUninstall: 'Audly 제거',
    tagline: '가볍고 빠른 오디오 편집 도구',
    location: '설치 위치', change: '바꾸기…', pickTitle: '설치할 폴더 고르기',
    desktop: '바탕 화면에 바로가기 만들기',
    shellMenu: '탐색기 우클릭 메뉴에 ‘Audly로 편집’ 넣기',
    space: '필요한 공간 {need} · 남은 공간 {free}', spaceBad: '공간이 부족해요. 필요한 공간 {need} · 남은 공간 {free}',
    install: '설치', update: '업데이트', reinstall: '다시 설치',
    updateNote: '지금 버전 {old} → 새 버전 {new}', sameNote: '{old} 버전이 이미 설치돼 있어요.',
    prepare: '준비하고 있어요', extract: '파일을 설치하고 있어요', finish: '바로가기를 만들고 있어요', shell: '우클릭 메뉴를 넣고 있어요', remove: '파일을 지우고 있어요',
    doneInstall: '설치했어요.', doneInstallNote: '시작 메뉴에서도 Audly를 찾을 수 있어요.',
    doneUninstall: 'Audly를 제거했어요.', doneUninstallNote: '저장한 오디오 파일과 녹음은 그대로 있어요.',
    launch: 'Audly 열기', close: '닫기', retry: '다시 시도', cancel: '취소',
    errTitle: '문제가 생겼어요.',
    unQuestion: '이 PC에서 Audly를 제거할까요?', unData: '설정과 내 프리셋, 직접 고친 번역도 지우기', uninstall: '제거',
    runTitle: 'Audly가 켜져 있어요.', runText: '계속하려면 Audly를 꺼야 해요. 저장하지 않은 작업은 사라져요.',
    runClose: '끄고 계속',
  },
  en: {
    titleUninstall: 'Uninstall Audly',
    tagline: 'A light, fast audio editor',
    location: 'Install location', change: 'Change…', pickTitle: 'Choose a folder',
    desktop: 'Create a desktop shortcut',
    shellMenu: 'Add “Edit with Audly” to the Explorer right-click menu',
    space: 'Needs {need} · {free} free', spaceBad: 'Not enough space. Needs {need} · {free} free',
    install: 'Install', update: 'Update', reinstall: 'Reinstall',
    updateNote: 'Installed {old} → new {new}', sameNote: 'Version {old} is already installed.',
    prepare: 'Preparing', extract: 'Installing files', finish: 'Creating shortcuts', shell: 'Adding the right-click menu', remove: 'Removing files',
    doneInstall: 'Audly is installed.', doneInstallNote: 'You can also find Audly in the Start menu.',
    doneUninstall: 'Audly has been removed.', doneUninstallNote: 'Your saved audio files and recordings are still there.',
    launch: 'Open Audly', close: 'Close', retry: 'Try again', cancel: 'Cancel',
    errTitle: 'Something went wrong.',
    unQuestion: 'Remove Audly from this PC?', unData: 'Also delete settings, my presets and edited translations', uninstall: 'Uninstall',
    runTitle: 'Audly is running.', runText: 'Audly must be closed to continue. Unsaved work will be lost.',
    runClose: 'Close it and continue',
  },
};
let L = STR.ko;
const tr = (k, v) => (L[k] || k).replace(/\{(\w+)\}/g, (m, n) => (v && n in v ? v[n] : m));

let info = null;
let dir = '';

function show(id) {
  document.querySelectorAll('.page').forEach((p) => p.classList.toggle('on', p.id === id));
}
const firstPage = () => (info.mode === 'install' ? 'pageInstall' : 'pageUninstall');
const fmtSize = (b) => (b >= 1073741824 ? `${(b / 1073741824).toFixed(1)} GB` : `${Math.max(1, Math.round(b / 1048576))} MB`);

async function updateSpace() {
  $('dirText').textContent = dir;
  $('dirText').title = dir;
  const free = await invoke('disk_free', { dir });
  const need = info.required + 4 * 1048576;
  const bad = free > 0 && free < need;
  $('spaceText').textContent = tr(bad ? 'spaceBad' : 'space', { need: fmtSize(need), free: fmtSize(free) });
  $('spaceText').classList.toggle('bad', bad);
  $('btnInstall').disabled = bad;
}

function progress(step, pct) {
  $('statusText').textContent = tr(step === 'done' ? 'finish' : step);
  $('bar').style.width = `${Math.round(pct * 100)}%`;
  $('pctText').textContent = `${Math.round(pct * 100)}%`;
}

function fail(e) {
  $('errText').textContent = String((e && e.message) || e);
  show('pageError');
}

/** Audly가 켜져 있으면 물어보고 끔 → 계속해도 되는지 */
async function ensureClosed() {
  if (!(await invoke('audly_running'))) return true;
  show('pageRunning');
  const go = await new Promise((resolve) => {
    $('btnRunCancel').onclick = () => resolve(false);
    $('btnRunClose').onclick = () => resolve(true);
  });
  if (go) await invoke('close_audly');
  else show(firstPage());
  return go;
}

async function run(cmd, args, done) {
  try {
    if (!(await ensureClosed())) return;
    progress('prepare', 0);
    show('pageProgress');
    const ch = new T.core.Channel();
    ch.onmessage = ({ step, pct }) => progress(step, pct);
    await invoke(cmd, { ...args(), onProgress: ch });
    $('doneTitle').textContent = tr(done);
    $('doneNote').textContent = tr(`${done}Note`);
    $('btnLaunch').classList.toggle('hidden', cmd !== 'install');
    show('pageDone');
    (cmd === 'install' ? $('btnLaunch') : $('btnClose')).focus();
  } catch (e) { fail(e); }
}
const runInstall = () => run('install', () => ({ dir, desktop: $('chkDesktop').checked, shell: $('chkShell').checked }), 'doneInstall');
const runUninstall = () => run('uninstall', () => ({ removeData: $('chkData').checked }), 'doneUninstall');

// ---------- 시작 ----------
(async () => {
  info = await invoke('setup_info');
  L = STR[info.lang] || STR.en;
  document.documentElement.lang = info.lang;
  document.querySelectorAll('[data-t]').forEach((el) => { el.textContent = tr(el.dataset.t); });
  dir = info.defaultDir;
  if (info.mode === 'install') {
    $('title').textContent = `Audly ${info.version}`;
    const old = info.installedVersion;
    $('btnInstall').textContent = tr(!old ? 'install' : old === info.version ? 'reinstall' : 'update');
    if (old) $('updateNote').textContent = tr(old === info.version ? 'sameNote' : 'updateNote', { old, new: info.version });
    await updateSpace();
  } else {
    $('title').textContent = tr('titleUninstall');
    $('unDirText').textContent = dir;
    $('unDirText').title = dir;
  }
  show(firstPage());
})().catch(fail).finally(() => {
  document.body.classList.remove('pending');
  requestAnimationFrame(() => win.show());
});

$('btnDir').onclick = async () => {
  const p = await invoke('pick_dir', { title: tr('pickTitle'), current: dir });
  if (!p) return;
  // 고른 폴더 안에 Audly 폴더를 만들어 설치
  dir = /[\\/]audly$/i.test(p) ? p : `${p.replace(/[\\/]+$/, '')}\\Audly`;
  updateSpace();
};
$('btnInstall').onclick = runInstall;
$('btnUninstall').onclick = runUninstall;
$('btnRetry').onclick = () => (info.mode === 'install' ? runInstall() : runUninstall());
for (const id of ['btnUnCancel', 'btnClose', 'btnErrClose']) $(id).onclick = () => win.close();
$('btnLaunch').onclick = async () => { await invoke('launch', { dir }); win.close(); };

document.addEventListener('contextmenu', (e) => e.preventDefault());
document.addEventListener('keydown', (e) => {
  if (e.key === 'F5' || (e.ctrlKey && ['r', 'f', 'p', 'u'].includes(e.key.toLowerCase()))) e.preventDefault();
});

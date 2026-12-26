'use strict';
// 전체 묶기: 화면 바꾸기, 단추, 단축키, 파일 받기, 시작
let backTo = 'home'; // 녹음·설정에서 '뒤로'를 누르면 갈 화면

function showView(v, section = '') {
  const cur = body.dataset.view;
  if (cur === v || Rec.on || Rec.busy || SV.busy) return;
  stopPlay();
  closePopover();
  closeMenu();
  if (v === 'rec' || v === 'set') { if (cur === 'home' || cur === 'edit') backTo = cur; }
  body.dataset.view = v;
  document.activeElement?.blur?.();
  renderAll();
  if (v === 'edit') { if (TL.fit && hasClips()) fitAll(); } else if (v === 'rec') enterRec(); else if (v === 'set') { readShell(); $('setPage').scrollTop = 0; }
  if (section) $(`set-${section}`)?.scrollIntoView({ block: 'start' });
}
/** 보이는 화면을 처음부터 다시 그림 (화면·언어가 바뀌었을 때) */
function renderAll() {
  const v = body.dataset.view;
  if (v === 'edit') { renderBar(); renderPanel(); redraw(); } else if (v === 'rec') renderRec(); else if (v === 'set') renderSettings();
}
/** 위아래 줄의 단추 상태 */
function renderBar() {
  const some = hasClips();
  $('empty').classList.toggle('hidden', some);
  $('hbar').classList.toggle('hidden', !some);
  $('btnUndo').disabled = !PJ.undo.length;
  $('btnRedo').disabled = !PJ.redo.length;
  for (const id of ['btnSplit', 'btnSilence', 'btnSave', 'btnPlay', 'btnStart', 'btnFit', 'btnZoomIn', 'btnZoomOut', 'zoom']) $(id).disabled = !some;
  $('btnDelete').disabled = !PJ.range && !PJ.sel.size;
  $('timeAll').textContent = `/ ${fmt(projLen(PJ.P))}`;
  $('btnRepeat').classList.toggle('on', PJ.repeat);
  wake();
}
api.on('changed', renderBar);
api.on('selected', renderBar);
api.on('head', () => $('btnRepeat').classList.toggle('on', PJ.repeat));

async function openPaths(paths, where = null, ask = false) {
  if (!paths?.length) return;
  if (Rec.on || Rec.busy || SV.busy) { toast(tr('busy.first')); return; }
  closeSave();
  if (asking) { asking.add(paths); return; } // 묻는 동안 더 끌어다 놓으면 함께
  if (ask && hasClips()) {
    const r = await askOpen(paths);
    if (!r) return;
    paths = r.paths;
    if (r.fresh) where = { replace: true };
  }
  showView('edit');
  await openFiles(paths, where);
}
/** 편집하던 것이 있을 때 밖에서 파일이 들어오면: 더할지, 새로 열지 → { paths, fresh } 또는 null */
let asking = null;
function askOpen(first) {
  closePopover();
  closeMenu();
  return new Promise((resolve) => {
    const paths = [...first];
    const show = () => { $('askFiles').textContent = paths.slice(0, 4).map(baseName).join('\n') + (paths.length > 4 ? `\n${tr('ask.more', { n: paths.length - 4 })}` : ''); };
    const end = (r) => { asking = null; $('askModal').classList.add('hidden'); resolve(r); };
    asking = { add(l) { paths.push(...l); show(); }, end };
    $('askAdd').onclick = () => end({ paths, fresh: false });
    $('askNew').onclick = () => end({ paths, fresh: true });
    $('askCancel').onclick = () => end(null);
    show();
    $('askModal').classList.remove('hidden');
    $('askAdd').focus();
  });
}
const pickFiles = async () => openPaths(await api.openDialog());

// ---------- 단추 ----------
$('homeRec').onclick = () => showView('rec');
$('homeEdit').onclick = () => showView('edit');
$('homeSettings').onclick = $('btnSettings').onclick = () => showView('set');
$('btnHome').onclick = () => showView('home');
$('btnRec').onclick = () => showView('rec');
$('recBack').onclick = $('setBack').onclick = () => showView(backTo);
$('btnOpen').onclick = $('btnOpen2').onclick = pickFiles;
$('btnUndo').onclick = undo;
$('btnRedo').onclick = redo;
$('btnSplit').onclick = doSplit;
$('btnDelete').onclick = () => doDelete();
$('btnSilence').onclick = openSilence;
$('btnSave').onclick = () => openSave();
const goStart = () => { if (PJ.range) select([...PJ.sel]); seek(0); showTime(0); };
const toggleRepeat = () => { setRepeat(!PJ.repeat); renderBar(); };
$('btnStart').onclick = goStart;
$('btnPlay').onclick = togglePlay;
$('btnRepeat').onclick = toggleRepeat;
$('btnZoomOut').onclick = () => zoomBy(1 / 1.6);
$('btnZoomIn').onclick = () => zoomBy(1.6);
$('btnFit').onclick = fitAll;
function applyVolume() {
  $('volume').value = SET.volume;
  $('volume').style.setProperty('--p', `${SET.volume}%`);
  Player.applyVolume();
}
const toggleMute = () => body.classList.toggle('muted', Player.toggleMute());
$('btnMute').onclick = toggleMute;
$('volume').addEventListener('input', () => { SET.volume = Number($('volume').value); if (Player.muted) toggleMute(); applyVolume(); });
$('volume').addEventListener('change', () => saveSet({ volume: SET.volume }));

// ---------- 단축키 ----------
/** 재생 위치 옮기기 (고른 구간은 풀고, 고른 클립은 그대로) */
function goTime(t) {
  if (!hasClips()) return;
  if (PJ.range) select([]);
  seek(clamp(t, 0, projLen(PJ.P)));
  showTime(PJ.head);
}
const nudge = (e, d) => goTime(curTime() + d * SET.nudge * (e.shiftKey ? 10 : 1));
const CTRL_KEYS = {
  o: pickFiles,
  s: (e) => (e.shiftKey ? quickSave() : openSave()),
  e: () => openSave(),
  z: (e) => (e.shiftKey ? redo : undo)(),
  y: redo,
  a: selectAll,
  c: doCopy,
  x: doCut,
  v: doPaste,
  d: doDuplicate,
  n: clearAll,
};
const PLAIN_KEYS = {
  ' ': (e) => { if (!e.repeat) togglePlay(); },
  arrowleft: (e) => nudge(e, -1),
  arrowright: (e) => nudge(e, 1),
  arrowup: () => gainBy(1),
  arrowdown: () => gainBy(-1),
  home: goStart,
  end: () => goTime(projLen(PJ.P)),
  pageup: () => goClip(-1),
  pagedown: () => goClip(1),
  s: doSplit,
  q: () => doTrim(true),
  w: () => doTrim(false),
  i: () => markRange(false),
  o: () => markRange(true),
  delete: (e) => doDelete(!e.shiftKey),
  backspace: (e) => doDelete(!e.shiftKey),
  enter: doKeep,
  f2: () => { const c = selClips()[0]; if (c) startRename(c.id); },
  '+': () => zoomBy(1.6),
  '=': () => zoomBy(1.6),
  '-': () => zoomBy(1 / 1.6),
  f: fitView,
  l: toggleRepeat,
  b: () => { setBypass(!PJ.bypass); renderPanel(); toast(tr(PJ.bypass ? 'fx.bypassOn' : 'fx.bypassOff')); },
  m: toggleMute,
  escape: () => { if (cancelDrag()) return; if (silence) closeSilence(); else select([]); },
};
document.addEventListener('keydown', (e) => {
  const k = e.key.toLowerCase();
  // 브라우저 기본 동작(찾기, 인쇄, 새로 고침 등) 막기
  if ((e.ctrlKey && ['p', 'f', 'g', 'j', 'u', 'r', 'h', '+', '-', '=', '0'].includes(k)) || ['f3', 'f5', 'f7', 'f12'].includes(k) || (e.altKey && k.startsWith('arrow'))) e.preventDefault();
  const v = body.dataset.view;
  const typing = e.target instanceof Element && e.target.matches('input[type=text], select');
  if (asking) {
    if (k === 'escape') $('askCancel').click();
    else if (k === 'enter' && e.target.tagName !== 'BUTTON') $('askAdd').click();
    else if (!['tab', 'enter', ' '].includes(k)) e.preventDefault();
    return;
  }
  if (menuOpen()) { if (k === 'escape') { closeMenu(); return; } closeMenu(); }
  if (saveOpen()) {
    if (k === 'escape') { if (SV.busy) SV.cancel?.(); else closeSave(); }
    if (k === 'enter' && !SV.busy && !e.target.closest?.('button, summary')) { e.preventDefault(); runSave(); }
    return;
  }
  if (SV.busy) return;
  if (k === 'escape' && popAnchor) { closePopover(); return; }
  if (e.ctrlKey && k === ',') { showView(v === 'set' ? backTo : 'set'); return; }
  if (e.ctrlKey && k === 'r') { showView('rec'); return; }
  if (v === 'rec') {
    if (k === 'escape') showView(backTo);
    else if (k === ' ' && !typing && !e.repeat) { e.preventDefault(); if (!$('btnRecGo').disabled) toggleRec(); }
    return;
  }
  if (v === 'set') { if (k === 'escape') showView(backTo); return; }
  if (v === 'home') { if (e.ctrlKey && k === 'o') { e.preventDefault(); pickFiles(); } return; }
  if (typing) return;
  const f = e.ctrlKey ? CTRL_KEYS[k] : e.altKey || e.metaKey ? null : PLAIN_KEYS[k];
  if (!f) return;
  e.preventDefault();
  if (TL.drag && k !== 'escape') return; // 끄는 도중에는 다른 편집을 하지 않음
  f(e);
});
// 단추를 누른 뒤 Space나 Enter가 그 단추를 다시 누르지 않게
document.addEventListener('pointerup', () => setTimeout(() => {
  const a = document.activeElement;
  if (a && (a.tagName === 'BUTTON' || a.matches('input[type=range], input[type=checkbox], input[type=radio]'))) a.blur();
}));

// ---------- 파일 받기 ----------
let taking = null;
/** 탐색기에서 여러 파일을 한꺼번에 열면 조금씩 나뉘어 올 수 있어 잠깐 모음 */
const takeFiles = () => { clearTimeout(taking); taking = setTimeout(async () => openPaths(await api.takeFiles(), null, true), 120); };
api.on('pending-files', takeFiles);
api.on('drop-hover', (pos) => {
  const off = !pos || Rec.on || saveOpen() || asking;
  body.classList.toggle('dropping', !off && !hasClips());
  const d = off || body.dataset.view !== 'edit' ? null : dropPlace(pos);
  if (JSON.stringify(d) !== JSON.stringify(TL.drop)) { TL.drop = d; redraw(); }
});
api.on('drop-files', (paths, pos) => openPaths(paths, body.dataset.view === 'edit' ? dropPlace(pos) : null, true));

// ---------- 시작 ----------
TB.ready.then(async () => {
  if (TB.host.env.task) return;
  SET = TB.settings.get();
  applyVolume();
  applyLang(api.i18nGet());
  body.classList.remove('i18n-pending');
  openPaths(await api.takeFiles());
  setTimeout(() => api.ffmpegVersion().then((v) => { ffVersion = v; renderSettings(); }), 1500); // 처음 화면에는 필요 없음
}).catch((e) => {
  body.classList.remove('i18n-pending');
  toast(String(e?.message || e), 'error');
});

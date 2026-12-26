'use strict';
// 녹음 화면: 프로그램(그 프로그램의 소리만) / 스피커(컴퓨터에서 나는 모든 소리) / 마이크
const Rec = {
  on: false, paused: false, busy: false,
  time: 0, hist: [],
  programs: [], pid: 0, exe: '', // 고른 프로그램
  devices: null,
  takes: [], // 이번에 녹음한 것들 { path, seconds }
};
const recSource = () => SET.rec.source;
const recErr = (e) => {
  const m = api.cleanErr(e);
  const k = { NO_PROGRAM: 'rec.err.noProgram', UNSUPPORTED: 'rec.err.unsupported', PROGRAM_EXIT: 'rec.err.exit', FULL: 'rec.err.full', NO_OUTPUT: 'rec.err.noOut', NO_INPUT: 'rec.err.noIn' }[m];
  return k ? tr(k) : m;
};
function setNote(t, bad = false) {
  $('recNote').textContent = t;
  $('recNote').classList.toggle('error', bad);
}

/** 녹음 화면이 열릴 때 */
function enterRec() {
  if (!Rec.on) { Rec.hist = []; Rec.time = 0; setNote(tr('rec.folder', { p: api.recFolder() })); }
  renderRec();
  loadDevices();
  loadPrograms();
}

// ---------- 고르기 ----------
async function loadDevices() {
  try { Rec.devices = await TB.host.invoke('rec_devices'); } catch (e) { setNote(api.cleanErr(e), true); }
  renderDevice();
}
function renderDevice() {
  const s = recSource();
  const el = $('recDevice');
  el.classList.toggle('hidden', s === 'program');
  if (s === 'program' || !Rec.devices) return;
  const l = s === 'mic' ? Rec.devices.inputs : Rec.devices.outputs;
  const def = l.find((x) => x.default);
  el.innerHTML = `<option value="">${esc(l.length ? tr('rec.default', { name: def?.name || '?' }) : tr('rec.none'))}</option>${l.map((x) => `<option value="${esc(x.id)}">${esc(x.name)}</option>`).join('')}`;
  el.value = SET.rec[s];
  if (el.selectedIndex < 0) el.value = ''; // 저장해 둔 장치가 지금은 없음
}

let progTimer = null;
/** 실행 중인 프로그램 목록 (이 화면을 보는 동안 2초마다 새로 고침) */
async function loadPrograms() {
  clearTimeout(progTimer);
  if (body.dataset.view !== 'rec' || recSource() !== 'program') return;
  if (!Rec.on && !Rec.busy) {
    try {
      const l = await TB.host.invoke('rec_programs');
      if (Rec.on || Rec.busy) return;
      Rec.programs = l;
      if (!l.some((x) => x.pid === Rec.pid)) Rec.pid = l.find((x) => x.exe === Rec.exe)?.pid || 0; // 다시 켠 프로그램
      if (!Rec.pid) Rec.pid = l.find((x) => x.sounding)?.pid || 0;
      renderPrograms();
    } catch (e) { setNote(api.cleanErr(e), true); }
  }
  clearTimeout(progTimer);
  progTimer = setTimeout(loadPrograms, 2000);
}
let progKey = '';
function renderPrograms() {
  const box = $('recPrograms');
  box.classList.toggle('hidden', recSource() !== 'program');
  const lock = Rec.on || Rec.busy;
  const key = JSON.stringify([Rec.programs.map((x) => [x.pid, x.name, x.title, x.sounding]), Rec.pid, lock, LANG.lang]);
  $('btnRecGo').disabled = Rec.busy || (!Rec.on && recSource() === 'program' && !Rec.pid);
  if (key === progKey) return;
  progKey = key;
  const at = box.scrollTop;
  box.innerHTML = '';
  if (!Rec.programs.length) { const p = document.createElement('p'); p.textContent = tr('rec.noPrograms'); box.append(p); return; }
  for (const x of Rec.programs) {
    const b = button('', () => { Rec.pid = x.pid; Rec.exe = x.exe; renderPrograms(); }, {
      cls: x.pid === Rec.pid ? 'on' : '',
      html: `${x.icon ? `<img src="${esc(x.icon)}" alt="">` : '<span class="noicon"></span>'}<b>${esc(x.name)}</b><span>${esc(x.title === x.name ? '' : x.title)}</span>${x.sounding ? `<i>${esc(tr('rec.sounding'))}</i>` : ''}`,
    });
    b.disabled = lock;
    box.append(b);
  }
  box.scrollTop = at;
}

// ---------- 화면 ----------
function renderRec() {
  const s = recSource();
  const lock = Rec.on || Rec.busy;
  setSeg('recSrc', s);
  for (const b of $('recSrc').children) b.disabled = lock;
  $('recDevice').disabled = lock;
  $('recBack').disabled = lock;
  $('recDesc').textContent = tr(`rec.${s}.desc`);
  body.classList.toggle('recording', Rec.on && !Rec.paused);
  renderDevice();
  renderPrograms();
  const go = $('btnRecGo');
  go.textContent = tr(Rec.busy ? 'rec.wait' : Rec.on ? 'rec.stop' : 'rec.start');
  go.classList.toggle('danger', Rec.on);
  $('btnRecPause').classList.toggle('hidden', !Rec.on);
  $('btnRecPause').textContent = tr(Rec.paused ? 'rec.resume' : 'rec.pause');
  $('recTime').textContent = fmt(Rec.time, 1);
  drawRec();
  renderTakes();
}
function drawRec() {
  const f = fitCanvas($('recWave'));
  if (!f) return;
  const { g, w, h } = f;
  g.fillStyle = C.line;
  g.fillRect(0, h / 2 - 0.5, w, 1);
  const l = Rec.hist.slice(-Math.floor(w / 3));
  l.forEach((m, i) => {
    const y = Math.max(0.5, clamp(1 + 20 * Math.log10(m + 1e-6) / 54, 0, 1) * (h / 2 - 3));
    g.fillStyle = m >= 0.99 ? C.danger : C.wave;
    g.fillRect(w - (l.length - i) * 3, h / 2 - y, 2, y * 2);
  });
}

// ---------- 녹음 ----------
async function startRec() {
  if (Rec.on || Rec.busy) return;
  Player.stop();
  const s = recSource();
  const d = new Date();
  const name = `${tr('rec.file')} ${d.getFullYear()}-${p2(d.getMonth() + 1)}-${p2(d.getDate())} ${p2(d.getHours())}${p2(d.getMinutes())}${p2(d.getSeconds())}.wav`;
  Object.assign(Rec, { busy: true, hist: [], time: 0 });
  renderRec();
  try {
    await TB.host.invoke('rec_start', { source: s, target: s === 'program' ? String(Rec.pid) : SET.rec[s], path: await api.uniquePath(TB.host.path.join(api.recFolder(), name)) });
    Object.assign(Rec, { on: true, paused: false });
    setNote(tr('rec.on'));
  } catch (e) { setNote(recErr(e), true); }
  Rec.busy = false;
  renderRec();
}
async function stopRec(err = '') {
  if (!Rec.on || Rec.busy) return;
  Rec.busy = true;
  renderRec();
  let take = null;
  try { take = await TB.host.invoke('rec_stop'); } catch (e) { err ||= recErr(e); }
  Object.assign(Rec, { on: false, busy: false, paused: false });
  if (take) Rec.takes.unshift(take);
  setNote(err || tr(take ? 'rec.saved' : 'rec.empty'), !!err || !take);
  renderRec();
  loadPrograms();
}
api.on('rec-level', (v) => {
  if (!Rec.on) return;
  Rec.time = v.time;
  if (!Rec.paused) Rec.hist.push(v.level);
  if (Rec.hist.length > 2000) Rec.hist.splice(0, 1000);
  $('recTime').textContent = fmt(Rec.time, 1);
  drawRec();
  if (v.error && !Rec.busy) stopRec(recErr(v.error)); // 여기까지 녹음한 것은 저장됨
});
const toggleRec = () => (Rec.on ? stopRec() : startRec());
function pauseRec() {
  if (!Rec.on || Rec.busy) return;
  Rec.paused = !Rec.paused;
  TB.host.invoke('rec_pause', { paused: Rec.paused });
  setNote(tr(Rec.paused ? 'rec.pausedNote' : 'rec.on'));
  renderRec();
}

// ---------- 녹음한 것들 ----------
let takesKey = '';
function renderTakes() {
  const playing = Player.tag?.k === 'take' ? Player.tag.path : '';
  const key = JSON.stringify([Rec.takes, playing, LANG.lang]);
  if (key === takesKey) return;
  takesKey = key;
  $('recTakes').replaceChildren(...Rec.takes.map((t) => {
    const name = document.createElement('b');
    name.textContent = baseName(t.path);
    name.title = t.path;
    const len = document.createElement('span');
    len.className = 'muted';
    len.textContent = fmt(t.seconds, 1);
    const small = (k, run) => button(tr(k), run, { cls: 'btn small' });
    // 실수로 지우지 않게 두 번 눌러야 지움
    const del = small('rec.delete', async () => {
      if (!del.dataset.sure) {
        del.dataset.sure = 1;
        del.textContent = tr('rec.deleteSure');
        setTimeout(() => { delete del.dataset.sure; del.textContent = tr('rec.delete'); }, 3000);
        return;
      }
      if (playing === t.path) Player.stop();
      await TB.host.fs.rm(t.path);
      Rec.takes = Rec.takes.filter((x) => x !== t);
      renderTakes();
    });
    return div('take', name, len,
      small(playing === t.path ? 'rec.stopPlay' : 'rec.play', () => playTake(t)),
      button(tr('home.edit'), () => { showView('edit'); openFiles([t.path]); }, { cls: 'btn small primary' }),
      small('save.reveal', () => api.reveal(t.path)), del);
  }));
}
async function playTake(t) {
  if (Player.tag?.k === 'take' && Player.tag.path === t.path) { Player.stop(); renderTakes(); return; }
  try {
    const s = await loadSource(t.path, 0);
    const spec = compact(mixSpec([[newClip(s, s.name)]], s.rate, () => s));
    await Player.play(spec, 0, { tag: { k: 'take', path: t.path } });
  } catch (e) { toast(tr('err.play', { msg: openError(e) }), 'error'); }
}
api.on('head', () => { if (body.dataset.view === 'rec') renderTakes(); });
api.on('redraw', () => { if (body.dataset.view === 'rec') drawRec(); });

bindSeg('recSrc', (v) => { saveSet({ rec: { source: v } }); Rec.hist = []; Rec.time = 0; setNote(tr('rec.folder', { p: api.recFolder() })); renderRec(); loadPrograms(); });
$('recDevice').onchange = () => saveSet({ rec: { [recSource()]: $('recDevice').value } });
$('btnRecGo').onclick = toggleRec;
$('btnRecPause').onclick = pauseRec;

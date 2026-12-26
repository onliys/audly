'use strict';
// 저장: 무엇을(한 파일 / 파일마다 / 클립마다) · 형식 · 자세히를 고르고 → Windows 저장 창에서 이름과 폴더를 정함
// 같은 이름이 있으면 Windows가 물어본 뒤 덮어씀. 여러 파일이면 폴더만 고르고, 이름은 규칙대로
const X = () => SET.export;
const FORMATS = ['mp3', 'wav', 'ogg', 'm4a', 'flac', 'opus'];
const LOSSY = ['mp3', 'ogg', 'm4a', 'opus'];
const RATES = { mp3: [8000, 11025, 12000, 16000, 22050, 24000, 32000, 44100, 48000], opus: [8000, 12000, 16000, 24000, 48000], m4a: [8000, 11025, 12000, 16000, 22050, 24000, 32000, 44100, 48000, 64000, 88200, 96000] };
const SV = { scope: 'all', only: false, busy: false, cancel: null, dir: '', dirBase: '' };
const saveOpen = () => !$('saveModal').classList.contains('hidden');

// ---------- 형식 ----------
/** 형식이 지원하는 가장 가까운(같거나 높은) 샘플레이트 */
function fitRate(f, r) {
  const l = RATES[f];
  if (!l || l.includes(r)) return r;
  return l.find((x) => x >= r) || l[l.length - 1];
}
/** ffmpeg에 넘길 저장 형식 → { rate, ch, args } */
function encodeArgs(srcRate, stereo) {
  const x = X();
  const f = x.format;
  const rate = fitRate(f, Number(x.rate) || srcRate);
  const ch = x.ch ? Number(x.ch) : stereo ? 2 : 1;
  const k = Number(x.kbps);
  const enc = {
    wav: () => ['-c:a', { 16: 'pcm_s16le', 24: 'pcm_s24le', '32f': 'pcm_f32le' }[x.bits] || 'pcm_s16le', '-f', 'wav'],
    flac: () => (x.bits === '16' ? ['-c:a', 'flac', '-sample_fmt', 's16', '-f', 'flac'] : ['-c:a', 'flac', '-sample_fmt', 's32', '-bits_per_raw_sample', '24', '-f', 'flac']),
    mp3: () => ['-c:a', 'libmp3lame', '-b:a', `${k}k`, '-f', 'mp3'],
    // Vorbis는 비트레이트 지정이 까다로워(모노·낮은 레이트에서 실패) 품질 값으로
    ogg: () => ['-c:a', 'libvorbis', '-q:a', String({ 96: 2, 128: 4, 160: 5, 192: 6, 256: 8, 320: 9 }[k] ?? 6), '-f', 'ogg'],
    m4a: () => ['-c:a', 'aac', '-b:a', `${ch === 1 ? Math.min(k, 160) : k}k`, '-movflags', '+faststart', '-f', 'ipod'],
    opus: () => ['-c:a', 'libopus', '-b:a', `${ch === 1 ? Math.min(k, 256) : k}k`, '-f', 'opus'],
  }[f]();
  return { rate, ch, args: ['-map', '0:a', '-ar', String(rate), '-ac', String(ch), ...enc] };
}

// ---------- 무엇을 저장할지 ----------
/** 저장할 클립들 (음소거한 트랙은 뺌) */
function saveParts() {
  const r = SV.only && SV.scope === 'range' ? PJ.range : null;
  const ids = SV.only && SV.scope === 'clips' ? PJ.sel : null;
  const P = { tracks: PJ.P.tracks.filter((t, i) => !t.mute && (!r || (i >= r.t0 && i <= r.t1))) };
  if (r) P.tracks = P.tracks.map((t) => ({ ...t, clips: t.clips.filter((c) => c.start < r.b - TOUCH && clipEnd(c) > r.a + TOUCH) }));
  const clips = allClips(P).filter((c) => !ids || ids.has(c.id)).sort((a, b) => a.start - b.start);
  const files = new Set(clips.map((c) => c.gid)).size;
  // 의미가 겹치는 선택지는 빼고 보여 줌
  const kinds = ['one', ...(r || files < 2 ? [] : ['file']), ...(r || clips.length <= files ? [] : ['clip'])];
  let what = X().what;
  if (!kinds.includes(what)) what = what === 'clip' && kinds.includes('file') ? 'file' : 'one';
  return { P, r, clips, files, kinds, what };
}
/** 만들 파일들 → [{ name, clips, rows, r, file }]. base: 저장 창에서 정한 이름 (한 파일로 저장할 때) */
function saveJobs(q, base = '') {
  const x = X();
  const group = (l) => ({ name: l[0].name, clips: l, rows: q.r ? q.P.tracks.map((t) => t.clips) : pullTogether(q.P, new Set(l.map((c) => c.id))), r: q.r });
  let jobs;
  if (!q.clips.length) return [];
  if (q.what === 'one') jobs = [group(q.clips)];
  else if (q.what === 'clip') jobs = q.clips.map((c) => ({ name: c.name, clips: [c], rows: [[{ ...c, start: 0 }]] }));
  else jobs = [...new Set(q.clips.map((c) => c.gid))].map((g) => group(q.clips.filter((c) => c.gid === g)));
  if (x.vary) {
    const n = clamp(Math.round(x.varyN), 2, 50);
    jobs = jobs.flatMap((j) => Array.from({ length: n }, (_, i) => {
      // 첫 번째는 원래 소리 그대로, 나머지는 범위 안에서 조금씩 다르게
      const r = (amt) => (i ? (Math.random() * 2 - 1) * amt : 0);
      return { ...j, vary: { pitch: r(x.varyPitch), gain: r(x.varyGain) } };
    }));
  }
  // 이름: 정한 이름이 없으면 규칙대로, 같은 이름끼리는 번호를 붙임
  jobs.forEach((j, i) => { j.file = base || TB.settings.fileName(SET.fileNamePattern, { name: j.name, format: x.format, n: q.what === 'one' ? 1 : i + 1 }); });
  const by = new Map();
  for (const j of jobs) { const k = j.file.toLowerCase(); by.set(k, [...(by.get(k) || []), j]); }
  for (const l of by.values()) if (l.length > 1) l.forEach((j, i) => { j.file += `_${String(i + 1).padStart(Math.max(2, String(l.length).length), '0')}`; });
  return jobs;
}
/** Rust 렌더러에 넘길 값 */
async function jobSpec(j) {
  const x = X();
  const rate = projRate(j.clips);
  await prepare(j.clips, rate);
  let s = mixSpec(j.rows, rate, pcmAt(rate), { peaksOf });
  if (j.r) s = { ...s, from: j.r.a, to: j.r.b };
  s = compact(s);
  if (j.vary) for (const c of s.kind === 'clip' ? [s.clip] : s.items.map((i) => i.clip)) { c.pitch += j.vary.pitch; c.gain += j.vary.gain; }
  const o = s.kind === 'clip' ? s.clip : s;
  if (x.norm !== 'off' && NORMS[x.norm]) { [o.norm] = NORMS[x.norm]; o[s.kind === 'clip' ? 'normTarget' : 'target'] = NORMS[x.norm][1]; }
  if (x.loop) o.loopMs = x.loopMs;
  return s;
}
const jobFormat = (j) => encodeArgs(projRate(j.clips), j.clips.some((c) => srcOf(c).ch === 2 || widens(c)));

// ---------- 어디에 ----------
/** 저장 창을 처음 열 폴더: 정해 둔 폴더 또는 원본과 같은 폴더. 창에서 다른 폴더로 바꿨으면 다음에도 그곳 */
function startDir(c) {
  const base = SET.saveLocation === 'folder' && SET.saveFolder ? SET.saveFolder : homeOf(srcOf(c));
  if (SV.dirBase !== base) Object.assign(SV, { dirBase: base, dir: base });
  return SV.dir;
}
/** Windows 창으로 이름·폴더를 정함 → 저장 경로(out)가 채워진 작업들. 취소하면 null */
async function askWhere(q) {
  const { path, fs } = TB.host;
  const first = saveJobs(q)[0];
  const dir = startDir(first.clips[0]);
  let sure = new Set(); // 저장 창이 이미 덮어써도 되는지 물어본 경로
  let jobs;
  if (q.what === 'one') {
    const f = X().format;
    const name = TB.settings.fileName(SET.fileNamePattern, { name: first.name, format: f });
    let p = await api.saveDialog(dir, `${name}.${f}`, [f, ...FORMATS.filter((x) => x !== f)]);
    if (!p) return null;
    sure.add(p.toLowerCase());
    const ext = path.extname(p).slice(1).toLowerCase();
    if (!FORMATS.includes(ext)) p += `.${f}`; // 'a.b'처럼 형식을 알 수 없는 이름
    else if (ext !== f) saveSet({ export: { format: ext } }); // 저장 창에서 형식을 바꿈
    SV.dir = path.dirname(p);
    jobs = saveJobs(q, path.basename(p, path.extname(p)));
  } else {
    const p = await api.pickFolder(dir, tr('dlg.saveFolder'));
    if (!p) return null;
    SV.dir = p;
    jobs = saveJobs(q);
  }
  for (const j of jobs) j.out = path.join(SV.dir, `${j.file}.${X().format}`);
  const old = [];
  for (const j of jobs) if (!sure.has(j.out.toLowerCase()) && await fs.exists(j.out)) old.push(baseName(j.out));
  if (old.length && !(await api.confirm(tr('save.overwrite', { n: old.length, names: old.slice(0, 5).join('\n') + (old.length > 5 ? '\n…' : '') }), tr('save.overwrite.ok')))) return null;
  return jobs;
}

// ---------- 창 ----------
function buildSave() {
  const row = (k, o) => sliderRow({ label: tr(`save.${k}`), def: TB.settings.DEFAULTS.export[k], value: X()[k], ...o, onInput: (v) => { X()[k] = v; renderSave(); }, onCommit: (v) => saveSet({ export: { [k]: v } }) });
  $('selNorm').innerHTML = `<option value="off">${esc(tr('norm.off'))}</option>${Object.keys(NORMS).map((k) => `<option value="${k}">${esc(tr(`norm.${k}`))}</option>`).join('')}`;
  $('loopRows').replaceChildren(row('loopMs', { min: 5, max: 1000, step: 5, unit: 'ms', log: 1 }));
  $('varyRows').replaceChildren(
    row('varyN', { min: 2, max: 30, step: 1 }), row('varyPitch', { min: 0, max: 6, step: 0.1, unit: tr('unit.semi') }), row('varyGain', { min: 0, max: 12, step: 0.5, unit: 'dB' }));
}
/** mode: 'range' 고른 구간만 / 'clips' 고른 클립만 / 없으면 전체 */
function openSave(mode = null) {
  if (saveOpen() || SV.busy) return;
  commitLive();
  if (!hasClips()) { toast(tr('save.empty')); return; }
  stopPlay();
  closePopover();
  SV.scope = PJ.range ? 'range' : 'clips';
  SV.only = !!mode;
  const x = X();
  $('saveMore').open = x.norm !== 'off' || !!x.rate || !!x.ch || x.loop || x.vary;
  buildSave();
  $('toasts').replaceChildren(); // 지난 알림이 창을 가리지 않게
  $('saveModal').classList.remove('hidden');
  showSaving(false);
  renderSave();
  $('btnSaveGo').focus();
}
function closeSave() {
  if (SV.busy) return;
  if (Player.tag?.k === 'try') Player.stop();
  $('saveModal').classList.add('hidden');
}
function showSaving(on) {
  $('saveForm').classList.toggle('hidden', on);
  $('saving').classList.toggle('hidden', !on);
  for (const id of ['btnTry', 'btnSaveGo']) $(id).classList.toggle('hidden', on);
}

function renderSave() {
  if (!saveOpen()) return;
  if (Player.tag?.k === 'try') Player.stop();
  const x = X();
  const q = saveParts();
  // 무엇을
  $('rowWhat').classList.toggle('hidden', q.kinds.length < 2);
  $('saveWhat').innerHTML = q.kinds.map((k) => `<label><input type="radio" name="what" value="${k}"${k === q.what ? ' checked' : ''}><span>${esc(tr(k === 'file' && !q.kinds.includes('clip') ? 'save.what.each' : `save.what.${k}`, { n: k === 'file' ? q.files : q.clips.length }))}</span></label>`).join('');
  const some = SV.scope === 'range' ? !!PJ.range : PJ.sel.size > 0 && PJ.sel.size < allClips(PJ.P).length;
  $('rowSel').classList.toggle('hidden', !some);
  $('saveSel').checked = SV.only;
  $('saveSelText').textContent = SV.scope === 'range' && PJ.range ? tr('save.onlyRange', { t: fmt(PJ.range.b - PJ.range.a) }) : tr('save.onlyClips', { n: PJ.sel.size });
  // 형식
  setSeg('segFormat', x.format);
  $('selKbps').classList.toggle('hidden', !LOSSY.includes(x.format));
  $('selBits').classList.toggle('hidden', LOSSY.includes(x.format));
  $('selBits').lastElementChild.hidden = x.format === 'flac';
  if (x.format === 'flac' && x.bits === '32f') x.bits = '24';
  for (const [id, k] of [['selKbps', 'kbps'], ['selBits', 'bits'], ['selNorm', 'norm'], ['selRate', 'rate'], ['selCh', 'ch']]) $(id).value = x[k];
  $('chkLoop').checked = x.loop;
  $('loopRows').classList.toggle('hidden', !x.loop);
  $('chkVary').checked = x.vary;
  $('varyRows').classList.toggle('hidden', !x.vary);
  // 여러 개면 만들어질 이름 미리 보여 주기 (한 개면 Windows 저장 창에서 정함)
  const jobs = saveJobs(q);
  $('rowNames').classList.toggle('hidden', jobs.length < 2);
  $('saveNames').textContent = jobs.slice(0, 4).map((j) => `${j.file}.${x.format}`).join(', ') + (jobs.length > 4 ? ' …' : '');
  // 알아 둘 점
  const notes = [];
  const bad = !jobs.length;
  if (bad) notes.push(tr('save.muted'));
  else {
    const f = jobs[0] && jobFormat(jobs[0]);
    if (Number(x.rate) ? f.rate !== Number(x.rate) : f.rate !== projRate(jobs[0].clips)) notes.push(tr('note.rate', { f: x.format.toUpperCase(), r: fmtRate(f.rate) }));
    if (x.loop && ['mp3', 'm4a'].includes(x.format)) notes.push(tr('note.loop', { f: x.format.toUpperCase() }));
  }
  $('saveNote').textContent = notes.join('\n');
  $('saveNote').classList.toggle('error', bad);
  $('btnSaveGo').disabled = $('btnTry').disabled = bad;
  $('btnSaveGo').textContent = jobs.length > 1 ? tr('save.goMany', { n: jobs.length }) : tr('save.go');
  renderTry();
}
const renderTry = () => { $('btnTry').textContent = tr(Player.tag?.k === 'try' ? 'save.tryStop' : 'save.try'); };

/** 저장될 소리를 그대로 들어 보기 (여러 개면 첫 번째, 변형이면 매번 다른 것) */
async function trySave() {
  if (Player.tag?.k === 'try') { Player.stop(); return; }
  const jobs = saveJobs(saveParts());
  const j = X().vary && jobs.length > 1 ? jobs[1 + Math.floor(Math.random() * (jobs.length - 1))] : jobs[0];
  if (!j) return;
  $('btnTry').disabled = true;
  try { await Player.play(await jobSpec(j), 0, { repeat: X().loop, tag: { k: 'try' } }); } catch (e) { toast(tr('err.play', { msg: api.cleanErr(e) }), 'error'); }
  $('btnTry').disabled = false;
}

// ---------- 저장 ----------
async function runSave() {
  if (SV.busy) return;
  const q = saveParts();
  if (!q.clips.length) { toast(tr('save.muted')); return; }
  SV.busy = true;
  SV.cancel = null;
  Player.stop();
  let jobs = null;
  try { jobs = await askWhere(q); } catch (e) { toast(api.cleanErr(e), 'error'); }
  if (!jobs) { SV.busy = false; return; } // 취소: 고르던 창은 그대로 둠
  const started = performance.now();
  const prog = new Array(jobs.length).fill(0);
  const running = new Set();
  const failed = [];
  let canceled = false;
  let done = 0;
  let next = 0;
  const show = () => {
    $('savingBar').style.width = `${prog.reduce((a, b) => a + b, 0) / jobs.length * 100}%`;
    $('savingText').textContent = jobs.length > 1 ? tr('save.savingMany', { i: Math.min(done + 1, jobs.length), n: jobs.length }) : tr('save.saving', { name: baseName(jobs[0].out) });
  };
  show();
  showSaving(true);
  const late = setTimeout(() => $('saveModal').classList.remove('hidden'), 250); // 창 없이 바로 저장할 때도 오래 걸리면 보여 줌
  SV.cancel = () => { canceled = true; for (const p of running) p.cancel(); };
  const work = async () => {
    while (next < jobs.length && !canceled) {
      const i = next++;
      const j = jobs[i];
      try {
        const spec = await jobSpec(j);
        if (canceled) return;
        const p = api.job('audio_export', { spec, args: jobFormat(j).args, out: j.out }, (v) => { prog[i] = v; show(); });
        running.add(p);
        try { await p; } finally { running.delete(p); }
        j.ok = true;
      } catch (e) { if (!e.canceled) failed.push(`${j.file}: ${e.message}`); }
      prog[i] = 1;
      done++;
      show();
    }
  };
  try {
    await Promise.all(Array.from({ length: Math.min(jobs.length, clamp(Math.floor(TB.host.env.cores / 2), 1, 6)) }, work));
  } catch (e) { failed.push(api.cleanErr(e)); }
  clearTimeout(late);
  SV.busy = false;
  SV.cancel = null;
  const ok = jobs.filter((j) => j.ok);
  if (failed.length || canceled) { // 고쳐서 다시 저장할 수 있게 창은 그대로 둠
    showSaving(false);
    renderSave();
  } else closeSave();
  if (ok.length) {
    const s = ((performance.now() - started) / 1000).toFixed(1);
    toast(ok.length === 1 ? tr('save.done', { s, name: baseName(ok[0].out) }) : tr('save.doneMany', { s, n: ok.length }), 'success', { label: tr('save.reveal'), run: () => api.reveal(ok[0].out) });
    if (SET.afterExport === 'reveal') api.reveal(ok[0].out);
  }
  if (failed.length) toast(tr('save.failed', { msg: failed.slice(0, 3).join('\n') }), 'error');
  else if (canceled) toast(tr('save.canceled'));
}
/** 지난번 설정 그대로 바로 Windows 저장 창으로 */
function quickSave() {
  if (saveOpen() || SV.busy || !hasClips()) return;
  commitLive();
  stopPlay();
  Object.assign(SV, { scope: 'clips', only: false });
  buildSave();
  runSave();
}

// ---------- 단추 ----------
const setX = (p) => { saveSet({ export: p }); renderSave(); };
$('saveWhat').onchange = (e) => setX({ what: e.target.value });
$('saveSel').onchange = () => { SV.only = $('saveSel').checked; renderSave(); };

bindSeg('segFormat', (v) => setX({ format: v }));
for (const [id, k] of [['selKbps', 'kbps'], ['selBits', 'bits'], ['selNorm', 'norm'], ['selRate', 'rate'], ['selCh', 'ch']]) $(id).onchange = () => setX({ [k]: $(id).value });
$('chkLoop').onchange = () => setX({ loop: $('chkLoop').checked });
$('chkVary').onchange = () => setX({ vary: $('chkVary').checked });
$('btnTry').onclick = trySave;
$('btnSaveGo').onclick = runSave;
$('btnSaveCancel').onclick = () => { if (SV.busy) SV.cancel?.(); else closeSave(); };
api.on('head', () => { if (saveOpen()) renderTry(); });

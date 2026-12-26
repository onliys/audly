'use strict';
// 편집 상태: 클립, 고른 것, 되돌리기, 파일 열기, 재생, 편집 명령
// 바뀌면 'changed'(내용) / 'selected'(고른 것) / 'head'(재생 위치) 이벤트를 보내고, 화면은 그걸 듣고 다시 그림
const PJ = {
  P: newProject(),
  src: new Map(), // 원본 id → 풀어 둔 소리
  sel: new Set(), // 고른 클립 id
  range: null, // 고른 구간 { a, b, t0, t1 } (초, 트랙 번호)
  head: 0, // 재생 위치
  track: 0, // 마지막으로 만진 트랙 (붙여 넣기와 열기가 들어갈 곳)
  repeat: false,
  bypass: false, // 효과 끄고 듣기
  undo: [],
  redo: [],
  copied: null,
};
const srcOf = (c) => PJ.src.get(c.src);
const hasClips = () => PJ.P.tracks.some((t) => t.clips.length);
const selClips = (P = PJ.P) => allClips(P).filter((c) => PJ.sel.has(c.id));
const allTracks = (P = PJ.P) => P.tracks.map((t, i) => i);
const rangeTracks = (P = PJ.P) => allTracks(P).filter((i) => PJ.range && i >= PJ.range.t0 && i <= PJ.range.t1);

// ---------- 바꾸기 · 되돌리기 ----------
const UNDO_MAX = 100;
const viewState = () => ({ p: JSON.stringify(PJ.P), sel: [...PJ.sel], range: PJ.range && { ...PJ.range } });
function setState(s) {
  PJ.P = JSON.parse(s.p);
  useIds(PJ.P);
  PJ.sel = new Set(s.sel);
  PJ.range = s.range && { ...s.range };
}
function pushUndo(s) {
  PJ.undo.push(s);
  if (PJ.undo.length > UNDO_MAX) PJ.undo.shift();
  PJ.redo = [];
}
/** 되돌릴 수 있는 변경 하나. fn이 false를 돌려주면 없던 일로 */
function change(fn) {
  commitLive();
  const before = viewState();
  if (fn(PJ.P) === false) { setState(before); return false; }
  normalize(PJ.P);
  if (JSON.stringify(PJ.P) !== before.p) pushUndo(before);
  changed();
  return true;
}
// 끄는 동안(슬라이더, 가장자리): 늘 처음 상태에서 다시 계산하고, 놓을 때 한 번만 기록
let live = null;
function liveChange(fn) {
  live ||= viewState();
  setState(live);
  fn(PJ.P);
  normalize(PJ.P);
  changed(true);
}
function commitLive() {
  if (!live) return;
  const b = live;
  live = null;
  if (JSON.stringify(PJ.P) === b.p) return;
  pushUndo(b);
  changed();
}
function cancelLive() {
  if (!live) return;
  setState(live);
  live = null;
  changed();
}
function undo() {
  commitLive();
  const s = PJ.undo.pop();
  if (!s) return;
  PJ.redo.push(viewState());
  setState(s);
  changed();
}
function redo() {
  const s = PJ.redo.pop();
  if (!s) return;
  PJ.undo.push(viewState());
  setState(s);
  changed();
}

let title = '';
let lastLen = 0;
function changed(isLive = false) {
  const len = projLen(PJ.P);
  if (!isLive) { // 짧아져서 재생 위치가 밖으로 밀려나면 끝으로 (일부러 밖에 둔 것은 그대로)
    if (PJ.head > len && PJ.head <= lastLen) PJ.head = len;
    lastLen = len;
  }
  const ids = new Set(allClips(PJ.P).map((c) => c.id));
  for (const id of PJ.sel) if (!ids.has(id)) PJ.sel.delete(id);
  const last = PJ.P.tracks.length - 1;
  PJ.track = clamp(PJ.track, 0, last);
  if (PJ.range) { PJ.range.t1 = Math.min(PJ.range.t1, last); if (PJ.range.t0 > last || !ids.size) PJ.range = null; }
  const name = projectName();
  if (name !== title) { title = name; TB.setTitle(name); }
  syncPlay();
  TB.send('changed', isLive);
}
/** 첫 번째 클립의 이름 */
const projectName = () => allClips(PJ.P).reduce((m, c) => (!m || c.start < m.start ? c : m), null)?.name || '';

function select(ids, range = null) {
  commitLive();
  PJ.sel = new Set(ids);
  PJ.range = range;
  TB.send('selected');
}

// ---------- 파일 열기 ----------
let srcSeq = 0;
const decoding = new Map();
async function loadSource(path, track, onProgress) {
  const st = await TB.host.fs.stat(path);
  const key = [path.toLowerCase(), track, st?.size, st?.mtimeMs].join('|');
  for (const s of PJ.src.values()) if (s.key === key) return s; // 이미 열어 둔 파일
  if (!decoding.has(key)) {
    const p = api.decode(path, { track }, onProgress).then((d) => {
      const s = {
        id: ++srcSeq, key, path, name: baseName(path).replace(/\.[^.]+$/, ''), track, tracks: d.tracks || [],
        rate: d.rate, ch: d.ch, frames: d.frames, duration: d.duration, pcm: d.pcm, mips: buildMips(d.peaks, d.ch), at: {}, wait: {},
      };
      s.at[s.rate] = s;
      PJ.src.set(s.id, s);
      return s;
    }).finally(() => decoding.delete(key));
    decoding.set(key, p);
  }
  return decoding.get(key);
}
function openError(e) {
  const m = api.cleanErr(e);
  if (m === 'NO_AUDIO') return tr('err.noAudio');
  return /Invalid (argument|data)|could not find codec|moov atom/i.test(m) ? tr('err.badFile') : m;
}

const loads = new Set();
function showLoading() {
  const l = [...loads].flat();
  $('loading').classList.toggle('hidden', !l.length);
  if (!l.length) return;
  $('loadText').textContent = l.length > 1 ? tr('load.many', { i: l.filter((v) => v >= 1).length, n: l.length }) : tr('load.one');
  $('loadBar').style.width = `${l.reduce((s, v) => s + v, 0) / l.length * 100}%`;
}
/** 이제 어디에서도 쓰지 않는 원본의 임시 파일 정리 */
function dropUnused() {
  const used = new Set();
  const scan = (s) => { for (const m of s.matchAll(/"src":(\d+)/g)) used.add(Number(m[1])); };
  for (const s of [...PJ.undo, ...PJ.redo, viewState()]) scan(s.p);
  scan(JSON.stringify(PJ.copied || ''));
  for (const [id, s] of PJ.src) {
    if (used.has(id)) continue;
    PJ.src.delete(id);
    if (s.temp) TB.host.fs.rm(s.path).catch(() => {});
    for (const x of Object.values(s.at)) TB.host.fs.rm(x.pcm).catch(() => {});
  }
}

let lastOpen = Promise.resolve();
/** 파일들을 풀어서 타임라인에 넣음. where: { ref, after } 클립 옆 / { track, t } 트랙 위 / { fresh, t } 새 트랙 / { replace } 지금 것을 비우고 / null 끝에 */
async function openFiles(paths, where = null) {
  if (!paths?.length) return;
  const list = await api.expand(paths);
  if (!list.length) { toast(tr('err.noFiles')); return; }
  const prog = new Array(list.length).fill(0);
  const got = new Array(list.length);
  const bad = [];
  let next = 0;
  loads.add(prog);
  showLoading();
  const work = async () => {
    while (next < list.length) {
      const i = next++;
      try {
        got[i] = await loadSource(list[i], 0, (v) => { prog[i] = Math.min(v, 0.99); showLoading(); });
      } catch (e) { bad.push(`${baseName(list[i])}: ${openError(e)}`); }
      prog[i] = 1;
      showLoading();
    }
  };
  const before = lastOpen; // 여러 번 연달아 열어도 연 순서대로 놓이게
  const mine = Promise.all(Array.from({ length: Math.min(4, list.length) }, work));
  lastOpen = mine.then(() => before);
  await lastOpen;
  loads.delete(prog);
  showLoading();
  const srcs = got.filter(Boolean);
  if (srcs.length) insertSources(srcs, where);
  if (bad.length) toast(tr('err.open', { msg: bad.slice(0, 4).join('\n') + (bad.length > 4 ? '\n…' : '') }), 'error');
}
function insertSources(srcs, where) {
  if (where?.replace) stopPlay();
  const empty = !hasClips() || !!where?.replace;
  const clips = srcs.map((s) => newClip(s, s.name));
  change((P) => {
    if (where?.replace) P.tracks = [{ mute: false, clips: [] }];
    if (where?.ref && findClip(P, where.ref)) { insertClips(P, clips, where.ref, where.after); return; }
    if (where?.fresh && !empty) P.tracks.push({ mute: false, clips: [] });
    const t = P.tracks[where?.fresh ? P.tracks.length - 1 : clamp(where?.track ?? PJ.track, 0, P.tracks.length - 1)];
    let at = empty ? 0 : Math.max(trackEnd(t), where?.t || 0);
    for (const c of clips) { c.start = at; at += clipLen(c); t.clips.push(c); }
  });
  if (empty) PJ.head = 0;
  select(clips.length === 1 ? [clips[0].id] : []);
  TB.send('inserted', clips.map((c) => c.id), empty);
  if (!loads.size) dropUnused();
  prepare(allClips(PJ.P), projRate()).catch(() => {}); // 처음 재생할 때 기다리지 않게 미리
}
/** 동영상에 소리 트랙이 여러 개일 때 바꾸기 (같은 파일에서 나온 조각 모두) */
async function setAudioTrack(gid, track) {
  const c = allClips(PJ.P).find((x) => x.gid === gid);
  const prog = [0];
  loads.add(prog);
  showLoading();
  try {
    const s = await loadSource(srcOf(c).path, track, (v) => { prog[0] = v; showLoading(); });
    change((P) => {
      for (const x of allClips(P)) {
        if (x.gid !== gid || srcOf(x).path !== s.path) continue;
        x.src = s.id;
        x.b = Math.min(x.b, s.duration);
        x.a = Math.min(x.a, x.b);
      }
    });
  } catch (e) { toast(tr('err.open', { msg: openError(e) }), 'error'); }
  loads.delete(prog);
  showLoading();
}

// ---------- 샘플레이트 맞추기 ----------
/** 섞어서 처리할 샘플레이트: 쓰인 원본 중 가장 높은 값 */
const projRate = (clips = allClips(PJ.P)) => clamp(clips.reduce((m, c) => Math.max(m, srcOf(c).rate), 8000), 8000, 96000);
/** 원본들을 그 샘플레이트로 준비 */
async function prepare(clips, rate) {
  await Promise.all([...new Set(clips.map(srcOf))].map((s) => {
    if (s.at[rate]) return null;
    s.wait[rate] ||= api.decode(s.path, { track: s.track, rate })
      .then(({ peaks, ...d }) => { s.at[rate] = d; })
      .finally(() => { delete s.wait[rate]; });
    return s.wait[rate];
  }));
}
const peaksOf = (id) => { const s = PJ.src.get(id); return { pk: peakAbs(s), dt: PEAK / s.rate }; };
/** 원본이 있던 폴더 (Audly가 만든 소리면 그 재료가 있던 곳) */
const homeOf = (s) => s.home || TB.host.path.dirname(s.path);
const pcmAt = (rate) => (id) => PJ.src.get(id).at[rate];

// ---------- 재생 ----------
const isPlaying = () => Player.tag?.k === 'project';
const curTime = () => (isPlaying() ? Player.tag.from + Player.pos() : PJ.head);
let playSeq = 0;

async function playSpec(range) {
  let rate;
  for (;;) { // 준비하는 동안 다른 파일이 더해졌으면 그것까지
    rate = projRate();
    if (allClips(PJ.P).every((c) => srcOf(c).at[rate])) break;
    await prepare(allClips(PJ.P), rate);
  }
  const s = mixSpec(audible(PJ.P), rate, pcmAt(rate), { bypass: PJ.bypass, peaksOf });
  return range ? { ...s, from: range.a, to: range.b } : s;
}
/** 고른 구간이 있으면 그 부분만, 없으면 재생 위치부터 */
async function startPlay(at = null) {
  const len = projLen(PJ.P);
  if (!len) return;
  const r = PJ.range && PJ.range.a < len - 0.005 ? { ...PJ.range, b: Math.min(PJ.range.b, len) } : null;
  let t = at ?? (r ? r.a : PJ.head);
  if (r && (t < r.a || t > r.b - 0.005)) t = r.a;
  if (!r && t > len - 0.01) t = 0;
  const my = ++playSeq;
  const tag = { k: 'project', range: r, from: r ? r.a : 0, back: t };
  try {
    const spec = await playSpec(r);
    if (my === playSeq) await Player.play(spec, t - tag.from, { repeat: PJ.repeat, tag });
  } catch (e) { toast(tr('err.play', { msg: api.cleanErr(e) }), 'error'); }
}
function stopPlay() {
  playSeq++;
  if (isPlaying()) PJ.head = curTime();
  Player.stop();
  TB.send('head');
}
const togglePlay = () => (Player.playing ? stopPlay() : startPlay());
/** 재생하면서 편집: 바뀐 내용을 이어서 들려줌 */
function syncPlay() {
  const t = Player.tag;
  if (t?.k !== 'project') return;
  if (!hasClips() || (t.range && (!PJ.range || PJ.range.a !== t.range.a))) { stopPlay(); return; }
  playSpec(t.range && PJ.range).then((s) => { if (Player.tag === t) Player.update(s, () => startPlay(curTime())); })
    .catch((e) => toast(tr('err.play', { msg: api.cleanErr(e) }), 'error'));
}
function seek(t) {
  t = Math.max(0, t);
  if (isPlaying()) startPlay(t);
  PJ.head = t;
  TB.send('head');
}
Player.cbs.state = (on) => { body.classList.toggle('playing', on); TB.send('head'); };
Player.cbs.error = (m) => toast(tr('err.play', { msg: m }), 'error');
Player.cbs.ended = (tag) => { if (tag?.k === 'project') PJ.head = tag.back; TB.send('head'); TB.send('play-ended', tag); };

function setRepeat(on) {
  PJ.repeat = on;
  if (isPlaying()) startPlay(curTime());
}
function setBypass(on) {
  PJ.bypass = on;
  syncPlay();
}

// ---------- 편집 명령 ----------
function doSplit() {
  const r = PJ.range;
  const t = curTime();
  const right = [];
  const ok = change((P) => {
    if (r) { clipsIn(P, r.a, r.b, rangeTracks(P)).forEach((c) => right.push(c.id)); return; }
    const old = new Set(allClips(P).map((c) => c.id));
    const sel = selClips(P).filter((c) => c.start < t && clipEnd(c) > t).map((c) => c.id);
    splitAt(P, t, allTracks(P), sel.length ? new Set(sel) : null);
    for (const c of allClips(P)) if (!old.has(c.id)) right.push(c.id);
    if (!right.length) return false;
  });
  if (ok) select(right); else toast(tr('ed.split.none'));
}
/** close: 빈자리를 닫을지, 그대로 둘지(무음) */
function doDelete(close = true) {
  const r = PJ.range;
  if (r) {
    const t = r.a;
    change((P) => { removeRange(P, r.a, r.b, rangeTracks(P), close); });
    select([]);
    seek(t);
  } else if (PJ.sel.size) {
    change((P) => removeClips(P, PJ.sel, close));
    select([]);
  } else toast(tr('ed.delete.none'));
}
function doKeep() {
  const r = PJ.range;
  if (!r) return;
  const starts = [];
  change((P) => {
    keepRange(P, r.a, r.b, rangeTracks(P));
    starts.push(...rangeTracks(P).flatMap((i) => P.tracks[i].clips.filter((c) => c.start <= r.a + TOUCH).map((c) => c.start)));
  });
  select([]);
  if (starts.length) seek(Math.max(...starts));
}
/** 고른 것의 복사본 → [{ d: 트랙 차이, clips }] (시작 시각은 상대값) */
function pickRows() {
  const P = JSON.parse(JSON.stringify(PJ.P));
  const r = PJ.range;
  const list = r ? clipsIn(P, r.a, r.b, rangeTracks(P)) : selClips(P);
  if (!list.length) return null;
  const t0 = r ? r.a : Math.min(...list.map((c) => c.start));
  const rows = P.tracks.map((t) => t.clips.filter((c) => list.includes(c)));
  const first = rows.findIndex((x) => x.length);
  for (const c of list) c.start = Math.max(0, c.start - t0);
  return rows.map((clips, i) => ({ d: i - first, clips })).filter((x) => x.clips.length);
}
function doCopy() {
  const rows = pickRows();
  if (rows) PJ.copied = rows;
  return !!rows;
}
function doCut() { if (doCopy()) doDelete(); }
function doPaste() {
  if (!PJ.copied) return;
  const t = PJ.range ? PJ.range.a : curTime();
  const rows = PJ.copied.map((r) => ({ d: r.d, clips: r.clips.map((c) => copyClip(c)) }));
  const clips = rows.flatMap((r) => r.clips);
  const track = PJ.range ? PJ.range.t0 : PJ.track;
  change((P) => pasteAt(P, rows, t, track));
  select(clips.map((c) => c.id));
  seek(Math.max(...clips.map(clipEnd))); // 이어서 또 붙여 넣기 쉽게
}
function doDuplicate() {
  if (PJ.range) { doCopy(); return; }
  const ids = [];
  change((P) => {
    for (const t of P.tracks) {
      const l = sorted(t).filter((c) => PJ.sel.has(c.id));
      if (!l.length) continue;
      const n = l.map((c) => copyClip(c));
      ids.push(...n.map((c) => c.id));
      insertClips(P, n, l[l.length - 1].id, true);
    }
    return ids.length > 0;
  });
  if (ids.length) select(ids);
}
const selectAll = () => select(allClips(PJ.P).map((c) => c.id));
function clearAll() {
  if (!hasClips()) return;
  stopPlay();
  change((P) => { P.tracks = []; });
  PJ.head = 0;
  select([]);
}
/** 재생 위치에 걸친 클립: 고른 것 먼저, 없으면 만지던 트랙, 그다음 아무 트랙 */
function clipsAt(t) {
  const hit = (c) => c.start < t - TOUCH && clipEnd(c) > t + TOUCH;
  const s = selClips().filter(hit);
  if (s.length) return s;
  const f = PJ.P.tracks[PJ.track].clips.filter(hit);
  return f.length ? f : allClips(PJ.P).filter(hit);
}
/** 재생 위치 앞(front)이나 뒤 잘라 내기 */
function doTrim(front) {
  const t = curTime();
  const l = clipsAt(t).map((c) => c.id);
  if (!l.length) { toast(tr('ed.split.none')); return; }
  const was = PJ.sel.size;
  change((P) => { for (const id of l) trimTo(P, id, t, front); });
  const c = findClip(PJ.P, l[0])?.c;
  if (was) select(l); else select([]);
  if (c) seek(front ? c.start : clipEnd(c));
}
/** 재생 위치를 구간의 시작(또는 끝)으로 */
function markRange(end) {
  const t = curTime();
  const r = PJ.range;
  const c = clipsAt(t)[0];
  const b = end ? t : r && r.b > t ? r.b : c ? clipEnd(c) : projLen(PJ.P);
  const a = !end ? t : r && r.a < t ? r.a : c ? c.start : 0;
  const i = c ? findClip(PJ.P, c.id).t : PJ.track;
  if (b - a > 0.005) select([], { a, b, t0: r ? r.t0 : i, t1: r ? r.t1 : i });
}
/** 고른 클립들, 또는 고른 구간 안의 조각들 (구간 경계에서 나눔) */
const targets = (P) => (PJ.range ? clipsIn(P, PJ.range.a, PJ.range.b, rangeTracks(P)) : selClips(P));
/** 고른 것 모두에 적용. 길이가 바뀌면 뒤 클립도 따라 움직임 */
function each(P, fn) {
  const l = targets(P);
  const end = () => l.reduce((m, c) => Math.max(m, clipEnd(c)), 0);
  const e = end();
  for (const c of l) resize(findClip(P, c.id).track, c, fn);
  if (PJ.range) PJ.range.b += end() - e; // 구간의 길이가 바뀌면 고른 범위도 맞춤
}
function gainBy(d) {
  if (PJ.range || PJ.sel.size) change((P) => each(P, (c) => { c.base.gain = clamp(Math.round((c.base.gain + d) * 10) / 10, -60, 36); }));
}
/** 이전/다음 클립으로 */
function goClip(dir) {
  const t = curTime();
  const l = [...PJ.P.tracks[PJ.track].clips].sort((x, y) => x.start - y.start);
  if (!l.length) return;
  const cur = l.find((c) => PJ.sel.has(c.id));
  let i = cur ? l.indexOf(cur) + dir : dir > 0 ? l.findIndex((c) => c.start > t + TOUCH) : l.findLastIndex((c) => c.start < t - TOUCH);
  i = clamp(i, 0, l.length - 1);
  select([l[i].id]);
  seek(l[i].start);
  TB.send('reveal-clip', l[i].id);
}

// ---------- 음량 맞추기 ----------
const NORMS = { m14: ['lufs', -14], m16: ['lufs', -16], m23: ['lufs', -23], m30: ['lufs', -30], peak: ['peak', -1] };
/** 고른 것의 크기를 재서 목표에 맞게 음량을 조절. join: 바로 앞의 변경과 한 번에 되돌리게 */
async function matchLoudness(kind, target = NORMS[kind][1], join = false) {
  commitLive();
  const norm = NORMS[kind][0];
  const was = JSON.stringify(PJ.P);
  const P = JSON.parse(was);
  const ids = new Set(targets(P).map((c) => c.id));
  // 이어지는 조각들은 한 소리로 재서 똑같이 조절
  const groups = P.tracks.flatMap((t) => runs(t.clips.filter((c) => ids.has(c.id))));
  let next = 0;
  const work = async () => {
    while (next < groups.length) {
      const g = groups[next++];
      const s = PJ.src.get(g[0].src);
      const m = await TB.host.invoke('audio_measure', { clip: runSpec(g, s, false) });
      if (m[0] < -90) continue; // 소리가 없음
      const d = target - (norm === 'peak' ? m[0] : m[1]) - g[0].base.gain;
      for (const c of g) c.base.gain = clamp(Math.round((c.base.gain + d) * 10) / 10, -60, 36);
    }
  };
  try {
    await Promise.all([work(), work(), work(), work()]);
  } catch (e) { toast(api.cleanErr(e), 'error'); return; }
  if (JSON.stringify(PJ.P) !== was) return; // 재는 동안 다른 편집을 함
  const n = PJ.undo.length;
  change(() => { PJ.P = P; });
  if (join && PJ.undo.length > n) PJ.undo.pop();
}

// ---------- 무음 ----------
/** 클립에서 소리가 있는 원본 구간 */
const soundsOf = (c, opt = SET.silence) => clipSounds(peakAbs(srcOf(c)), PEAK / srcOf(c).rate, c, opt);
/** 무음 정리할 클립: 고른 것, 없으면 전부 */
const silenceClips = () => { const s = selClips(); return s.length ? s : allClips(PJ.P); };
/** how: all(전부 지우기) | ends(앞뒤만) | split(소리마다 나누기) → 바뀐 클립 수 */
function doSilence(how) {
  let n = 0;
  const made = [];
  change((P) => {
    for (const { id } of silenceClips()) {
      const { c } = findClip(P, id);
      let r = soundsOf(c);
      if (!r.length) continue; // 전부 조용하면 그대로 둠
      if (how === 'ends') r = [[r[0][0], r[r.length - 1][1]]];
      if (r.length === 1 && r[0][0] - c.a < 0.001 && c.b - r[0][1] < 0.001) continue;
      if (how === 'split' && r.length < 2) continue;
      made.push(...(how === 'split' ? splitSounds : dropSilence)(P, id, r).map((x) => x.id));
      n++;
    }
    return n > 0;
  });
  if (n) select(how === 'split' ? made : []);
  return how === 'split' ? made.length : n;
}

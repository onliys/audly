'use strict';
// 타임라인의 편집 계산. 화면·Tauri에 의존하지 않음 (scripts/test-model.js에서 검사)
//  프로젝트 = { tracks: [{ mute, clips: [클립…] }] }
//  클립 = { id, gid, name, src, start, a, b, base, fx }
//    start: 타임라인에서 시작하는 시각(초), a~b: 원본에서 쓰는 부분(초)
//    gid: 같은 파일에서 나온 조각끼리 같은 값 ('파일마다 따로 저장'에 씀)
// 원본은 건드리지 않고 '무엇을 할지'만 기록함

// curve: 페이드 모양, low: 페이드의 가장 작은 음량(%), smear: 느리게 할 때 번지게(아주 길게 늘이기)
const BASE = { gain: 0, fadeIn: 0, fadeOut: 0, curve: 'sine', low: 0, speed: 1, keep: true, pitch: 0, reverse: false, smear: false };
const MIN_LEN = 0.005;
const TOUCH = 1e-4; // 이 안이면 붙어 있는 것으로 봄

let idSeq = 0;
const newId = () => ++idSeq;
/** 되돌리기로 예전 프로젝트를 불러왔을 때 id가 겹치지 않게 */
const useIds = (P) => { for (const c of allClips(P)) idSeq = Math.max(idSeq, c.id, c.gid, ...c.fx.map((f) => f.id || 0)); };

const newProject = () => ({ tracks: [{ mute: false, clips: [] }] });
function newClip(src, name) {
  const id = newId();
  return { id, gid: id, name, src: src.id, start: 0, a: 0, b: src.duration, base: { ...BASE }, fx: [] };
}
/** 복사본 (own: 다른 소리로 취급) */
function copyClip(c, own = false) {
  const n = { ...c, id: newId(), base: { ...c.base }, fx: c.fx.map((f) => ({ ...f, id: newId(), p: { ...f.p } })) };
  if (own) n.gid = n.id;
  return n;
}

const clipLen = (c) => (c.b - c.a) / c.base.speed;
const clipEnd = (c) => c.start + clipLen(c);
const allClips = (P) => P.tracks.flatMap((t) => t.clips);
const projLen = (P) => allClips(P).reduce((m, c) => Math.max(m, clipEnd(c)), 0);
const trackEnd = (t) => t.clips.reduce((m, c) => Math.max(m, clipEnd(c)), 0);
function findClip(P, id) {
  for (let t = 0; t < P.tracks.length; t++) {
    const c = P.tracks[t].clips.find((x) => x.id === id);
    if (c) return { c, t, track: P.tracks[t] };
  }
  return null;
}
/** 타임라인 시각 ↔ 원본 시각 */
const toSrc = (c, t) => (c.base.reverse ? c.b - (t - c.start) * c.base.speed : c.a + (t - c.start) * c.base.speed);
const toTime = (c, s) => c.start + (c.base.reverse ? c.b - s : s - c.a) / c.base.speed;

/** 시간순 정렬, 빈 트랙 정리, 페이드가 길이를 넘지 않게 */
function normalize(P) {
  for (const t of P.tracks) {
    t.clips = t.clips.filter((c) => c.b - c.a > 1e-6);
    t.clips.sort((x, y) => x.start - y.start || x.id - y.id);
    for (const c of t.clips) {
      const l = clipLen(c);
      c.start = Math.max(0, c.start);
      c.base.fadeIn = Math.min(c.base.fadeIn, l);
      c.base.fadeOut = Math.min(c.base.fadeOut, l - c.base.fadeIn);
    }
  }
  const some = P.tracks.filter((t) => t.clips.length);
  P.tracks = some.length ? some : [{ mute: false, clips: [] }];
  return P;
}

// ---------- 붙어 있는 클립 ----------
const sorted = (t) => [...t.clips].sort((x, y) => x.start - y.start);
/** c 바로 뒤에 붙어 있는(또는 겹친) 클립 */
function nextTouching(track, c) {
  const e = clipEnd(c);
  return sorted(track).find((x) => x !== c && x.start > c.start && x.start <= e + TOUCH) || null;
}
const prevTouching = (track, c) => track.clips.find((x) => x !== c && x.start < c.start && clipEnd(x) >= c.start - TOUCH) || null;
/** c부터 뒤로 이어 붙어 있는 클립들 */
function chain(track, c) {
  const out = [];
  for (let x = c; x; x = nextTouching(track, x)) out.push(x);
  return out;
}
const shift = (list, d) => { for (const c of list) c.start = Math.max(0, c.start + d); };
/** first부터 이어진 클립들을 d초 밀기. 그 뒤에 떨어져 있던 클립은 부딪힐 때만 같이 밀림 */
function push(track, first, d) {
  const l = sorted(track);
  const ch = chain(track, first);
  const last = ch[ch.length - 1];
  const rest = l[l.indexOf(last) + 1];
  const over = rest ? clipEnd(last) + d - rest.start : 0;
  if (over > 0) push(track, rest, over);
  shift(ch, d);
}
/** c 바로 다음 클립 (떨어져 있어도) */
const following = (track, c) => sorted(track).find((x) => x !== c && x.start > c.start) || null;

/** 속도처럼 길이가 바뀌는 값을 바꿀 때: 붙어 있던 클립은 계속 붙어 있게, 떨어진 클립은 부딪히면 밀리게 */
function resize(track, c, fn) {
  const nx = nextTouching(track, c);
  const rest = nx ? null : following(track, c);
  const e = clipEnd(c);
  fn(c);
  if (nx) push(track, nx, clipEnd(c) - e);
  else if (rest && rest.start < clipEnd(c)) push(track, rest, clipEnd(c) - rest.start);
}
/** 클립의 앞(front)이나 뒤 가장자리를 d초 옮김. dur: 원본 길이, done: 끌기가 끝났는지 (끝나면 앞쪽 빈틈을 닫음) */
function trimEdge(P, id, front, d, dur, done = true) {
  const { c, track } = findClip(P, id);
  const v = c.base.speed;
  const len = clipLen(c);
  // 원본에 남은 소리만큼만 늘릴 수 있음
  const more = (front === c.base.reverse ? dur - c.b : c.a) / v;
  const cut = (x) => { if (front === c.base.reverse) c.b -= x * v; else c.a += x * v; };
  if (!front) {
    const nx = nextTouching(track, c);
    const rest = nx ? null : following(track, c);
    const to = clamp01(d, MIN_LEN - len, Math.min(more, rest ? rest.start - clipEnd(c) : Infinity));
    cut(-to);
    if (nx) push(track, nx, to);
    return;
  }
  const prev = sorted(track).filter((x) => x.start < c.start).pop();
  const linked = c.start < TOUCH || !!prevTouching(track, c);
  const to = clamp01(d, -Math.min(more, linked ? Infinity : c.start - (prev ? clipEnd(prev) : 0)), len - MIN_LEN);
  if (to < 0 && linked) { // 앞으로 늘리기: 시작 위치는 그대로, 뒤가 밀림
    const nx = nextTouching(track, c);
    cut(to);
    if (nx) push(track, nx, -to);
    return;
  }
  cut(to);
  c.start += to;
  if (linked && done) shift(chain(track, c), -to);
}
const clamp01 = (v, a, b) => Math.max(a, Math.min(b, v));
// ---------- 자르기 ----------
/** 타임라인 시각 t에서 나누기 → 뒤 조각 (나눌 수 없으면 null) */
function splitClip(track, c, t) {
  const off = (t - c.start) * c.base.speed;
  if (off < MIN_LEN || c.b - c.a - off < MIN_LEN) return null;
  const r = copyClip(c);
  r.start = t;
  if (c.base.reverse) { r.b = c.b - off; c.a = c.b - off; } else { r.a = c.a + off; c.b = c.a + off; }
  c.base.fadeOut = 0;
  c.base.fadeIn = Math.min(c.base.fadeIn, clipLen(c));
  r.base.fadeIn = 0;
  r.base.fadeOut = Math.min(r.base.fadeOut, clipLen(r));
  track.clips.push(r);
  return r;
}
/** 시각 t에 걸친 클립들을 나눔. ids가 있으면 그 클립만 → 나눈 수 */
function splitAt(P, t, tracks, ids = null) {
  let n = 0;
  for (const i of tracks) {
    const tr = P.tracks[i];
    for (const c of [...tr.clips]) if ((!ids || ids.has(c.id)) && c.start < t && clipEnd(c) > t && splitClip(tr, c, t)) n++;
  }
  return n;
}
/** 구간 [a, b]의 경계에서 나눈 뒤 안에 든 클립들 */
function clipsIn(P, a, b, tracks) {
  splitAt(P, a, tracks);
  splitAt(P, b, tracks);
  return tracks.flatMap((i) => P.tracks[i].clips.filter((c) => c.start > a - MIN_LEN && clipEnd(c) < b + MIN_LEN));
}

/** 클립 지우기. close: 뒤에 붙어 있던 클립을 당겨 빈틈을 없앰 */
function removeClips(P, ids, close = true) {
  for (const tr of P.tracks) {
    for (const c of sorted(tr).reverse()) {
      if (!ids.has(c.id)) continue;
      const nx = close ? nextTouching(tr, c) : null;
      const ch = nx ? chain(tr, nx) : [];
      const d = nx ? nx.start - c.start : 0;
      tr.clips = tr.clips.filter((x) => x !== c);
      shift(ch, -d);
    }
  }
}
/** 구간 [a, b] 지우기 */
function removeRange(P, a, b, tracks, close = true) {
  for (const i of tracks) {
    const tr = P.tracks[i];
    const inside = clipsIn(P, a, b, [i]);
    tr.clips = tr.clips.filter((c) => !inside.includes(c));
    if (!close || !inside.length) continue;
    const nx = sorted(tr).find((c) => Math.abs(c.start - b) < MIN_LEN);
    if (nx) shift(chain(tr, nx), a - nx.start);
  }
}
/** 구간에 걸친 클립만 그 부분으로 줄이기 (다른 클립은 그대로) */
function keepRange(P, a, b, tracks) {
  for (const i of tracks) {
    const tr = P.tracks[i];
    for (const c of sorted(tr).reverse()) {
      const [s, e] = [c.start, clipEnd(c)];
      if (e <= a + TOUCH || s >= b - TOUCH) continue;
      if (b < e - TOUCH) removeRange(P, b, e, [i]);
      if (a > s + TOUCH) removeRange(P, s, a, [i], true);
    }
  }
}
/** 재생 위치 t 앞(front)이나 뒤를 잘라 냄. 붙어 있는 클립은 계속 붙어 있게 → 잘랐는지 */
function trimTo(P, id, t, front) {
  const f = findClip(P, id);
  if (!f || t <= f.c.start + TOUCH || t >= clipEnd(f.c) - TOUCH) return false;
  const { c, track } = f;
  const linked = c.start < TOUCH || !!prevTouching(track, c);
  const rest = splitClip(track, c, t);
  if (!rest) return false;
  if (front) {
    const start = c.start;
    // 남는 쪽이 원래 클립의 id와 페이드 설정을 이어받게
    track.clips = track.clips.filter((x) => x !== rest);
    Object.assign(c, { a: rest.a, b: rest.b, start: rest.start });
    c.base = { ...rest.base };
    if (linked) shift(chain(track, c), start - c.start);
  } else {
    const nx = nextTouching(track, rest);
    track.clips = track.clips.filter((x) => x !== rest);
    if (nx) shift(chain(track, nx), t - nx.start);
  }
  return true;
}

// ---------- 옮기기 ----------
/** 겹치는 곳 정리: 살짝 겹치면 크로스페이드로 두고, 너무 많이 겹치면 뒤로 밀어냄 */
function settle(track, moved) {
  const max = (x, y) => Math.min(clipLen(x), clipLen(y)) / 2;
  // 앞 클립과 너무 많이 겹치면 그 끝에 붙임
  for (const c of sorted(track)) {
    if (!moved.has(c.id)) continue;
    for (const p of sorted(track)) {
      if (p === c || moved.has(p.id) || p.start > c.start) continue;
      if (clipEnd(p) - c.start > max(p, c) + TOUCH || clipEnd(p) > clipEnd(c)) c.start = clipEnd(p);
    }
  }
  // 앞에서부터 차례로 확인하며 뒤쪽을 밀기
  const l = sorted(track);
  for (let i = 1; i < l.length; i++) {
    const [p, c] = [l[i - 1], l[i]];
    const over = clipEnd(p) - c.start;
    if (over <= TOUCH) continue;
    const pp = l[i - 2];
    if (over > max(p, c) + TOUCH || (pp && clipEnd(pp) > c.start + TOUCH)) push(track, c, over);
  }
}
/** 클립들을 dt초, dTrack 트랙만큼 옮김 (맨 아래로 넘어가면 새 트랙) */
function moveClips(P, ids, dt, dTrack) {
  const list = [];
  P.tracks.forEach((tr, i) => tr.clips.filter((c) => ids.has(c.id)).forEach((c) => list.push([c, i])));
  const d = Math.max(dt, -Math.min(...list.map(([c]) => c.start)));
  const minT = Math.min(...list.map(([, i]) => i));
  const dT = Math.max(dTrack, -minT);
  for (const [c, i] of list) {
    P.tracks[i].clips = P.tracks[i].clips.filter((x) => x !== c);
    while (P.tracks.length <= i + dT) P.tracks.push({ mute: false, clips: [] });
    c.start += d;
    P.tracks[i + dT].clips.push(c);
  }
  for (const tr of P.tracks) settle(tr, ids);
}
/** 클립들을 다른 클립(ref)의 앞이나 뒤에 끼워 넣음. 뒤의 클립은 밀려남 */
function insertClips(P, clips, refId, after) {
  const { c: ref, track } = findClip(P, refId);
  let t = after ? clipEnd(ref) : ref.start;
  const l = sorted(track);
  const nx = after ? l[l.indexOf(ref) + 1] : ref;
  const total = clips.reduce((s, c) => s + clipLen(c), 0);
  if (nx && nx.start < t + total) push(track, nx, t + total - nx.start);
  for (const c of clips) { c.start = t; t += clipLen(c); track.clips.push(c); }
}
/** 순서 바꾸기: 원래 자리의 빈틈은 닫고 ref 옆에 끼워 넣음 */
function reorder(P, ids, refId, after) {
  if (ids.has(refId)) return;
  const clips = P.tracks.flatMap((t) => sorted(t).filter((c) => ids.has(c.id)));
  removeClips(P, ids, true);
  insertClips(P, clips, refId, after);
}
/** 시각 t에 붙여 넣기. 자리가 없으면 그 자리에서 나누고 뒤를 밀어냄. rows: [{ d: 트랙 차이, clips(시작 시각은 상대값) }] */
function pasteAt(P, rows, t, trackIdx) {
  const span = Math.max(...rows.flatMap((r) => r.clips.map(clipEnd)));
  for (const { d, clips } of rows) {
    const i = trackIdx + d;
    while (P.tracks.length <= i) P.tracks.push({ mute: false, clips: [] });
    const tr = P.tracks[i];
    if (tr.clips.some((c) => c.start < t + span - TOUCH && clipEnd(c) > t + TOUCH)) {
      splitAt(P, t, [i]);
      const nx = sorted(tr).find((c) => c.start > t - MIN_LEN);
      if (nx && nx.start < t + span) push(tr, nx, t + span - nx.start);
    }
    for (const c of clips) { c.start += t; tr.clips.push(c); }
  }
}

// ---------- 무음 ----------
/** 파형 최고값으로 소리가 있는 구간 찾기 → [[a, b]…] (초). pk: 칸별 최대 절댓값(0~1), dt: 칸 길이 */
function soundRegions(pk, dt, { thr, min, pad }) {
  const lim = 10 ** (thr / 20);
  const total = pk.length * dt;
  const r = [];
  let st = -1;
  let last = -1;
  for (let i = 0; i < pk.length; i++) {
    if (pk[i] < lim) continue;
    if (st < 0) st = i;
    else if ((i - last - 1) * dt >= min) { r.push([st, last + 1]); st = i; }
    last = i;
  }
  if (st >= 0) r.push([st, last + 1]);
  const out = [];
  for (const [a, b] of r) {
    const x = Math.max(0, a * dt - pad);
    const y = Math.min(total, b * dt + pad);
    if (out.length && x <= out[out.length - 1][1]) out[out.length - 1][1] = y;
    else out.push([x, y]);
  }
  return out;
}
/** 클립 안에서 소리가 있는 원본 구간 */
function clipSounds(pk, dt, c, opt) {
  const i = Math.floor(c.a / dt);
  return soundRegions(pk.slice(i, Math.ceil(c.b / dt)), dt, opt)
    .map(([x, y]) => [Math.max(c.a, x + i * dt), Math.min(c.b, y + i * dt)])
    .filter(([x, y]) => y - x > MIN_LEN);
}
/** 소리가 있는 곳만 남기고 붙임 → 조각들 */
function dropSilence(P, id, regions) {
  const { c, track } = findClip(P, id);
  const nx = nextTouching(track, c);
  const oldEnd = clipEnd(c);
  const parts = pieces(c, regions);
  let t = c.start;
  for (const p of parts) { p.start = t; t += clipLen(p); }
  if (nx) push(track, nx, t - oldEnd);
  track.clips = track.clips.filter((x) => x !== c).concat(parts);
  return parts;
}
/** 소리마다 따로 떨어진 클립으로 (제자리에 둠) */
function splitSounds(P, id, regions) {
  const { c, track } = findClip(P, id);
  const at = regions.map(([x, y]) => toTime(c, c.base.reverse ? y : x));
  const parts = pieces(c, regions);
  if (c.base.reverse) at.reverse();
  const w = String(parts.length).length;
  parts.forEach((p, i) => { p.start = at[i]; p.gid = p.id; p.name = `${c.name}_${String(i + 1).padStart(Math.max(2, w), '0')}`; });
  track.clips = track.clips.filter((x) => x !== c).concat(parts);
  return parts;
}
function pieces(c, regions) {
  const parts = regions.map(([a, b], i) => {
    const p = i ? copyClip(c) : { ...c, base: { ...c.base } };
    return Object.assign(p, { a, b });
  });
  if (c.base.reverse) parts.reverse();
  parts.forEach((p, i) => {
    if (i) p.base.fadeIn = 0;
    if (i < parts.length - 1) p.base.fadeOut = 0;
  });
  return parts;
}

// ---------- Rust 렌더러에 넘길 값 ----------
const fxKey = (c) => JSON.stringify(c.fx.filter((f) => f.on).map((f) => [f.t, f.p]));
/** 페이드의 크기(0~1). x: 0(가장 작게) → 1. src-tauri/src/render.rs의 fade_shape와 같은 식 */
function fadeShape(b, x) {
  x = Math.max(0, Math.min(1, x));
  const v = { linear: x, exp: x ** 3, log: 1 - (1 - x) ** 3, s: 0.5 - 0.5 * Math.cos(Math.PI * x), studio: 0.5 - 0.5 * Math.cos(Math.PI * x) }[b.curve] ?? Math.sin(x * Math.PI / 2);
  return b.low / 100 + (1 - b.low / 100) * v;
}
/** 이어서 한 소리로 처리해도 되는 두 조각인지 (잔향 같은 효과가 이음매에서 끊기지 않게) */
function joinable(p, c) {
  if (p.src !== c.src || Math.abs(clipEnd(p) - c.start) > TOUCH || p.base.fadeOut || c.base.fadeIn) return false;
  for (const k of ['speed', 'keep', 'pitch', 'reverse', 'smear', ...(p.base.fadeIn || c.base.fadeOut ? ['curve', 'low'] : [])]) if (p.base[k] !== c.base[k]) return false;
  const k = fxKey(p);
  return k === fxKey(c) && (p.base.gain === c.base.gain || k === '[]');
}
/** 한 트랙의 클립들을 이어지는 묶음으로 */
function runs(clips) {
  const out = [];
  for (const c of [...clips].sort((x, y) => x.start - y.start)) {
    const r = out[out.length - 1];
    if (r && joinable(r[r.length - 1], c)) r.push(c);
    else out.push([c]);
  }
  return out;
}
function runSpec(run, pcm, bypass) {
  const [f, l] = [run[0], run[run.length - 1]];
  const b = f.base;
  const e = l.base.fadeOut ? l.base : b;
  const fix = new Map(run.flatMap((c) => c.fix || []).map((x) => [x.join(), x]));
  const ranges = [];
  for (const c of b.reverse ? [...run].reverse() : run) {
    const g = 10 ** ((c.base.gain - b.gain) / 20);
    const p = ranges[ranges.length - 1];
    if (p && Math.abs(p.b - c.a) < 1e-9 && Math.abs(p.g - g) < 1e-9) p.b = c.b;
    else ranges.push({ a: c.a, b: c.b, g });
  }
  return {
    pcm: pcm.pcm, rate: pcm.rate, ch: pcm.ch, frames: pcm.frames, ranges,
    reverse: b.reverse, speed: b.speed, keepPitch: b.keep, pitch: b.pitch, loopMs: 0,
    fx: bypass ? [] : f.fx.filter((x) => x.on && x.t !== 'duck').map((x) => ({ t: x.t, p: x.p })),
    norm: 'off', normTarget: 0, gain: b.gain, fadeIn: b.fadeIn, fadeOut: l.base.fadeOut, curve: e.curve, low: e.low / 100, tail: true,
    smear: b.smear, fix: [...fix.values()],
  };
}
/** 다른 트랙에서 소리가 나는 동안 줄일 양 → [[이 묶음 안의 초, dB]…]. peaksOf(원본 id): { pk, dt } */
function duckLine(run, tracks, peaksOf) {
  const on = (c) => c.fx.find((f) => f.on && f.t === 'duck');
  const d = on(run[0])?.p;
  if (!d) return [];
  const own = tracks.find((t) => t.includes(run[0]));
  const [t0, t1] = [run[0].start, clipEnd(run[run.length - 1])];
  const [down, hold, up] = [d.atk / 1000, d.hold / 1000, d.rel / 1000];
  const talk = [];
  for (const c of tracks.flatMap((t) => (t === own ? [] : t))) {
    if (on(c) || clipEnd(c) < t0 - up || c.start > t1 + down) continue;
    const { pk, dt } = peaksOf(c.src);
    for (const [a, b] of clipSounds(pk, dt, c, { thr: d.thr - c.base.gain, min: Math.min(hold, 0.05), pad: 0 })) {
      const [x, y] = [toTime(c, a), toTime(c, b)];
      talk.push([Math.min(x, y), Math.max(x, y)]);
    }
  }
  const out = [];
  for (const [a, b] of talk.sort((x, y) => x[0] - y[0])) {
    const p = out[out.length - 1];
    // 잠깐 쉬는 사이에는 다시 커지지 않게
    if (p && a - p[1] < Math.max(hold, down + up)) p[1] = Math.max(p[1], b);
    else out.push([a, b]);
  }
  return out.flatMap(([a, b]) => [[a - down, 0], [a, -d.amt], [b, -d.amt], [b + up, 0]]).map(([t, v]) => [t - t0, v]);
}
/** 트랙별 클립 배열 → 믹스. pcmOf(원본 id): { pcm, rate, ch, frames } */
function mixSpec(tracks, rate, pcmOf, { bypass = false, peaksOf = null } = {}) {
  const items = [];
  for (const clips of tracks) {
    const rs = runs(clips);
    rs.forEach((r, i) => {
      const over = (x, y) => { const o = x && y ? clipEnd(x[x.length - 1]) - y[0].start : 0; return o > TOUCH ? o : 0; };
      items.push({ clip: runSpec(r, pcmOf(r[0].src), bypass), start: r[0].start, xIn: over(rs[i - 1], r), xOut: over(r, rs[i + 1]), duck: bypass || !peaksOf ? [] : duckLine(r, tracks, peaksOf) });
    });
  }
  return { kind: 'mix', rate, items, norm: 'off', target: 0, from: 0, to: null, loopMs: 0 };
}
/** 들려줄 클립 (음소거한 트랙 제외) */
const audible = (P, only = null) => P.tracks.map((t) => (t.mute ? [] : t.clips.filter((c) => !only || only.has(c.id))));

/** 일부 클립만 따로 저장할 때: 맨 앞으로 당기고, 사이에 다른 클립이 있던 자리는 닫음 */
function pullTogether(P, ids) {
  const rows = P.tracks.map((t) => t.clips.filter((c) => ids.has(c.id)).map((c) => ({ ...c })));
  const l = rows.flat().sort((x, y) => x.start - y.start);
  if (!l.length) return rows;
  const others = allClips(P).filter((c) => !ids.has(c.id));
  let d = l[0].start;
  let end = clipEnd(l[0]);
  l[0].start = 0;
  for (const c of l.slice(1)) {
    const e = clipEnd(c);
    if (c.start > end + TOUCH && others.some((o) => o.start < c.start - TOUCH && clipEnd(o) > end + TOUCH)) d += c.start - end;
    c.start -= d;
    end = Math.max(end, e);
  }
  return rows;
}
/** 앞의 빈 시간 없애기. 클립 하나뿐이면 믹스 대신 클립으로 (원본 그대로 저장할 수 있게) */
function compact(spec) {
  const s0 = Math.min(...spec.items.map((i) => i.start));
  const items = spec.items.map((i) => ({ ...i, start: i.start - s0 }));
  if (items.length === 1 && !spec.from && spec.to == null) return { kind: 'clip', clip: items[0].clip };
  return { ...spec, items, from: Math.max(0, spec.from - s0), to: spec.to == null ? null : spec.to - s0 };
}

/** 결과가 스테레오가 되는 효과가 있는지 (모노 파일을 모노로 저장해도 되는지 판단) */
const STEREO_FX = ['reverb', 'echo', 'stereo', 'autopan', 'chorus', 'flanger', 'phaser'];
const widens = (c) => c.fx.some((f) => f.on && ((f.t === 'invert' && f.p.ch > 0) || STEREO_FX.includes(f.t) && !(f.t === 'echo' && !f.p.ping) && !(f.t === 'stereo' && !f.p.pan)));

if (typeof module !== 'undefined') {
  module.exports = {
    newProject, newClip, copyClip, clipLen, clipEnd, allClips, projLen, trackEnd, findClip, toSrc, toTime, normalize, useIds,
    nextTouching, prevTouching, chain, resize, trimEdge, splitClip, splitAt, clipsIn, removeClips, removeRange, keepRange, trimTo, moveClips, insertClips, reorder, pasteAt,
    soundRegions, clipSounds, dropSilence, splitSounds, runs, mixSpec, audible, pullTogether, compact, widens, fadeShape, duckLine,
  };
}

// 편집 계산 검사: node --test scripts/test-model.js
'use strict';
const test = require('node:test');
const assert = require('node:assert');
const M = require('../src/app/model.js');

const near = (a, b, m = '') => assert.ok(Math.abs(a - b) < 1e-6, `${m} ${a} != ${b}`);
const SRC = { id: 1, duration: 10 };
/** 'A3 B2 _1 C4' → 한 트랙에 이어 붙은 클립 (_: 빈 시간) */
function make(...rows) {
  const P = M.newProject();
  P.tracks = rows.map((row) => {
    let t = 0;
    const clips = [];
    for (const w of row.split(' ')) {
      const n = Number(w.slice(1));
      if (w[0] !== '_') clips.push({ ...M.newClip(SRC, w[0]), start: t, b: n });
      t += n;
    }
    return { mute: false, clips };
  });
  return P;
}
/** 다시 글자로: 이름@시작+길이 */
const show = (P) => M.normalize(P).tracks.map((t) => t.clips.map((c) => `${c.name}@${+c.start.toFixed(3)}+${+M.clipLen(c).toFixed(3)}`).join(' '));
const ids = (P, names) => new Set(M.allClips(P).filter((c) => names.includes(c.name)).map((c) => c.id));
const id = (P, n) => M.allClips(P).find((c) => c.name === n).id;

test('구간을 지우면 붙어 있던 뒤 클립이 당겨지고, 떨어진 클립은 제자리', () => {
  const P = make('A3 B2 _1 C4', 'D9');
  M.removeRange(P, 1, 2, [0]);
  assert.deepEqual(show(P), ['A@0+1 A@1+1 B@2+2 C@6+4', 'D@0+9']);
  const Q = make('A3 B2');
  M.removeRange(Q, 1, 2, [0], false);
  assert.deepEqual(show(Q), ['A@0+1 A@2+1 B@3+2']);
  const R = make('A3 B2 C1'); // 여러 클립에 걸친 구간
  M.removeRange(R, 2, 5, [0]);
  assert.deepEqual(show(R), ['A@0+2 C@2+1']);
});

test('클립 지우기: 붙어 있으면 빈틈을 닫음', () => {
  const P = make('A3 B2 C1', 'X1 _2 Y1 _1 Z1');
  M.removeClips(P, ids(P, 'BY'));
  assert.deepEqual(show(P), ['A@0+3 C@3+1', 'X@0+1 Z@5+1']);
  const Q = make('A3 B2 C1');
  M.removeClips(Q, ids(Q, 'AB'));
  assert.deepEqual(show(Q), ['C@0+1']);
  const R = make('A3 B2');
  M.removeClips(R, ids(R, 'A'), false);
  assert.deepEqual(show(R), ['B@3+2']);
});

test('이 부분만 남기기는 걸친 클립에만 적용', () => {
  const P = make('A3 B4 C2');
  M.keepRange(P, 4, 5, [0]);
  assert.deepEqual(show(P), ['A@0+3 B@3+1 C@4+2']);
  near(M.allClips(P)[1].a, 1);
});

test('재생 위치까지 앞/뒤 자르기', () => {
  const P = make('A3 B4 C2', '_2 D4');
  assert.ok(M.trimTo(P, id(P, 'B'), 4, true));
  assert.deepEqual(show(P)[0], 'A@0+3 B@3+3 C@6+2');
  assert.ok(M.trimTo(P, id(P, 'B'), 5, false));
  assert.deepEqual(show(P)[0], 'A@0+3 B@3+2 C@5+2');
  M.trimTo(P, id(P, 'D'), 3, true); // 떨어져 있는 클립은 소리가 나던 자리 그대로
  assert.deepEqual(show(P)[1], 'D@3+3');
  assert.equal(M.trimTo(P, id(P, 'A'), 3, false), false);
});

test('가장자리 끌기: 붙어 있으면 이웃도 따라오고, 떨어져 있으면 이웃 앞에서 멈춤', () => {
  const cut = (P, n, front, d, done) => { M.trimEdge(P, id(P, n), front, d, 10, done); return show(P); };
  assert.deepEqual(cut(make('A3 B4 C2'), 'B', false, -1), ['A@0+3 B@3+3 C@6+2']);
  assert.deepEqual(cut(make('A3 B4 C2'), 'B', false, 99), ['A@0+3 B@3+10 C@13+2']); // 원본 길이까지만
  assert.deepEqual(cut(make('A3 _1 B2'), 'A', false, 5), ['A@0+4 B@4+2']);
  // 앞쪽: 끄는 동안은 빈틈이 보이고, 놓으면 닫힘
  assert.deepEqual(cut(make('A3 B4 C2'), 'B', true, 1, false), ['A@0+3 B@4+3 C@7+2']);
  assert.deepEqual(cut(make('A3 B4 C2'), 'B', true, 1), ['A@0+3 B@3+3 C@6+2']);
  const P = make('A3 B4 C2');
  M.trimEdge(P, id(P, 'B'), true, 2, 10);
  assert.deepEqual(cut(P, 'B', true, -1.5), ['A@0+3 B@3+3.5 C@6.5+2']);
  near(M.allClips(P)[1].a, 0.5);
  const Q = make('A3 _2 B4');
  M.trimEdge(Q, id(Q, 'B'), true, 1, 10);
  assert.deepEqual(show(Q), ['A@0+3 B@6+3']);
  assert.deepEqual(cut(Q, 'B', true, -9), ['A@0+3 B@5+4']);
  // 거꾸로 + 2배속: 앞쪽 끝은 원본의 뒤쪽
  const R = make('_1 A8');
  Object.assign(M.allClips(R)[0].base, { reverse: true, speed: 2 });
  M.trimEdge(R, id(R, 'A'), true, 1, 10);
  near(M.allClips(R)[0].b, 6); near(M.allClips(R)[0].start, 2);
});

test('속도를 바꾸면 붙은 클립은 따라오고, 떨어진 클립은 부딪힐 때만 밀림', () => {
  const P = make('A4 B2 _1 C1');
  const [t] = P.tracks;
  M.resize(t, t.clips[0], (c) => { c.base.speed = 2; });
  assert.deepEqual(show(P), ['A@0+2 B@2+2 C@7+1']);
  M.resize(t, t.clips[1], (c) => { c.base.speed = 0.25; });
  assert.deepEqual(show(P), ['A@0+2 B@2+8 C@10+1']);
});

test('나누면 같은 소리로 이어지고, 거꾸로도 시각이 맞음', () => {
  const P = make('A8');
  const [t] = P.tracks;
  const c = t.clips[0];
  Object.assign(c.base, { reverse: true, speed: 2, fadeIn: 0.5, fadeOut: 1 });
  near(M.clipLen(c), 4);
  near(M.toSrc(c, 1), 6);
  near(M.toTime(c, 6), 1);
  const r = M.splitClip(t, c, 1);
  near(M.toSrc(c, 0.5), 7); near(M.toSrc(r, 1), 6); near(M.toSrc(r, 4), 0);
  assert.deepEqual([c.base.fadeIn, c.base.fadeOut, r.base.fadeIn, r.base.fadeOut], [0.5, 0, 0, 1]);
  const s = M.mixSpec(M.audible(P), 48000, () => ({ pcm: 'x', rate: 48000, ch: 2, frames: 480000 }));
  assert.equal(s.items.length, 1);
  assert.deepEqual(s.items[0].clip.ranges, [{ a: 0, b: 8, g: 1 }]);
  assert.deepEqual([s.items[0].clip.fadeIn, s.items[0].clip.fadeOut], [0.5, 1]);
  assert.equal(M.splitClip(t, c, 0.001), null);
});

test('순서 바꾸기', () => {
  const P = make('A3 B2 C1');
  M.reorder(P, ids(P, 'C'), id(P, 'A'), false);
  assert.deepEqual(show(P), ['C@0+1 A@1+3 B@4+2']);
  M.reorder(P, ids(P, 'C'), id(P, 'B'), true);
  assert.deepEqual(show(P), ['A@0+3 B@3+2 C@5+1']);
  M.reorder(P, ids(P, 'AB'), id(P, 'C'), true);
  assert.deepEqual(show(P), ['C@0+1 A@1+3 B@4+2']);
  // 다른 트랙의 클립을 끼워 넣기. 뒤에 떨어져 있던 클립은 부딪힐 때만 밀림
  const Q = make('A3 B2 _1 C4', '_1 X2');
  M.reorder(Q, ids(Q, 'X'), id(Q, 'A'), true);
  assert.deepEqual(show(Q), ['A@0+3 X@3+2 B@5+2 C@7+4']);
});

test('자유롭게 옮기기: 새 트랙, 크로스페이드, 많이 겹치면 밀기', () => {
  const P = make('A4 B4');
  M.moveClips(P, ids(P, 'B'), -2, 1);
  assert.deepEqual(show(P), ['A@0+4', 'B@2+4']);
  M.moveClips(P, ids(P, 'B'), 1, -1); // 3초에 시작 → 1초 겹침 = 크로스페이드
  assert.deepEqual(show(P), ['A@0+4 B@3+4']);
  const s = M.mixSpec(M.audible(P), 48000, () => ({}));
  assert.deepEqual(s.items.map((i) => [i.xIn, i.xOut]), [[0, 1], [1, 0]]);
  M.moveClips(P, ids(P, 'B'), -2.5, 0); // 너무 많이 겹침 → 끝에 붙음
  assert.deepEqual(show(P), ['A@0+4 B@4+4']);
  M.moveClips(P, ids(P, 'A'), 5, 0); // 앞에 있던 클립을 뒤로. 0초보다 앞으로는 못 감
  M.moveClips(P, ids(P, 'B'), -99, 0);
  assert.deepEqual(show(P), ['B@0+4 A@8+4']);
  const Q = make('A2 _1 B2 _1 C2'); // 가운데 클립을 완전히 덮으면 뒤로 밀려남
  M.moveClips(Q, ids(Q, 'A'), 2.5, 0);
  assert.deepEqual(show(Q), ['A@2.5+2 B@4.5+2 C@6.5+2']);
});

test('붙여 넣기: 자리가 있으면 그대로, 없으면 나누고 밀기', () => {
  const P = make('A4 _4 B2');
  const x = () => [{ d: 0, clips: [{ ...M.newClip(SRC, 'X'), b: 2 }] }];
  M.pasteAt(P, x(), 5, 0);
  assert.deepEqual(show(P), ['A@0+4 X@5+2 B@8+2']);
  M.pasteAt(P, x(), 1, 0);
  assert.deepEqual(show(P), ['A@0+1 X@1+2 A@3+3 X@6+2 B@8+2']);
  M.pasteAt(P, x(), 0, 1);
  assert.equal(P.tracks.length, 2);
});

test('무음 지우기와 소리마다 나누기', () => {
  const pk = [0, 0, 1, 1, 0, 1, 0, 0, 0, 0, 1, 0];
  const opt = { thr: -40, min: 0.3, pad: 0 };
  const r = M.soundRegions(pk, 0.1, opt);
  assert.equal(r.length, 2);
  near(r[0][0], 0.2); near(r[0][1], 0.6); near(r[1][0], 1); near(r[1][1], 1.1);
  assert.deepEqual(M.soundRegions([0, 0], 0.1, { ...opt, pad: 0.1 }), []);
  const P = make('A1.2 B1');
  const c = M.allClips(P)[0];
  near(M.clipSounds(pk, 0.1, { ...c, a: 0.3 }, opt)[0][0], 0.3);
  M.dropSilence(P, c.id, r);
  assert.deepEqual(show(P), ['A@0+0.4 A@0.4+0.1 B@0.5+1']);
  const Q = make('A1.2 B1');
  const parts = M.splitSounds(Q, M.allClips(Q)[0].id, r);
  assert.deepEqual(show(Q), ['A_01@0.2+0.4 A_02@1+0.1 B@1.2+1']);
  assert.notEqual(parts[0].gid, parts[1].gid);
  const R = make('A1.2');
  R.tracks[0].clips[0].base.reverse = true;
  M.splitSounds(R, M.allClips(R)[0].id, r);
  assert.deepEqual(show(R), ['A_01@0.1+0.1 A_02@0.6+0.4']);
});

test('이어 처리할 조각과 따로 처리할 조각', () => {
  const P = make('A6');
  const t = P.tracks[0];
  M.removeRange(P, 2, 3, [0]);
  M.normalize(P);
  assert.equal(M.runs(t.clips).length, 1);
  t.clips[1].base.gain = 6; // 효과가 없으면 음량 차이는 구간 음량으로
  const pcm = () => ({ pcm: 'x', rate: 44100, ch: 1, frames: 1 });
  const s = M.mixSpec(M.audible(P), 44100, pcm);
  assert.equal(s.items.length, 1);
  near(s.items[0].clip.ranges[1].g, 10 ** 0.3);
  const fx = () => [{ id: 1, t: 'reverb', on: true, p: { mix: 30 } }];
  t.clips[0].fx = fx(); t.clips[1].fx = fx();
  assert.equal(M.runs(t.clips).length, 2);
  t.clips[1].base.gain = 0;
  assert.equal(M.runs(t.clips).length, 1);
  assert.equal(M.mixSpec(M.audible(P), 44100, pcm, { bypass: true }).items[0].clip.fx.length, 0);
  t.mute = true;
  assert.equal(M.mixSpec(M.audible(P), 44100, pcm).items.length, 0);
});

test('파일마다 따로 저장할 때의 배치', () => {
  const P = make('A2 B3 _2 A1', '_1 A1');
  const row = M.pullTogether(P, ids(P, 'A'));
  assert.deepEqual(row.map((r) => r.map((c) => +c.start.toFixed(3))), [[0, 2], [1]]); // B가 있던 자리는 닫힘
  const Q = make('_3 A2 _1 A1');
  assert.deepEqual(M.pullTogether(Q, ids(Q, 'A'))[0].map((c) => c.start), [0, 3]); // 일부러 둔 빈틈은 유지
  const pcm = () => ({ pcm: 'x', rate: 48000, ch: 2, frames: 1 });
  assert.equal(M.compact(M.mixSpec([[Q.tracks[0].clips[0]]], 48000, pcm)).kind, 'clip');
  const m = M.compact({ ...M.mixSpec(M.audible(Q), 48000, pcm), from: 4, to: 5 });
  assert.deepEqual([m.from, m.to, m.items[0].start], [1, 2, 0]);
});

test('오토 덕: 다른 트랙에서 소리가 나는 동안만 줄임', () => {
  const P = make('M10', '_2 V2 _1 V1 _2 V1');
  const [m] = P.tracks[0].clips;
  m.fx = [{ id: 1, t: 'duck', on: true, p: { amt: 12, thr: -35, atk: 200, hold: 800, rel: 300 } }];
  const loud = { pk: new Array(100).fill(0.5), dt: 0.1 };
  const line = (o) => M.mixSpec(M.audible(P), 48000, () => ({}), { peaksOf: () => loud, ...o }).items.map((i) => i.duck.map(([t, v]) => [+t.toFixed(3), v]));
  const at = (a, b) => [[a - 0.2, 0], [a, -12], [b, -12], [b + 0.3, 0]].map(([t, v]) => [+t.toFixed(3), v]);
  // 1초 쉰 사이에는 다시 커지고, 말하는 트랙 자신은 그대로
  assert.deepEqual(line(), [[...at(2, 4), ...at(5, 6), ...at(8, 9)], [], [], []]);
  m.fx[0].p.hold = 1500; // 1.5초까지는 기다림
  assert.deepEqual(line()[0], [...at(2, 6), ...at(8, 9)]);
  assert.deepEqual(M.mixSpec(M.audible(P), 48000, () => ({}), { peaksOf: () => loud }).items[0].clip.fx, []); // 엔진에는 선으로만 넘김
  assert.deepEqual(line({ bypass: true })[0], []);
  loud.pk.fill(0.001);
  assert.deepEqual(line()[0], []);
});

test('페이드 모양과 고친 곳은 이어진 조각에서도 맞게 넘어감', () => {
  const P = make('A6');
  const [t] = P.tracks;
  M.splitAt(P, 3, [0]);
  M.normalize(P);
  Object.assign(t.clips[1].base, { fadeOut: 1, curve: 'exp', low: 20 });
  t.clips[1].fix = [[4, 4.01]];
  const spec = () => M.mixSpec(M.audible(P), 48000, () => ({ pcm: 'x', rate: 48000, ch: 2, frames: 1 })).items.map((i) => i.clip);
  assert.equal(spec().length, 2);
  Object.assign(t.clips[0].base, { curve: 'exp', low: 20 });
  assert.deepEqual(spec().map((c) => [c.curve, c.low, c.fix]), [['exp', 0.2, [[4, 4.01]]]]);
  near(M.fadeShape({ curve: 'exp', low: 20 }, 0.5), 0.2 + 0.8 * 0.125);
  near(M.fadeShape({ curve: 'sine', low: 0 }, 1), 1);
});

test('정리: 빈 트랙과 길이를 넘는 페이드', () => {
  const P = make('A2', 'B1');
  P.tracks[1].clips = [];
  Object.assign(P.tracks[0].clips[0].base, { fadeIn: 3, fadeOut: 1 });
  M.normalize(P);
  assert.equal(P.tracks.length, 1);
  assert.deepEqual([P.tracks[0].clips[0].base.fadeIn, P.tracks[0].clips[0].base.fadeOut], [2, 0]);
  P.tracks[0].clips = [];
  assert.equal(M.normalize(P).tracks.length, 1);
});

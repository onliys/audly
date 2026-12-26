'use strict';
// 효과 목록과 프리셋. 매개변수 이름은 src-tauri/src/dsp.rs와 같아야 함
// p: [최소, 최대, 기본값, 단위, { step, log, opts }]
const FX = {
  // 다듬기
  denoise: { cat: 'clean', p: { amt: [3, 40, 18, 'dB'], sens: [0, 100, 50, '%'] } },
  gate: { cat: 'clean', p: { thr: [-80, -10, -45, 'dB'], hold: [0, 500, 80, 'ms'], rel: [10, 1000, 100, 'ms'] } },
  deess: { cat: 'clean', p: { amt: [0, 24, 10, 'dB'], thr: [-60, -10, -34, 'dB'], freq: [3000, 10000, 5500, 'Hz', { step: 100 }] } },
  comp: { cat: 'vol', p: { thr: [-60, 0, -20, 'dB'], ratio: [1, 20, 3, ':1', { step: 0.1 }], atk: [0.1, 100, 10, 'ms', { step: 0.1, log: 1 }], rel: [10, 1000, 150, 'ms'], gain: [0, 24, 4, 'dB', { step: 0.5 }] } },
  declick: { cat: 'clean', p: { sens: [0, 100, 50, '%'], len: [0.1, 5, 1, 'ms', { step: 0.1 }] } },
  declip: { cat: 'clean', p: { lim: [50, 100, 95, '%'], gain: [-24, 0, -6, 'dB', { step: 0.5 }] } },
  notch: { cat: 'clean', p: { freq: [20, 16000, 60, 'Hz', { log: 1 }], q: [1, 100, 20, '', { log: 1 }], n: [1, 30, 1, ''] } },
  dc: { cat: 'clean', p: {} },
  // 음량
  limit: { cat: 'vol', p: { kind: [0, 3, 0, '', { opts: ['limSoft', 'limHard', 'clipSoft', 'clipHard'] }], gain: [-24, 24, 0, 'dB', { step: 0.5 }], thr: [-30, 0, -3, 'dB', { step: 0.5 }], rel: [10, 500, 80, 'ms'], mk: [0, 1, 0, '', { opts: ['off', 'on'] }] } },
  duck: { cat: 'vol', p: { amt: [1, 40, 12, 'dB'], thr: [-60, -10, -35, 'dB'], atk: [50, 3000, 400, 'ms', { log: 1 }], hold: [50, 5000, 800, 'ms', { log: 1 }], rel: [50, 5000, 800, 'ms', { log: 1 }] } },
  // 음색
  eq: { cat: 'tone', p: { b1: [-18, 18, 0, 'dB', { step: 0.5 }], b2: [-18, 18, 0, 'dB', { step: 0.5 }], b3: [-18, 18, 0, 'dB', { step: 0.5 }], b4: [-18, 18, 0, 'dB', { step: 0.5 }], b5: [-18, 18, 0, 'dB', { step: 0.5 }] } },
  geq: { cat: 'tone', p: Object.fromEntries(Array.from({ length: 10 }, (_, i) => [`g${i + 1}`, [-20, 20, 0, 'dB', { step: 0.5 }]])) },
  curve: { cat: 'tone', p: {}, start: { n: 5, f1: 80, g1: 0, f2: 300, g2: 0, f3: 1000, g3: 0, f4: 4000, g4: 0, f5: 12000, g5: 0 } },
  shelf: { cat: 'tone', p: { lo: [-24, 24, 6, 'dB', { step: 0.5 }], lof: [40, 1000, 250, 'Hz', { log: 1 }], hi: [-24, 24, 0, 'dB', { step: 0.5 }], hif: [1000, 16000, 4000, 'Hz', { log: 1 }], gain: [-24, 12, 0, 'dB', { step: 0.5 }] } },
  filter: { cat: 'tone', p: { lo: [20, 5000, 20, 'Hz', { log: 1 }], hi: [200, 20000, 20000, 'Hz', { log: 1 }], slope: [0, 4, 2, '', { opts: ['db6', 'db12', 'db24', 'db36', 'db48'] }] } },
  classic: { cat: 'tone', p: { type: [0, 2, 0, '', { opts: ['butter', 'cheb1', 'cheb2'] }], pass: [0, 1, 0, '', { opts: ['lowpass', 'highpass'] }], freq: [20, 20000, 1000, 'Hz', { log: 1 }], order: [1, 10, 6, ''], ripple: [0.1, 6, 1, 'dB', { step: 0.1 }], att: [10, 100, 40, 'dB'] } },
  band: { cat: 'tone', p: { lo: [20, 20000, 2000, 'Hz', { log: 1 }], hi: [20, 20000, 4000, 'Hz', { log: 1 }], gain: [-80, 24, -80, 'dB'] } },
  bass: { cat: 'tone', p: { amt: [0, 18, 6, 'dB', { step: 0.5 }], freq: [40, 200, 90, 'Hz'], harm: [0, 100, 30, '%'] } },
  punch: { cat: 'vol', p: { atk: [-100, 100, 50, '%'], sus: [-100, 100, 0, '%'] } },
  // 공간
  reverb: { cat: 'space', p: { mix: [0, 100, 25, '%'], decay: [0.1, 10, 1.8, 's', { step: 0.1, log: 1 }], size: [0, 100, 50, '%'], damp: [0, 100, 45, '%'], pre: [0, 200, 10, 'ms'] } },
  echo: { cat: 'space', p: { mix: [0, 100, 30, '%'], time: [20, 2000, 300, 'ms', { log: 1 }], fb: [0, 90, 40, '%'], tone: [0, 100, 70, '%'], ping: [0, 1, 0, '', { opts: ['off', 'on'] }] } },
  delay: { cat: 'space', p: { mode: [0, 2, 0, '', { opts: ['even', 'bounce', 'unbounce'] }], time: [20, 1000, 300, 'ms', { log: 1 }], n: [1, 20, 5, ''], lvl: [-24, 0, -6, 'dB', { step: 0.5 }], semi: [-12, 12, 0, '', { step: 0.5 }], mix: [0, 100, 50, '%'] } },
  stereo: { cat: 'space', p: { width: [0, 200, 100, '%'], pan: [-100, 100, 0, ''] } },
  autopan: { cat: 'space', p: { rate: [0.05, 5, 0.2, 'Hz', { step: 0.01, log: 1 }], depth: [0, 100, 80, '%'] } },
  // 움직임
  chorus: { cat: 'mod', p: { mix: [0, 100, 40, '%'], rate: [0.05, 5, 0.8, 'Hz', { step: 0.01, log: 1 }], depth: [0, 100, 50, '%'] } },
  flanger: { cat: 'mod', p: { mix: [0, 100, 50, '%'], rate: [0.05, 5, 0.3, 'Hz', { step: 0.01, log: 1 }], depth: [0, 100, 50, '%'], fb: [-90, 90, 50, '%'] } },
  phaser: { cat: 'mod', p: { mix: [0, 100, 50, '%'], rate: [0.05, 5, 0.4, 'Hz', { step: 0.01, log: 1 }], depth: [0, 100, 80, '%'], fb: [0, 90, 40, '%'] } },
  wah: { cat: 'mod', p: { rate: [0.1, 8, 1.5, 'Hz', { step: 0.1, log: 1 }], depth: [0, 100, 70, '%'], base: [0, 100, 30, '%'], res: [0.5, 10, 2.5, '', { step: 0.1 }], mix: [0, 100, 100, '%'] } },
  tremolo: { cat: 'mod', p: { wave: [0, 4, 0, '', { opts: ['sine', 'tri', 'sawUp', 'sawDown', 'square'] }], rate: [0.5, 30, 5, 'Hz', { step: 0.1, log: 1 }], depth: [0, 100, 80, '%'] } },
  vibrato: { cat: 'mod', p: { rate: [0.5, 15, 5, 'Hz', { step: 0.1 }], depth: [0, 100, 50, '%'] } },
  // 변형
  dist: { cat: 'char', p: { type: [0, 11, 0, '', { opts: ['soft', 'hard', 'fuzz', 'over1', 'over2', 'over3', 'odd', 'evenH', 'expand', 'level', 'rect', 'lim'] }], drive: [0, 48, 18, 'dB'], tone: [500, 18000, 8000, 'Hz', { log: 1 }], mix: [0, 100, 100, '%'], out: [-24, 12, 0, 'dB', { step: 0.5 }] } },
  crush: { cat: 'char', p: { bits: [1, 16, 6, 'bit'], rate: [1000, 44100, 11025, 'Hz', { log: 1 }], mix: [0, 100, 100, '%'] } },
  ring: { cat: 'char', p: { freq: [5, 2000, 60, 'Hz', { log: 1 }], mix: [0, 100, 70, '%'] } },
  vocoder: { cat: 'char', p: { car: [0, 2, 0, '', { opts: ['saw', 'noise', 'right'] }], freq: [40, 800, 110, 'Hz', { log: 1 }], bands: [6, 60, 24, ''], mix: [0, 100, 100, '%'] } },
  vocal: { cat: 'char', p: { act: [0, 1, 0, '', { opts: ['remove', 'isolate'] }], str: [0, 100, 50, '%'], lo: [20, 1000, 120, 'Hz', { log: 1 }], hi: [1000, 20000, 9000, 'Hz', { log: 1 }] } },
  invert: { cat: 'char', p: { ch: [0, 2, 0, '', { opts: ['both', 'left', 'right'] }] } },
};
const FX_CATS = ['clean', 'vol', 'tone', 'space', 'mod', 'char'];

// base에 적은 값만 바뀌고, 나머지(페이드, 자르기 등)는 그대로 둠
const PRESETS = [
  { cat: 'video', id: 'voice', fx: [['filter', { lo: 80 }], ['denoise', { amt: 16 }], ['deess', { amt: 8 }], ['comp', { thr: -22, ratio: 3, gain: 3 }], ['eq', { b2: -2, b4: 2.5 }]], base: { norm: 'lufs', normTarget: -16 } },
  { cat: 'video', id: 'narration', fx: [['filter', { lo: 70 }], ['comp', { thr: -26, ratio: 4, atk: 5, gain: 5 }], ['eq', { b1: 2, b2: -2, b4: 3, b5: 2 }]], base: { norm: 'lufs', normTarget: -14 } },
  { cat: 'video', id: 'bgm', fx: [['eq', { b3: -4, b4: -3 }], ['comp', { thr: -24, ratio: 2, atk: 30, rel: 400, gain: 0 }]], base: { norm: 'lufs', normTarget: -30 } },
  { cat: 'video', id: 'phone', fx: [['filter', { lo: 400, hi: 3200 }], ['dist', { drive: 12, tone: 4000 }], ['comp', { thr: -24, ratio: 6, gain: 6 }]] },
  { cat: 'video', id: 'radio', fx: [['filter', { lo: 250, hi: 5000 }], ['dist', { type: 1, drive: 14, tone: 5000, mix: 60 }], ['eq', { b3: 5 }], ['crush', { bits: 9, rate: 16000, mix: 40 }]] },
  { cat: 'video', id: 'hall', fx: [['reverb', { mix: 38, decay: 3.2, size: 85, damp: 35, pre: 30 }]] },
  { cat: 'video', id: 'wall', fx: [['filter', { lo: 60, hi: 550 }], ['reverb', { mix: 18, decay: 0.7, size: 25, damp: 80 }]] },
  { cat: 'video', id: 'dream', fx: [['chorus', { mix: 45, rate: 0.4 }], ['echo', { mix: 30, time: 380, fb: 45, ping: 1 }], ['reverb', { mix: 45, decay: 4, size: 80 }]] },
  { cat: 'game', id: 'retro', fx: [['crush', { bits: 4, rate: 8000 }], ['filter', { lo: 120, hi: 9000 }]] },
  { cat: 'game', id: 'punchy', fx: [['punch', { atk: 90, sus: -25 }], ['bass', { amt: 5, freq: 80, harm: 45 }], ['comp', { thr: -14, ratio: 3, atk: 15, rel: 80, gain: 3 }]], base: { norm: 'peak', normTarget: -1 } },
  { cat: 'game', id: 'monster', fx: [['bass', { amt: 7, freq: 90, harm: 60 }], ['dist', { drive: 14, tone: 5000, mix: 55 }], ['reverb', { mix: 15, decay: 1.2, size: 60 }]], base: { pitch: -7 } },
  { cat: 'game', id: 'tiny', fx: [['filter', { lo: 180 }]], base: { pitch: 7 } },
  { cat: 'game', id: 'robot', fx: [['ring', { freq: 55, mix: 60 }], ['flanger', { mix: 50, rate: 0.05, depth: 8, fb: 80 }], ['crush', { bits: 8, rate: 14000, mix: 50 }]] },
  { cat: 'game', id: 'water', fx: [['filter', { lo: 40, hi: 700 }], ['vibrato', { rate: 1.6, depth: 20 }], ['chorus', { mix: 50, rate: 0.6, depth: 80 }], ['reverb', { mix: 25, decay: 1.5, damp: 80 }]] },
  { cat: 'game', id: 'cave', fx: [['echo', { mix: 28, time: 170, fb: 45, tone: 45, ping: 1 }], ['reverb', { mix: 40, decay: 4.5, size: 100, damp: 55, pre: 40 }]] },
  { cat: 'game', id: 'boom', fx: [['bass', { amt: 12, freq: 65, harm: 70 }], ['dist', { drive: 20, tone: 4500, mix: 60 }], ['reverb', { mix: 25, decay: 2.2, size: 90, damp: 60 }]], base: { pitch: -5, norm: 'peak', normTarget: -1 } },
  { cat: 'game', id: 'magic', fx: [['phaser', { mix: 50, rate: 0.6, fb: 60 }], ['echo', { mix: 35, time: 140, fb: 55, tone: 90, ping: 1 }], ['reverb', { mix: 40, decay: 3, size: 70, damp: 10 }]], base: { pitch: 3 } },
];

let fxSeq = 0;
/** 효과 하나 만들기 (빠진 값은 기본값) */
function makeFx(t, over = {}, on = true) {
  const p = FX[t].start ? { ...(over.n ? over : FX[t].start) } : {}; // 곡선 EQ는 점의 수가 정해져 있지 않음
  for (const [k, d] of Object.entries(FX[t].p)) p[k] = Number.isFinite(over[k]) ? over[k] : d[2];
  for (const k of ['na', 'nb']) if (Number.isFinite(over[k])) p[k] = over[k];
  return { id: ++fxSeq, t, on, p };
}

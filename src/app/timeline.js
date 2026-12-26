'use strict';
// 타임라인: 그리기와 마우스 조작
//  눈금 = 재생 위치 · 이름 줄 끌기 = 옮기기 · 파형이나 빈 곳 끌기 = 네모로 여러 클립 고르기
//  가장자리 끌기 = 길이 · 위쪽 동그라미 = 페이드 · 구간은 I, O 키로 고름
const TL = {
  t0: 0, // 화면 왼쪽 끝 시각
  pps: 100, // 1초의 픽셀 수
  y: 0, // 세로 스크롤
  fit: true, // 전체 보기 상태 (파일을 더하거나 창 크기가 바뀌면 다시 맞춤)
  seen: true, // 재생 위치가 화면에 보이는지
  hover: null,
  drag: null,
  ghost: null, // 옮기는 중인 모습
  box: null, // 네모로 고르는 중 { t0, t1 (초), y0, y1 (트랙 맨 위부터의 높이) }
  drop: null, // 파일을 끌어다 놓을 자리
  quiet: null, // 무음 미리보기: 클립 id → 조용한 원본 구간
  born: new Map(), // 방금 들어온 클립 id → 시각 (파형이 자라나는 모습)
};
const GROW = 320; // ms
const cv = $('timeline');
const RULER = 26;
const NAME_H = 20;
const GAP = 6;
const PAD = 20; // 맨 왼쪽 여백: 첫 클립의 가장자리가 창 크기 조절 자리와 붙지 않게
const BELOW = 44; // 트랙 아래 빈 곳 (여기에 놓으면 새 트랙)
const KNOB = 9; // 페이드 손잡이가 가장자리에서 떨어진 정도
const MAX_PPS = 200000;

// ---------- 좌표 ----------
const headW = () => (PJ.P.tracks.length > 1 ? 44 : 0);
const xOf = (t) => headW() + (t - TL.t0) * TL.pps;
const tOf = (x) => TL.t0 + (x - headW()) / TL.pps;
const viewW = () => Math.max(50, cv.clientWidth - headW());
const viewSpan = () => viewW() / TL.pps;
function lanes() {
  const n = PJ.P.tracks.length;
  const h = cv.clientHeight - RULER;
  const th = clamp((h - BELOW) / n - GAP, 90, 260);
  TL.y = clamp(TL.y, 0, Math.max(0, n * (th + GAP) + BELOW - h));
  return { n, th, top: (i) => RULER + GAP + i * (th + GAP) - TL.y };
}
/** 세로 위치 → 트랙 번호 (트랙 수와 같으면 맨 아래 빈 곳) */
function trackAt(y) {
  const { n, th } = lanes();
  return clamp(Math.floor((y - RULER - GAP / 2 + TL.y) / (th + GAP)), 0, n);
}

// ---------- 확대 · 이동 ----------
/** 화면 왼쪽 끝이 갈 수 있는 가장 앞 (여백만큼 0초보다 앞) */
const minT0 = () => -PAD / TL.pps;
const minPps = () => viewW() / (Math.max(projLen(PJ.P), 0.05) * 3);
function setView(t0, pps, fit = false) {
  TL.pps = clamp(pps, minPps(), MAX_PPS);
  const s = viewSpan();
  TL.t0 = clamp(t0, minT0(), Math.max(minT0(), projLen(PJ.P) - s * 0.7));
  TL.fit = fit;
  const x = xOf(curTime());
  TL.seen = x >= headW() && x <= cv.clientWidth;
  redraw();
}
const fitAll = () => setView(-Infinity, (viewW() - PAD - 40) / Math.max(projLen(PJ.P), 0.05), true);
function fitTo(a, b) { const p = (b - a) * 0.05; setView(a - p, viewW() / (b - a + 2 * p)); }
/** 고른 구간이나 클립에 맞춤. 이미 맞춰져 있으면 전체로 */
function fitView() {
  const s = selClips();
  const r = PJ.range || (s.length && { a: Math.min(...s.map((c) => c.start)), b: Math.max(...s.map(clipEnd)) });
  if (!r) { fitAll(); return; }
  const was = [TL.t0, TL.pps];
  fitTo(r.a, r.b);
  if (Math.abs(was[1] / TL.pps - 1) < 0.001 && Math.abs(was[0] - TL.t0) * TL.pps < 1) fitAll();
}
function zoomAt(x, k) { const t = tOf(x); setView(t - (x - headW()) / clamp(TL.pps * k, minPps(), MAX_PPS), TL.pps * k); }
/** 재생 위치를 기준으로 확대 (안 보이면 화면 가운데) */
function zoomBy(k) { const x = xOf(curTime()); zoomAt(x >= headW() && x <= cv.clientWidth ? x : headW() + viewW() / 2, k); }
const pan = (px) => setView(TL.t0 + px / TL.pps, TL.pps);
/** 그 시각이 보이게 */
function showTime(t) {
  const x = xOf(t);
  if (x < headW() || x > cv.clientWidth - 8) { setView(t - viewSpan() * 0.15, TL.pps, TL.fit); TL.seen = true; }
}

// ---------- 그리기 ----------
let dirty = true;
let raf = 0;
const wake = () => { raf ||= requestAnimationFrame(frame); };
const redraw = () => { dirty = true; wake(); };
function frame() {
  raf = 0;
  if (body.dataset.view !== 'edit') return;
  if (isPlaying() && !TL.drag) { // 재생 위치가 오른쪽 끝을 넘으면 화면을 넘김 (다른 곳을 보고 있으면 그대로)
    const x = xOf(curTime());
    const seen = x >= headW() && x <= cv.clientWidth - 12;
    if (!seen && TL.seen) { setView(curTime() - viewSpan() * 0.08, TL.pps); TL.seen = true; } else TL.seen ||= seen;
  }
  if (TL.drag) autoScroll();
  if (dirty) { dirty = false; draw(); }
  drawHead();
  if (TL.born.size) {
    const now = performance.now();
    for (const [id, t] of TL.born) if (now - t > GROW) TL.born.delete(id);
    redraw();
  }
  if (Player.playing || TL.drag) wake();
}
function drawHead() {
  const t = TL.drag?.scrub ?? curTime();
  const x = xOf(t);
  const el = $('playhead');
  el.style.visibility = hasClips() && x >= headW() - 1 && x <= cv.clientWidth ? 'visible' : 'hidden';
  el.style.transform = `translateX(${x}px)`;
  $('timeNow').textContent = fmt(t);
}

const FONT = '12px "Segoe UI Variable Text", "Segoe UI", "Malgun Gothic", sans-serif';
/** 폭에 맞게 줄인 글자 */
function cutText(g, s, w) {
  if (g.measureText(s).width <= w) return s;
  let [a, b] = [0, s.length];
  while (a < b) { const m = (a + b + 1) >> 1; if (g.measureText(`${s.slice(0, m)}…`).width <= w) a = m; else b = m - 1; }
  return a ? `${s.slice(0, a)}…` : '';
}

function draw() {
  const f = fitCanvas(cv);
  if (!f) return;
  const { g, w, h } = f;
  const G = lanes();
  const hw = headW();
  g.font = FONT;
  g.textBaseline = 'middle';
  g.fillStyle = C.tlBg;
  g.fillRect(0, 0, w, h);
  g.save();
  g.beginPath();
  g.rect(hw, RULER, w - hw, h - RULER);
  g.clip();
  PJ.P.tracks.forEach((t, i) => {
    const y = G.top(i);
    if (y > h || y + G.th < RULER) return;
    const x0 = Math.max(hw, xOf(0));
    g.fillStyle = C.tlLane;
    g.fillRect(x0, y, w - x0, G.th);
    let end = 0;
    for (const c of sorted(t)) {
      g.globalAlpha = (t.mute ? 0.4 : 1) * (TL.ghost && !TL.ghost.copy && PJ.sel.has(c.id) ? 0.35 : 1);
      drawClip(g, c, y, G.th, hw, w, end);
      end = Math.max(end, clipEnd(c));
    }
    g.globalAlpha = 1;
  });
  drawRange(g, G, h);
  drawGhost(g, G, w, hw);
  drawBox(g);
  g.restore();
  drawRuler(g, w, hw);
  drawBar();
  placeHeads(G);
}

function drawClip(g, c, y, th, hw, w, prevEnd) {
  const x0 = xOf(c.start);
  const x1 = xOf(clipEnd(c));
  if (x1 < hw || x0 > w) return;
  const on = PJ.sel.has(c.id);
  const a = Math.max(x0, hw - 3);
  const b = Math.min(x1, w + 3);
  const src = srcOf(c);
  const top = y + NAME_H;
  const bh = th - NAME_H;
  // 앞 클립과 겹친 곳(크로스페이드)은 비쳐 보이게
  const mix = Math.min(b, xOf(prevEnd));
  g.fillStyle = C.clip;
  if (mix > a + 0.5) { const k = g.globalAlpha; g.globalAlpha = k * 0.6; g.fillRect(a, top, mix - a, bh); g.globalAlpha = k; }
  g.fillRect(Math.max(a, mix), top, b - Math.max(a, mix), bh);

  // 파형: 보이는 부분만
  const [pa, pb] = [Math.max(x0, hw), Math.min(x1, w)];
  if (pb - pa > 0.5) {
    const k = 10 ** (c.base.gain / 20);
    const len = clipLen(c);
    const grow = TL.born.has(c.id) ? 1 - (1 - clamp((performance.now() - TL.born.get(c.id)) / GROW, 0, 1)) ** 3 : 1;
    const k2 = k * grow;
    const amp = (s) => {
      const t = toTime(c, s) - c.start;
      let v = k2;
      if (t < c.base.fadeIn) v *= fadeShape(c.base, t / c.base.fadeIn);
      if (len - t < c.base.fadeOut) v *= fadeShape(c.base, (len - t) / c.base.fadeOut);
      return v;
    };
    const [sa, sb] = [toSrc(c, tOf(pa)), toSrc(c, tOf(pb))];
    if (c.base.reverse) {
      g.save();
      g.translate(pa + pb, 0);
      g.scale(-1, 1);
      drawWave(g, src, sb, sa, pa, top, pb - pa, bh, C.wave, amp);
      g.restore();
    } else drawWave(g, src, sa, sb, pa, top, pb - pa, bh, C.wave, amp);
  }
  const quiet = TL.quiet?.get(c.id);
  if (quiet) {
    g.fillStyle = C.quiet;
    for (const [p, q] of quiet) { const [m, n] = [xOf(toTime(c, p)), xOf(toTime(c, q))]; g.fillRect(Math.min(m, n), top, Math.max(1, Math.abs(n - m)), bh); }
  }

  // 페이드 선과 손잡이
  const knobs = (on || TL.hover === c.id) && x1 - x0 > 56;
  g.strokeStyle = C.muted;
  g.lineWidth = 1;
  const { fadeIn, fadeOut } = c.base;
  const [fx, ox] = [xOf(c.start + fadeIn), xOf(clipEnd(c) - fadeOut)];
  g.beginPath();
  for (const [from, to, len] of [[x0, fx, fadeIn], [x1, ox, fadeOut]]) {
    if (len <= 0) continue;
    for (let i = 0; i <= 24; i++) g[i ? 'lineTo' : 'moveTo'](from + (to - from) * i / 24, y + th - bh * fadeShape(c.base, i / 24));
  }
  if (mix > a + 0.5) { g.moveTo(x0, y + th); g.lineTo(xOf(prevEnd), top); g.moveTo(x0, top); g.lineTo(xOf(prevEnd), y + th); }
  g.stroke();

  // 이름 줄
  g.fillStyle = on ? C.selHead : C.clipHead;
  g.fillRect(a, y, b - a, NAME_H);
  g.strokeStyle = on ? C.selHead : C.clipLine;
  g.lineWidth = on ? 2 : 1;
  const o = g.lineWidth / 2;
  g.strokeRect(x0 + o, y + o, Math.max(1, x1 - x0 - 2 * o), th - 2 * o);
  const tx = Math.max(x0, hw) + 6;
  const tw = Math.min(x1, w) - tx - 6;
  if (tw > 14) {
    g.fillStyle = on ? C.selText : C.clipText;
    const n = c.fx.filter((q) => q.on).length;
    const meta = [n ? tr('clip.fx', { n }) : '', fmt(clipLen(c), 2)].filter(Boolean).join(' · ');
    const mw = g.measureText(meta).width;
    const showMeta = tw > mw + 60;
    g.fillText(cutText(g, c.name, showMeta ? tw - mw - 12 : tw), tx, y + NAME_H / 2 + 0.5);
    if (showMeta) g.fillText(meta, tx + tw - mw, y + NAME_H / 2 + 0.5);
  }
  if (knobs) {
    for (const x of [fx + KNOB, ox - KNOB]) {
      g.beginPath();
      g.arc(x, top + KNOB, 4.5, 0, 7);
      g.fillStyle = C.clip;
      g.fill();
      g.strokeStyle = C.accent;
      g.lineWidth = 2;
      g.stroke();
    }
  }
}

function drawRange(g, G, h) {
  const r = PJ.range;
  if (!r) return;
  const [a, b] = [xOf(r.a), xOf(r.b)];
  const y0 = G.top(r.t0);
  const y1 = Math.min(h, G.top(r.t1) + G.th);
  g.fillStyle = C.range;
  g.fillRect(a, y0, b - a, y1 - y0);
  g.fillStyle = C.accent;
  g.fillRect(a - 1, y0, 2, y1 - y0);
  g.fillRect(b - 1, y0, 2, y1 - y0);
}

function drawBox(g) {
  const b = TL.box;
  if (!b) return;
  const [x, y, w, h] = [xOf(b.t0), b.y0 - TL.y, (b.t1 - b.t0) * TL.pps, b.y1 - b.y0];
  g.fillStyle = C.range;
  g.fillRect(x, y, w, h);
  g.strokeStyle = C.accent;
  g.lineWidth = 1;
  g.strokeRect(Math.round(x) + 0.5, Math.round(y) + 0.5, Math.round(w), Math.round(h));
}

function drawGhost(g, G, w, hw) {
  const bar = (x, i) => { g.fillStyle = C.accent; g.fillRect(x - 2, G.top(i) - 2, 4, G.th + 4); };
  const box = (x0, x1, i, name) => {
    const y = G.top(i);
    const th = i < G.n ? G.th : Math.min(G.th, 60);
    g.globalAlpha = 0.3;
    g.fillStyle = C.accent;
    g.fillRect(x0, y, x1 - x0, th);
    g.globalAlpha = 1;
    g.strokeStyle = C.accent;
    g.lineWidth = 2;
    g.strokeRect(x0 + 1, y + 1, Math.max(1, x1 - x0 - 2), th - 2);
    const tx = Math.max(x0, hw) + 6;
    g.fillStyle = C.clipText;
    g.fillText(cutText(g, name, Math.max(0, Math.min(x1, w) - tx - 6)), tx, y + NAME_H / 2);
  };
  const at = ({ ref, after }) => { const f = findClip(PJ.P, ref); if (f) bar(xOf(after ? clipEnd(f.c) : f.c.start), f.t); };
  const q = TL.ghost;
  if (q?.ref) at(q);
  else if (q) for (const c of selClips()) box(xOf(c.start + q.dt), xOf(clipEnd(c) + q.dt), findClip(PJ.P, c.id).t + q.dTrack, c.name);
  const d = TL.drop;
  if (d?.ref) at(d);
  else if (d) { const x = xOf(d.t); box(x, Math.max(x + 60, Math.min(w - 4, x + 220)), d.track, ''); }
}

function drawRuler(g, w, hw) {
  g.fillStyle = C.tlBg;
  g.fillRect(0, 0, w, RULER);
  if (PJ.range) { g.fillStyle = C.range; g.fillRect(Math.max(hw, xOf(PJ.range.a)), 0, xOf(PJ.range.b) - Math.max(hw, xOf(PJ.range.a)), RULER); }
  const st = tickStep(TL.pps);
  const digits = st >= 1 ? 0 : st >= 0.1 ? 1 : st >= 0.01 ? 2 : st >= 0.001 ? 3 : 4;
  const sub = st * TL.pps > 110 ? 10 : 5;
  g.strokeStyle = C.tlTick;
  g.fillStyle = C.tlText;
  g.lineWidth = 1;
  g.beginPath();
  for (let i = Math.max(0, Math.floor(TL.t0 / st)); i * st <= tOf(w); i++) {
    const x = Math.round(xOf(i * st)) + 0.5;
    if (x >= hw) { g.moveTo(x, 6); g.lineTo(x, RULER); g.fillText(fmt(i * st, digits), x + 4, 11); }
    for (let k = 1; k < sub; k++) { const q = Math.round(xOf((i + k / sub) * st)) + 0.5; if (q >= hw) { g.moveTo(q, RULER - 5); g.lineTo(q, RULER); } }
  }
  g.moveTo(0, RULER - 0.5);
  g.lineTo(w, RULER - 0.5);
  g.stroke();
}

/** 스크롤 막대: 맨 앞 시각, 손잡이 너비(px), 손잡이가 움직일 수 있는 너비, 그동안 지나가는 시간 */
function barGeo() {
  const w = $('hbar').clientWidth;
  const span = viewSpan();
  const lo = minT0();
  const all = Math.max(projLen(PJ.P), TL.t0 + span) - lo;
  const tw = clamp(span / all * w, 32, w); // 긴 파일을 크게 확대해도 잡을 수 있게
  return { lo, tw, room: Math.max(1, w - tw), time: Math.max(0, all - span) };
}
/** 아래 스크롤 막대와 확대 슬라이더 */
function drawBar() {
  const b = barGeo();
  const th = $('hthumb').style;
  th.left = `${b.time ? (TL.t0 - b.lo) / b.time * b.room : 0}px`;
  th.width = `${b.tw}px`;
  const z = $('zoom');
  const p = Math.log(TL.pps / minPps()) / Math.log(MAX_PPS / minPps()) * 1000;
  if (document.activeElement !== z) z.value = p;
  z.style.setProperty('--p', `${p / 10}%`);
}

// 트랙이 둘 이상일 때 왼쪽의 음소거 단추
let headsKey = '';
function placeHeads(G) {
  const box = $('heads');
  const key = G.n > 1 ? PJ.P.tracks.map((t) => (t.mute ? 1 : 0)).join() + LANG.lang : '';
  if (key !== headsKey) {
    headsKey = key;
    box.innerHTML = '';
    if (key) {
      PJ.P.tracks.forEach((t, i) => {
        const b = button('', () => change((P) => { P.tracks[i].mute = !P.tracks[i].mute; }), { cls: 'btn icon flat', tip: tr('tl.mute.tip'), html: $('btnMute').innerHTML });
        box.appendChild(div(`head${t.mute ? ' off' : ''}`, b, String(i + 1)));
      });
    }
  }
  box.classList.toggle('hidden', !key);
  [...box.children].forEach((el, i) => { el.style.top = `${G.top(i) - RULER}px`; el.style.height = `${G.th}px`; });
}

// ---------- 무엇 위에 있는지 ----------
function hit(x, y) {
  const t = tOf(x);
  if (y < RULER) return { zone: 'ruler', t, clip: null, track: PJ.track };
  const G = lanes();
  const i = trackAt(y);
  if (i >= G.n) return { zone: 'below', t, clip: null, track: G.n };
  const l = sorted(PJ.P.tracks[i]).reverse();
  const box = (c) => [xOf(c.start), xOf(clipEnd(c))];
  const c = l.find((q) => { const [a, b] = box(q); return x >= a && x < b; }) || null;
  const r = { zone: 'empty', t, clip: c, track: i };
  const dy = y - G.top(i);
  if (c) {
    const [a, b] = box(c);
    if (b - a > 56) {
      const near = (p) => Math.hypot(x - p, dy - NAME_H - KNOB) <= 8;
      if (near(xOf(c.start + c.base.fadeIn) + KNOB)) return { ...r, zone: 'fade', front: true };
      if (near(xOf(clipEnd(c) - c.base.fadeOut) - KNOB)) return { ...r, zone: 'fade', front: false };
    }
  }
  if (PJ.range && i >= PJ.range.t0 && i <= PJ.range.t1 && dy > NAME_H) {
    if (Math.abs(x - xOf(PJ.range.a)) <= 5) return { ...r, zone: 'range', front: true };
    if (Math.abs(x - xOf(PJ.range.b)) <= 5) return { ...r, zone: 'range', front: false };
  }
  const out = c ? 3 : 8; // 옆이 비어 있으면 가장자리 바깥도 넉넉히 잡힘
  for (const q of c ? [c, ...l] : l) {
    const [a, b] = box(q);
    const m = Math.min(6, (b - a) / 4);
    if (x >= a - out && x < a + m) return { ...r, clip: q, zone: 'edge', front: true };
    if (x > b - m && x <= b + out) return { ...r, clip: q, zone: 'edge', front: false };
  }
  if (c) r.zone = dy < NAME_H ? 'name' : 'wave';
  return r;
}
const CURSOR = { fade: 'pointer', range: 'ew-resize', edge: 'ew-resize', name: 'grab' };

/** 달라붙을 시각들: 처음, 재생 위치, 다른 클립의 양 끝 */
function snapPoints(skip = new Set()) {
  const p = [0, curTime()];
  for (const c of allClips(PJ.P)) if (!skip.has(c.id)) p.push(c.start, clipEnd(c));
  return p;
}
function snap(t, pts, off = false) {
  if (off) return t;
  let best = t;
  let d = 8 / TL.pps;
  for (const p of pts) if (Math.abs(p - t) < d) { d = Math.abs(p - t); best = p; }
  return best;
}

// ---------- 끌기 ----------
function beginDrag(e, d) {
  cv.setPointerCapture(e.pointerId);
  TL.drag = { x0: e.offsetX, y0: e.offsetY, x: e.offsetX, y: e.offsetY, moved: false, shift: e.shiftKey, alt: e.altKey, ...d };
  wake();
}
function cancelDrag() {
  const d = TL.drag;
  if (!d) return false;
  TL.drag = null;
  TL.ghost = TL.box = null;
  cancelLive();
  d.cancel?.();
  redraw();
  return true;
}
/** 화면 끝으로 끌면 저절로 넘어감 */
function autoScroll() {
  const d = TL.drag;
  if (!d.moved || !d.auto) return;
  const right = d.x - (cv.clientWidth - 24);
  const left = headW() + 24 - d.x;
  let v = right > 0 ? Math.min(right, 60) : left > 0 && TL.t0 > minT0() ? -Math.min(left, 60) : 0;
  if (v > 0 && d.auto !== 'far' && tOf(cv.clientWidth) > projLen(PJ.P) + 40 / TL.pps) v = 0;
  if (!v) return;
  TL.t0 = Math.max(minT0(), TL.t0 + v * 0.35 / TL.pps);
  TL.fit = false;
  d.move(d);
  redraw();
}

cv.addEventListener('pointerdown', (e) => {
  if (TL.drag) return;
  e.preventDefault(); // 가운데 단추 자동 스크롤 막기
  document.activeElement?.blur?.();
  if (!hasClips()) return;
  const h = hit(e.offsetX, e.offsetY);
  if (e.button === 1) { const t0 = TL.t0; const y0 = TL.y; beginDrag(e, { move(d) { TL.y = y0 - (d.y - d.y0); setView(t0 - (d.x - d.x0) / TL.pps, TL.pps); }, cursor: 'grabbing' }); return; }
  if (e.button !== 0) return;
  if (h.track < PJ.P.tracks.length) PJ.track = h.track;
  const { clip: c, t } = h;
  const id = c?.id;

  if (h.zone === 'ruler') { // 눈금: 재생 위치 옮기기 (다른 곳을 눌러서는 옮겨지지 않음)
    beginDrag(e, {
      auto: true, moved: true, scrub: Math.max(0, t),
      move(d) { d.scrub = Math.max(0, snap(tOf(d.x), snapPoints().filter((p) => p !== curTime()), d.shift)); },
      up(d) { seek(d.scrub); },
    });
    return;
  }
  if (h.zone === 'fade') {
    if (!PJ.sel.has(id)) select([id]);
    beginDrag(e, {
      moved: true,
      move(d) {
        const v = h.front ? tOf(d.x - KNOB) - c.start : clipEnd(c) - tOf(d.x + KNOB);
        const max = clipLen(c) - (h.front ? c.base.fadeOut : c.base.fadeIn);
        liveChange((P) => { findClip(P, id).c.base[h.front ? 'fadeIn' : 'fadeOut'] = clamp(Math.round(v * 100) / 100, 0, max); });
      },
      up: commitLive,
    });
    return;
  }
  if (h.zone === 'edge') {
    if (!PJ.sel.has(id) || PJ.sel.size > 1) select([id]);
    const at = h.front ? c.start : clipEnd(c);
    const { track } = findClip(PJ.P, id);
    const dur = srcOf(c).duration;
    // 같이 움직이는 이웃에는 달라붙지 않게
    const pts = snapPoints(new Set([...chain(track, c), prevTouching(track, c) || c].map((q) => q.id)));
    const apply = (d, done) => {
      const to = snap(at + tOf(d.x) - t, pts, d.shift);
      liveChange((P) => trimEdge(P, id, h.front, to - at, dur, done));
    };
    beginDrag(e, { auto: true, cursor: 'ew-resize', move: (d) => apply(d, false), up(d) { if (d.moved) { apply(d, true); commitLive(); } } });
    return;
  }
  if (h.zone === 'range') { // 고른 구간의 양 끝 고치기
    const r = { ...PJ.range };
    beginDrag(e, {
      auto: true, cursor: 'ew-resize',
      move(d) {
        const v = snap(tOf(d.x), snapPoints(), d.shift);
        const o = h.front ? r.b : r.a;
        PJ.range = { ...r, a: Math.max(0, Math.min(v, o)), b: Math.min(projLen(PJ.P), Math.max(v, o)) };
        redraw();
      },
      up() { if (PJ.range.b - PJ.range.a < 2 / TL.pps) PJ.range = r; rangeDone(); },
      cancel() { PJ.range = r; },
    });
    return;
  }
  if (h.zone === 'name') { // 옮기기
    if (e.ctrlKey || e.shiftKey) { toggleSel(id); return; }
    const many = PJ.sel.size > 1 && PJ.sel.has(id);
    if (!PJ.sel.has(id)) select([id]);
    beginDrag(e, {
      auto: 'far', cursor: 'grabbing',
      move(d) { TL.ghost = moveTo(d, h); redraw(); },
      up(d) { if (d.moved) dropClips(); else if (many) select([id]); },
    });
    return;
  }
  // 파형이나 빈 곳: 누르면 그 클립, 끌면 네모에 닿은 클립 모두 (Ctrl이나 Shift면 고른 것에 더함)
  const more = e.ctrlKey || e.shiftKey;
  const was = { sel: PJ.sel, range: PJ.range };
  const y0 = e.offsetY + TL.y;
  beginDrag(e, {
    auto: true,
    move(d) {
      const [u, y] = [tOf(d.x), Math.max(RULER, d.y) + TL.y];
      TL.box = { t0: Math.min(t, u), t1: Math.max(t, u), y0: Math.min(y0, y), y1: Math.max(y0, y) };
      PJ.range = null;
      PJ.sel = new Set([...(more && !was.range ? was.sel : []), ...inBox(TL.box)]);
      redraw();
    },
    up(d) {
      TL.box = null;
      if (d.moved) select(PJ.sel);
      else if (!more) select(c ? [id] : []);
      else if (c) toggleSel(id);
    },
    cancel() { Object.assign(PJ, was); TB.send('selected'); },
  });
});
/** 네모에 닿은 클립들 */
function inBox(b) {
  const G = lanes();
  return PJ.P.tracks.flatMap((t, i) => {
    const y = G.top(i) + TL.y;
    return y < b.y1 && y + G.th > b.y0 ? t.clips.filter((c) => c.start < b.t1 && clipEnd(c) > b.t0).map((c) => c.id) : [];
  });
}
function rangeDone() {
  const r = PJ.range;
  const on = isPlaying() && Player.tag.range; // 구간을 듣던 중이면 새 구간으로
  if (!isPlaying()) PJ.head = r.a;
  select([], r);
  if (on) startPlay();
  TB.send('head');
}
function toggleSel(id) {
  const s = new Set(PJ.range ? [] : PJ.sel);
  if (!s.delete(id)) s.add(id);
  select(s);
}

/** 끌고 있는 클립을 놓을 자리: 다른 클립 위면 그 옆에 끼우고, 아니면 그 시각에 */
function moveTo(d, h) {
  const n = PJ.P.tracks.length;
  const i = trackAt(d.y);
  const t = tOf(d.x);
  const copy = d.alt;
  const over = i < n && PJ.P.tracks[i].clips.find((c) => (copy || !PJ.sel.has(c.id)) && c.start <= t && clipEnd(c) > t);
  if (over) return { copy, ref: over.id, after: t > (over.start + clipEnd(over)) / 2 };
  const l = selClips();
  const [a, b] = [Math.min(...l.map((c) => c.start)), Math.max(...l.map(clipEnd))];
  let dt = t - h.t;
  if (!d.shift) {
    let best = 8 / TL.pps;
    const raw = dt;
    for (const p of [a, ...snapPoints(copy ? new Set() : PJ.sel)]) {
      for (const q of [p - a, p - b]) if (Math.abs(q - raw) < best) { best = Math.abs(q - raw); dt = q; }
    }
  }
  const minT = Math.min(...l.map((c) => findClip(PJ.P, c.id).t));
  return { copy, dt: Math.max(dt, -a), dTrack: Math.max(i - h.track, -minT) };
}
function dropClips() {
  const q = TL.ghost;
  TL.ghost = null;
  if (!q || (!q.ref && !q.copy && !q.dt && !q.dTrack)) return;
  let ids = new Set(PJ.sel);
  change((P) => {
    if (q.copy) {
      const l = P.tracks.flatMap((t) => sorted(t).filter((c) => ids.has(c.id)).map((c) => [t, copyClip(c)]));
      ids = new Set(l.map(([, c]) => c.id));
      if (q.ref) { insertClips(P, l.map(([, c]) => c), q.ref, q.after); return; }
      for (const [t, c] of l) t.clips.push(c);
    }
    if (q.ref) reorder(P, ids, q.ref, q.after);
    else moveClips(P, ids, q.dt, q.dTrack);
  });
  const f = findClip(PJ.P, [...ids][0]);
  if (f) PJ.track = f.t;
  select(ids);
}

cv.addEventListener('pointermove', (e) => {
  const d = TL.drag;
  if (!d) {
    const h = hasClips() ? hit(e.offsetX, e.offsetY) : { zone: '' };
    cv.style.cursor = CURSOR[h.zone] || 'default';
    const id = h.clip?.id ?? null;
    if (id !== TL.hover) { TL.hover = id; redraw(); }
    return;
  }
  Object.assign(d, { x: e.offsetX, y: e.offsetY, shift: e.shiftKey, alt: e.altKey });
  if (!d.moved && Math.hypot(d.x - d.x0, d.y - d.y0) < 4) return;
  d.moved = true;
  cv.style.cursor = d.cursor || cv.style.cursor;
  d.move(d);
  wake();
});
cv.addEventListener('pointerup', () => {
  const d = TL.drag;
  if (!d) return;
  TL.drag = null;
  d.up?.(d);
  redraw();
});
cv.addEventListener('pointercancel', cancelDrag);
cv.addEventListener('pointerleave', () => { if (TL.hover != null && !TL.drag) { TL.hover = null; redraw(); } });

cv.addEventListener('dblclick', (e) => {
  if (!hasClips()) return;
  const h = hit(e.offsetX, e.offsetY);
  if (h.zone === 'name') startRename(h.clip.id);
  else if (h.zone === 'wave') { select([h.clip.id]); fitView(); }
});

// ---------- 휠 ----------
$('stage').addEventListener('wheel', (e) => {
  e.preventDefault();
  if (!hasClips() || TL.drag) return;
  const x = e.clientX - cv.getBoundingClientRect().left;
  const dy = e.deltaMode === 1 ? e.deltaY * 33 : e.deltaY;
  if (x < headW()) { TL.y += dy; redraw(); return; }
  if (e.shiftKey || Math.abs(e.deltaX) > Math.abs(dy)) pan(e.deltaX || dy);
  else if (e.ctrlKey || SET.wheel === 'zoom') zoomAt(x, Math.exp(-dy * 0.0022));
  else pan(dy);
}, { passive: false });

// ---------- 스크롤 막대 · 확대 슬라이더 ----------
$('hbar').addEventListener('pointerdown', (e) => {
  const bar = $('hbar');
  const b = barGeo();
  if (e.target !== $('hthumb')) setView(b.lo + (e.offsetX - b.tw / 2) / b.room * b.time, TL.pps);
  const [x0, t0] = [e.clientX, TL.t0];
  bar.setPointerCapture(e.pointerId);
  bar.onpointermove = (m) => setView(t0 + (m.clientX - x0) / b.room * b.time, TL.pps);
  bar.onpointerup = bar.onpointercancel = () => { bar.onpointermove = null; };
});
$('zoom').addEventListener('input', () => {
  const pps = minPps() * (MAX_PPS / minPps()) ** (Number($('zoom').value) / 1000);
  zoomBy(pps / TL.pps);
});

// ---------- 이름 바꾸기 ----------
let renaming = null;
function startRename(id) {
  const f = findClip(PJ.P, id);
  if (!f) return;
  showTime(Math.max(f.c.start, TL.t0));
  const el = $('renameBox');
  const x = Math.max(xOf(f.c.start), headW());
  renaming = id;
  el.value = f.c.name;
  Object.assign(el.style, { left: `${x}px`, top: `${lanes().top(f.t) - 2}px`, width: `${clamp(xOf(clipEnd(f.c)) - x, 140, 320)}px` });
  el.classList.remove('hidden');
  el.focus();
  el.select();
}
function endRename(ok) {
  const id = renaming;
  if (id == null) return;
  renaming = null;
  $('renameBox').classList.add('hidden');
  const name = $('renameBox').value.trim();
  if (ok && name) change((P) => { const f = findClip(P, id); if (f) f.c.name = name; });
}
$('renameBox').addEventListener('blur', () => endRename(true));
$('renameBox').addEventListener('keydown', (e) => {
  if (e.key === 'Enter') endRename(true);
  else if (e.key === 'Escape') endRename(false);
  e.stopPropagation();
});

// ---------- 우클릭 메뉴 ----------
cv.addEventListener('contextmenu', (e) => {
  if (TL.drag) return;
  const h = hasClips() ? hit(e.offsetX, e.offsetY) : { zone: 'below' };
  const r = PJ.range;
  const paste = [tr('m.paste'), 'Ctrl+V', doPaste, !!PJ.copied];
  if (r && h.t >= r.a && h.t <= r.b && h.track >= r.t0 && h.track <= r.t1) {
    openMenu(e.clientX, e.clientY, [
      [tr('m.delete'), 'Delete', () => doDelete()],
      [tr('m.keep'), 'Enter', doKeep],
      [tr('m.mute'), 'Shift+Delete', () => doDelete(false)],
      null,
      [tr('m.copy'), 'Ctrl+C', doCopy],
      [tr('m.cut'), 'Ctrl+X', doCut],
      paste,
      null,
      [tr('m.saveRange'), '', () => openSave('range')],
      [tr('m.zoom'), 'F', fitView],
    ]);
    return;
  }
  if (h.clip) {
    if (!PJ.sel.has(h.clip.id)) select([h.clip.id]);
    PJ.track = h.track;
    const one = PJ.sel.size === 1;
    const cut = clipsAt(curTime()).some((c) => PJ.sel.has(c.id)); // 재생 위치가 고른 클립 위에 있을 때만
    openMenu(e.clientX, e.clientY, [
      [tr('m.split'), 'S', doSplit, cut],
      [tr('m.front'), 'Q', () => doTrim(true), cut],
      [tr('m.back'), 'W', () => doTrim(false), cut],
      null,
      [tr('m.copy'), 'Ctrl+C', doCopy],
      [tr('m.cut'), 'Ctrl+X', doCut],
      paste,
      [tr('m.dup'), 'Ctrl+D', doDuplicate],
      null,
      [tr('m.rename'), 'F2', () => startRename(h.clip.id), one],
      [tr('m.saveClip'), '', () => openSave('clips')],
      [tr('m.delete'), 'Delete', () => doDelete()],
    ]);
    return;
  }
  if (h.t != null && h.track < PJ.P.tracks.length) PJ.track = h.track;
  openMenu(e.clientX, e.clientY, [
    paste,
    [tr('m.open'), 'Ctrl+O', pickFiles],
    null,
    [tr('m.all'), 'Ctrl+A', selectAll, hasClips()],
    [tr('m.fit'), 'F', fitAll, hasClips()],
    [tr('m.clear'), 'Ctrl+N', clearAll, hasClips()],
  ]);
});

// ---------- 파일을 끌어다 놓을 자리 ----------
/** 창 기준 위치 → 놓을 자리 (타임라인 밖이면 null = 맨 끝) */
function dropPlace(pos) {
  if (!pos || !hasClips()) return null;
  const b = cv.getBoundingClientRect();
  const [x, y] = [pos.x - b.left, pos.y - b.top];
  if (x < headW() || x > b.width || y < RULER || y > b.height) return null;
  const i = trackAt(y);
  const t = Math.max(0, snap(tOf(x), snapPoints()));
  if (i >= PJ.P.tracks.length) return { fresh: true, track: i, t };
  const over = PJ.P.tracks[i].clips.find((c) => c.start <= tOf(x) && clipEnd(c) > tOf(x));
  if (over) return { ref: over.id, after: tOf(x) > (over.start + clipEnd(over)) / 2 };
  return { track: i, t: Math.max(t, trackEnd(PJ.P.tracks[i])) };
}

// ---------- 이벤트 ----------
api.on('changed', (isLive) => {
  // 많이 짧아져서 빈 곳만 보이게 되면 화면을 되돌림
  if (!isLive && hasClips() && TL.t0 > Math.max(0, projLen(PJ.P) - viewSpan() * 0.7)) { if (TL.fit) fitAll(); else setView(TL.t0, TL.pps); } else redraw();
});
api.on('selected', redraw);
api.on('head', wake);
api.on('redraw', redraw);
const calm = matchMedia('(prefers-reduced-motion: reduce)');
api.on('inserted', (ids, empty) => {
  if (!calm.matches && ids.length <= 40) for (const i of ids) TL.born.set(i, performance.now());
  if (empty || TL.fit) fitAll();
  else { const l = ids.map((i) => findClip(PJ.P, i)?.c).filter(Boolean); if (l.length) showTime(l[0].start); }
});
api.on('reveal-clip', (id) => {
  const f = findClip(PJ.P, id);
  if (f && (xOf(f.c.start) < headW() || xOf(clipEnd(f.c)) > cv.clientWidth)) setView(f.c.start - viewSpan() * 0.05, TL.pps, TL.fit);
});
new ResizeObserver(() => { if (TL.fit && hasClips()) fitAll(); else redraw(); }).observe($('stage'));

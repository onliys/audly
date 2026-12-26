'use strict';
// 곡선 EQ 편집기: 점을 끌어서 주파수마다의 크기를 그림. 빈 곳을 누르면 점이 생기고, 두 번 누르거나 우클릭하면 지워짐
const CURVE = { f0: 20, f1: 20000, db: 24, max: 16 };

const curvePoints = (p) => Array.from({ length: p.n || 0 }, (_, i) => ({ f: p[`f${i + 1}`], g: p[`g${i + 1}`] })).sort((a, b) => a.f - b.f);
const curveParams = (pts) => pts.reduce((o, q, i) => Object.assign(o, { [`f${i + 1}`]: q.f, [`g${i + 1}`]: q.g }), { n: pts.length });

/** 점들을 매끄럽게 이은 곡선의 높이(dB). src-tauri/src/dsp/extra.rs의 curve_at과 같은 식 */
function curveAt(pts, f) {
  const n = pts.length;
  if (!n) return 0;
  const X = (i) => Math.log(pts[i].f);
  const x = Math.log(f);
  if (x <= X(0)) return pts[0].g;
  if (x >= X(n - 1)) return pts[n - 1].g;
  let i = 0;
  while (X(i + 1) <= x) i++;
  const slope = (j) => (pts[j + 1].g - pts[j].g) / (X(j + 1) - X(j));
  const tan = (j) => {
    if (j === 0 || j === n - 1) return 0;
    const [a, b] = [slope(j - 1), slope(j)];
    return a * b <= 0 ? 0 : 2 * a * b / (a + b);
  };
  const h = X(i + 1) - X(i);
  const t = (x - X(i)) / h;
  const [t2, t3] = [t * t, t * t * t];
  return (2 * t3 - 3 * t2 + 1) * pts[i].g + (t3 - 2 * t2 + t) * h * tan(i) + (3 * t2 - 2 * t3) * pts[i + 1].g + (t3 - t2) * h * tan(i + 1);
}

/** put(점들, 끄는 중인지), done(): 놓았을 때 → { el, show(p) } */
function curveBox(p, put, done) {
  const box = div('curve');
  const cvs = document.createElement('canvas');
  const info = text(tr('fx.curve.how'));
  box.append(cvs, info);
  let pts = curvePoints(p);
  let drag = -1;
  const PAD = 7;
  const span = Math.log(CURVE.f1 / CURVE.f0);
  const px = (f) => PAD + Math.log(f / CURVE.f0) / span * (cvs.clientWidth - 2 * PAD);
  const py = (g) => PAD + (CURVE.db - g) / (2 * CURVE.db) * (cvs.clientHeight - 2 * PAD);
  const at = (x, y) => ({
    f: Math.round(CURVE.f0 * Math.exp(clamp((x - PAD) / (cvs.clientWidth - 2 * PAD), 0, 1) * span)),
    g: Math.round(clamp(CURVE.db - (y - PAD) / (cvs.clientHeight - 2 * PAD) * 2 * CURVE.db, -CURVE.db, CURVE.db) * 2) / 2,
  });
  const near = (e) => pts.findIndex((q) => Math.hypot(px(q.f) - e.offsetX, py(q.g) - e.offsetY) < 11);
  const say = (i) => { info.textContent = i >= 0 ? `${pts[i].f >= 1000 ? `${(pts[i].f / 1000).toFixed(1)} kHz` : `${pts[i].f} Hz`}   ${pts[i].g > 0 ? '+' : ''}${pts[i].g} dB` : tr('fx.curve.how'); };
  function paint() {
    const c = fitCanvas(cvs);
    if (!c) return;
    const { g, w, h } = c;
    g.font = '10px "Segoe UI", sans-serif';
    g.lineWidth = 1;
    g.strokeStyle = C.line;
    g.fillStyle = C.muted;
    g.beginPath();
    for (const f of [100, 1000, 10000]) { const x = Math.round(px(f)) + 0.5; g.moveTo(x, 0); g.lineTo(x, h); g.fillText(f < 1000 ? f : `${f / 1000}k`, x + 3, h - 4); }
    for (const v of [12, 0, -12]) { const y = Math.round(py(v)) + 0.5; g.moveTo(0, y); g.lineTo(w, y); g.fillText(v > 0 ? `+${v}` : v, 3, y - 3); }
    g.stroke();
    g.strokeStyle = C.accent;
    g.lineWidth = 2;
    g.beginPath();
    for (let x = PAD; x <= w - PAD; x += 2) g.lineTo(x, py(curveAt(pts, CURVE.f0 * Math.exp((x - PAD) / (w - 2 * PAD) * span))));
    g.stroke();
    g.fillStyle = C.accent;
    for (const q of pts) { g.beginPath(); g.arc(px(q.f), py(q.g), 4.5, 0, 7); g.fill(); }
  }
  const remove = (e) => {
    e.preventDefault();
    const i = near(e);
    if (i < 0 || pts.length < 2) return;
    pts.splice(i, 1);
    drag = -1;
    say(-1);
    put(pts, false);
    paint();
  };
  cvs.addEventListener('pointerdown', (e) => {
    if (e.button) return;
    drag = near(e);
    if (drag < 0) {
      if (pts.length >= CURVE.max) return;
      const q = at(e.offsetX, e.offsetY);
      if (pts.some((r) => r.f === q.f)) return;
      pts = [...pts, q].sort((a, b) => a.f - b.f);
      drag = pts.indexOf(q);
      put(pts, true);
    }
    cvs.setPointerCapture(e.pointerId);
    say(drag);
    paint();
  });
  cvs.addEventListener('pointermove', (e) => {
    if (drag < 0) { const i = near(e); cvs.style.cursor = i >= 0 ? 'grab' : 'crosshair'; say(i); return; }
    const q = at(e.offsetX, e.offsetY);
    // 옆 점을 넘어가지 않게
    q.f = clamp(q.f, drag ? pts[drag - 1].f * 1.02 : CURVE.f0, drag < pts.length - 1 ? pts[drag + 1].f / 1.02 : CURVE.f1);
    pts[drag] = q;
    say(drag);
    put(pts, true);
    paint();
  });
  const up = () => { if (drag >= 0) { drag = -1; done(); } };
  cvs.addEventListener('pointerup', up);
  cvs.addEventListener('pointercancel', up);
  cvs.addEventListener('pointerleave', () => { if (drag < 0) say(-1); });
  cvs.addEventListener('dblclick', remove);
  cvs.addEventListener('contextmenu', remove);
  requestAnimationFrame(paint);
  return { el: box, show(q) { if (drag < 0) { pts = curvePoints(q); paint(); } } };
}

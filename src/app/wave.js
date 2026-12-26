'use strict';
// 파형 그리기: 미리 계산한 피크를 확대 단계별로 줄여 두고(밉맵), 아주 크게 확대하면 PCM을 직접 읽음
const PEAK = 256; // Rust(media.rs)와 같은 값

/** 피크 밉맵. levels[k].d = Int16 [칸][채널][최소, 최대], levels[k].n = 칸 수, 칸 크기 = PEAK * 4^k */
function buildMips(peaks, ch) {
  const lv = [{ d: peaks, n: peaks.length / (2 * ch), size: PEAK }];
  while (lv[lv.length - 1].n > 600) {
    const p = lv[lv.length - 1];
    const n = Math.ceil(p.n / 4);
    const d = new Int16Array(n * 2 * ch);
    for (let i = 0; i < n; i++) {
      for (let c = 0; c < ch; c++) {
        let a = 32767; let b = -32768;
        for (let k = i * 4; k < Math.min(i * 4 + 4, p.n); k++) {
          a = Math.min(a, p.d[(k * ch + c) * 2]);
          b = Math.max(b, p.d[(k * ch + c) * 2 + 1]);
        }
        d[(i * ch + c) * 2] = a;
        d[(i * ch + c) * 2 + 1] = b;
      }
    }
    lv.push({ d, n, size: p.size * 4 });
  }
  return lv;
}

/** 칸별 최대 절댓값(0~1) — 무음 찾기용 */
function peakAbs(src) {
  if (src.abs) return src.abs;
  const { d, n } = src.mips[0];
  const w = 2 * src.ch;
  const out = new Float32Array(n);
  for (let i = 0; i < n; i++) {
    let m = 0;
    for (let k = 0; k < w; k++) m = Math.max(m, Math.abs(d[i * w + k]));
    out[i] = m / 32767;
  }
  src.abs = out;
  return out;
}

// 크게 확대했을 때 쓰는 원본 샘플 (보이는 부분만, 최근 것 몇 개)
const rawCache = [];
function rawFor(src, a, b) {
  const i = rawCache.findIndex((c) => c.pcm === src.pcm && a >= c.start && b <= c.end);
  if (i >= 0) {
    const [c] = rawCache.splice(i, 1);
    rawCache.push(c);
    return c.data ? c : null;
  }
  const pad = Math.ceil((b - a) * 0.5);
  const start = Math.max(0, a - pad);
  const c = { pcm: src.pcm, start, end: Math.min(src.frames, b + pad), data: null };
  rawCache.push(c);
  if (rawCache.length > 12) rawCache.shift();
  api.pcmRead(src.pcm, src.ch, start, c.end - start).then((data) => { c.data = data; TB.send('redraw'); })
    .catch(() => { rawCache.splice(rawCache.indexOf(c), 1); });
  return null;
}

/** 원본 [v0, v1]초의 파형을 x0..x0+w, y0..y0+h에 그림. amp(t): 그 시각(원본 기준)의 음량 배율 */
function drawWave(g, src, v0, v1, x0, y0, w, h, color, amp) {
  const spp = (v1 - v0) * src.rate / w; // 픽셀당 샘플
  const lanes = src.ch === 2 && h >= 70 ? 2 : 1;
  const lh = h / lanes;
  let raw = null;
  if (spp < PEAK) {
    const a = Math.max(0, Math.floor(v0 * src.rate) - 2);
    const b = Math.min(src.frames, Math.ceil(v1 * src.rate) + 2);
    if (b > a) raw = rawFor(src, a, b);
  }
  let lv = src.mips[0];
  for (const m of src.mips) if (m.size <= spp) lv = m;
  const ch = src.ch;
  g.beginPath();
  for (let ln = 0; ln < lanes; ln++) {
    const mid = y0 + lh * (ln + 0.5);
    const sc = Math.max(1, lh / 2 - 2);
    const [c0, c1] = lanes === 2 ? [ln, ln] : [0, ch - 1];
    if (raw && spp < 3) { // 샘플을 선으로 이어 그림
      const a = Math.max(raw.start, Math.floor(v0 * src.rate));
      const b = Math.min(raw.start + raw.data.length / ch - 1, Math.ceil(v1 * src.rate));
      for (let i = a; i <= b; i++) {
        const v = raw.data[(i - raw.start) * ch + c0] * amp(i / src.rate);
        const x = x0 + (i - v0 * src.rate) / spp;
        const y = mid - clamp(v, -1, 1) * sc;
        if (i === a) g.moveTo(x, y); else g.lineTo(x, y);
      }
      continue;
    }
    for (let px = 0; px < w; px++) {
      const s0 = (v0 + (v1 - v0) * px / w) * src.rate;
      const s1 = s0 + spp;
      if (s1 <= 0) continue;
      if (s0 >= src.frames) break;
      let lo = 1; let hi = -1;
      if (raw) {
        const a = Math.max(0, Math.floor(s0) - raw.start);
        const b = Math.min(raw.data.length / ch, Math.max(Math.ceil(s1) - raw.start, a + 1));
        for (let i = a; i < b; i++) for (let c = c0; c <= c1; c++) { const v = raw.data[i * ch + c]; if (v < lo) lo = v; if (v > hi) hi = v; }
      } else {
        const a = clamp(Math.floor(s0 / lv.size), 0, lv.n - 1);
        const b = clamp(Math.ceil(s1 / lv.size), a + 1, lv.n);
        let l = 32767; let u = -32768;
        for (let i = a; i < b; i++) {
          for (let c = c0; c <= c1; c++) {
            const p = (i * ch + c) * 2;
            if (lv.d[p] < l) l = lv.d[p];
            if (lv.d[p + 1] > u) u = lv.d[p + 1];
          }
        }
        lo = l / 32767; hi = u / 32767;
      }
      if (hi < lo) continue;
      const k = amp((s0 + s1) / 2 / src.rate);
      const y1 = mid - clamp(hi * k, -1, 1) * sc;
      const y2 = mid - clamp(lo * k, -1, 1) * sc;
      g.rect(x0 + px, y1 - 0.5, 1, Math.max(1, y2 - y1 + 1));
    }
  }
  if (raw && spp < 3) { g.strokeStyle = color; g.lineWidth = 1.4; g.stroke(); } else { g.fillStyle = color; g.fill(); }
}

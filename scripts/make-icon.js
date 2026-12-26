'use strict';
// 프로그램 아이콘 만들기: 아래 모양 값을 고치고 `node scripts/make-icon.js` → src-tauri/icons/icon.{svg,png,ico}
// 작은 크기도 또렷하도록 막대를 픽셀에 맞춰 직접 그림
const fs = require('fs');
const path = require('path');
const zlib = require('zlib');

const BLUE = [0x25, 0x66, 0xd8]; // 앱의 파란색(src/styles.css의 --accent)과 같음
const CORNER = 0.2; // 모서리 둥근 정도
const BARS = { h: [0.32, 0.7, 0.48, 0.24], w: 0.11, gap: 0.08 }; // 탁 치고 잦아드는 소리

/** 막대들 → [x, y, 너비, 높이]. snap: 픽셀에 맞춤 */
function bars(s, snap = true) {
  const { h, w, gap } = BARS;
  const r = snap ? Math.round : (v) => v;
  const [bw, bg] = [r(s * w), r(s * gap)];
  const x0 = (snap ? Math.floor : (v) => v)((s - h.length * bw - (h.length - 1) * bg) / 2);
  return h.map((v, i) => {
    let bh = r(s * v);
    if (snap && (bh - s) % 2) bh++; // 위아래 같은 여백
    return [x0 + i * (bw + bg), (s - bh) / 2, bw, bh];
  });
}
/** 점이 둥근 사각형에 얼마나 덮이는지 (0~1, 경계는 부드럽게) */
function cover(px, py, x, y, w, h, r) {
  const qx = Math.abs(px - x - w / 2) - w / 2 + r;
  const qy = Math.abs(py - y - h / 2) - h / 2 + r;
  const d = Math.hypot(Math.max(qx, 0), Math.max(qy, 0)) + Math.min(Math.max(qx, qy), 0) - r;
  return Math.min(1, Math.max(0, 0.5 - d));
}
/** RGBA 픽셀 */
function draw(s) {
  const out = Buffer.alloc(s * s * 4);
  const l = bars(s);
  for (let y = 0; y < s; y++) {
    for (let x = 0; x < s; x++) {
      const at = [x + 0.5, y + 0.5];
      const white = Math.max(...l.map(([bx, by, w, h]) => cover(...at, bx, by, w, h, w / 2)));
      const i = (y * s + x) * 4;
      BLUE.forEach((c, k) => { out[i + k] = Math.round(c + (255 - c) * white); });
      out[i + 3] = Math.round(255 * cover(...at, 0, 0, s, s, s * CORNER));
    }
  }
  return out;
}

const CRC = Array.from({ length: 256 }, (_, n) => { let c = n; for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1; return c >>> 0; });
function chunk(type, data) {
  const b = Buffer.alloc(12 + data.length);
  b.writeUInt32BE(data.length, 0);
  b.write(type, 4, 'latin1');
  data.copy(b, 8);
  let c = 0xffffffff;
  for (const v of b.subarray(4, 8 + data.length)) c = CRC[(c ^ v) & 255] ^ (c >>> 8);
  b.writeUInt32BE((c ^ 0xffffffff) >>> 0, 8 + data.length);
  return b;
}
function png(s) {
  const px = draw(s);
  const head = Buffer.alloc(13);
  head.writeUInt32BE(s, 0);
  head.writeUInt32BE(s, 4);
  head[8] = 8; // 비트
  head[9] = 6; // RGBA
  const raw = Buffer.alloc((s * 4 + 1) * s);
  for (let y = 0; y < s; y++) px.copy(raw, y * (s * 4 + 1) + 1, y * s * 4, (y + 1) * s * 4);
  return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk('IHDR', head), chunk('IDAT', zlib.deflateSync(raw, { level: 9 })), chunk('IEND', Buffer.alloc(0))]);
}
function ico(sizes) {
  const list = sizes.map(png);
  const head = Buffer.alloc(6 + 16 * sizes.length);
  head.writeUInt16LE(1, 2);
  head.writeUInt16LE(sizes.length, 4);
  let at = head.length;
  sizes.forEach((s, i) => {
    const o = 6 + 16 * i;
    head[o] = head[o + 1] = s % 256; // 0 = 256
    head.writeUInt16LE(1, o + 4);
    head.writeUInt16LE(32, o + 6);
    head.writeUInt32LE(list[i].length, o + 8);
    head.writeUInt32LE(at, o + 12);
    at += list[i].length;
  });
  return Buffer.concat([head, ...list]);
}
function svg() {
  const n = (v) => Number(v.toFixed(2));
  const l = bars(1024, false).map(([x, y, w, h]) => `<rect x="${n(x)}" y="${n(y)}" width="${n(w)}" height="${n(h)}" rx="${n(w / 2)}"/>`).join('');
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024"><rect width="1024" height="1024" rx="${n(1024 * CORNER)}" fill="#${Buffer.from(BLUE).toString('hex')}"/><g fill="#fff">${l}</g></svg>\n`;
}

module.exports = { png };
if (require.main === module) {
  const dir = path.join(__dirname, '..', 'src-tauri', 'icons');
  fs.writeFileSync(path.join(dir, 'icon.svg'), svg());
  fs.writeFileSync(path.join(dir, 'icon.png'), png(512));
  // 32px가 맨 앞: 창 아이콘은 첫 번째 것을 씀
  fs.writeFileSync(path.join(dir, 'icon.ico'), ico([32, 16, 20, 24, 40, 48, 64, 128, 256]));
  console.log(`아이콘 → ${dir}`);
}

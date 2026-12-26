'use strict';
// 공용: 번역, 숫자/시간 표시, 알림, 슬라이더 줄, 팝오버, 우클릭 메뉴, 캔버스
const $ = (id) => document.getElementById(id);
const body = document.body;
const api = TB.api;
const clamp = (v, a, b) => Math.min(b, Math.max(a, v));
const esc = (s) => String(s).replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));

let SET = TB.settings.DEFAULTS; // 앱 설정 (시작할 때 불러옴)
const saveSet = (patch) => { SET = TB.settings.set(patch); };

// ---------- 번역 ----------
let L = {};
let LANG = { lang: 'ko', pref: 'auto', list: [] };
function tr(key, vars) {
  const s = L[key] ?? key;
  return vars ? s.replace(/\{(\w+)\}/g, (m, k) => (k in vars ? String(vars[k]) : m)) : s;
}
function applyI18n(root = document) {
  document.documentElement.lang = LANG.lang;
  for (const el of root.querySelectorAll('[data-i18n]')) el.textContent = tr(el.dataset.i18n);
  for (const el of root.querySelectorAll('[data-i18n-title]')) el.title = tr(el.dataset.i18nTitle);
}

// ---------- 표시 ----------
const p2 = (v) => String(v).padStart(2, '0');
function fmt(t, digits = 3) {
  if (!Number.isFinite(t) || t < 0) t = 0;
  const k = 10 ** digits;
  const n = Math.round(t * k);
  const s = Math.floor(n / k);
  const h = Math.floor(s / 3600);
  return `${h ? `${h}:` : ''}${p2(Math.floor((s % 3600) / 60))}:${p2(s % 60)}${digits ? `.${String(n % k).padStart(digits, '0')}` : ''}`;
}
const fmtNum = (v, step = 1) => String(Number(Number(v).toFixed(step >= 1 ? 0 : step >= 0.1 ? 1 : 2)));
const fmtRate = (r) => `${Number((r / 1000).toFixed(2))} kHz`;
const baseName = (p) => TB.host.path.basename(p);

function toast(msg, type = 'info', action) {
  const el = document.createElement('div');
  el.className = `toast ${type}`;
  el.innerHTML = `<span>${esc(msg)}</span>`;
  const dismiss = () => { el.classList.add('out'); setTimeout(() => el.remove(), 220); };
  if (action) {
    const b = document.createElement('button');
    b.textContent = action.label;
    b.onclick = () => { action.run(); dismiss(); };
    el.appendChild(b);
  }
  $('toasts').appendChild(el);
  while ($('toasts').children.length > 3) $('toasts').firstChild.remove();
  setTimeout(dismiss, action ? 7000 : type === 'error' ? 6000 : 3000);
}

/** 버튼 만들기 */
function button(label, run, { cls = 'btn', tip = '', html = '' } = {}) {
  const b = document.createElement('button');
  b.className = cls;
  if (html) b.innerHTML = html; else b.textContent = label;
  if (tip) b.title = tip;
  b.onclick = run;
  return b;
}
const div = (cls, ...kids) => { const d = document.createElement('div'); d.className = cls; d.append(...kids); return d; };

// ---------- 버튼 묶음 ----------
function setSeg(id, v) { for (const b of $(id).children) b.classList.toggle('on', b.dataset.v === String(v)); }
function bindSeg(id, onPick) {
  $(id).addEventListener('click', (e) => {
    const b = e.target.closest('button');
    if (b) { setSeg(id, b.dataset.v); onPick(b.dataset.v); }
  });
}

// ---------- 슬라이더 한 줄: 이름 · 슬라이더 · 숫자 ----------
// 두 번 클릭하면 기본값. onInput은 끄는 동안 계속, onCommit은 놓을 때 한 번
function sliderRow({ label, min, max, def, unit = '', step = 1, log = 0, mid = null, value, tip = '', onInput, onCommit }) {
  const el = document.createElement('div');
  el.className = 'sl';
  if (tip) el.title = tip;
  const N = 1000;
  // log: 주파수·시간처럼 넓은 범위는 로그 눈금
  const toPos = (v) => clamp(log ? Math.log(v / min) / Math.log(max / min) : (v - min) / (max - min), 0, 1) * N;
  const toVal = (p) => (log ? min * (max / min) ** (p / N) : min + (max - min) * (p / N));
  const snap = (v) => {
    let s = step;
    if (log && step >= 1) s = v >= 10000 ? 100 : v >= 1000 ? 10 : v >= 100 ? 5 : 1;
    return clamp(Number((Math.round(v / s) * s).toFixed(4)), min, max);
  };
  el.innerHTML = `<span class="sl-name">${esc(label)}</span><input type="range" min="0" max="${N}" step="1" tabindex="-1">`
    + `<label class="sl-val"><input type="text" spellcheck="false"><em>${esc(unit)}</em></label>`;
  const range = el.querySelector('input[type=range]');
  const num = el.querySelector('input[type=text]');
  const zero = mid != null || (min < 0 && max > 0) ? toPos(mid ?? 0) / N * 100 : 0; // 가운데에서 양쪽으로 칠할 기준
  let cur = value;
  const paint = () => {
    const p = toPos(cur) / N * 100;
    range.value = toPos(cur);
    range.style.setProperty('--a', `${Math.min(p, zero)}%`);
    range.style.setProperty('--p', `${Math.max(p, zero)}%`);
    if (document.activeElement !== num) num.value = fmtNum(cur, step);
    el.classList.toggle('changed', Math.abs(cur - def) > 1e-6);
  };
  const set = (v, commit) => {
    const nv = snap(v);
    if (nv !== cur) { cur = nv; onInput(nv); }
    paint();
    if (commit) onCommit?.(cur);
  };
  range.addEventListener('input', () => set(toVal(Number(range.value))));
  range.addEventListener('change', () => { onCommit?.(cur); range.blur(); });
  el.querySelector('.sl-name').addEventListener('dblclick', () => set(def, true));
  range.addEventListener('dblclick', () => set(def, true));
  num.addEventListener('focus', () => num.select());
  num.addEventListener('keydown', (e) => {
    if (e.key === 'Enter') num.blur();
    else if (e.key === 'Escape') { e.stopPropagation(); num.value = fmtNum(cur, step); num.blur(); } else if (e.key === 'ArrowUp' || e.key === 'ArrowDown') {
      e.preventDefault();
      set(cur + (e.key === 'ArrowUp' ? step : -step), true);
      num.value = fmtNum(cur, step);
    }
  });
  num.addEventListener('blur', () => {
    const v = parseFloat(num.value.replace(',', '.'));
    if (Number.isFinite(v) && fmtNum(v, step) !== fmtNum(cur, step)) set(v, true); else paint();
  });
  paint();
  el.setValue = (v) => { cur = v; paint(); };
  return el;
}

// ---------- 팝오버 ----------
let popAnchor = null;
function openPopover(anchor, build, cls = '') {
  if (popAnchor === anchor) { closePopover(); return; }
  closePopover();
  const p = $('popover');
  p.className = `popover ${cls}`;
  p.innerHTML = '';
  build(p);
  popAnchor = anchor;
  const r = anchor.getBoundingClientRect();
  const [w, h] = [p.offsetWidth, p.offsetHeight];
  p.style.left = `${clamp(r.left, 8, innerWidth - w - 8)}px`;
  p.style.top = `${r.bottom + 6 + h <= innerHeight - 8 ? r.bottom + 6 : Math.max(8, r.top - 6 - h >= 8 ? r.top - 6 - h : innerHeight - h - 8)}px`;
}
function closePopover() {
  if (!popAnchor) return;
  popAnchor = null;
  $('popover').classList.add('hidden');
  TB.send('popover-closed');
}

// ---------- 우클릭 메뉴 ----------
// items: [이름, 단축키, 할 일, 쓸 수 있는지] 또는 null(구분선)
function openMenu(x, y, items) {
  closePopover();
  const m = $('menu');
  m.innerHTML = '';
  for (const it of items) {
    if (!it) { m.appendChild(document.createElement('hr')); continue; }
    const [label, key, run, ok = true] = it;
    const b = button('', () => { closeMenu(); run(); }, { cls: '', html: `<span>${esc(label)}</span><kbd>${esc(key)}</kbd>` });
    b.disabled = !ok;
    m.appendChild(b);
  }
  m.classList.remove('hidden');
  m.style.left = `${Math.min(x, innerWidth - m.offsetWidth - 6)}px`;
  m.style.top = `${Math.max(6, Math.min(y, innerHeight - m.offsetHeight - 6))}px`;
}
const menuOpen = () => !$('menu').classList.contains('hidden');
const closeMenu = () => $('menu').classList.add('hidden');

document.addEventListener('pointerdown', (e) => {
  if (popAnchor && !e.target.closest('#popover') && !popAnchor.contains(e.target)) closePopover();
  if (menuOpen() && !e.target.closest('#menu')) closeMenu();
}, true);
window.addEventListener('blur', closeMenu);

// ---------- 캔버스 ----------
/** 화면 배율에 맞춰 캔버스 크기를 잡고 { g, w, h } 반환 (보이지 않으면 null) */
function fitCanvas(c) {
  const w = c.clientWidth;
  const h = c.clientHeight;
  if (!w || !h) return null;
  const d = devicePixelRatio || 1;
  const W = Math.round(w * d);
  const H = Math.round(h * d);
  if (c.width !== W || c.height !== H) { c.width = W; c.height = H; }
  const g = c.getContext('2d');
  g.setTransform(W / w, 0, 0, H / h, 0, 0);
  g.clearRect(0, 0, w, h);
  return { g, w, h };
}
/** 캔버스에 쓸 색 (밝은/어두운 모드가 바뀌면 다시 읽음) */
let C = {};
function readColors() {
  const s = getComputedStyle(document.documentElement);
  for (const k of ['tl-bg', 'tl-lane', 'tl-tick', 'tl-text', 'clip', 'clip-head', 'clip-text', 'clip-line', 'wave', 'sel-head', 'sel-text', 'range', 'quiet', 'accent', 'danger', 'line', 'muted']) {
    C[k.replace(/-(\w)/g, (m, c) => c.toUpperCase())] = s.getPropertyValue(`--${k}`).trim();
  }
}
readColors();
matchMedia('(prefers-color-scheme: dark)').addEventListener('change', () => { readColors(); TB.send('redraw'); });

/** 눈금 간격: 화면에 알맞은 1/2/5 단위 */
function tickStep(pxPerSec) {
  for (const s of [0.0001, 0.0002, 0.0005, 0.001, 0.002, 0.005, 0.01, 0.02, 0.05, 0.1, 0.2, 0.5, 1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 1800, 3600]) if (s * pxPerSec >= 80) return s;
  return 7200;
}

'use strict';
// 오른쪽 패널: 고른 클립이나 구간의 음량·속도·효과. 아무것도 고르지 않았으면 조작 안내
let binds = []; // 값만 바뀌었을 때 다시 채우는 함수들
let panelSig = '';
let silence = false; // 무음 정리 중
const openFx = new Set(); // 자세히 펼친 효과 종류
let justOpen = ''; // 방금 펼친 효과 (펼쳐지는 모습은 한 번만)

/** 보여 줄 클립들 (구간이면 걸친 클립) */
function panelClips() {
  const r = PJ.range;
  if (!r) return selClips().sort((x, y) => x.start - y.start);
  return rangeTracks().flatMap((i) => sorted(PJ.P.tracks[i]).filter((c) => c.start < r.b - TOUCH && clipEnd(c) > r.a + TOUCH));
}
const fxTypes = (c) => c.fx.map((f) => f.t).join();

function renderPanel(isLive = false) {
  if (body.dataset.view !== 'edit') return;
  if (silence && (PJ.range || !hasClips())) closeSilence(false);
  if (silence) { silencePart(); return; }
  const l = panelClips();
  const c = l[0];
  const same = l.every((x) => fxTypes(x) === fxTypes(c));
  const sig = JSON.stringify([
    !!PJ.range, PJ.range ? l.length > 0 : l.map((x) => x.id), l.length > 1, same, PJ.bypass, LANG.lang, SET.wheel, SET.presets.length, !!PJ.range && PJ.range.b - PJ.range.a <= REPAIR_MAX, !!c?.base.smear,
    c && [srcOf(c).id, same && c.fx.map((f) => [f.t, f.on, Number.isFinite(f.p.na), openFx.has(f.t)]), l.some((x) => x.fx.length)],
  ]);
  if (isLive || sig === panelSig) { // 구조가 그대로면 값만 (끌고 있는 슬라이더나 입력 중인 칸이 사라지지 않게)
    if (c) for (const b of binds) b(c, l);
    return;
  }
  panelSig = sig;
  binds = [];
  const p = $('panel');
  p.innerHTML = '';
  if (PJ.range) p.append(rangePart(l));
  else if (!c) { p.append(guidePart()); return; } else p.append(clipPart(l));
  if (c) p.append(soundPart(c), fxPart(l, same));
}

const section = (...kids) => { const s = document.createElement('section'); s.append(...kids.filter(Boolean)); return s; };
const heading = (t) => { const h = document.createElement('h3'); h.textContent = t; return h; };
const text = (t, cls = 'note') => { const x = document.createElement('p'); x.className = cls; x.textContent = t; return x; };

// ---------- 안내 ----------
function keyTable(rows) {
  const d = div('keys');
  d.innerHTML = rows.map(([a, b]) => `<b>${esc(a)}</b><span>${esc(b)}</span>`).join('');
  return d;
}
function guidePart() {
  const f = document.createDocumentFragment();
  const zoom = SET.wheel === 'zoom';
  f.append(
    section(heading(tr('help.mouse')), keyTable([
      [tr('help.ruler'), tr('help.ruler.do')], [tr('help.wave'), tr('help.wave.do')], [tr('help.name'), tr('help.name.do')], [tr('help.below'), tr('help.below.do')], [tr('help.edge'), tr('help.edge.do')],
      [tr('help.knob'), tr('help.knob.do')], [tr(zoom ? 'help.wheel' : 'help.ctrlWheel'), tr('help.wheel.do')],
    ])),
    section(heading(tr('help.keys')), keyTable([
      ['Space', tr('key.play')], ['S', tr('key.split')], ['Q / W', tr('key.trim')], ['Delete', tr('key.delete')], ['I / O', tr('key.inout')], ['Enter', tr('key.keep')], ['Ctrl+Z', tr('key.undo1')], ['Ctrl+S', tr('key.save')],
    ]), button(tr('help.all'), () => showView('set', 'keys'), { cls: 'btn small' })),
  );
  return f;
}

// ---------- 구간 · 클립 ----------
function rangePart(l) {
  const h = heading('');
  const put = () => { h.textContent = tr('panel.range', { t: fmt(PJ.range.b - PJ.range.a) }); };
  put();
  binds.push(put);
  if (!l.length) return section(h, text(tr('panel.rangeEmpty')));
  const g = div('two',
    button(tr('m.delete'), () => doDelete(), { tip: 'Delete' }),
    button(tr('m.keep'), doKeep, { tip: 'Enter' }),
    button(tr('m.mute'), () => doDelete(false), { tip: 'Shift+Delete' }),
    button(tr('m.saveRange'), () => openSave('range')));
  const fix = PJ.range.b - PJ.range.a <= REPAIR_MAX && button(tr('tool.repair'), doRepair, { tip: tr('tool.repair.desc') });
  const nr = l.some((c) => c.fx.some((f) => f.t === 'denoise')) && button(tr('nr.use'), useNoise, { tip: tr('nr.use.tip') });
  return section(h, g, nr, fix, text(tr('panel.rangeNote')));
}
/** 고른 구간을 잡음 견본으로 (같은 파일에서 나온 조각 모두에) */
function useNoise() {
  const r = PJ.range;
  const c = panelClips().find((x) => x.fx.some((f) => f.t === 'denoise'));
  const [x, y] = [toSrc(c, Math.max(r.a, c.start)), toSrc(c, Math.min(r.b, clipEnd(c)))];
  if (Math.abs(y - x) < 0.1) { toast(tr('nr.short')); return; }
  change((P) => {
    for (const q of allClips(P)) if (q.src === c.src) for (const f of q.fx) if (f.t === 'denoise') Object.assign(f.p, { na: Math.min(x, y), nb: Math.max(x, y) });
  });
  toast(tr('nr.done'), 'success');
}

function clipPart(l) {
  const c = l[0];
  if (l.length > 1) return section(heading(tr('panel.many', { n: l.length })), text(tr('panel.manyNote')));
  const src = srcOf(c);
  const name = document.createElement('input');
  Object.assign(name, { type: 'text', className: 'name', value: c.name, spellcheck: false, title: tr('panel.name.tip') });
  name.onchange = () => { const v = name.value.trim(); if (v) change((P) => { findClip(P, c.id).c.name = v; }); else name.value = c.name; };
  name.onkeydown = (e) => { if (e.key === 'Enter') name.blur(); };
  const info = text('', 'muted');
  const put = (x) => { info.textContent = [fmt(clipLen(x)), fmtRate(src.rate), tr(src.ch === 1 ? 'ch.mono' : 'ch.stereo')].join(' · '); if (document.activeElement !== name) name.value = x.name; };
  put(c);
  binds.push(put);
  let track = null;
  if (src.tracks.length > 1) { // 동영상에 소리가 여러 개일 때
    const s = document.createElement('select');
    s.innerHTML = src.tracks.map((t, i) => `<option value="${i}">${esc([tr('panel.track', { n: i + 1 }), t.lang, t.codec].filter(Boolean).join(' · '))}</option>`).join('');
    s.value = src.track;
    s.onchange = () => setAudioTrack(c.gid, Number(s.value));
    track = div('opt', tr('panel.audio'), s);
  }
  return section(name, info, track);
}

// ---------- 소리 ----------
function check(label, tip, get, set) {
  const el = document.createElement('label');
  el.className = 'chk';
  el.title = tip;
  el.innerHTML = `<input type="checkbox"><span>${esc(label)}</span>`;
  const i = el.firstChild;
  i.onchange = () => set(i.checked);
  binds.push((c) => { i.checked = get(c); });
  return el;
}
const FADES = ['sine', 'linear', 'exp', 'log', 's', 'studio'];
function soundPart(c) {
  const semi = tr('unit.semi');
  const row = (k, o, apply) => {
    const el = sliderRow({
      label: tr(`base.${k}`), value: c.base[k], def: BASE[k], ...o,
      onInput: (v) => liveChange((P) => (apply ? apply(P, v) : each(P, (x) => { x.base[k] = v; }))), onCommit: commitLive,
    });
    binds.push((x) => el.setValue(x.base[k]));
    return el;
  };
  // 구간의 페이드는 첫 조각의 앞, 마지막 조각의 뒤에만
  const fade = (k) => (P, v) => {
    const l = targets(P);
    const pick = PJ.range ? rangeTracks(P).map((i) => l.filter((x) => P.tracks[i].clips.includes(x)).sort((x, y) => (x.start - y.start) * (k === 'fadeIn' ? 1 : -1))[0]).filter(Boolean) : l;
    for (const x of pick) x.base[k] = v;
  };
  const len = PJ.range ? PJ.range.b - PJ.range.a : clipLen(c);
  const sec = { min: 0, max: clamp(Math.ceil(len * 10) / 10, 0.1, 10), unit: tr('unit.sec'), step: 0.01 };
  const norm = document.createElement('select');
  norm.title = tr('base.norm.tip');
  norm.innerHTML = `<option value="">${esc(tr('base.norm'))}</option>${Object.keys(NORMS).map((k) => `<option value="${k}">${esc(tr(`norm.${k}`))}</option>`).join('')}`;
  norm.onchange = async () => { const k = norm.value; norm.disabled = true; await matchLoudness(k); norm.disabled = false; norm.value = ''; };
  const shape = document.createElement('select');
  shape.innerHTML = FADES.map((k) => `<option value="${k}">${esc(tr(`fade.${k}`))}</option>`).join('');
  shape.onchange = () => { change((P) => each(P, (x) => { x.base.curve = shape.value; })); shape.blur(); };
  const fades = div('sub', div('opt', tr('base.curve'), shape), row('low', { min: 0, max: 100, unit: '%', tip: tr('base.low.tip') }));
  binds.push((x) => { shape.value = x.base.curve; fades.classList.toggle('hidden', !panelClips().some((q) => q.base.fadeIn || q.base.fadeOut)); });
  const { smear } = c.base;
  const s = section(
    div('head-row', heading(tr('base.title')), button(tr('base.reset'), () => change((P) => each(P, (x) => { x.base = { ...BASE }; })), { cls: 'btn flat small', tip: tr('base.reset.tip') })),
    row('gain', { min: -40, max: 30, unit: 'dB', step: 0.5 }),
    norm,
    row('fadeIn', sec, fade('fadeIn')),
    row('fadeOut', sec, fade('fadeOut')),
    fades,
    row('speed', { min: smear ? 0.01 : 0.25, max: 4, unit: tr('unit.speed'), step: 0.01, log: 1, mid: 1 }),
    smear && check(tr('tool.smear.on'), tr('tool.smear.desc'), (x) => x.base.smear, (v) => change((P) => each(P, (x) => { x.base.smear = v; x.base.speed = Math.max(x.base.speed, v ? 0 : 0.25); }))),
    row('pitch', { min: -24, max: 24, unit: semi, step: 0.5, tip: tr('base.pitch.tip') }),
    check(tr('base.keep'), tr('base.keep.tip'), (x) => x.base.keep, (v) => change((P) => each(P, (x) => { x.base.keep = v; }))),
    check(tr('base.reverse'), '', (x) => x.base.reverse, (v) => change((P) => each(P, (x) => { x.base.reverse = v; }))),
  );
  for (const b of binds) b(c);
  return s;
}

// ---------- 효과 ----------
const ICON = {
  up: '<svg viewBox="0 0 24 24"><path d="M6 14l6-6 6 6"/></svg>',
  down: '<svg viewBox="0 0 24 24"><path d="M6 10l6 6 6-6"/></svg>',
  del: '<svg viewBox="0 0 24 24"><path d="M6 6l12 12M18 6L6 18"/></svg>',
};
const editFx = (fn) => change((P) => { for (const c of targets(P)) c.fx = fn(c.fx, c) || c.fx; });

function fxPart(l, same) {
  const c = l[0];
  const s = section(div('head-row', heading(tr('fx.title')),
    button(tr('fx.preset'), (e) => presetMenu(e.currentTarget), { cls: 'btn small' }),
    button(tr('fx.add'), (e) => addMenu(e.currentTarget), { cls: 'btn small' })));
  if (!same) {
    const fx = c.fx;
    s.append(text(tr('fx.differ')), div('two',
      button(tr('fx.same'), () => editFx(() => fx.map((f) => ({ ...f, id: newId(), p: { ...f.p } }))), { tip: tr('fx.same.tip') }),
      button(tr('fx.clear'), () => editFx(() => []))));
  } else if (!c.fx.length) s.append(text(tr('fx.empty')));
  else c.fx.forEach((f, i) => s.append(fxBox(f, i, c.fx.length)));
  if (l.some((x) => x.fx.length)) {
    const el = document.createElement('label');
    el.className = 'chk';
    el.innerHTML = `<input type="checkbox"${PJ.bypass ? ' checked' : ''}><span>${esc(tr('fx.bypass'))}</span>`;
    el.title = tr('fx.bypass.tip');
    el.firstChild.onchange = () => { setBypass(el.firstChild.checked); renderPanel(); };
    s.append(el);
  }
  return s;
}
function fxBox(f, i, n) {
  const box = div(`fx${f.on ? '' : ' off'}`);
  const on = document.createElement('input');
  Object.assign(on, { type: 'checkbox', checked: f.on, title: tr('fx.on.tip') });
  on.onchange = () => editFx((fx) => { if (fx[i]) fx[i].on = on.checked; });
  const small = (html, tip, run, off) => { const b = button('', run, { cls: 'btn icon flat', tip, html }); b.disabled = !!off; return b; };
  const swap = (d) => () => editFx((fx) => { [fx[i], fx[i + d]] = [fx[i + d], fx[i]]; });
  box.append(div('fx-top', on,
    button(tr(`fx.${f.t}`), () => { if (!openFx.delete(f.t)) { openFx.add(f.t); justOpen = f.t; } renderPanel(); }, { cls: 't', tip: tr(`fx.${f.t}.desc`) }),
    small(ICON.up, tr('fx.up.tip'), swap(-1), i === 0),
    small(ICON.down, tr('fx.down.tip'), swap(1), i === n - 1),
    small(ICON.del, tr('fx.del.tip'), () => editFx((fx) => fx.filter((x, k) => k !== i)))));
  if (!openFx.has(f.t)) return box;
  const b = div(`fx-body${justOpen === f.t ? ' pop' : ''}`);
  if (justOpen === f.t) justOpen = '';
  const put = (k, v, soon) => (soon ? liveChange : change)((P) => { for (const c of targets(P)) if (c.fx[i]?.t === f.t) c.fx[i].p[k] = v; });
  for (const [k, [min, max, def, unit, o = {}]] of Object.entries(FX[f.t].p)) {
    const label = tr(L[`fx.${f.t}.${k}`] ? `fx.${f.t}.${k}` : `p.${k}`);
    if (o.opts) {
      const s = document.createElement('select');
      s.innerHTML = o.opts.map((x, v) => `<option value="${v}">${esc(tr(`opt.${x}`))}</option>`).join('');
      s.value = f.p[k];
      s.onchange = () => { put(k, Number(s.value)); s.blur(); };
      binds.push((c) => { if (c.fx[i]) s.value = c.fx[i].p[k]; });
      b.append(div('opt', label, s));
    } else {
      const el = sliderRow({ label, min, max, def, unit: unit === 's' ? tr('unit.sec') : unit, step: o.step || 1, log: o.log, value: f.p[k], onInput: (v) => put(k, v, true), onCommit: commitLive });
      binds.push((c) => { if (c.fx[i]) el.setValue(c.fx[i].p[k]); });
      b.append(el);
    }
  }
  if (FX[f.t].start) {
    const set = (pts, soon) => (soon ? liveChange : change)((P) => { for (const c of targets(P)) if (c.fx[i]?.t === f.t) c.fx[i].p = curveParams(pts); });
    const e = curveBox(f.p, set, commitLive);
    binds.push((c) => { if (c.fx[i]?.p.n) e.show(c.fx[i].p); });
    b.append(e.el);
  }
  if (L[`fx.${f.t}.note`]) b.append(text(tr(`fx.${f.t}.note`)));
  if (f.t === 'denoise') {
    const has = Number.isFinite(f.p.na);
    b.append(text(has ? tr('nr.region', { a: fmt(f.p.na, 2), b: fmt(f.p.nb, 2) }) : tr('nr.auto')));
    if (has) b.append(button(tr('nr.clear'), () => editFx((fx) => { delete fx[i].p.na; delete fx[i].p.nb; }), { cls: 'btn small' }));
  }
  box.append(b);
  return box;
}

const item = (name, desc, run) => button('', run, { cls: 'item', html: `${esc(name)}${desc ? `<small>${esc(desc)}</small>` : ''}` });
const title4 = (t) => { const h = document.createElement('h4'); h.textContent = t; return h; };

function addMenu(anchor) {
  openPopover(anchor, (p) => {
    // 이름만 보여 주고, 가리킨 것의 설명은 맨 아래 한 줄에
    const desc = div('desc', tr('fx.add.hint'));
    const one = (key, run) => { const b = item(tr(key), '', run); b.onpointerenter = b.onfocus = () => { desc.textContent = tr(`${key}.desc`); }; return b; };
    for (const cat of FX_CATS) {
      p.append(title4(tr(`cat.${cat}`)), div('grid', ...Object.keys(FX).filter((t) => FX[t].cat === cat).map((t) => one(`fx.${t}`, () => {
        closePopover();
        openFx.add(t);
        justOpen = t;
        editFx((fx) => [...fx, makeFx(t)]);
      }))));
    }
    p.append(title4(tr('cat.tool')), div('grid', ...Object.keys(TOOLS).map((t) => one(`tool.${t}`, () => { closePopover(); TOOLS[t](anchor); }))), desc);
  }, 'pick wide');
}

function presetMenu(anchor) {
  openPopover(anchor, (p) => {
    const fill = () => {
      p.innerHTML = '';
      for (const cat of ['video', 'game']) {
        p.append(title4(tr(`pre.${cat}`)), div('grid', ...PRESETS.filter((x) => x.cat === cat).map((x) => item(tr(`pre.${x.id}`), '', () => applyPreset(x)))));
      }
      p.append(title4(tr('pre.mine')));
      SET.presets.forEach((x, i) => p.append(div('mine', item(x.name, '', () => applyPreset(x)),
        button('', () => { saveSet({ presets: SET.presets.filter((q, k) => k !== i) }); fill(); }, { cls: 'btn icon flat', tip: tr('pre.del'), html: ICON.del }))));
      const name = document.createElement('input');
      Object.assign(name, { type: 'text', maxLength: 30, placeholder: tr('pre.name'), spellcheck: false });
      name.style.flex = '1';
      const save = () => {
        const n = name.value.trim();
        const c = panelClips()[0];
        if (!n || !c) { name.focus(); return; }
        // 잡음 견본(na, nb)은 이 파일에만 맞는 값이라 저장하지 않음
        const fx = c.fx.filter((f) => f.on).map((f) => { const { na, nb, ...q } = f.p; return [f.t, q]; });
        const { pitch, speed, keep } = c.base;
        saveSet({ presets: [...SET.presets.filter((x) => x.name !== n), { name: n, fx, base: { pitch, speed, keep } }] });
        fill();
        toast(tr('pre.saved', { name: n }), 'success');
      };
      name.onkeydown = (e) => { if (e.key === 'Enter') save(); };
      p.append(div('row', name, button(tr('pre.save'), save, { cls: 'btn small' })));
    };
    fill();
  }, 'pick');
}
async function applyPreset(x) {
  openFx.clear();
  const { norm, normTarget, ...base } = x.base || {};
  const list = x.fx.filter(([t]) => FX[t]);
  change((P) => each(P, (c) => {
    c.fx = list.map(([t, p]) => makeFx(t, p));
    Object.assign(c.base, { pitch: 0, speed: 1, keep: true, smear: false }, base);
  }));
  if (norm) await matchLoudness(norm === 'peak' ? 'peak' : 'm14', normTarget, true);
}

// ---------- 무음 정리 ----------
/** 노란색으로 미리 보여 줄 조용한 부분 */
function quietParts() {
  TL.quiet = new Map(silenceClips().map((c) => {
    const out = [];
    let at = c.a;
    for (const [a, b] of soundsOf(c)) { if (a > at) out.push([at, a]); at = b; }
    if (at < c.b) out.push([at, c.b]);
    return [c.id, out];
  }));
  redraw();
}
function openSilence() {
  if (silence) { closeSilence(); return; }
  if (!hasClips()) return;
  closePopover();
  if (PJ.range) select([]);
  silence = true;
  $('btnSilence').classList.add('on');
  renderPanel();
}
function closeSilence(draw = true) {
  silence = false;
  TL.quiet = null;
  $('btnSilence').classList.remove('on');
  redraw();
  if (draw) renderPanel();
}
function silencePart() {
  quietParts();
  const n = PJ.sel.size;
  const sig = JSON.stringify(['silence', n, LANG.lang]);
  if (sig === panelSig) return;
  panelSig = sig;
  const s = section(div('head-row', heading(tr('ed.silence')), button('', () => closeSilence(), { cls: 'btn icon flat', tip: 'Esc', html: ICON.del })),
    text(tr(n ? 'sil.sel' : 'sil.all', { n })));
  const D = TB.settings.DEFAULTS.silence;
  for (const [k, min, max, step, unit] of [['thr', -80, -10, 1, 'dB'], ['min', 0.05, 3, 0.05, tr('unit.sec')], ['pad', 0, 0.5, 0.01, tr('unit.sec')]]) {
    s.append(sliderRow({
      label: tr(`sil.${k}`), min, max, step, unit, def: D[k], value: SET.silence[k],
      onInput: (v) => { SET.silence[k] = v; quietParts(); }, onCommit: () => saveSet({ silence: { ...SET.silence } }),
    }));
  }
  const run = (how) => () => {
    const m = doSilence(how);
    if (m) closeSilence();
    toast(m ? tr(how === 'split' ? 'sil.doneSplit' : 'sil.done', { n: m }) : tr(how === 'split' ? 'sil.noneSplit' : 'sil.none'), m ? 'success' : 'info');
  };
  s.append(button(tr('sil.del'), run('all'), { tip: tr('sil.del.tip') }), button(tr('sil.ends'), run('ends'), { tip: tr('sil.ends.tip') }), button(tr('sil.split'), run('split'), { tip: tr('sil.split.tip') }));
  $('panel').replaceChildren(s);
}
api.on('changed', renderPanel);
api.on('selected', () => renderPanel());

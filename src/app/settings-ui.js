'use strict';
// 설정 화면: 한 페이지에 전부. 바꾸면 바로 저장됨
const KEYS = [
  ['Space', 'play'], ['← →', 'nudge'], ['Shift + ← →', 'step'], ['Home / End', 'homeEnd'], ['Page Up / Page Down', 'clip'],
  ['S', 'split'], ['Q / W', 'trim'], ['I / O', 'inout'], ['Delete', 'delete'], ['Shift + Delete', 'mute'], ['Enter', 'keep'],
  ['↑ ↓', 'gain'], ['Ctrl + C / X / V', 'copy'], ['Ctrl + D', 'dup'], ['Ctrl + A', 'all'], ['Ctrl + Z / Y', 'undo'], ['F2', 'rename'],
  ['+ / −', 'zoom'], ['F', 'fit'], ['L', 'repeat'], ['B', 'bypass'], ['M', 'volume'], ['Esc', 'esc'],
  ['Ctrl + O', 'open'], ['Ctrl + N', 'clear'], ['Ctrl + S', 'save'], ['Ctrl + Shift + S', 'quickSave'], ['Ctrl + R', 'rec'], ['Ctrl + ,', 'settings'],
];
let ffVersion = null;
let shellState = null; // { enabled, modern, supported }

function renderSettings() {
  if (body.dataset.view !== 'set') return;
  const page = $('setPage');
  const at = page.scrollTop;
  page.innerHTML = '';
  const head = (k) => { const h = heading(tr(k)); h.id = k.replace('.', '-'); page.append(h); };
  const row = (label, desc, ...ctl) => {
    const l = document.createElement('div');
    l.textContent = label;
    if (desc) { const s = document.createElement('small'); s.textContent = desc; l.append(s); }
    const r = div('set', l, div('row', ...ctl));
    page.append(r);
    return r;
  };
  const pick = (value, options, set) => {
    const s = document.createElement('select');
    s.innerHTML = options.map(([v, t]) => `<option value="${esc(v)}">${esc(t)}</option>`).join('');
    s.value = value;
    s.onchange = () => { set(s.value); s.blur(); };
    return s;
  };
  const put = (key) => (v) => { saveSet({ [key]: v }); renderSettings(); };
  const small = (k, run) => button(tr(k), run, { cls: 'btn small' });

  head('set.save');
  const name = document.createElement('input');
  Object.assign(name, { type: 'text', value: SET.fileNamePattern, spellcheck: false });
  const preview = () => tr('set.pattern.preview', { name: `${TB.settings.fileName(name.value, { name: projectName() || tr('set.pattern.sample'), format: SET.export.format })}.${SET.export.format}` });
  const nameRow = row(tr('set.pattern'), preview(), name);
  name.oninput = () => { saveSet({ fileNamePattern: name.value }); nameRow.querySelector('small').textContent = preview(); };
  const tokens = ['name', 'n', 'date', 'time', 'format'].map((k) => button(tr(`tok.${k}`), () => {
    const i = name.selectionStart ?? name.value.length;
    name.setRangeText(`{${k}}`, i, name.selectionEnd ?? i, 'end');
    name.oninput();
    name.focus();
  }, { cls: 'btn small', tip: `{${k}}` }));
  row(tr('set.pattern.tokens'), '', ...tokens);
  row(tr('set.loc'), SET.saveLocation === 'folder' ? SET.saveFolder || tr('set.noFolder') : '',
    ...(SET.saveLocation === 'folder' ? [small('save.change', async () => { const p = await api.pickFolder(); if (p) put('saveFolder')(p); })] : []),
    pick(SET.saveLocation, [['source', tr('set.loc.source')], ['folder', tr('set.loc.folder')]], put('saveLocation')));
  row(tr('set.after'), '', pick(SET.afterExport, [['notify', tr('set.after.notify')], ['reveal', tr('save.reveal')]], put('afterExport')));

  head('set.edit');
  row(tr('set.nudge'), tr('set.nudge.desc'), pick(SET.nudge, [0.01, 0.05, 0.1, 0.5, 1].map((v) => [v, `${v} ${tr('unit.sec')}`]), (v) => put('nudge')(Number(v))));
  row(tr('set.wheel'), tr('set.wheel.desc'), pick(SET.wheel, [['zoom', tr('set.wheel.zoom')], ['scroll', tr('set.wheel.scroll')]], put('wheel')));

  head('set.rec');
  row(tr('set.recFolder'), api.recFolder(),
    small('save.change', async () => { const p = await api.pickFolder(); if (p) put('recFolder')(p); }),
    small('set.openFolder', async () => { await TB.host.fs.mkdir(api.recFolder()); api.openPath(api.recFolder()); }));

  head('set.shell');
  shellRows(row);

  head('set.lang');
  row(tr('set.lang'), tr('set.lang.desc'), pick(LANG.list.some((l) => l.code === LANG.pref) ? LANG.pref : 'auto',
    [['auto', tr('set.lang.auto')], ...LANG.list.map((l) => [l.code, `${l.name}${l.user ? ` (${l.code}.json)` : ''}`])], async (v) => applyLang(await api.i18nSet(v))));
  row(tr('set.langFiles'), tr('set.langFiles.desc'),
    small('set.openFolder', () => api.i18nOpenFolder()),
    small('set.reload', async () => { applyLang(await api.i18nReload()); toast(tr('set.reloaded'), 'success'); }));

  head('set.keys');
  page.append(keyTable(KEYS.map(([k, t]) => [k, tr(`key.${t}`)])));

  head('set.about');
  const e = TB.host.env;
  row(`Audly ${e.version}`, `WebView2 ${e.webview} · FFmpeg ${ffVersion || '…'}\n${tr('set.author')}`, small('set.homepage', () => api.openUrl('https://github.com/onliys')));
  row(tr('set.data'), e.userData, small('set.openFolder', () => api.openPath(e.userData)));
  row(tr('set.reset'), tr('set.reset.desc'), small('set.reset.btn', () => { SET = TB.settings.reset(); applyVolume(); renderSettings(); toast(tr('set.reset.done'), 'success'); }));
  page.scrollTop = at;
}

// ---------- 탐색기 메뉴 ----------
function shellRows(row) {
  const s = shellState;
  const run = (fn, ok) => async () => {
    for (const x of $('setPage').querySelectorAll('.shell')) x.disabled = true;
    try { await fn(); toast(tr(ok), 'success'); } catch (e) { toast(tr('set.shell.fail', { msg: api.cleanErr(e) }), 'error'); }
    await readShell();
  };
  const on = document.createElement('input');
  Object.assign(on, { type: 'checkbox', checked: !!s?.enabled, disabled: !s, className: 'shell' });
  on.onchange = run(async () => { const v = on.checked; await (v ? TB.shellMenu.enable() : TB.shellMenu.disable()); saveSet({ shellMenu: v }); }, on.checked ? 'set.shell.off' : 'set.shell.on');
  row(tr('set.shell.menu'), tr('set.shell.menu.desc'), on);
  if (!s?.enabled || !s.supported) return;
  if (s.modern) row(tr('set.shell.modern'), tr('set.shell.modern.done'));
  else row(tr('set.shell.modern'), tr('set.shell.modern.desc'), button(tr('set.shell.modern.btn'), run(() => TB.shellMenu.enableModern(), 'set.shell.modern.ok'), { cls: 'btn small shell' }));
}
async function readShell() {
  shellState = await TB.shellMenu.status().catch(() => null);
  renderSettings();
}

// ---------- 언어 ----------
function applyLang(st) {
  LANG = st;
  L = st.dict || {};
  applyI18n();
  renderAll();
}

'use strict';
// 번역 검사: 화면에서 쓰는 키가 ko/en에 모두 있는지, 두 언어의 키와 {자리표시}가 같은지
const { test } = require('node:test');
const assert = require('node:assert');
const fs = require('fs');
const path = require('path');

const root = path.join(__dirname, '..');
const read = (p) => fs.readFileSync(path.join(root, p), 'utf8');
const ko = JSON.parse(read('locales/ko.json'));
const en = JSON.parse(read('locales/en.json'));

function sources() {
  const out = [];
  for (const d of ['src/app', 'src/backend']) for (const f of fs.readdirSync(path.join(root, d))) out.push(read(`${d}/${f}`));
  return out;
}

test('두 언어의 키와 자리표시가 같다', () => {
  assert.deepStrictEqual(Object.keys(ko).sort(), Object.keys(en).sort());
  const vars = (s) => [...new Set(s.match(/\{\w+\}/g) || [])].sort().join();
  for (const k of Object.keys(ko)) assert.strictEqual(vars(ko[k]), vars(en[k]), k);
});

test('쓰이는 키가 모두 있고, 안 쓰는 키는 없다', () => {
  const used = new Set(['_name']);
  for (const m of read('src/index.html').matchAll(/data-i18n(?:-title)?="([^"]+)"/g)) used.add(m[1]);
  // 'a.b' 꼴의 글자 중 tr(...), small('...'), head('...')처럼 키로 쓰이는 것
  const all = sources().join('\n');
  for (const m of all.matchAll(/\b(?:tr|t|small|head|run)\((?:[^()'`]*[?,(]\s*)*'([a-z]\w*(?:\.\w+)*)'/g)) if (m[1] in ko || m[1].includes('.')) used.add(m[1]);
  for (const m of all.matchAll(/'([a-z]+(?:\.\w+)+)'/g)) if (m[1] in ko) used.add(m[1]);
  // 이름을 조립해서 쓰는 키
  const { FX, FX_CATS, PRESETS } = new Function(`${read('src/app/fx.js')}; return { FX, FX_CATS, PRESETS };`)();
  for (const c of FX_CATS) used.add(`cat.${c}`);
  for (const p of PRESETS) used.add(`pre.${p.id}`);
  for (const [t, d] of Object.entries(FX)) {
    used.add(`fx.${t}`); used.add(`fx.${t}.desc`);
    if (`fx.${t}.note` in ko) used.add(`fx.${t}.note`);
    for (const [k, v] of Object.entries(d.p)) {
      if (!(`fx.${t}.${k}` in ko)) used.add(`p.${k}`);
      for (const o of v[4]?.opts || []) used.add(`opt.${o}`);
    }
  }
  for (const m of read('src/app/settings-ui.js').match(/const KEYS = \[[\s\S]*?\];/)[0].matchAll(/, '(\w+)'\]/g)) used.add(`key.${m[1]}`);
  // 이름의 앞부분만 코드에 적힌 키: tr(`base.${k}`) 등
  const made = {
    base: ['gain', 'fadeIn', 'fadeOut', 'speed', 'pitch', 'low'], fade: ['sine', 'linear', 'exp', 'log', 's', 'studio'],
    tool: ['smear', 'slide', 'repeat', 'repair'].flatMap((t) => [t, `${t}.desc`]), cat: ['tool'], sil: ['thr', 'min', 'pad'], tok: ['name', 'n', 'date', 'time', 'format'],
    'save.what': ['one', 'file', 'clip'], save: ['loopMs', 'varyN', 'varyPitch', 'varyGain'], norm: ['off', 'm14', 'm16', 'm23', 'm30', 'peak'],
    pre: ['video', 'game'], rec: ['program.desc', 'speaker.desc', 'mic.desc'],
  };
  for (const [a, l] of Object.entries(made)) for (const b of l) used.add(`${a}.${b}`);
  for (const k of Object.keys(ko)) if (/^fx\.\w+\.\w+$/.test(k) && k.split('.')[1] in FX && k.split('.')[2] in FX[k.split('.')[1]].p) used.add(k);
  assert.deepStrictEqual([...used].filter((k) => !(k in ko)), [], '없는 키');
  assert.deepStrictEqual(Object.keys(ko).filter((k) => !used.has(k)), [], '안 쓰는 키');
});

test('스크립트를 한 범위에 모아도 이름이 겹치지 않는다', () => {
  const files = [...read('src/index.html').matchAll(/<script src="([^"]+)"/g)].map((m) => m[1]);
  assert.deepStrictEqual(files.filter((f) => f.startsWith('app/')).sort(), fs.readdirSync(path.join(root, 'src/app')).map((f) => `app/${f}`).sort());
  new Function(files.map((f) => read(`src/${f}`).replace(/^'use strict';/, '')).join('\n;\n'));
});

test('자바스크립트가 찾는 요소가 화면에 있다', () => {
  const html = read('src/index.html');
  const ids = new Set([...html.matchAll(/\bid="([^"]+)"/g)].map((m) => m[1]));
  const code = sources().join('\n');
  for (const m of code.matchAll(/id="(\w+)"/g)) ids.add(m[1]);
  const missing = [...new Set([...code.matchAll(/(?:\$|setSeg|bindSeg)\('(\w+)'/g)].map((m) => m[1]))].filter((x) => !ids.has(x));
  assert.deepStrictEqual(missing, []);
});

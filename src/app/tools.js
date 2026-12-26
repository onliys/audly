'use strict';
// 도구: 소리의 길이나 파형을 한 번 바꾸는 것들 (효과처럼 켜고 끄지 않고, 되돌리기로 되돌림)

/** 값 몇 개를 정하고 단추를 누르는 작은 창. rows: [이름, sliderRow 설정] */
function askValues(anchor, name, note, rows, run) {
  openPopover(anchor, (p) => {
    const v = {};
    p.append(heading(tr(name)), text(tr(note)));
    for (const [k, label, o] of rows) {
      v[k] = o.def;
      p.append(sliderRow({ label: tr(label), value: o.def, onInput: (x) => { v[k] = x; }, ...o }));
    }
    const go = button(tr('tool.apply'), async () => { go.disabled = true; try { await run(v); closePopover(); } finally { go.disabled = false; } }, { cls: 'btn primary' });
    p.append(go);
  });
}

// ---------- 아주 길게 늘이기 ----------
function openSmear(anchor) {
  askValues(anchor, 'tool.smear', 'tool.smear.note', [['x', 'tool.smear.x', { min: 2, max: 100, def: 8, step: 0.5, log: 1, unit: tr('unit.speed') }]], ({ x }) => {
    change((P) => each(P, (c) => { Object.assign(c.base, { smear: true, keep: true, speed: 1 / x }); }));
  });
}

// ---------- 점점 빠르게 · 느리게 ----------
function openSlide(anchor) {
  const speed = { min: 0.25, max: 4, def: 1, step: 0.01, log: 1, mid: 1, unit: tr('unit.speed') };
  const semi = { min: -24, max: 24, def: 0, step: 0.5, unit: tr('unit.semi') };
  askValues(anchor, 'tool.slide', 'tool.slide.note', [
    ['v0', 'tool.slide.v0', speed], ['v1', 'tool.slide.v1', speed], ['p0', 'tool.slide.p0', semi], ['p1', 'tool.slide.p1', semi],
  ], runSlide);
}
/** 고른 조각마다 바뀐 소리를 새로 만들어 바꿔 끼움 */
async function runSlide({ v0, v1, p0, p1 }) {
  commitLive();
  const was = JSON.stringify(PJ.P);
  const P = JSON.parse(was);
  const list = targets(P);
  try {
    for (const c of list) {
      const s = PJ.src.get(c.src);
      const out = api.tempFile('wav');
      await TB.host.invoke('audio_slide', { clip: runSpec([c], s, true), speed: [v0, v1], semi: [p0, p1], out });
      const n = await loadSource(out, 0);
      Object.assign(n, { name: s.name, home: homeOf(s), temp: true });
      resize(findClip(P, c.id).track, c, () => {
        Object.assign(c, { src: n.id, a: 0, b: n.duration, fix: [] });
        Object.assign(c.base, { speed: 1, pitch: 0, keep: true, reverse: false, smear: false });
      });
    }
  } catch (e) {
    const m = api.cleanErr(e);
    toast(m === 'TOO_LONG' ? tr('tool.slide.long') : m, 'error');
    return;
  }
  if (JSON.stringify(PJ.P) !== was || !list.length) return; // 만드는 동안 다른 편집을 함
  change(() => { PJ.P = P; });
  select(list.map((c) => c.id));
}

// ---------- 여러 번 반복 ----------
function openRepeat(anchor) {
  askValues(anchor, 'tool.repeat', 'tool.repeat.note', [['n', 'tool.repeat.n', { min: 1, max: 50, def: 3, unit: tr('tool.repeat.unit') }]], ({ n }) => {
    const ids = [];
    change((P) => {
      const l = targets(P);
      for (const t of P.tracks) {
        const own = sorted(t).filter((c) => l.includes(c));
        if (!own.length) continue;
        const more = Array.from({ length: n }, () => own.map((c) => copyClip(c))).flat();
        insertClips(P, more, own[own.length - 1].id, true);
        ids.push(...own.map((c) => c.id), ...more.map((c) => c.id));
      }
    });
    select(ids);
  });
}

// ---------- 튀는 곳 고치기 ----------
const REPAIR_MAX = 0.05;
/** 고른 아주 짧은 구간을 앞뒤 소리에 이어지게 다시 만듦 */
function doRepair() {
  const r = PJ.range;
  if (!r || r.b - r.a > REPAIR_MAX) { toast(tr('tool.repair.how')); return; }
  change((P) => {
    for (const i of rangeTracks(P)) {
      for (const c of P.tracks[i].clips) {
        const [a, b] = [Math.max(r.a, c.start), Math.min(r.b, clipEnd(c))];
        if (b - a <= 0) continue;
        const [x, y] = [toSrc(c, a), toSrc(c, b)];
        c.fix = [...(c.fix || []), [Math.min(x, y), Math.max(x, y)]];
      }
    }
  });
  toast(tr('tool.repair.done'), 'success');
}

/** 효과 추가 창에 함께 보이는 도구들 */
const TOOLS = { smear: openSmear, slide: openSlide, repeat: openRepeat, repair: doRepair };

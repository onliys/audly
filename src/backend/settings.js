'use strict';
// 앱 설정 (userData/settings.json)
(() => {
  const { path, fs } = TB.host;

  const DEFAULTS = {
    v: 2, // 설정 구조 버전
    // 저장 창의 값 (마지막으로 쓴 값이 그대로 남음)
    export: {
      what: 'one', // one: 한 파일로 | file: 파일마다 따로 | clip: 클립마다 따로
      format: 'mp3', // mp3 | wav | ogg | m4a | flac | opus
      kbps: '192',
      bits: '16', // 16 | 24 | 32f (wav), 16 | 24 (flac)
      rate: '', // '' = 원본
      ch: '', // '' = 원본, 1, 2
      norm: 'off', // off | m14 | m16 | m23 | m30 | peak
      loop: false, // 끝과 처음이 이어지게
      loopMs: 50,
      vary: false, // 게임용 변형
      varyN: 5,
      varyPitch: 1, // ± 반음
      varyGain: 1.5, // ± dB
    },
    saveLocation: 'source', // source: 원본과 같은 폴더 | folder
    saveFolder: '',
    fileNamePattern: '{name}',
    afterExport: 'notify', // notify | reveal

    // 재생 · 편집
    volume: 100, // 듣는 음량 (저장에는 영향 없음)
    nudge: 0.1, // ← → 이동 간격(초)
    wheel: 'zoom', // 마우스 휠: zoom | scroll
    silence: { thr: -45, min: 0.3, pad: 0.05 },

    // 녹음
    rec: { source: 'speaker', speaker: '', mic: '' }, // source: program | speaker | mic
    recFolder: '', // '' = 음악\Audly

    presets: [], // 내 프리셋 [{ name, fx, base }]
    language: 'auto', // auto | ko | en | 사용자 번역 파일 코드
    shellMenu: null, // null = 아직 정하지 않음
  };

  let file = null;
  let cache = null;

  function merge(base, over) {
    const out = { ...base };
    for (const k of Object.keys(over || {})) {
      if (base[k] && typeof base[k] === 'object' && !Array.isArray(base[k])) out[k] = merge(base[k], over[k]);
      else if (k in base) out[k] = over[k];
    }
    return out;
  }

  /** 1.0에서 쓰던 설정 옮기기 */
  function migrate(raw) {
    if (raw.v >= 2) return raw;
    const r = { ...raw, v: 2 };
    if (r.fileNamePattern === '{name}_edit') r.fileNamePattern = '{name}'; // 예전 기본값
    if (r.rec) r.rec = { source: r.rec.source === 'mic' ? 'mic' : 'speaker', speaker: r.rec.system || '', mic: r.rec.mic || '' };
    if (Array.isArray(r.presets)) {
      r.presets = r.presets.map((p) => { // 음량 맞춤 · 반복은 이제 프리셋이 아니라 따로 고름
        const { norm, normTarget, loop, loopMs, tail, ...base } = p.base || {};
        return { ...p, base };
      });
    }
    return r;
  }

  async function init(userDataDir) {
    file = path.join(userDataDir, 'settings.json');
    let raw = {};
    try { raw = JSON.parse(await fs.readText(file)); } catch { /* 처음 실행 */ }
    cache = merge(DEFAULTS, migrate(raw && typeof raw === 'object' ? raw : {}));
    if (!Array.isArray(cache.presets)) cache.presets = [];
    return cache;
  }

  const get = () => cache;

  // 쓰기는 순서대로, 슬라이더처럼 연달아 바뀔 때는 모아서
  let writing = Promise.resolve();
  let timer = null;
  function write() {
    clearTimeout(timer);
    timer = null;
    const text = JSON.stringify(cache, null, 2);
    writing = writing.then(() => fs.writeText(file, text)).catch(() => {});
    return writing;
  }
  function set(patch) {
    cache = merge(cache, patch);
    if (!timer) timer = setTimeout(write, 150);
    return cache;
  }

  function reset() {
    // 탐색기 메뉴 상태, 언어, 내 프리셋은 초기화해도 그대로
    const { shellMenu, language, presets } = cache;
    cache = merge(DEFAULTS, { shellMenu, language, presets });
    write();
    return cache;
  }

  /** 파일 이름 규칙 적용: {name} {date} {time} {n} {format} */
  function fileName(pattern, { name, format, n = 1 }) {
    const d = new Date();
    const p2 = (v) => String(v).padStart(2, '0');
    const out = String(pattern || '{name}')
      .replace(/\{name\}/g, () => name)
      .replace(/\{date\}/g, `${d.getFullYear()}-${p2(d.getMonth() + 1)}-${p2(d.getDate())}`)
      .replace(/\{time\}/g, `${p2(d.getHours())}${p2(d.getMinutes())}${p2(d.getSeconds())}`)
      .replace(/\{n\}/g, p2(n))
      .replace(/\{format\}/g, format);
    return cleanName(out) || 'audio';
  }
  const cleanName = (s) => String(s).replace(/[<>:"/\\|?*\x00-\x1f]/g, '_').replace(/[. ]+$/, '').trim();

  TB.settings = { DEFAULTS, init, get, set, reset, fileName, cleanName, migrate, flush: () => write() };
})();

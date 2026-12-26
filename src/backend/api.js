'use strict';
// 시작 준비(설정·번역·임시 폴더) + 화면이 쓰는 기능 모음 → TB.api
(() => {
  const T = window.__TAURI__;
  const H = TB.host;
  const { path, fs, invoke } = H;
  const { settings, shellMenu, i18n } = TB;
  const { t } = i18n;

  // ---------- 이벤트 ----------
  const listeners = {};
  const on = (ch, cb) => { (listeners[ch] ||= new Set()).add(cb); };
  const send = (ch, ...a) => { for (const cb of listeners[ch] || []) { try { cb(...a); } catch (e) { console.error(e); } } };
  T.event.listen('open-files', () => send('pending-files'));
  T.event.listen('rec-level', (e) => send('rec-level', e.payload));

  const cleanErr = (e) => String((e && e.message) || e);

  // ---------- 시작 ----------
  let tmpDir = null;
  const boot = (async () => {
    await H.init();
    await settings.init(H.env.userData);
    await i18n.init({ userData: H.env.userData, resourceDir: H.env.resourceDir, locale: H.env.locale, pref: settings.get().language });
    const root = path.join(H.env.tmpdir, 'audly');
    if (!H.env.task) await fs.rm(root); // 지난번에 남은 임시 파일
    tmpDir = path.join(root, String(H.env.pid));
    await fs.mkdir(tmpDir);
  })();

  boot.then(async () => {
    if (H.env.task) { // 설치 프로그램이 부른 작업: 창 없이 우클릭 메뉴를 등록/해제하고 종료
      const add = H.env.task === 'register-shell';
      try { await (add ? shellMenu.enable() : shellMenu.disable()); settings.set({ shellMenu: add }); } catch (e) { console.error(e); }
      await settings.flush();
      await invoke('app_exit');
      return;
    }
    // 빌드된 exe: 우클릭 메뉴를 기본으로 등록하고, exe 위치가 바뀌었으면 갱신
    if (!H.env.packaged || settings.get().shellMenu === false) return;
    try {
      if (!(await shellMenu.status()).current) await shellMenu.enable();
      if (settings.get().shellMenu !== true) settings.set({ shellMenu: true });
    } catch { /* ignore */ }
  });

  // ---------- 작업(취소 가능) ----------
  let jobSeq = 0;
  function job(cmd, args, onProgress) {
    const id = ++jobSeq;
    const ch = new T.core.Channel();
    if (onProgress) ch.onmessage = onProgress;
    const p = invoke(cmd, { id, ...args, onProgress: ch }).catch((e) => {
      const m = cleanErr(e);
      throw Object.assign(new Error(m), { canceled: m === 'CANCELED' });
    });
    p.cancel = () => invoke('job_cancel', { id });
    return p;
  }

  let pcmSeq = 0;
  /** 파일을 PCM으로 풀고 정보·파형을 받음 → { ...정보, pcm, duration, peaks } */
  function decode(file, { track = 0, rate = null } = {}, onProgress) {
    const out = path.join(tmpDir, `${++pcmSeq}.pcm`);
    const p = job('audio_decode', { path: file, track, rate, out }, onProgress);
    const r = p.then((buf) => {
      const n = new DataView(buf).getUint32(0, true);
      const info = JSON.parse(new TextDecoder().decode(new Uint8Array(buf, 4, n)));
      const at = 4 + n + ((4 + n) % 2);
      return { ...info, track, pcm: out, duration: info.frames / info.rate, peaks: new Int16Array(buf, at) };
    });
    r.cancel = p.cancel;
    return r;
  }

  async function uniquePath(p, taken) {
    const dir = path.dirname(p);
    const ext = path.extname(p);
    const base = path.basename(p, ext);
    for (let n = 1; ; n++) {
      const q = n === 1 ? p : path.join(dir, `${base} (${n})${ext}`);
      if (!(taken && taken.has(q.toLowerCase())) && !(await fs.exists(q))) { taken?.add(q.toLowerCase()); return q; }
    }
  }

  const i18nState = () => ({ lang: i18n.current(), pref: settings.get().language, dict: i18n.getDict(), list: i18n.list() });

  TB.api = {
    on,
    job,
    decode,
    uniquePath,
    cleanErr,
    tempFile: (ext) => path.join(tmpDir, `${++pcmSeq}.${ext}`),
    pcmRead: (pcm, ch, start, frames) => invoke('pcm_read', { path: pcm, ch, start, frames }).then((b) => new Float32Array(b)),
    takeFiles: () => invoke('take_files'),
    expand: (paths) => invoke('expand_paths', { paths }),
    openDialog: () => invoke('dlg_open', {
      title: t('dlg.open'),
      filters: [
        { name: t('dlg.media'), extensions: [...shellMenu.AUDIO_EXTS, ...shellMenu.VIDEO_EXTS] },
        { name: t('dlg.allFiles'), extensions: ['*'] },
      ],
    }),
    pickFolder: (dir = null, title = t('dlg.folder')) => invoke('dlg_folder', { title, dir }),
    /** Windows 저장 창 → 고른 경로 (취소하면 null). formats: 앞의 것이 처음 골라진 형식 */
    saveDialog: (dir, name, formats) => invoke('dlg_save', { dir, name, filters: formats.map((f) => ({ name: `${f.toUpperCase()} (*.${f})`, extensions: [f] })) }),
    confirm: (text, ok) => invoke('dlg_confirm', { text, ok, cancel: t('cancel') }),
    reveal: (p) => invoke('reveal', { path: p }),
    openPath: (p) => invoke('open_path', { path: p }),
    openUrl: (url) => invoke('open_url', { url }),
    recFolder: () => settings.get().recFolder || path.join(H.env.music, 'Audly'),
    async ffmpegVersion() {
      const r = await H.exec('ffmpeg', ['-version']);
      return (r.ok && (/ffmpeg version ([\d.]+)/.exec(r.stdout) || [])[1]) || '?';
    },
    i18nGet: i18nState,
    async i18nSet(pref) {
      settings.set({ language: pref });
      await i18n.setLang(pref);
      if (H.env.packaged) shellMenu.relabel().catch(() => {}); // 탐색기 메뉴 이름도 새 언어로
      return i18nState();
    },
    async i18nReload() { await i18n.setLang(settings.get().language); return i18nState(); },
    async i18nOpenFolder() { return invoke('open_path', { path: await i18n.prepareUserDir() }); },
  };
  TB.ready = boot;
  TB.send = send;
})();

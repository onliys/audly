'use strict';
// 재생: Rust 엔진이 만든 소리를 작은 조각으로 받아 이어 붙여 재생.
// 내보내기와 같은 엔진이라 들리는 그대로 저장되고, 재생 중에 값을 바꾸면 바로 반영됨
const Player = (() => {
  const invoke = TB.host.invoke;
  let ctx = null;
  let master = null;
  let an = [];
  let cur = null;
  let seq = 0;
  let muted = false;
  const cbs = { state: () => {}, error: () => {} };

  function ensureCtx(rate) {
    if (ctx && ctx.sampleRate === rate && ctx.state !== 'closed') { ctx.resume(); return; }
    ctx?.close();
    ctx = new AudioContext({ sampleRate: rate, latencyHint: 'interactive' });
    master = ctx.createGain();
    const sp = ctx.createChannelSplitter(2);
    an = [0, 1].map((i) => { const a = ctx.createAnalyser(); a.fftSize = 1024; sp.connect(a, i); return a; });
    master.connect(sp);
    master.connect(ctx.destination);
    applyVolume();
    ctx.resume();
  }
  function applyVolume() {
    if (master) master.gain.value = muted ? 0 : (SET.volume / 100) ** 2;
  }

  const specRate = (spec) => (spec.kind === 'mix' ? spec.rate : spec.clip.rate);

  /** spec을 start초(결과 기준)부터 재생. tag: 무엇을 재생 중인지 구분용 */
  async function play(spec, start, { repeat = false, tag = null } = {}) {
    stop(true);
    const rate = specRate(spec);
    const S = { id: ++seq, tag, rate, start, repeat, next: 0, marks: [], nodes: new Set(), eof: false, total: 0, opened: false };
    cur = S;
    ensureCtx(rate);
    cbs.state(true);
    try {
      const total = await invoke('preview_open', { id: S.id, spec, start: Math.round(start * rate), repeat });
      if (cur !== S) { invoke('preview_close', { id: S.id }); return; }
      S.total = total / rate;
      S.opened = true;
      S.gain = ctx.createGain();
      S.gain.connect(master);
      await pump(S);
    } catch (e) {
      if (cur === S) { stop(); cbs.error(api.cleanErr(e)); }
    }
  }

  async function pump(S) {
    if (S.pumping) return;
    S.pumping = true;
    clearTimeout(S.timer);
    try {
      while (cur === S && !S.eof) {
        // 창이 가려지면 타이머가 느려지므로 넉넉히 미리 받아 둠
        if (S.next && S.next - ctx.currentTime > (document.hidden ? 3 : 0.2)) break;
        const n = Math.round(S.rate * (document.hidden ? 0.5 : 0.045));
        const buf = await invoke('preview_pull', { id: S.id, frames: n });
        if (cur !== S) return;
        // [이 조각의 위치(샘플) f64][f32 스테레오…]. 반복 재생에서는 끝에서 짧게 끊겨 올 수 있음
        const at = new Float64Array(buf, 0, 1)[0];
        const f = new Float32Array(buf, 8);
        const got = f.length / 2;
        if (!got || (got < n && !S.repeat)) S.eof = true;
        if (!got) break;
        const ab = ctx.createBuffer(2, got, S.rate);
        const l = ab.getChannelData(0);
        const r = ab.getChannelData(1);
        for (let i = 0; i < got; i++) { l[i] = f[2 * i]; r[i] = f[2 * i + 1]; }
        const now = ctx.currentTime;
        if (S.next < now + 0.004) S.next = now + (S.next ? 0.02 : 0.03); // 처음이거나 늦었으면 조금 뒤에
        const node = ctx.createBufferSource();
        node.buffer = ab;
        node.connect(S.gain);
        node.start(S.next);
        node.onended = () => { S.nodes.delete(node); node.disconnect(); pump(S); };
        S.nodes.add(node);
        S.marks.push([S.next, at / S.rate]);
        S.next += got / S.rate;
      }
    } catch (e) {
      if (cur === S) { stop(); cbs.error(api.cleanErr(e)); }
    } finally { S.pumping = false; }
    if (cur !== S) return;
    if (S.eof && ctx.currentTime >= S.next - 0.005) { finish(S); return; }
    S.timer = setTimeout(() => pump(S), S.eof ? Math.max(10, (S.next - ctx.currentTime) * 1000) : 30);
  }

  function finish(S) {
    stop();
    cbs.ended?.(S.tag);
  }

  function stop(quiet) {
    const S = cur;
    if (!S) return;
    cur = null;
    clearTimeout(S.timer);
    if (S.gain) {
      S.gain.gain.setTargetAtTime(0, ctx.currentTime, 0.004); // 뚝 끊기는 소리 방지
      const nodes = [...S.nodes];
      setTimeout(() => { for (const n of nodes) { try { n.onended = null; n.stop(); n.disconnect(); } catch { /* 이미 끝남 */ } } S.gain.disconnect(); }, 40);
    }
    if (S.opened) invoke('preview_close', { id: S.id });
    if (!quiet) cbs.state(false);
  }

  /** 재생 중 설정 변경. 이어서 재생할 수 없으면 onRestart() */
  async function update(spec, onRestart) {
    const S = cur;
    if (!S) return;
    if (S.updating || !S.opened) { S.pending = [spec, onRestart]; if (!S.opened) setTimeout(() => flush(S), 60); return; }
    S.updating = true;
    try {
      const total = await invoke('preview_update', { id: S.id, spec });
      if (cur !== S) return;
      if (total == null) { if (!S.pending) { onRestart(); return; } } else S.total = total / S.rate;
    } catch (e) {
      if (cur === S) { stop(); cbs.error(api.cleanErr(e)); }
      return;
    } finally { S.updating = false; }
    flush(S);
  }
  function flush(S) {
    if (cur !== S || !S.pending) return;
    if (S.updating || !S.opened) { setTimeout(() => flush(S), 60); return; }
    const p = S.pending;
    S.pending = null;
    update(...p);
  }

  /** 지금 들리는 위치(결과 기준 초) */
  function pos() {
    const S = cur;
    if (!S) return 0;
    const q = S.marks;
    if (!q.length) return S.start;
    const now = ctx.currentTime - Math.min(ctx.outputLatency || 0, 0.3);
    while (q.length > 1 && q[1][0] <= now) q.shift();
    const t = q[0][1] + Math.max(0, now - q[0][0]);
    return S.repeat && S.total > 0 ? t % S.total : Math.min(t, S.total || t);
  }

  const mbuf = new Float32Array(1024);
  /** 좌우 출력 레벨 0~1 */
  function levels() {
    if (!cur || !an.length) return [0, 0];
    return an.map((a) => { a.getFloatTimeDomainData(mbuf); let m = 0; for (const v of mbuf) m = Math.max(m, Math.abs(v)); return m; });
  }

  return {
    play, stop, update, pos, levels, applyVolume, cbs,
    get playing() { return !!cur; },
    get tag() { return cur && cur.tag; },
    get muted() { return muted; },
    toggleMute() { muted = !muted; applyVolume(); return muted; },
  };
})();

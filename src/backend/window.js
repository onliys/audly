'use strict';
// 창: 파일 끌어다 놓기, 기본 우클릭 메뉴 막기, 준비되면 표시
(() => {
  const T = window.__TAURI__;
  const win = T.window.getCurrentWindow();

  document.addEventListener('contextmenu', (e) => e.preventDefault());

  // 파일 끌어다 놓기: 웹뷰 대신 창이 경로를 알려 줌
  const at = (e) => { const p = e.payload?.position; const d = devicePixelRatio || 1; return p ? { x: p.x / d, y: p.y / d } : null; };
  T.event.listen('tauri://drag-enter', (e) => TB.send('drop-hover', at(e)));
  T.event.listen('tauri://drag-over', (e) => TB.send('drop-hover', at(e)));
  T.event.listen('tauri://drag-leave', () => TB.send('drop-hover', null));
  T.event.listen('tauri://drag-drop', (e) => {
    TB.send('drop-hover', null);
    if (e.payload?.paths?.length) TB.send('drop-files', e.payload.paths, at(e));
  });

  TB.setTitle = (s) => win.setTitle(s ? `${s} - Audly` : 'Audly').catch(() => {});

  const start = () => TB.ready.finally(() => {
    if (TB.host.env?.task) return; // 설치 프로그램이 부른 작업: 창을 띄우지 않음
    requestAnimationFrame(() => win.show());
  });
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', start, { once: true });
  else start();
})();

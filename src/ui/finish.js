// Laser Live finish layer, UI spec v5: fader fill, RGB LED meters and the
// status bar. Drawing only. Nothing here arms, lights, blacks out or opens USB.
(function () {
  'use strict';
  const $ = id => document.getElementById(id);

  // ---- Fader fill: the slot fills up to the thumb, in the slider's colour.
  function fillRange(el) {
    const min = Number(el.min || 0), max = Number(el.max || 100);
    const pct = max > min ? ((Number(el.value) - min) / (max - min)) * 100 : 0;
    const v = Math.max(0, Math.min(100, pct)).toFixed(1) + '%';
    if (el.style.getPropertyValue('--fill') !== v) el.style.setProperty('--fill', v);
  }
  const ranges = () => document.querySelectorAll('.shell input[type="range"]');
  document.addEventListener('input', e => { if (e.target.matches && e.target.matches('input[type="range"]')) fillRange(e.target); }, true);

  // ---- RGB LED meters from the Peak RGB readout (0-255).
  const SEG = 16;
  const meters = ['R', 'G', 'B'].map(c => {
    const box = $('led' + c);
    if (!box) return null;
    const segs = [];
    for (let i = 0; i < SEG; i++) {
      const s = document.createElement('i');
      if (i >= Math.round(SEG * 0.9)) s.className = 'peak';
      else if (i >= Math.round(SEG * 0.7)) s.className = 'hot';
      box.appendChild(s);
      segs.push(s);
    }
    return { src: $('lv' + c), val: $('led' + c + 'v'), segs, last: -1 };
  }).filter(Boolean);

  // ---- Status bar, from the header readouts.
  const text = id => { const el = $(id); return el ? el.textContent.trim() : ''; };
  const put = (id, v) => { const el = $(id); if (el && el.textContent !== v) el.textContent = v; };
  function tick() {
    ranges().forEach(fillRange);
    meters.forEach(m => {
      const n = Math.max(0, Math.min(255, parseInt(m.src && m.src.textContent, 10) || 0));
      if (n === m.last) return;
      m.last = n;
      const lit = Math.round((n / 255) * SEG);
      m.segs.forEach((s, i) => s.classList.toggle('on', i < lit));
      m.val.textContent = String(n);
    });
    const bar = $('statusBar');
    if (bar) {
      const wd = $('wdStat');
      const lost = LCLink.lost();
      const health = lost ? 'fault' : wd && wd.classList.contains('tripped') ? 'fault' : wd && wd.classList.contains('late') ? 'late' : 'ok';
      if (bar.dataset.health !== health) bar.dataset.health = health;
      put('sbEngine', lost ? 'Engine not answering' : health === 'fault' ? 'Watchdog fault' : health === 'late' ? 'Heartbeat late' : 'Engine running');
      put('sbState', text('statePill'));
      put('sbSrc', text('unitLine1'));
      put('sbLink', text('tLink'));
      put('sbLock', text('tLock'));
      put('sbFps', text('hudFps'));
    }
  }
  setInterval(tick, 250);
  tick();
})();

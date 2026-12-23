// Laser Live finish layer, UI spec v5: fader fill, RGB LED meters and the
// status bar. Drawing only. Nothing here arms, lights, blacks out or opens USB.
(function () {
  'use strict';
  const $ = id => document.getElementById(id);

  // ---- Fader fill: the slot fills up to the thumb, in the slider's color.
  function fillRange(el) {
    const min = Number(el.min || 0), max = Number(el.max || 100);
    const pct = max > min ? ((Number(el.value) - min) / (max - min)) * 100 : 0;
    const v = Math.max(0, Math.min(100, pct)).toFixed(1) + '%';
    if (el.style.getPropertyValue('--fill') !== v) el.style.setProperty('--fill', v);
  }
  const ranges = () => document.querySelectorAll('.shell input[type="range"]');
  document.addEventListener('input', e => { if (e.target.matches && e.target.matches('input[type="range"]')) fillRange(e.target); }, true);

  // ---- RGB LED meters (0-255): the Peak RGB readout with a cube, and the
  // brightest point of the simulated output without one.
  function peaks() {
    const s = typeof state === 'undefined' ? null : state;
    const sim = !!s && !s.allow_usb;
    put('monSub', sim ? 'Peak color, simulated output' : 'Peak color to the cube, 1 s');
    const title = $('monSub').textContent;
    if ($('ledR').parentNode.parentNode.title !== title) $('ledR').parentNode.parentNode.title = title;
    if (!sim) return meters.map(m => parseInt(m.src && m.src.textContent, 10) || 0);
    const on = s.output_state === 'laser_on' && !LCLink.lost();
    return ['r', 'g', 'b'].map(k => (on ? s.preview.reduce((a, p) => Math.max(a, p[k]), 0) : 0));
  }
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

  // ---- Status bar: the engine in words.
  const put = (id, v) => { const el = $(id); if (el && el.textContent !== v) el.textContent = v; };
  function tick() {
    ranges().forEach(fillRange);
    const now = peaks();
    meters.forEach((m, i) => {
      const n = Math.max(0, Math.min(255, now[i]));
      if (n === m.last) return;
      m.last = n;
      const lit = Math.round((n / 255) * SEG);
      m.segs.forEach((s, j) => s.classList.toggle('on', j < lit));
      m.val.textContent = String(n);
    });
    const bar = $('statusBar');
    if (bar) {
      const wd = $('wdStat');
      const lost = LCLink.lost();
      const health = lost ? 'fault' : wd && wd.classList.contains('tripped') ? 'fault' : wd && wd.classList.contains('late') ? 'late' : 'ok';
      if (bar.dataset.health !== health) bar.dataset.health = health;
      put('sbEngine', lost ? 'Engine not answering' : health === 'fault' ? 'Watchdog fault' : health === 'late' ? 'Heartbeat late' : 'Engine running');
    }
  }
  setInterval(tick, 250);
  tick();
})();

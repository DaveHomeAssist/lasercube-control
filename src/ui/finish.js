// Laser Live finish layer, UI spec v5: fader fill, master ring knob, RGB LED
// meters and the status bar. Drawing only. The knob changes the master dimmer
// through the #dimmer slider's own input and change events, so the edit goes
// through the same in-order edit queue as a slider drag. Nothing here arms,
// lights, blacks out or opens USB.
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

  // ---- Master ring knob, mirrors and drives #dimmer.
  const dim = $('dimmer');
  const knob = $('dimKnob');
  const SWEEP = 270;
  if (knob && dim) {
    const ticks = $('kTicks');
    const NT = 28;
    const tickEls = [];
    for (let i = 0; i < NT; i++) {
      const a = (-135 + (SWEEP * i) / (NT - 1)) * Math.PI / 180;
      const r1 = 60, r2 = i % 3 === 0 ? 66 : 63;
      const l = document.createElementNS('http://www.w3.org/2000/svg', 'line');
      l.setAttribute('class', 'k-tick');
      l.setAttribute('x1', (66 + r1 * Math.sin(a)).toFixed(2));
      l.setAttribute('y1', (66 - r1 * Math.cos(a)).toFixed(2));
      l.setAttribute('x2', (66 + r2 * Math.sin(a)).toFixed(2));
      l.setAttribute('y2', (66 - r2 * Math.cos(a)).toFixed(2));
      ticks.appendChild(l);
      tickEls.push(l);
    }
    let shown = null;
    const paint = () => {
      const v = Math.round(Number(dim.value));
      if (v === shown) return;
      shown = v;
      const f = v / 100;
      $('kVal').setAttribute('stroke-dasharray', (75 * f).toFixed(2) + ' 100');
      $('kPtr').setAttribute('transform', 'rotate(' + (-135 + SWEEP * f).toFixed(1) + ' 66 66)');
      $('knobVal').textContent = String(v);
      knob.setAttribute('aria-valuenow', String(v));
      knob.setAttribute('aria-valuetext', v + '%');
      tickEls.forEach((t, i) => t.classList.toggle('on', i / (NT - 1) <= f && f > 0));
    };
    const set = (v, commit) => {
      const min = Number(dim.min || 0), max = Number(dim.max || 100);
      const n = String(Math.max(min, Math.min(max, Math.round(v))));
      if (dim.value !== n) {
        dim.value = n;
        dim.dispatchEvent(new Event('input', { bubbles: true }));
      }
      if (commit) dim.dispatchEvent(new Event('change', { bubbles: true }));
      fillRange(dim);
      paint();
    };
    let drag = null;
    knob.addEventListener('pointerdown', e => {
      if (e.button !== 0) return;
      e.preventDefault();
      knob.focus();
      knob.setPointerCapture(e.pointerId);
      drag = { y: e.clientY, v: Number(dim.value) };
      // Hold off repaint from a state poll while dragging, as for the slider.
      try { dragging = 'dimmer'; } catch (_) { /* console script not loaded */ }
    });
    knob.addEventListener('pointermove', e => {
      if (!drag) return;
      set(drag.v + (drag.y - e.clientY) * 0.5, false);
    });
    const end = () => {
      if (!drag) return;
      drag = null;
      try { dragging = null; } catch (_) { /* ignore */ }
      set(Number(dim.value), true);
    };
    knob.addEventListener('pointerup', end);
    knob.addEventListener('pointercancel', end);
    knob.addEventListener('wheel', e => {
      e.preventDefault();
      set(Number(dim.value) + (e.deltaY < 0 ? 1 : -1), true);
    }, { passive: false });
    knob.addEventListener('keydown', e => {
      const step = { ArrowUp: 1, ArrowRight: 1, ArrowDown: -1, ArrowLeft: -1, PageUp: 10, PageDown: -10 }[e.key];
      if (step === undefined) return; // Space and Esc stay Blackout
      e.preventDefault();
      set(Number(dim.value) + step, true);
    });
    setInterval(paint, 200);
    paint();
  }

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

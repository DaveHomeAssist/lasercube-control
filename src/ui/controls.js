// Position pad and Move tool (T260).
//
// Layout and input only. Every edit goes through the Geometry fields and
// pushSafety(), or the Size slider's own events, so there is one path to the
// engine, one edit order, and Blind stages it like any other edit.
(function () {
  'use strict';
  const $ = id => document.getElementById(id);
  const LIMIT = 0.8; // the engine's offset range
  const clamp = (v, lo, hi) => Math.max(lo, Math.min(hi, v));
  const round2 = v => Math.round(v * 100) / 100 || 0; // no "-0"

  // ---------- Position ----------
  // The engine flips after it offsets, so on screen the offset is mirrored.
  // Everything here works in screen terms: right is right, whatever the flips.
  const sign = axis => ($('flip' + axis).checked ? -1 : 1);
  const center = () => ({ x: sign('X') * Number($('geoOffX').value) || 0, y: sign('Y') * Number($('geoOffY').value) || 0 });
  function place(x, y) {
    if (!state) return;
    const ox = String(round2(sign('X') * clamp(x, -LIMIT, LIMIT)));
    const oy = String(round2(sign('Y') * clamp(y, -LIMIT, LIMIT)));
    if ($('geoOffX').value !== ox || $('geoOffY').value !== oy) {
      $('geoOffX').value = ox;
      $('geoOffY').value = oy;
      pushSafety();
    }
    paint();
  }
  function nudge(e) {
    const d = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, 1], ArrowDown: [0, -1] }[e.key];
    if (!d) return;
    e.preventDefault();
    const step = e.shiftKey ? 0.1 : 0.01, c = center();
    place(c.x + d[0] * step, c.y + d[1] * step);
  }

  const pad = $('posPad');
  let padDrag = false;
  const padTo = e => {
    const r = pad.getBoundingClientRect();
    let x = ((e.clientX - r.left) / r.width * 2 - 1) * LIMIT;
    let y = (1 - (e.clientY - r.top) / r.height * 2) * LIMIT;
    if (Math.abs(x) < 0.04) x = 0; // easy to find the middle again
    if (Math.abs(y) < 0.04) y = 0;
    place(x, y);
  };
  pad.addEventListener('pointerdown', e => {
    if (e.button !== 0) return;
    padDrag = true;
    pad.setPointerCapture(e.pointerId);
    padTo(e);
  });
  pad.addEventListener('pointermove', e => { if (padDrag) padTo(e); });
  ['pointerup', 'pointercancel', 'lostpointercapture'].forEach(t => pad.addEventListener(t, () => { padDrag = false; }));
  pad.addEventListener('dblclick', () => place(0, 0));
  pad.addEventListener('keydown', nudge);
  $('btnCenter').addEventListener('click', () => place(0, 0));

  // ---------- Move tool on the preview ----------
  const frame = document.querySelector('.frame');
  const scope = $('scope');
  let moving = false;
  let grab = null;
  function setMove(on, focus) {
    moving = on;
    grab = null;
    $('btnMove').setAttribute('aria-pressed', String(on));
    $('moveHud').hidden = !on;
    frame.classList.toggle('moving', on);
    if (on) scope.tabIndex = 0; else scope.removeAttribute('tabindex');
    if (on && focus) scope.focus({ preventScroll: true }); // so the arrow keys nudge at once
    paint();
  }
  $('btnMove').addEventListener('click', e => setMove(!moving, e.detail > 0));
  scope.addEventListener('pointerdown', e => {
    // A keystone corner under the pointer wins (its handler ran first).
    if (!moving || e.button !== 0 || !state || ksDrag) return;
    grab = { x: e.clientX, y: e.clientY, from: center() };
    scope.setPointerCapture(e.pointerId);
    frame.classList.add('grabbing');
  });
  scope.addEventListener('pointermove', e => {
    if (!grab) return;
    const across = 2 * view.h; // field units the preview shows
    const r = scope.getBoundingClientRect();
    place(grab.from.x + (e.clientX - grab.x) / r.width * across, grab.from.y - (e.clientY - grab.y) / r.height * across);
  });
  ['pointerup', 'pointercancel', 'lostpointercapture'].forEach(t => scope.addEventListener(t, () => {
    grab = null;
    frame.classList.remove('grabbing');
  }));
  scope.addEventListener('dblclick', () => { if (moving) place(0, 0); });
  scope.addEventListener('keydown', e => { if (moving) nudge(e); });

  // Scroll sizes through the Size slider, so its rules apply here too. Small
  // trackpad steps add up instead of rounding away.
  // A burst of steps is one Size gesture: input for each, change when it stops.
  let wheelSize = null, wheelEnd = 0;
  function endWheel() {
    wheelSize = null;
    if (dragging === 'geoSize') dragging = null;
    $('geoSize').dispatchEvent(new Event('change', { bubbles: true }));
  }
  scope.addEventListener('wheel', e => {
    const size = $('geoSize');
    if (!moving || !state) return;
    e.preventDefault();
    if (wheelSize === null) { wheelSize = Number(size.value); dragging = 'geoSize'; }
    clearTimeout(wheelEnd);
    wheelEnd = setTimeout(endWheel, 400);
    const px = e.deltaY * (e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? 400 : 1);
    wheelSize = clamp(wheelSize * Math.exp(-clamp(px, -120, 120) * 0.0008), Number(size.min), Number(size.max));
    const v = String(Math.round(wheelSize));
    if (size.value === v) return;
    size.value = v;
    size.dispatchEvent(new Event('input', { bubbles: true }));
    paint();
  }, { passive: false });
  // Scrolling past a control never changes it. A browser may turn the wheel into
  // a new value (a number field that has focus, a slider in some web views), so
  // the wheel is taken here and scrolls the panel instead.
  window.addEventListener('wheel', e => {
    const el = e.target.closest && e.target.closest('input[type="range"], input[type="number"]');
    if (!el || e.ctrlKey || (el.type === 'number' && el !== document.activeElement)) return;
    e.preventDefault();
    const by = e.deltaY * (e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? innerHeight : 1);
    for (let p = el.parentElement; by && p; p = p.parentElement) {
      if (!/auto|scroll/.test(getComputedStyle(p).overflowY)) continue;
      const was = p.scrollTop;
      p.scrollTop += by;
      if (p.scrollTop !== was) return;
    }
  }, { passive: false, capture: true });
  // Steps of 15 degrees from wherever it is, past half a turn and on.
  const STEP = 15;
  function turn(dir) {
    if (!state) return;
    let v = (dir > 0 ? Math.floor(rotSeen() / STEP) + 1 : Math.ceil(rotSeen() / STEP) - 1) * STEP;
    if (Math.abs(v) > 180) v -= Math.sign(v) * 360;
    setTurn(v);
    paint();
  }
  $('btnTurnLeft').addEventListener('click', () => turn(1));
  $('btnTurnRight').addEventListener('click', () => turn(-1));
  $('btnMoveCenter').addEventListener('click', () => place(0, 0));
  $('btnMoveReset').addEventListener('click', e => { if (e.detail < 2) $('btnGeoReset').click(); paint(); });

  window.addEventListener('keydown', e => {
    if ((e.key !== 'm' && e.key !== 'M') || e.repeat || e.ctrlKey || e.metaKey || e.altKey) return;
    const pop = document.documentElement.dataset.pop;
    if ((pop && pop !== 'preview') || document.querySelector('dialog[open]')) return;
    // Out of sight, a drag later would move the live picture by surprise.
    if (LCSetup.page || LCPanels.covered || !LCPanels.visible('preview')) return;
    const at = document.activeElement;
    if (isTextEntry(at)) return;
    e.preventDefault();
    setMove(!moving, true);
  });

  // ---------- Readouts ----------
  const put = (id, v) => { if ($(id).textContent !== v) $(id).textContent = v; };
  function paint() {
    put('btnMoveReset', $('btnGeoReset').dataset.undo ? 'Undo reset' : 'Reset');
    const c = center();
    const xy = `X ${c.x.toFixed(2)} Y ${c.y.toFixed(2)}`;
    put('posRead', xy);
    $('posDot').style.left = `${(c.x / LIMIT + 1) * 50}%`;
    $('posDot').style.top = `${(1 - c.y / LIMIT) * 50}%`;
    if (!moving) return;
    const sx = $('geoScaleX').value, sy = $('geoScaleY').value;
    put('moveRead', `${sx === sy ? sx + '%' : `${sx} × ${sy}%`} ${rotSeen() ? turnText() + ' ' : ''}${xy}`);
  }
  setInterval(paint, 150);
  paint();
})();

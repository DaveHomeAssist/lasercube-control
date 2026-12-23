// Output filter tabs, position pad and Move tool (T260).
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

  // ---------- Tabs ----------
  const tabs = [...document.querySelectorAll('.dock-tab')];
  function showTab(name, focus) {
    const pick = tabs.find(t => t.dataset.dock === name) || tabs[0];
    for (const t of tabs) {
      const on = t === pick;
      t.setAttribute('aria-selected', String(on));
      t.tabIndex = on ? 0 : -1;
      const pane = $(t.getAttribute('aria-controls'));
      pane.hidden = !on;
      if (on) pane.scrollTop = 0; // always opens at its main controls
    }
    if (focus) pick.focus();
    try { localStorage.setItem('lc-dock-tab', pick.dataset.dock); } catch (e) {}
    paint();
  }
  // Same query as the stacked layout in console.css.
  const stacked = window.matchMedia('(max-width: 899px), (orientation: portrait) and (max-width: 1100px)');
  let open = false;
  function setOpen(v) { open = v; document.body.dataset.dock = v ? 'open' : 'closed'; }
  setOpen(false);
  document.querySelectorAll('.tabs .tab').forEach(t => t.addEventListener('click', () => setOpen(false)));
  tabs.forEach((t, i) => {
    t.addEventListener('click', () => {
      // On a phone an open tab takes the cue area; the same tab closes it.
      setOpen(!(open && stacked.matches && t.getAttribute('aria-selected') === 'true'));
      showTab(t.dataset.dock);
    });
    t.addEventListener('keydown', e => {
      const to = { ArrowRight: i + 1, ArrowLeft: i - 1, Home: 0, End: tabs.length - 1 }[e.key];
      if (to === undefined) return;
      e.preventDefault();
      showTab(tabs[(to + tabs.length) % tabs.length].dataset.dock, true);
    });
  });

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
  function setMove(on) {
    moving = on;
    grab = null;
    $('btnMove').setAttribute('aria-pressed', String(on));
    $('moveHud').hidden = !on;
    frame.classList.toggle('moving', on);
    if (on) scope.tabIndex = 0; else scope.removeAttribute('tabindex');
    paint();
  }
  $('btnMove').addEventListener('click', () => setMove(!moving));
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
  $('btnMoveCenter').addEventListener('click', () => place(0, 0));
  $('btnMoveReset').addEventListener('click', () => { $('btnGeoReset').click(); paint(); });

  window.addEventListener('keydown', e => {
    if ((e.key !== 'm' && e.key !== 'M') || e.repeat || e.ctrlKey || e.metaKey || e.altKey) return;
    if (document.documentElement.dataset.pop || document.body.dataset.studio === 'on' || document.querySelector('dialog[open]')) return;
    const at = document.activeElement;
    if (isTextEntry(at)) return;
    e.preventDefault();
    setMove(!moving);
  });

  // ---------- Readouts ----------
  const put = (id, v) => { if ($(id).textContent !== v) $(id).textContent = v; };
  function paint() {
    const c = center();
    const xy = `X ${c.x.toFixed(2)} Y ${c.y.toFixed(2)}`;
    put('posRead', xy);
    $('posDot').style.left = `${(c.x / LIMIT + 1) * 50}%`;
    $('posDot').style.top = `${(1 - c.y / LIMIT) * 50}%`;
    if (!moving) return;
    const sx = $('geoScaleX').value, sy = $('geoScaleY').value;
    put('moveRead', `${sx === sy ? sx + '%' : `${sx} × ${sy}%`} ${xy}`);
  }
  setInterval(paint, 150);
  let saved = null;
  try { saved = localStorage.getItem('lc-dock-tab'); } catch (e) {}
  showTab(saved || 'level');
})();

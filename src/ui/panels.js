// Panel layout (T240 to T242): resizable side panel and timeline, and pop-out.
//
// - The side panel (rack) and the timeline deck resize by dragging their edge
//   (arrow keys work too, double-click resets). Sizes stay in localStorage.
// - Either one can pop out into its own window: the same page opened with
//   #pop=side or #pop=timeline, showing that panel only.
// - The safety bar (Arm, Laser on, Disarm, Blackout) never leaves the main
//   window. Space and Esc still black out from a popped-out window.
// - A popped-out window never sends the UI heartbeat (index.html skips it), so
//   it cannot keep the output alive after the main console has gone.
(function () {
  'use strict';
  const root = document.documentElement;
  const POP = root.dataset.pop || '';
  const $ = id => document.getElementById(id);
  const store = {
    get(k) { try { return localStorage.getItem(k); } catch (e) { return null; } },
    set(k, v) { try { if (v === null) localStorage.removeItem(k); else localStorage.setItem(k, v); } catch (e) {} },
  };
  const NAMES = { side: 'Side panel', timeline: 'Timeline' };
  // Same query as the stacked layout in console.css.
  const stacked = window.matchMedia('(max-width: 899px), (orientation: portrait) and (max-width: 1100px)');
  const out = { side: false, timeline: false };
  const wins = { side: null, timeline: null };
  const native = !POP && window.ipc && typeof window.ipc.postMessage === 'function' ? window.ipc : null;
  const chan = 'BroadcastChannel' in window ? new BroadcastChannel('lc-panels') : null;
  const say = m => { if (chan) chan.postMessage(m); };
  const redraw = () => { if (typeof render === 'function' && typeof state !== 'undefined' && state) render(); };

  // ---------- Resizing ----------
  const MIN_STAGE_W = 420, MIN_STAGE_H = 200;
  const sizers = {
    side: {
      el: $('rackSizer'), key: 'lc-rack-w', prop: '--rack-w', min: 330,
      max: () => window.innerWidth - MIN_STAGE_W,
      size: () => document.querySelector('.rack').getBoundingClientRect().width,
      at: e => window.innerWidth - e.clientX, grow: 'ArrowLeft', shrink: 'ArrowRight',
    },
    timeline: {
      el: $('deckSizer'), key: 'lc-deck-h', prop: '--deck-h', min: 170,
      max: () => window.innerHeight - document.querySelector('header.status').offsetHeight - (($('statusBar') || {}).offsetHeight || 0) - MIN_STAGE_H,
      size: () => $('deck').getBoundingClientRect().height,
      at: e => $('deck').getBoundingClientRect().bottom - e.clientY, grow: 'ArrowUp', shrink: 'ArrowDown',
    },
  };
  const clamp = (z, v) => Math.round(Math.max(z.min, Math.min(z.max(), v)));
  function setSize(z, v, save) {
    const px = clamp(z, v);
    root.style.setProperty(z.prop, px + 'px');
    if (save) store.set(z.key, String(px));
    aria(z);
  }
  function resetSize(z) { root.style.removeProperty(z.prop); store.set(z.key, null); aria(z); }
  function aria(z) {
    z.el.setAttribute('aria-valuemin', String(z.min));
    z.el.setAttribute('aria-valuemax', String(Math.max(z.min, Math.round(z.max()))));
    z.el.setAttribute('aria-valuenow', String(Math.round(z.size())));
  }
  // The saved size is kept as chosen; a small window only clamps what is shown.
  function restoreSizes() {
    for (const z of Object.values(sizers)) {
      const v = parseFloat(store.get(z.key));
      if (Number.isFinite(v)) setSize(z, v, false); else aria(z);
    }
  }
  for (const z of Object.values(sizers)) {
    let grab = null;
    z.el.addEventListener('pointerdown', e => {
      if (e.button !== 0) return;
      grab = z.size() - z.at(e);
      z.el.setPointerCapture(e.pointerId);
      document.body.classList.add('sizing');
    });
    z.el.addEventListener('pointermove', e => { if (grab !== null) setSize(z, z.at(e) + grab, true); });
    const end = () => { grab = null; document.body.classList.remove('sizing'); };
    z.el.addEventListener('pointerup', end);
    z.el.addEventListener('pointercancel', end);
    z.el.addEventListener('lostpointercapture', end);
    z.el.addEventListener('dblclick', () => resetSize(z));
    z.el.addEventListener('keydown', e => {
      const step = e.shiftKey ? 64 : 16;
      if (e.key === z.grow) setSize(z, z.size() + step, true);
      else if (e.key === z.shrink) setSize(z, z.size() - step, true);
      else if (e.key === 'Home') resetSize(z);
      else return;
      e.preventDefault();
    });
  }

  // ---------- Timeline deck ----------
  // Until the operator picks, an empty timeline stays collapsed so the preview
  // gets the space; it opens once there are entries.
  let picked = store.get('lc-deck-open');
  let open = picked === '1';
  function sawEntries(n) {
    if (open || picked !== null || !n) return;
    open = true;
    layout();
  }
  function setOpen(v) { open = v; picked = v ? '1' : '0'; store.set('lc-deck-open', v ? '1' : '0'); layout(); }
  $('deckToggle').onclick = () => setOpen(!open);

  // True when the timeline lives in the deck here rather than in a rack tab.
  const deckActive = () => POP === 'timeline' || (!POP && !stacked.matches && !out.timeline);

  function layout() {
    const inDeck = POP === 'timeline' || !stacked.matches;
    const panel = $('panelTimeline');
    const host = inDeck ? $('deckBody') : document.querySelector('.rack-pane');
    if (panel.parentNode !== host) host.appendChild(panel);
    const b = document.body.dataset;
    b.deck = POP === 'timeline' ? 'pop' : out.timeline ? 'out' : open ? 'open' : 'closed';
    b.side = out.side ? 'out' : 'in';
    $('tabTimeline').hidden = POP === 'side' || (!POP && (inDeck || out.timeline));
    $('deckToggle').textContent = open ? 'Collapse' : 'Expand';
    $('deckToggle').setAttribute('aria-expanded', String(open));
    for (const [btn, name] of [[$('btnPopSide'), 'side'], [$('btnPopTimeline'), 'timeline']]) {
      const back = !!POP || out[name];
      btn.textContent = back ? 'Dock' : 'Pop out';
      btn.title = back ? `Put the ${NAMES[name].toLowerCase()} back in the main window` : `Open the ${NAMES[name].toLowerCase()} in its own window. Blackout and Disarm stay here.`;
    }
    $('deckOut').hidden = !out.timeline;
    $('sideOut').hidden = !out.side;
    restoreSizes();
    redraw();
  }

  // ---------- Pop-out ----------
  function setOut(name, v) {
    if (!(name in out) || POP || out[name] === !!v) return;
    out[name] = !!v;
    if (!v) wins[name] = null;
    layout();
  }
  // Unsaved timeline edits live in this page only, so they must not be left behind.
  const unsaved = name => name === 'timeline' && window.LCTimeline && window.LCTimeline.dirty() &&
    (window.LCTimeline.note('Save or revert the entries first, then move the timeline.', true), true);

  function popOut(name) {
    if (unsaved(name)) return;
    if (native) { native.postMessage(`pop:${name}`); return; }
    const size = name === 'side' ? 'width=460,height=860' : 'width=1200,height=460';
    const w = window.open(`${location.pathname}#pop=${name}`, `lc-pop-${name}`, `popup=yes,${size}`);
    if (!w) { $('eventMsg').textContent = 'The browser blocked the pop-out window. Allow pop-ups for this page.'; return; }
    wins[name] = w;
    setOut(name, true);
  }
  function bringBack(name) {
    if (native) { native.postMessage(`dock:${name}`); return; }
    // The window closes itself, unless it holds unsaved timeline edits.
    say({ t: 'close', name });
  }
  function closeSelf() {
    if (unsaved(POP)) return;
    if (window.ipc && window.ipc.postMessage) window.ipc.postMessage(`dock:${POP}`);
    else window.close();
  }
  $('btnPopSide').onclick = () => (POP ? closeSelf() : popOut('side'));
  $('btnPopTimeline').onclick = () => (POP ? closeSelf() : popOut('timeline'));
  $('btnDockSide').onclick = () => bringBack('side');
  $('btnDockTimeline').onclick = () => bringBack('timeline');

  if (chan) {
    chan.onmessage = ({ data: m }) => {
      if (!m) return;
      if (m.t === 'keystone') {
        // The corner handles are on the main preview; the toggle may be popped out.
        $('ksEdit').checked = !!m.on;
        redraw();
      } else if (POP) {
        if (m.t === 'who') say({ t: 'here', name: POP });
        if (m.t === 'close' && m.name === POP) closeSelf();
      } else if (!native) {
        if (m.t === 'here') setOut(m.name, true);
        if (m.t === 'bye') setOut(m.name, false);
      }
    };
    $('ksEdit').addEventListener('change', e => say({ t: 'keystone', on: e.target.checked }));
  }
  if (POP) {
    document.title = `${NAMES[POP]} · Laser Live`;
    say({ t: 'here', name: POP });
    window.addEventListener('pagehide', () => say({ t: 'bye', name: POP }));
    window.addEventListener('beforeunload', e => { if (POP === 'timeline' && window.LCTimeline.dirty()) e.preventDefault(); });
  } else {
    say({ t: 'who' }); // after a reload, find panels that are still out
    setInterval(() => { for (const n of Object.keys(wins)) if (wins[n] && wins[n].closed) setOut(n, false); }, 500);
  }
  // Follow the theme picked in the main window.
  window.addEventListener('storage', e => {
    if (e.key === 'lc-theme' && typeof applyTheme === 'function') applyTheme(e.newValue === 'light' ? 'light' : 'dark');
  });

  stacked.addEventListener('change', layout);
  window.addEventListener('resize', restoreSizes);
  window.LCPanels = { deckActive, setOut, sawEntries };
  layout();
})();

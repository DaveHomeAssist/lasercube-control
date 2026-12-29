// The menu bar, its shortcuts, the fault line in the header and each pad's menu
// (menu system spec, sections 4 and 8). Every item runs a control that is
// already in the page or opens a place. Nothing here arms, turns the laser on,
// disarms or changes the mode. Only a pad's own menu, and the cue keys once they
// are turned on, can fire a cue.
(function () {
  'use strict';
  const $ = id => document.getElementById(id);

  // ---------- A pad's menu: right-click, long press or the menu key ----------
  const grid = $('cueGrid');
  function padMenu(b, x, y) {
    const id = Number(b.dataset.pad), address = `/lasercube/cue/${id}`;
    LCMenu.open(b, [
      { id: 'fire', icon: 'bolt', label: `Fire cue ${id}`, disabled: b.classList.contains('empty'), run: () => $(`cue-${id}`).click() },
      { id: 'put', icon: 'media', label: 'Put media on this pad…', run: () => LCMedia.pickFor(id) },
      { id: 'effects', icon: 'fx', label: 'Edit effects…', disabled: b.classList.contains('empty'), run: () => LCEffects.edit(id) },
      0,
      { id: 'learn', icon: 'midi', label: 'Learn MIDI control…', run: () => LCSetup.learn({ kind: 'cue', id }) },
      { id: 'osc', icon: 'osc', label: 'Copy OSC address', run: () => LCSetup.copy(address) },
    ], { x, y });
  }
  grid.addEventListener('contextmenu', e => {
    const b = e.target.closest('[data-pad]');
    if (!b) return;
    e.preventDefault();
    if (LCMenu.owner === b) return; // the long press opened it already
    const r = b.getBoundingClientRect(), at = e.clientX || e.clientY;
    padMenu(b, at ? e.clientX : r.left + 12, at ? e.clientY : r.top + 12);
  });
  // Touch in the Mac web view sends no contextmenu, so time the press here.
  let hold = 0, held = false;
  grid.addEventListener('pointerdown', e => {
    const b = e.target.closest('[data-pad]');
    held = false;
    if (!b || e.pointerType === 'mouse') return;
    hold = setTimeout(() => { held = true; padMenu(b, e.clientX, e.clientY); }, 550);
  });
  for (const t of ['pointerup', 'pointercancel', 'pointerleave']) grid.addEventListener(t, () => clearTimeout(hold));
  grid.addEventListener('pointermove', e => { if (Math.hypot(e.movementX, e.movementY) > 6) clearTimeout(hold); });
  grid.addEventListener('click', e => { if (held) { held = false; e.stopPropagation(); e.preventDefault(); } }, true); // letting go fires nothing

  // One Tab stop for the pads. Arrows move between them and fire nothing.
  function padFocus(b) {
    padStop = Number(b.dataset.pad);
    for (const x of grid.children) x.tabIndex = x === b ? 0 : -1;
  }
  grid.addEventListener('focusin', e => { const b = e.target.closest('[data-pad]'); if (b) padFocus(b); });
  grid.addEventListener('keydown', e => {
    if (e.ctrlKey || e.metaKey || e.altKey || e.shiftKey) return;
    const all = [...grid.children], at = all.indexOf(document.activeElement);
    const wide = getComputedStyle(grid).gridTemplateColumns.split(' ').length;
    const to = { ArrowRight: at + 1, ArrowLeft: at - 1, ArrowDown: at + wide, ArrowUp: at - wide, Home: 0, End: all.length - 1 }[e.key];
    if (at < 0 || to === undefined) return;
    e.preventDefault();
    if (all[to]) all[to].focus();
  });

  // ---------- Cue keys: off until the operator turns them on ----------
  // Kept for this session only, so the app always starts with them off. Every
  // window follows the same switch.
  const POP = document.documentElement.dataset.pop;
  const S = () => (typeof state === 'undefined' ? null : state);
  const chan = 'BroadcastChannel' in window ? new BroadcastChannel('lc-keys') : null;
  const tell = m => { if (chan) chan.postMessage(m); };
  let cueKeys = false;
  function setCueKeys(on) {
    cueKeys = on;
    grid.classList.toggle('keyed', on);
    if (POP) return;
    try { sessionStorage.setItem('lc-cue-keys', on ? 'on' : 'off'); } catch (_) {}
    tell({ cueKeys: on });
  }
  function cueKey(e) {
    if (!cueKeys || e.repeat || e.shiftKey || isTextEntry(document.activeElement)) return false;
    // Not while a pad is being chosen, or while an editor or Setup has the screen.
    const s = S();
    if (!s || s.op_mode === 'burn' || LCSetup.page || LCPanels.covered || grid.classList.contains('assigning')) return false;
    const k = e.key.toLowerCase(), n = k.length === 1 ? CUE_KEYS.indexOf(k) + 1 : 0;
    const b = k === 'g' ? $('tlGo') : n ? $(`cue-${n}`) : null;
    if (!b) return false;
    b.click();
    return true;
  }

  const mac = /Mac|iPhone|iPad/.test(navigator.platform);
  if (POP) {
    if (chan) chan.onmessage = ({ data: m }) => { if (m && 'cueKeys' in m) setCueKeys(m.cueKeys); };
    tell({ ask: true });
    // The menus and editors are in the main window, so their shortcuts go there.
    window.addEventListener('keydown', e => {
      if (document.body.dataset.asking || e.altKey || e.shiftKey && e.key !== '?') return;
      if (e.metaKey || e.ctrlKey) {
        const k = e.key.toLowerCase();
        if (!'osb'.includes(k)) return;
        e.preventDefault();
        if (e.repeat) return;
        tell({ key: k });
      } else if (e.key === '?' && !isTextEntry(document.activeElement)) {
        e.preventDefault();
        if (e.repeat) return;
        tell({ key: '?' });
      } else { if (cueKey(e)) e.preventDefault(); return; }
      if (window.opener) window.opener.focus();
    });
    return;
  }
  const press = id => () => $(id).click();
  const setup = (page, then) => () => { LCSetup.open(page); if (then) then(); };
  // A panel is no use under Setup, so Setup closes first.
  const panel = id => () => { LCSetup.close(); LCPanels.front(id); };
  const mod = mac ? '⌘' : 'Ctrl ';
  const light = () => document.documentElement.dataset.avTheme === 'light';
  const phone = matchMedia('(max-width: 899px), (orientation: portrait) and (max-width: 1100px)');

  const MENUS = {
    show: () => [
      { id: 'open', icon: 'open', label: 'Open show…', note: `${mod}O`, run: () => openShow() },
      { id: 'save', icon: 'save', label: 'Save show…', note: `${mod}S`, run: saveShow },
      0,
      { id: 'log', icon: 'log', label: 'Session log', run: setup('log') },
      { id: 'export', icon: 'out', label: 'Export log…', run: press('btnLogExport') },
    ],
    media: () => [
      { id: 'browse', icon: 'media', label: 'Browse media', note: `${mod}B`, run: press('btnMediaBrowse') },
      0,
      { id: 'import', icon: 'inn', label: 'Import files…', run: press('btnMediaImport') },
      { id: 'folder', icon: 'open', label: 'Import folder…', run: press('btnMediaFolder') },
      { id: 'movie', icon: 'film', label: 'Convert a movie…', run: press('btnVideo') },
      { id: 'text', icon: 'text', label: 'Write text…', run: press('btnText') },
      { id: 'motion', icon: 'motion', label: 'Animate an SVG…', run: press('btnMotion') },
    ],
    view: () => [
      { id: 'move', label: 'Move tool', note: 'M', checked: $('btnMove').getAttribute('aria-pressed') === 'true', run: () => { LCSetup.close(); $('btnMove').click(); } },
      { id: 'cuekeys', label: 'Cue keys', note: '1 to F, G', checked: cueKeys, run: () => setCueKeys(!cueKeys) },
      { id: 'jumps', label: 'Blanked jumps', checked: $('showBlank').checked, run: press('showBlank') },
      { id: 'theme', label: 'Light theme', checked: light(), run: () => applyTheme(light() ? 'dark' : 'light') },
    ],
    layout: () => LCPanels.layouts(),
    output: () => {
      const s = S(), usb = !!s && s.allow_usb, on = usb && !!s.usb && s.usb.connected;
      return [
        { info: usb ? 'Source: LaserCube on USB. Change it in the app menu.' : 'Source: Simulator. Change it in the app menu.' },
        { id: 'connect', icon: 'plug', label: 'Connect cube', disabled: !usb || on, run: press('btnUsbConn') },
        { id: 'disconnect', icon: 'unplug', label: 'Disconnect cube', disabled: !on, run: press('btnUsbDisc') },
        { id: 'usb', icon: 'cube', label: 'Cube and USB', run: setup('usb') },
        0,
        { id: 'level', icon: 'level', label: 'Level', run: panel('level') },
        { id: 'geometry', icon: 'geo', label: 'Geometry', run: panel('geometry') },
        { id: 'zones', icon: 'zone', label: 'Zones', run: panel('zones') },
        { id: 'color', icon: 'color', label: 'Color', run: panel('color') },
        0,
        { id: 'geo-reset', icon: 'reset', label: $('btnGeoReset').dataset.undo ? 'Undo geometry reset' : 'Reset geometry', run: press('btnGeoReset') },
        { id: 'ks-reset', icon: 'reset', label: $('btnKsReset').dataset.undo ? 'Undo keystone reset' : 'Reset keystone', run: press('btnKsReset') },
      ];
    },
    inputs: () => [
      ...[['osc', 'OSC'], ['dmx', 'DMX'], ['midi', 'MIDI'], ['watch', 'Watch']].map(([id, label]) => ({ id, icon: id, label, note: LCSetup.lamp(id)[1], run: setup(id) })),
      0,
      { id: 'map', icon: 'pads', label: 'Map MIDI controls…', run: setup('midi') },
      { id: 'deck', icon: 'deck', label: 'Stream Deck buttons…', run: setup('osc') },
      { id: 'fixtures', icon: 'out', label: 'Save fixture files…', run: setup('dmx', () => document.querySelector('[data-fixture]').focus()) },
    ],
    help: () => [
      { id: 'keys', icon: 'keys', label: 'Keyboard shortcuts', note: '?', run: setup('keys') },
      { id: 'diag', icon: 'diag', label: 'Diagnostics', run: setup('diag') },
      { id: 'report', icon: 'report', label: 'Report a problem…', run: setup('reports') },
      { id: 'about', icon: 'about', label: 'About Laser Live', run: setup('about') },
    ],
  };

  // ---------- The bar: one tab stop, arrows move, Down or Enter opens ----------
  const bar = $('menubar'), tops = [...bar.children];
  function stop(b) { for (const x of tops) x.tabIndex = x === b ? 0 : -1; }
  function open(b) {
    stop(b);
    LCMenu.open(b, MENUS[b.dataset.menu](), { left: true, side: d => step(b, d, true) });
  }
  function step(b, d, opened) {
    const n = tops[(tops.indexOf(b) + d + tops.length) % tops.length];
    stop(n);
    n.focus();
    if (opened) open(n);
  }
  for (const b of tops) {
    b.addEventListener('click', () => open(b));
    // With one menu open, the pointer opens the next one.
    b.addEventListener('pointerenter', e => { if (e.pointerType === 'mouse' && LCMenu.isOpen && tops.includes(LCMenu.owner) && LCMenu.owner !== b) { b.focus(); open(b); } });
    b.addEventListener('keydown', e => {
      if (LCMenu.isOpen) return;
      if (e.key === 'ArrowDown') { e.preventDefault(); open(b); }
      const to = { ArrowRight: 1, ArrowLeft: -1 }[e.key];
      if (to) { e.preventDefault(); step(b, to, false); }
    });
  }

  // Below 900 px the bar is one button. The panels are fixed there, so it has
  // no Layout menu.
  $('btnMenu').addEventListener('click', () => {
    const b = $('btnMenu');
    const list = () => tops.filter(t => t.dataset.menu !== 'layout').map(t => ({ id: `menu:${t.dataset.menu}`, label: t.textContent, note: '›', run: () => sub(t) }));
    const sub = t => LCMenu.open(b, [{ id: 'back', label: `‹ ${t.textContent}`, run: () => LCMenu.open(b, list(), { left: true }) }, 0, ...MENUS[t.dataset.menu]()], { left: true });
    LCMenu.open(b, list(), { left: true });
  });
  phone.addEventListener('change', () => LCMenu.close());

  // ---------- Shortcuts ----------
  // In an editor, Save means the clip on screen, not the show behind it.
  function saveHere() {
    const ed = !LCSetup.page && [['motionEd', 'moSave'], ['textEd', 'txSave'], ['studio', 'vsAdd']].find(([id]) => !$(id).hidden);
    if (!ed) { saveShow(); return; }
    const b = $(ed[1]);
    if (b.getClientRects().length) b.click(); // greyed out while there is nothing to save
  }
  const browse = () => $($('mediaBrowser').hidden ? 'btnMediaBrowse' : 'mbClose').click();
  const keysPage = () => { if (LCSetup.page === 'keys') LCSetup.close(); else LCSetup.open('keys'); };
  function shortcut(k, away) {
    const run = { o: () => openShow(away), s: saveHere, b: browse, '?': keysPage }[k];
    if (!run) return false;
    if (k !== '?') LCMenu.close();
    run();
    return true;
  }
  window.addEventListener('keydown', e => {
    if (document.body.dataset.asking || e.altKey || e.shiftKey && e.key !== '?') return;
    if (e.metaKey || e.ctrlKey) {
      if (!e.repeat && e.key !== '?' && shortcut(e.key.toLowerCase())) e.preventDefault();
    } else if (e.key === '?' && !isTextEntry(document.activeElement)) {
      e.preventDefault();
      if (!e.repeat) shortcut('?');
    } else if (cueKey(e)) e.preventDefault();
  });
  if (chan) chan.onmessage = ({ data: m }) => {
    if (!m) return;
    if (m.ask) tell({ cueKeys });
    if (m.key && !document.body.dataset.asking) shortcut(m.key, true);
  };
  let kept = null;
  try { kept = sessionStorage.getItem('lc-cue-keys'); } catch (_) {}
  setCueKeys(kept === 'on');

  // ---------- The first fault, in words, with a way to its page ----------
  const has = (id, cls) => $(id).classList.contains(cls);
  function fault() {
    const s = S();
    if (!s || LCLink.lost()) return null; // the engine warning already says it
    if (has('wdCell', 'fault')) return ['Watchdog late', 'diag'];
    if (has('lockCell', 'lock-on')) return ['Hardware locked', 'usb'];
    if (has('linkCell', 'fault')) return ['No cube linked', 'usb'];
    if (has('lvErr', 'err')) return ['USB error', 'usb'];
    if (/STUCK/.test($('lvRing').textContent)) return ['Cube buffer stuck', 'usb'];
    if (has('live', 'fault')) return ['Output fault', 'diag'];
    for (const n of ['osc', 'dmx', 'midi']) {
      const [l, t] = LCSetup.lamp(n);
      if (l === 'err' || l === 'warn') return [`${n.toUpperCase()}: ${t}`, n];
    }
    return null;
  }
  const line = $('hdrFault');
  setInterval(() => {
    const f = fault();
    if (line.hidden === !!f) line.hidden = !f;
    if (!f || (line.textContent === f[0] && line.dataset.page === f[1])) return;
    line.textContent = f[0];
    line.dataset.page = f[1];
    line.title = 'Show the details';
  }, 250);
  line.onclick = () => LCSetup.open(line.dataset.page);
})();

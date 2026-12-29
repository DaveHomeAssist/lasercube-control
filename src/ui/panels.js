// Panels (menu system spec, S7 to S10): twelve panels in columns.
//
// - A column holds stacks, and a stack holds one or more panels as tabs. Drag a
//   tab, or use the panel's menu, to put a panel anywhere, in its own window,
//   or away. Layouts have names, can be saved, and undo.
// - The side panel (.rack) is the column with the output bar. The bar itself is
//   never moved, hidden or covered, and it stays in the main window.
// - A popped-out panel is this page opened with #pop=<panel>. It never sends the
//   UI heartbeat (index.html skips it), so it cannot keep the output alive after
//   the main console has gone. Space and Esc still black out from it.
// - Arranging panels never changes the output, the mode or a cue. This file
//   makes no engine call.
// - Below 900 px the panels are the phone's fixed tabs, and the layout is kept
//   for the next wide window.
(function () {
  'use strict';
  const root = document.documentElement;
  const POP = root.dataset.pop || '';
  const $ = id => document.getElementById(id);
  const el = (tag, cls) => { const e = document.createElement(tag); if (cls) e.className = cls; return e; };
  const store = {
    get(k) { try { return localStorage.getItem(k); } catch (e) { return null; } },
    set(k, v) { try { if (v === null) localStorage.removeItem(k); else localStorage.setItem(k, v); } catch (e) {} },
  };
  const clone = x => JSON.parse(JSON.stringify(x));
  // Same query as the stacked layout in console.css.
  const stacked = matchMedia('(max-width: 899px), (orientation: portrait) and (max-width: 1100px)');
  const native = !POP && window.ipc && typeof window.ipc.postMessage === 'function' ? window.ipc : null;
  const chan = 'BroadcastChannel' in window ? new BroadcastChannel('lc-panels') : null;
  const say = m => { if (chan) chan.postMessage(m); };
  const note = t => { $('eventMsg').textContent = t; if (window.LCSay) LCSay(t); };
  const redraw = () => { if (typeof render === 'function' && typeof state !== 'undefined' && state) render(); };

  // name, tab button, what it holds, first window size
  const PANELS = {
    preview: ['Preview', 'tabPreview', ['.stage'], [720, 760]],
    timeline: ['Timeline', 'tabTimeline', ['#deck'], [1200, 460]],
    cues: ['Cues', 'tabShow', ['#panelShow', '#panelBurn'], [460, 620]],
    clips: ['Clips', 'tabClips', ['#panelClips'], [460, 760]],
    effects: ['Effects', 'tabEffects', ['#panelEffects'], [460, 760]],
    master: ['Master', 'tabMaster', ['.dim-pin', '#monitorCard'], [460, 260]],
    level: ['Level', 'dockTabLevel', ['#dockLevel'], [420, 220]],
    geometry: ['Geometry', 'dockTabGeometry', ['#dockGeometry'], [420, 460]],
    zones: ['Zones', 'dockTabZones', ['#dockZones'], [460, 420]],
    color: ['Color', 'dockTabColor', ['#dockColor'], [420, 420]],
    inputs: ['Inputs', 'tabInputs', ['#panelInputs'], [620, 260]],
    log: ['Session log', 'dockTabShow', ['#dockShow'], [460, 520]],
  };
  const IDS = Object.keys(PANELS);
  const nameOf = id => (id === 'cues' && document.body.dataset.op === 'forge' ? 'Forge job' : PANELS[id][0]);

  // ---------- Layouts ----------
  const MIN_W = 210, MIN_OUT = 330, MIN_H = 72;
  const st = (h, ...tabs) => ({ h, tabs, on: tabs[0] });
  const col = (w, out, ...stacks) => ({ w, out: !!out, stacks });
  const TOOLS = ['level', 'geometry', 'zones', 'color', 'log'];
  const sideW = () => Math.round(Math.max(MIN_OUT, Math.min(innerWidth < 1440 ? innerWidth * 0.32 : 400, 400)));
  const BUILT_IN = {
    Show: () => [col(900, 0, st(500, 'preview'), st(260, 'timeline')), col(sideW(), 1, st(330, 'cues', 'clips', 'effects'), st(150, 'master'), st(172, ...TOOLS))],
    Program: () => [col(300, 0, st(420, 'clips', 'log'), st(330, 'geometry', 'zones', 'color')), col(700, 0, st(500, 'preview'), st(260, 'timeline')), col(sideW(), 1, st(420, 'cues', 'effects'), st(200, 'master', 'level'))],
    'Big preview': () => [col(1100, 0, st(700, 'preview')), col(340, 1, st(430, 'cues', 'clips', 'effects', 'timeline'), st(150, 'master'))],
    'Inputs watch': () => [col(420, 0, st(300, 'inputs'), st(400, 'log')), col(600, 0, st(480, 'preview'), st(230, 'level', 'geometry', 'zones', 'color')), col(sideW(), 1, st(400, 'cues', 'clips', 'effects'), st(150, 'master'))],
  };
  // A layout from storage may be old, edited or broken. Returns null for one
  // that cannot be used: every panel at most once, one output column.
  function sound(cols) {
    if (!Array.isArray(cols) || !cols.length || cols.length > 12) return null;
    const seen = new Set(), size = (v, d) => (Number.isFinite(v) && v > 0 ? Math.min(v, 10000) : d);
    const out = [];
    for (const c of cols) {
      if (!c || !Array.isArray(c.stacks)) return null;
      const stacks = [];
      for (const s of c.stacks) {
        if (!s || !Array.isArray(s.tabs)) return null;
        const tabs = s.tabs.filter(t => PANELS[t] && !seen.has(t) && seen.add(t));
        if (tabs.length) stacks.push({ h: size(s.h, 200), tabs, on: tabs.includes(s.on) ? s.on : tabs[0] });
      }
      if (c.out || stacks.length) out.push({ w: size(c.w, 300), out: !!c.out, stacks });
    }
    return out.filter(c => c.out).length === 1 && seen.size ? out : null;
  }

  const KEY = 'lc-layout';
  let cols = null, name = 'Show', mine = {}, locked = false;
  const undo = [];
  function load() {
    let m = null;
    try { m = JSON.parse(store.get(KEY)); } catch (e) { /* not JSON: start with Show */ }
    if (m && typeof m === 'object') {
      cols = sound(m.cols);
      if (cols) name = typeof m.name === 'string' ? m.name : '';
      // A built-in layout kept from before the effect rack gets its tab (T282).
      // One that was changed, or where Effects was hidden, has no name.
      const cues = cols && BUILT_IN[name] && !(m.mine || {})[name] && !find('effects') && find('cues');
      if (cues) cues.s.tabs.push('effects');
      locked = m.locked === true;
      for (const [n, l] of Object.entries(m.mine || {})) { const c = l && sound(l.cols); if (c) mine[n] = { cols: c, out: (l.out || []).filter(t => PANELS[t]) }; }
    }
    if (cols) return;
    cols = BUILT_IN.Show();
    name = 'Show';
    if (m) return;
    // First run after the two-panel version: its sizes carry over.
    const w = parseFloat(store.get('lc-rack-w')), h = parseFloat(store.get('lc-deck-h'));
    if (w > 0) cols[1].w = Math.max(MIN_OUT, w);
    if (h > 0) cols[0].stacks[1].h = Math.max(MIN_H, h);
  }
  const save = () => { if (!POP) store.set(KEY, JSON.stringify({ cols, name, mine, locked })); };

  // ---------- Where things are ----------
  const out = new Set();     // panels in their own window
  const wins = {};
  let max = null;            // the panel that fills the workspace
  let guest = null;          // a covered or popped-out panel, shown for one job
  let drawn = [];            // what place() put up: [{ c, e, parts: [{ s, e }] }]
  let cover = false;         // Browse, the studio, the text or the motion editor is open
  const wide = () => !!POP || !stacked.matches;
  function find(id, from = cols) {
    for (const c of from) for (const s of c.stacks) if (s.tabs.includes(id)) return { c, s, ci: from.indexOf(c), si: c.stacks.indexOf(s) };
    return null;
  }
  const outCol = from => from.find(c => c.out);

  // What is on screen now: the layout without popped-out panels, with one panel
  // filling it, or with a guest. Each part points back at the layout part it
  // draws (src), so resizing changes the real one.
  function view() {
    if (POP) return [{ w: 1, stacks: [{ h: 1, tabs: guest ? [POP, guest] : [POP], on: guest || POP }] }];
    const hide = id => out.has(id) || id === guest || (id === 'timeline' && document.body.dataset.op === 'forge');
    let v = cols.map(c => ({ src: c, w: c.w, out: c.out, stacks: c.stacks.map(s => {
      const tabs = s.tabs.filter(t => !hide(t));
      return { src: s, h: s.h, tabs, on: tabs.includes(s.on) ? s.on : tabs[0] };
    }).filter(s => s.tabs.length) })).filter(c => c.out || c.stacks.length);
    if (max && find(max, v)) {
      const side = outCol(v);
      for (const s of side.stacks) { s.tabs = s.tabs.filter(t => t !== max); if (s.on === max) s.on = s.tabs[0]; }
      side.stacks = side.stacks.filter(s => s.tabs.length);
      v = [{ w: 900, stacks: [{ h: 1, tabs: [max], on: max }] }, side];
    }
    if (guest) {
      const side = outCol(v);
      if (!side.stacks.length) side.stacks.push({ h: 300, tabs: [], on: guest });
      side.stacks[0] = Object.assign({}, side.stacks[0], { tabs: [...side.stacks[0].tabs, guest], on: guest });
    }
    return v;
  }

  // ---------- The page's own parts ----------
  const box = {};   // panel -> wrapper that holds its content
  const home = new Map();  // element -> marker at its phone place
  const tabOf = id => $(PANELS[id][1]);
  function lift(e) {
    if (!e || home.has(e)) return;
    const m = document.createComment('panel');
    e.before(m);
    home.set(e, m);
  }
  const ws = $('ws'), park = $('park');
  const side = document.querySelector('.rack');
  const sideStacks = el('div', 'stacks');
  side.querySelector('.dock').before(sideStacks);
  for (const id of IDS) {
    const p = box[id] = el('div', ['master', ...TOOLS].includes(id) ? 'pn pn-tool' : 'pn');
    p.dataset.panel = id;
    p.id = `pn-${id}`;
    p.setAttribute('role', 'tabpanel');
    p.setAttribute('aria-labelledby', PANELS[id][1]);
    for (const q of PANELS[id][2]) lift(document.querySelector(q));
    const t = tabOf(id);
    lift(t);
    t.dataset.tab = id;
    t.dataset.cls = t.className;
  }
  lift(side); lift($('panelTimeline')); lift($('deckToggle'));
  $('deckBody').append($('panelTimeline'));

  function toWide() {
    if (root.dataset.ws === 'on') return;
    root.dataset.ws = 'on';
    side.removeAttribute('role');
    $('deckBody').append($('panelTimeline'));
    for (const id of IDS) for (const q of PANELS[id][2]) { const e = document.querySelector(q); e.hidden = false; box[id].append(e); }
    ws.hidden = false;
  }
  function toPhone() {
    if (root.dataset.ws === 'off') return;
    root.dataset.ws = 'off';
    for (const [e, m] of home) m.after(e);
    ws.hidden = true;
    ws.replaceChildren();
    sideStacks.replaceChildren();
    for (const id of IDS) {
      const t = tabOf(id), body = document.querySelector(PANELS[id][2][0]);
      t.className = t.dataset.cls;
      t.style.removeProperty('--c');
      if (body.id) t.setAttribute('aria-controls', body.id);
    }
    side.setAttribute('role', 'main'); // .ws, the wide layout's main region, is hidden
    max = guest = null;
    drawn = [];
  }

  // ---------- Drawing the wide layout ----------
  const FIRST = ['preview', 'cues', 'clips', 'effects', 'timeline', 'log', 'inputs'];
  // The part that takes the room left over, so the others keep their size.
  function grower(list, tabs) {
    for (const id of FIRST) { const g = list.find(x => tabs(x).includes(id)); if (g) return g; }
    return list[list.length - 1];
  }
  function place() {
    if (!wide()) { toPhone(); phone(); return; }
    const had = document.activeElement, tops = {};
    for (const id of IDS) tops[id] = box[id].scrollTop;
    toWide();
    const v = view();
    // Hidden panels stay in the page, parked: the console script reads their controls.
    for (const id of IDS) park.append(tabOf(id), box[id]);
    park.append($('deckToggle'));
    if (!POP) park.append(side);
    ws.replaceChildren();
    sideStacks.replaceChildren();
    ws.classList.toggle('locked', locked);
    drawn = v.map((c, ci) => {
      if (ci) ws.append(sizer(true));
      const e = c.out ? side : el('div', 'col');
      const into = c.out ? sideStacks : e;
      const big = c.stacks.length && grower(c.stacks, s => s.tabs);
      const parts = c.stacks.map((s, si) => {
        if (si) into.append(sizer(false));
        const k = stack(s);
        const shut = s.on === 'timeline' && !deckOpen && !POP;
        k.classList.toggle('shut', shut);
        // A built-in layout keeps two rows of pads in a low window.
        k.classList.toggle('roomy', s === big && !!c.out && !!BUILT_IN[name]);
        k.style.flex = s === big && !shut ? '1 1 0' : shut ? '0 0 auto' : `0 1 ${s.h}px`;
        into.append(k);
        return { s, e: k };
      });
      ws.append(e);
      return { c, e, parts };
    });
    const wideOne = grower(v, c => (c.out ? [] : c.stacks.flatMap(s => s.tabs)));
    for (const d of drawn) d.e.style.flex = d.c === wideOne ? '1 1 0' : `0 1 ${d.c.w}px`;
    for (const id of IDS) if (tops[id]) box[id].scrollTop = tops[id];
    for (const e of ws.querySelectorAll('.bar')) aria(e);
    fit();
    paintTabs();
    if (had && had !== document.body && had.isConnected && had !== document.activeElement) had.focus({ preventScroll: true });
  }

  function stack(s) {
    const k = el('section', 'stk'), strip = el('div', 'strip'), tabs = el('div', 'strip-tabs'), body = el('div', 'stk-body');
    k.classList.toggle('one', s.tabs.length === 1);
    k.setAttribute('aria-label', s.tabs.map(nameOf).join(', '));
    tabs.setAttribute('role', 'tablist');
    for (const id of s.tabs) {
      const t = tabOf(id);
      t.className = 'pt';
      t.setAttribute('aria-controls', `pn-${id}`);
      t.hidden = false;
      tabs.append(t);
      body.append(box[id]);
    }
    strip.append(tabs);
    if (s.tabs.includes('timeline')) strip.append($('deckToggle'));
    const b = el('button', 'pm');
    b.type = 'button';
    if (POP) { b.classList.add('dock-back'); b.textContent = 'Dock'; b.title = 'Put this panel back in the main window'; b.onclick = closeSelf; }
    else {
      b.innerHTML = '<svg viewBox="0 0 16 16" aria-hidden="true"><circle cx="3" cy="8" r="1.5"/><circle cx="8" cy="8" r="1.5"/><circle cx="13" cy="8" r="1.5"/></svg>';
      b.setAttribute('aria-haspopup', 'menu');
      b.setAttribute('aria-expanded', 'false');
      b.onclick = () => LCMenu.open(b, panelMenu(s.on));
    }
    strip.append(b);
    k.append(strip, body);
    return k;
  }

  // Which tab of each stack is on. Cheap: called on every state update.
  const text = (e, t) => { if (e.textContent !== t) e.textContent = t; };
  function paintTabs() {
    text($('tabShow'), nameOf('cues'));
    if (!wide()) { phone(); return; }
    for (const d of drawn) for (const { s, e } of d.parts) {
      for (const id of s.tabs) {
        const t = tabOf(id), on = id === s.on;
        if (t.getAttribute('aria-selected') !== String(on)) t.setAttribute('aria-selected', String(on));
        t.tabIndex = on ? 0 : -1;
        t.classList.toggle('active', on);
        if (box[id].hidden === on) box[id].hidden = !on;
      }
      const b = e.querySelector('.pm');
      b.dataset.pm = s.on;
      if (!POP) b.setAttribute('aria-label', `${nameOf(s.on)} panel menu`);
      e.classList.toggle('job', s.on === 'cues' && document.body.dataset.op === 'forge');
    }
    $('deckToggle').hidden = !!POP || !visible('timeline');
    showBodies();
  }
  // The cue grid and the Forge job share one panel.
  function showBodies() {
    const forge = document.body.dataset.op === 'forge';
    $('panelShow').style.display = forge ? 'none' : 'flex';
    $('panelBurn').style.display = forge ? 'flex' : 'none';
    $('panelClips').style.display = $('panelEffects').style.display = $('panelTimeline').style.display = 'flex';
  }

  // A tab was chosen, by click, key or code.
  function choose(id) {
    if (!wide()) { pickPhone(id); return; }
    for (const d of drawn) for (const { s } of d.parts) {
      if (!s.tabs.includes(id)) continue;
      if (guest && s.tabs.includes(guest) && id !== guest) {
        const g = find(id);
        if (g) g.s.on = id;
        guest = null;
        place(); save(); redraw();
        return;
      }
      s.on = id;
      if (s.src) s.src.on = id;
    }
    // A collapsed timeline takes a different height from its neighbors.
    if (find(id) && find(id).s.tabs.includes('timeline')) place(); else paintTabs();
    box[id].scrollTop = 0; // opens at its main controls
    save();
    redraw();
  }
  const visible = id => (wide() ? drawn.some(d => d.parts.some(p => p.s.on === id)) : phoneShows(id));

  // Bring a panel to the front for the operator or for a job such as Assign.
  function front(id) {
    if (!wide()) { pickPhone(id); return; }
    if (visible(id) && !(cover && !inOutCol(id))) { if (guest && guest !== id) { guest = null; place(); } return; }
    if (POP) { guest = id === POP ? null : id; place(); redraw(); return; }
    if (out.has(id) || (cover && find(id) && !inOutCol(id))) { guest = id; place(); redraw(); return; }
    if (!find(id)) { show(id); return; }
    if (max && max !== id && !drawn.some(d => d.parts.some(p => p.s.tabs.includes(id)))) { max = null; place(); }
    choose(id);
  }
  const inOutCol = id => { const f = find(id); return id === guest || (!!f && f.c.out); };

  // ---------- Changing the layout ----------
  function change(f) {
    undo.push(clone(cols));
    if (undo.length > 30) undo.shift();
    max = guest = null;
    f();
    for (const c of cols) c.stacks = c.stacks.filter(s => s.tabs.length);
    cols = cols.filter(c => c.out || c.stacks.length);
    name = '';
    place(); save(); redraw();
  }
  function take(id) {
    const f = find(id);
    if (!f) return;
    const i = f.s.tabs.indexOf(id);
    f.s.tabs.splice(i, 1);
    if (f.s.on === id) f.s.on = f.s.tabs[Math.max(0, i - 1)];
  }
  function show(id) {
    if (find(id)) { front(id); return; }
    change(() => {
      const c = outCol(cols), s = c.stacks[['cues', 'clips', 'effects'].includes(id) ? 0 : c.stacks.length - 1];
      if (s) { s.tabs.push(id); s.on = id; } else c.stacks.push(st(300, id));
    });
  }
  function hide(id) {
    if (unsaved(id)) return;
    if (out.has(id)) bringBack(id);
    change(() => take(id));
    note(`${PANELS[id][0]} hidden. Bring it back from the Layout menu.`);
  }
  const sizeOf = c => { const d = drawn.find(d => d.c.src === c); return d ? d.e.getBoundingClientRect().width : c.w; };
  const highOf = s => { for (const d of drawn) for (const p of d.parts) if (p.s.src === s) return p.e.getBoundingClientRect().height; return s.h; };
  const least = c => (c.out ? MIN_OUT : MIN_W);
  const room = () => ws.clientWidth >= cols.reduce((a, c) => a + least(c) + 7, 0) + MIN_W;
  // Saved sizes follow what is on screen before a panel lands beside another.
  function measure() {
    for (const d of drawn) {
      if (d.c.src) d.c.src.w = sizeOf(d.c.src);
      for (const p of d.parts) if (p.s.src && !p.e.classList.contains('shut')) p.s.src.h = highOf(p.s.src);
    }
  }
  function putBeside(id, at, where) {
    measure();
    if (where === 'tab') { take(id); at.s.tabs.push(id); at.s.on = id; return; }
    take(id);
    if (where === 'up' || where === 'down') {
      const h = Math.max(MIN_H, at.s.h / 2);
      at.s.h = h;
      at.c.stacks.splice(at.c.stacks.indexOf(at.s) + (where === 'down'), 0, st(h, id));
    } else {
      const w = Math.max(260, at.c.w * 0.35);
      at.c.w = Math.max(least(at.c), at.c.w - w);
      cols.splice(cols.indexOf(at.c) + (where === 'right'), 0, col(w, 0, st(300, id)));
    }
  }
  function move(id, way) {
    change(() => {
      measure();
      const f = find(id), alone = f.s.tabs.length === 1;
      if (way === 'up' || way === 'down') {
        const step = way === 'down' ? 1 : -1;
        if (!alone) { putBeside(id, f, way); return; }
        const j = f.si + step;
        [f.c.stacks[f.si], f.c.stacks[j]] = [f.c.stacks[j], f.c.stacks[f.si]];
        return;
      }
      const to = cols[f.ci + (way === 'right' ? 1 : -1)];
      if (!to) { putBeside(id, f, way); return; }
      take(id);
      to.stacks.push(st(Math.max(MIN_H, Math.min(f.s.h, 260)), id));
    });
  }
  const canMove = (id, way) => {
    const f = find(id), alone = f.s.tabs.length === 1;
    if (way === 'up') return !alone || f.si > 0;
    if (way === 'down') return !alone || f.si < f.c.stacks.length - 1;
    const edge = way === 'left' ? f.ci === 0 : f.ci === cols.length - 1;
    return !edge || ((!alone || f.c.stacks.length > 1 || f.c.out) && room());
  };
  function fill(id) { max = max === id ? null : id; guest = null; place(); redraw(); }

  function panelMenu(id) {
    if (id === guest) return [{ label: 'Close', id: 'close', run: () => { guest = null; place(); redraw(); } }];
    if (max) return [{ label: 'Back to layout', id: 'back', run: () => fill(max) }];
    const go = (label, way) => ({ label, id: way, disabled: !canMove(id, way), run: () => move(id, way) });
    return [
      { label: 'Fill the workspace', id: 'fill', run: () => fill(id) },
      { label: 'Pop out', id: 'pop', run: () => popOut(id) },
      0, go('Move up', 'up'), go('Move down', 'down'), go('Move left', 'left'), go('Move right', 'right'),
      0, { label: 'Hide', id: 'hide', run: () => hide(id) },
    ];
  }

  // ---------- Named layouts ----------
  function use(n) {
    const own = mine[n];
    change(() => { cols = own ? clone(own.cols) : BUILT_IN[n](); });
    name = n;
    save();
    for (const id of [...out]) if (!own || !own.out.includes(id)) bringBack(id);
    if (own) for (const id of own.out) if (!out.has(id)) popOut(id);
    note(`Layout: ${n}`);
  }
  function keep() {
    let i = 1;
    while (mine[`My layout ${i}`]) i++;
    measure();
    name = `My layout ${i}`;
    mine[name] = { cols: clone(cols), out: [...out] };
    save();
    note(`Saved as ${name}. It is in the Layout menu.`);
  }
  function back() {
    if (!undo.length) return;
    cols = undo.pop();
    name = '';
    max = guest = null;
    place(); save(); redraw();
  }
  const menu = () => [
    ...Object.keys(BUILT_IN).map(n => ({ label: n, id: `use:${n}`, checked: name === n, run: () => use(n) })),
    ...Object.keys(mine).map(n => ({ label: n, id: `use:${n}`, checked: name === n, run: () => use(n) })),
    0,
    { label: 'Save this layout', id: 'save', run: keep },
    ...(mine[name] ? [{ label: `Delete ${name}`, id: 'delete', run: () => { const n = name; delete mine[n]; name = ''; save(); note(`${n} deleted. The panels stay where they are.`); } }] : []),
    { label: 'Undo layout change', id: 'undo', disabled: !undo.length, run: back },
    { label: 'Lock panels', id: 'lock', checked: locked, run: () => { locked = !locked; place(); save(); } },
    0,
    ...IDS.map(id => ({ label: nameOf(id), id: `show:${id}`, checked: !!find(id), note: out.has(id) ? 'Own window' : '', disabled: locked, run: () => (find(id) ? hide(id) : show(id)) })),
  ];

  // ---------- Resize bars ----------
  function sizer(v) {
    const e = el('div', `bar ${v ? 'bar-v' : 'bar-h'}`);
    e.tabIndex = locked ? -1 : 0;
    e.setAttribute('role', 'separator');
    e.setAttribute('aria-orientation', v ? 'vertical' : 'horizontal');
    e.setAttribute('aria-label', v ? 'Resize columns' : 'Resize panels');
    e.title = 'Drag to resize. Double-click to even out.';
    const px = x => (v ? x.getBoundingClientRect().width : x.getBoundingClientRect().height);
    const min = x => (v ? (x === side ? MIN_OUT : MIN_W) : MIN_H);
    const pair = () => [e.previousElementSibling, e.nextElementSibling];
    const part = x => (v ? drawn.find(d => d.e === x).c : drawn.flatMap(d => d.parts).find(p => p.e === x).s);
    // Every part gets the size it has now, so only these two change.
    function freeze() {
      for (const x of e.parentNode.children) {
        x.classList.remove('roomy');
        if (x.classList.contains('bar') || x.classList.contains('shut')) continue;
        const p = part(x), s = px(x);
        p[v ? 'w' : 'h'] = s;
        if (p.src) p.src[v ? 'w' : 'h'] = s;
      }
    }
    function set(a) {
      const [A, B] = pair(), sum = px(A) + px(B);
      if (sum < min(A) + min(B)) return;
      const na = Math.max(min(A), Math.min(sum - min(B), a));
      for (const [x, s] of [[A, na], [B, sum - na]]) {
        const p = part(x);
        p[v ? 'w' : 'h'] = s;
        if (p.src) p.src[v ? 'w' : 'h'] = s;
        if (!x.style.flex.startsWith('1 1')) x.style.flex = `0 1 ${s}px`;
      }
      aria(e);
      region();
    }
    const stuck = () => locked || pair().some(x => x.classList.contains('shut'));
    let from = null, before = null;
    e.addEventListener('pointerdown', x => {
      if (x.button !== 0 || stuck()) return;
      before = clone(cols);
      freeze();
      from = (v ? x.clientX : x.clientY) - px(pair()[0]);
      e.setPointerCapture(x.pointerId);
      document.body.classList.add('sizing');
    });
    e.addEventListener('pointermove', x => { if (from !== null) set((v ? x.clientX : x.clientY) - from); });
    const end = () => {
      if (from === null) return;
      from = null;
      document.body.classList.remove('sizing');
      if (JSON.stringify(before) !== JSON.stringify(cols)) { undo.push(before); name = ''; save(); }
    };
    for (const t of ['pointerup', 'pointercancel', 'lostpointercapture']) e.addEventListener(t, end);
    const step = f => { if (stuck()) return; undo.push(clone(cols)); freeze(); f(); name = ''; save(); };
    e.addEventListener('dblclick', () => step(() => { const [A, B] = pair(); set((px(A) + px(B)) / 2); }));
    e.addEventListener('keydown', x => {
      const d = (v ? { ArrowLeft: -1, ArrowRight: 1 } : { ArrowUp: -1, ArrowDown: 1 })[x.key];
      if (!d) return;
      x.preventDefault();
      step(() => set(px(pair()[0]) + d * (x.shiftKey ? 64 : 16)));
    });
    return e;
  }
  function aria(e) {
    const v = e.classList.contains('bar-v'), px = x => (v ? x.offsetWidth : x.offsetHeight), a = px(e.previousElementSibling), b = px(e.nextElementSibling);
    e.setAttribute('aria-valuemin', '0');
    e.setAttribute('aria-valuemax', '100');
    e.setAttribute('aria-valuenow', String(Math.round(100 * a / Math.max(1, a + b))));
  }
  // A window too narrow for every column still shows the output bar whole.
  function fit() {
    if (!wide() || POP) return;
    const need = drawn.reduce((a, d) => a + (d.e === side ? MIN_OUT : MIN_W) + 7, 0);
    ws.classList.toggle('tight', need > ws.clientWidth);
    region();
  }
  // Setup, Browse, the studio and the text editor cover the columns on the
  // wider side of the output bar, or the panels above it when it stands alone.
  function region() {
    const m = ws.getBoundingClientRect(), o = side.getBoundingClientRect(), l = o.left - m.left, r = m.right - o.right;
    const alone = Math.max(l, r) < MIN_W, s = root.style;
    s.setProperty('--ov-l', alone || l >= r ? '0px' : `${Math.round(m.width - r)}px`);
    s.setProperty('--ov-r', alone || l < r ? '0px' : `${Math.round(m.width - l)}px`);
    s.setProperty('--ov-b', alone ? `${side.querySelector('.dock').offsetHeight}px` : '0px');
  }

  // ---------- Dragging a tab ----------
  // Pointer events, not the browser's drag and drop, which holds the keys back:
  // Space and Esc must reach Blackout in the middle of a drag.
  const zone = el('div', 'drop-zone'), ghost = el('div', 'drop-ghost');
  zone.hidden = ghost.hidden = true;
  document.body.append(zone, ghost);
  let drag = null;
  function target(x, y) {
    if (x < 0 || y < 0 || x >= innerWidth || y >= innerHeight) return { pop: true };
    const e = document.elementFromPoint(x, y), k = e && e.closest('.stk');
    if (!k) {
      if (e && e.closest('.dock')) return null;
      return e && e.closest('.ws') ? null : { pop: true };
    }
    const part = drawn.flatMap(d => d.parts).find(p => p.e === k), at = part && part.s.src && find(part.s.on);
    if (!at) return null;
    const r = k.getBoundingClientRect(), u = (x - r.left) / r.width, w = (y - r.top) / r.height;
    const spot = (where, label, l, t, sw, sh) => ({ at, where, label, l: r.left + l * r.width, t: r.top + t * r.height, w: sw * r.width, h: sh * r.height });
    if (y - r.top < 34) return spot('tab', 'Add as a tab', 0, 0, 1, 1);
    if (room() && u < 0.16) return spot('left', 'New column', 0, 0, 0.35, 1);
    if (room() && u > 0.84) return spot('right', 'New column', 0.65, 0, 0.35, 1);
    if (w < 1 / 3) return spot('up', 'Place above', 0, 0, 1, 0.5);
    if (w > 2 / 3) return spot('down', 'Place below', 0, 0.5, 1, 0.5);
    return spot('tab', 'Add as a tab', 0, 0, 1, 1);
  }
  const nothing = t => !t.pop && t.at.s.tabs.length === 1 && t.at.s.tabs[0] === drag.id;
  function endDrag() {
    drag = null;
    zone.hidden = ghost.hidden = true;
    document.body.classList.remove('dragging-panel');
  }
  document.addEventListener('pointerdown', e => {
    const t = e.target.closest('.pt');
    if (!t || e.button !== 0 || POP) return;
    drag = { id: t.dataset.tab, x: e.clientX, y: e.clientY, on: false, pointer: e.pointerId, tab: t };
  });
  document.addEventListener('pointermove', e => {
    if (!drag || e.pointerId !== drag.pointer) return;
    if (!drag.on) {
      if (locked || max || drag.id === guest || Math.hypot(e.clientX - drag.x, e.clientY - drag.y) < 6) return;
      drag.on = true;
      drag.tab.setPointerCapture(e.pointerId);
      document.body.classList.add('dragging-panel');
    }
    let t = target(e.clientX, e.clientY);
    if (t && nothing(t)) t = null;
    drag.to = t;
    zone.hidden = !t || !!t.pop;
    if (!zone.hidden) {
      zone.style.cssText = `left:${t.l}px;top:${t.t}px;width:${t.w}px;height:${t.h}px`;
      zone.textContent = t.label;
    }
    ghost.hidden = false;
    ghost.textContent = t && t.pop ? `${nameOf(drag.id)}: pop out` : nameOf(drag.id);
    ghost.style.transform = `translate(${e.clientX + 12}px, ${e.clientY + 12}px)`;
  });
  let swallow = false;
  document.addEventListener('pointerup', e => {
    if (!drag || e.pointerId !== drag.pointer) return;
    const { id, on, to } = drag;
    endDrag();
    if (!on) return;
    swallow = true;                      // the click that ends a drag chooses nothing
    setTimeout(() => { swallow = false; }, 0);
    if (!to) return;
    if (to.pop) popOut(id); else change(() => putBeside(id, to.at, to.where));
  });
  document.addEventListener('pointercancel', () => { if (drag) endDrag(); });
  // Esc drops the drag, and Blackout runs too. Letting go then chooses nothing.
  window.addEventListener('keydown', e => {
    if (!drag || e.key !== 'Escape') return;
    if (drag.on) {
      swallow = true;
      window.addEventListener('pointerup', () => setTimeout(() => { swallow = false; }, 0), { once: true });
    }
    endDrag();
  }, true);

  // ---------- Tabs ----------
  document.addEventListener('click', e => {
    const t = e.target.closest('[data-tab]');
    if (t && PANELS[t.dataset.tab] && !swallow) choose(t.dataset.tab);
  });
  document.addEventListener('keydown', e => {
    const t = e.target.closest && e.target.closest('[data-tab]');
    if (!t || !PANELS[t.dataset.tab]) return;
    const all = [...t.parentNode.querySelectorAll('[data-tab]')].filter(x => !x.hidden), i = all.indexOf(t);
    const to = { ArrowRight: i + 1, ArrowLeft: i - 1, Home: 0, End: all.length - 1 }[e.key];
    if (to === undefined) return;
    e.preventDefault();
    const n = all[(to + all.length) % all.length];
    choose(n.dataset.tab);
    n.focus();
  });

  // ---------- Phone: the fixed tabs ----------
  const RACK = ['cues', 'clips', 'effects', 'timeline'];
  let rack = 'cues', tool = store.get('lc-dock-tab') || 'level', toolOpen = false;
  const toolKey = id => (id === 'log' ? 'show' : id);
  const phoneShows = id => (RACK.includes(id) ? !toolOpen && rack === id : id === 'preview' || id === 'master' || (toolOpen && toolKey(id) === tool));
  function pickPhone(id) {
    if (RACK.includes(id)) { rack = id; toolOpen = false; }
    else if (TOOLS.includes(id)) {
      // An open tab takes the cue area; the same tab closes it.
      toolOpen = !(toolOpen && tool === toolKey(id));
      tool = toolKey(id);
      store.set('lc-dock-tab', tool);
    }
    phone();
    redraw();
  }
  function phone() {
    document.body.dataset.dock = toolOpen ? 'open' : 'closed';
    if (rack === 'timeline' && document.body.dataset.op === 'forge') rack = 'cues';
    $('tabTimeline').hidden = document.body.dataset.op === 'forge';
    for (const id of RACK) {
      const t = tabOf(id);
      t.classList.toggle('active', rack === id);
      t.tabIndex = 0;
      t.setAttribute('aria-selected', String(rack === id));
    }
    for (const id of TOOLS) {
      const t = tabOf(id), on = toolKey(id) === tool, pane = document.querySelector(PANELS[id][2][0]);
      t.setAttribute('aria-selected', String(on));
      t.tabIndex = on ? 0 : -1;
      if (pane.hidden === on) { pane.hidden = !on; pane.scrollTop = 0; }
    }
    showBodies();
    if (rack !== 'cues') $('panelShow').style.display = $('panelBurn').style.display = 'none';
    if (rack !== 'clips') $('panelClips').style.display = 'none';
    if (rack !== 'effects') $('panelEffects').style.display = 'none';
    if (rack !== 'timeline') $('panelTimeline').style.display = 'none';
  }

  // ---------- Timeline: a short strip until it has entries ----------
  let picked = store.get('lc-deck-open');
  let deckOpen = picked === '1';
  function paintDeck() {
    document.body.dataset.deck = deckOpen || POP ? 'open' : 'closed';
    $('deckToggle').textContent = deckOpen ? 'Collapse' : 'Expand';
    $('deckToggle').setAttribute('aria-expanded', String(deckOpen));
  }
  function setDeck(v) { deckOpen = v; paintDeck(); place(); redraw(); }
  function sawEntries(n) { if (!deckOpen && picked === null && n) setDeck(true); }
  $('deckToggle').onclick = () => { picked = deckOpen ? '0' : '1'; store.set('lc-deck-open', picked); setDeck(!deckOpen); };

  // ---------- Own windows ----------
  // Unsaved timeline edits live in this page only, so they must not be left behind.
  const unsaved = id => id === 'timeline' && !!window.LCTimeline && LCTimeline.dirty() &&
    (LCTimeline.note('Save or revert the entries first, then move the timeline.', true), true);
  function setOut(id, v) {
    if (!PANELS[id] || POP || out.has(id) === !!v) return;
    if (v) out.add(id); else { out.delete(id); delete wins[id]; }
    if (max === id) max = null;
    if (guest === id && !v) guest = null;
    place();
    redraw();
  }
  function popOut(id) {
    if (unsaved(id)) return;
    if (native) { native.postMessage(`pop:${id}`); return; }
    const [w, h] = PANELS[id][3];
    const win = window.open(`${location.pathname}#pop=${id}`, `lc-pop-${id}`, `popup=yes,width=${w},height=${h}`);
    if (!win) { note('The browser blocked the new window. Allow pop-ups for this page.'); return; }
    wins[id] = win;
    setOut(id, true);
  }
  function bringBack(id) {
    if (native) { native.postMessage(`dock:${id}`); return; }
    // The window closes itself, unless it holds unsaved timeline edits.
    say({ t: 'close', name: id });
  }
  function closeSelf() {
    if (unsaved(POP)) return;
    if (window.ipc && window.ipc.postMessage) window.ipc.postMessage(`dock:${POP}`);
    else window.close();
  }

  if (chan) {
    chan.onmessage = ({ data: m }) => {
      if (!m) return;
      if (m.t === 'keystone') {
        // The corner handles are on the preview; the toggle may be in another window.
        $('ksEdit').checked = !!m.on;
        redraw();
      } else if (POP) {
        if (m.t === 'who') say({ t: 'here', name: POP });
        if (m.t === 'close' && m.name === POP) closeSelf();
      } else {
        if (m.t === 'setup' && window.LCSetup) LCSetup.open(m.page);
        if (native) return;
        if (m.t === 'here') setOut(m.name, true);
        if (m.t === 'bye') setOut(m.name, false);
      }
    };
    $('ksEdit').addEventListener('change', e => say({ t: 'keystone', on: e.target.checked }));
  }
  if (POP) {
    document.title = `${PANELS[POP][0]} · Laser Live`;
    say({ t: 'here', name: POP });
    window.addEventListener('pagehide', () => say({ t: 'bye', name: POP }));
    window.addEventListener('beforeunload', e => { if (POP === 'timeline' && LCTimeline.dirty()) e.preventDefault(); });
  } else {
    say({ t: 'who' }); // after a reload, find panels that are still out
    setInterval(() => { for (const n of Object.keys(wins)) if (wins[n].closed) setOut(n, false); }, 500);
  }
  // Follow the theme picked in the main window.
  window.addEventListener('storage', e => {
    if (e.key === 'lc-theme' && typeof applyTheme === 'function') applyTheme(e.newValue === 'light' ? 'light' : 'dark');
  });

  // ---------- Live or Forge, and what covers the panels ----------
  let forge = null;
  function mode(burn) {
    if (forge === burn) return;
    const first = forge === null;
    forge = burn;
    place(); // the engine has no timeline in Forge, so its panel steps aside
    if (burn && (!POP || POP === 'cues')) front('cues');
    else if (first) paintTabs();
  }
  for (const id of ['mediaBrowser', 'studio', 'textEd', 'motionEd']) {
    new MutationObserver(() => {
      const was = cover;
      cover = ['mediaBrowser', 'studio', 'textEd', 'motionEd'].some(x => !$(x).hidden);
      if (was && !cover && guest && !out.has(guest)) { guest = null; place(); redraw(); }
    }).observe($(id), { attributes: true, attributeFilter: ['hidden'] });
  }

  load();
  paintDeck();
  stacked.addEventListener('change', () => { max = guest = null; place(); redraw(); });
  window.addEventListener('resize', fit);
  new ResizeObserver(() => { if (wide() && !POP) region(); }).observe(side.querySelector('.dock'));
  window.LCPanels = { front, visible, setOut, sawEntries, mode, paint: paintTabs, layouts: menu, say, get covered() { return cover; } };
  place();
})();

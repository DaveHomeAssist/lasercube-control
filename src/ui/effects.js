// Effect rack (T282, effect-rack-v1.md): the effects of one cue, as units with knobs.
//
// - It sends one kind of request, /api/cue_effects, and that changes nothing but
//   the pad's effects. Nothing here arms, turns the laser on, fires a cue or
//   changes the dimmer, zones or masks. Space and Esc stay Blackout, also in the
//   middle of a drag (the console's own handler).
// - The rack follows the active cue, or stays on the pad it was opened for.
// - A local copy (`units`) holds the edit until the engine has answered. Edits
//   go out in order, one at a time for each cue, and the last one always goes.
// - Each edit says if it was made in Blind. The engine refuses one that arrives
//   after Blind went on or off, so a staged edit never lands on the live show.
(function () {
  'use strict';
  const $ = id => document.getElementById(id);
  const root = $('panelEffects'), list = $('fxUnits');
  const MAX = 8, EVERY_MS = 33, SPEED = 10;
  const clamp = (v, a, b) => Math.max(a, Math.min(b, v));

  // ---------- The five effects ----------
  // A knob turns through 0 to 1. Speeds spend most of it on -2 to 2, where shows live.
  const speed = d => ({
    key: 'speed', label: 'Speed', min: -SPEED, max: SPEED, def: d, step: 0.01, small: 0.05, big: 0.5,
    at: v => { const a = Math.abs(v), t = a <= 2 ? a * 0.4 : 0.8 + (a - 2) / 40; return 0.5 + Math.sign(v) * t / 2; },
    from: p => { const t = p * 2 - 1, a = Math.abs(t); return Math.sign(t) * (a <= 0.8 ? a / 0.4 : 2 + (a - 0.8) * 40); },
    show: v => v.toFixed(2), unit: '/s',
  });
  const plain = (key, label, min, max, def, o) => ({
    key, label, min, max, def, at: v => (v - min) / (max - min), from: p => min + p * (max - min), ...o,
  });
  const pct = { step: 0.01, small: 0.01, big: 0.1, scale: 100, show: v => String(Math.round(v * 100)), unit: '%' };
  const KINDS = {
    rotate: { name: 'Rotate', color: '#4c9dff', say: 'turns a second', knobs: [speed(0.25)] },
    scale: { name: 'Pulse', color: '#2fe08c', say: 'pulses a second', knobs: [plain('min', 'Smallest', 0.25, 1.25, 0.6, pct), plain('max', 'Largest', 0.25, 1.25, 1, pct), speed(0.5)] },
    wave: { name: 'Wave', color: '#35d3ea', say: 'waves a second', knobs: [plain('amplitude', 'Height', 0, 0.25, 0.05, { ...pct, big: 0.05 }), plain('frequency', 'Waves', 0, 8, 2, { step: 0.1, small: 0.1, big: 1, show: v => v.toFixed(1), unit: '' }), speed(0.5)] },
    mirror: { name: 'Mirror', color: '#a77bff', knobs: [] },
    colour_cycle: { name: 'Color cycle', color: '#ffb937', say: 'trips a second', knobs: [speed(0.5)] },
  };
  const AXES = [['x', 'Left and right'], ['y', 'Top and bottom'], ['xy', 'Both']];
  const fresh = kind => Object.assign({ kind }, kind === 'mirror' ? { axis: 'x' } : Object.fromEntries(KINDS[kind].knobs.map(k => [k.key, k.def])));
  const isOn = u => u.on !== false;

  // ---------- What the rack shows ----------
  let pinned = null;       // a pad chosen from its menu, or null to follow live
  let cueId = null, blind = false;
  let units = [];          // the local copy, each with a key the engine keeps
  let taken = null;        // the engine's stack this copy came from, as text
  let dirty = false, flying = 0, timer = 0, sentAt = 0;
  let cleared = null;      // what Clear took away, until the next change
  let held = null;         // a knob or a grip in the hand: { stop }
  let nextKey = 1;
  const left = new Map();  // key -> until when "Not drawn" stays, so it does not blink
  const posters = new Map();
  const poster = id => { if (!posters.has(id)) posters.set(id, orderedPoster('/api/cue_effects')); return posters.get(id); };

  const say = t => { $('fxSay').textContent = t; };
  const cueOf = s => (edited(s).cues || []).find(c => c.id === cueId);
  const forge = () => !!state && state.op_mode === 'burn';

  // The engine's stack becomes the local copy. Stacks from older shows have no keys.
  function take(stack) {
    taken = JSON.stringify(stack);
    for (const u of stack) if (u.key != null) nextKey = Math.max(nextKey, u.key + 1);
    units = stack.map(u => ({ ...u, key: u.key != null ? u.key : nextKey++ }));
    build();
  }

  function forget() {
    if (held) held.stop();
    clearTimeout(timer);
    timer = 0;
    dirty = false;
    cleared = null;
    taken = null;
    left.clear();
  }

  function render(s, seen) {
    if (blind !== !!s.blind) {
      // Edits still on their way were made for the other side: the engine drops them.
      forget();
      blind = !!s.blind;
    }
    // A knob in the hand keeps its cue until it is let go.
    const want = pinned !== null ? pinned : edited(s).active_cue;
    if (want !== cueId && !held) {
      if (dirty) flush();
      forget();
      cueId = want;
    }
    if (!seen) return;
    const cue = cueOf(s), stack = (cue && cue.effects) || [];
    if (!dirty && !flying && !held && taken !== JSON.stringify(stack)) take(stack);
    paint(s, cue);
  }

  function paint(s, cue) {
    const off = forge() || !cue;
    root.classList.toggle('off', off);
    text($('fxCue'), cue ? `Cue ${cue.id} · ${cue.media ? cue.media.name : cue.label}` : 'No cue');
    $('fxFollow').setAttribute('aria-pressed', String(pinned === null));
    const live = s.effects && s.effects.cue === cueId && !blind ? s.effects : null;
    const read = $('fxRead');
    read.classList.toggle('warn', !!live && live.flicker && !forge());
    text(read, forge() ? 'Effects are for Live'
      : blind ? 'Blind: staged, not live until Apply'
      : live ? `${live.points} points · ${live.est_fps.toFixed(1)} redraws a second${live.flicker ? ' · will flicker' : ''}`
      : 'Not live now. Changes show when this cue fires.');
    text($('fxCount'), `${units.length} of ${MAX}`);
    $('fxAdd').disabled = off || units.length >= MAX;
    const c = $('fxClear');
    text(c, cleared ? 'Undo' : 'Clear');
    c.disabled = off || (!cleared && !units.length);
    $('fxEmpty').hidden = units.length > 0;
    if (list.inert !== off) list.inert = off;
    // Which mirrors the engine left out. The places are those of its own stack.
    const now = Date.now();
    if (live && !dirty && !flying) for (const i of live.skipped) if (units[i]) left.set(units[i].key, now + 1500);
    for (const e of list.children) {
      const key = Number(e.dataset.key), u = units.find(u => u.key === key);
      e.querySelector('.fx-left').hidden = !(live && u && isOn(u) && left.get(key) > now);
    }
  }
  const text = (e, t) => { if (e.textContent !== t) e.textContent = t; };

  // ---------- Sending ----------
  function changed(keepUndo) {
    if (!keepUndo) cleared = null;
    dirty = true;
    editSeq++; // a poll answered before this edit must not paint over it
    if (!timer) timer = setTimeout(flush, Math.max(0, sentAt + EVERY_MS - performance.now()));
    if (state) paint(state, cueOf(state));
  }
  async function flush() {
    clearTimeout(timer);
    timer = 0;
    if (!dirty) return;
    dirty = false;
    sentAt = performance.now();
    const seq = editSeq, id = cueId;
    let next = null;
    flying++;
    try {
      next = await poster(id)({ id, effects: units, blind });
    } catch (e) {
      let why = e.message;
      try { why = JSON.parse(why.replace(/^\S+ \d+ /, '')).error; } catch (_) {}
      say(`Not changed: ${why}`);
      if (cueId === id) taken = null; // show what the engine has
    } finally {
      flying--;
    }
    if (next && seq === editSeq) { state = next; window.render(); }
  }

  // ---------- Knobs ----------
  const NS = 'http://www.w3.org/2000/svg';
  const polar = (r, a) => `${(26 + r * Math.sin(a)).toFixed(2)} ${(26 - r * Math.cos(a)).toFixed(2)}`;
  const angle = p => (p - 0.5) * 1.5 * Math.PI;
  function arc(from, to) {
    const a = angle(Math.min(from, to)), b = angle(Math.max(from, to));
    return b - a < 0.01 ? '' : `M${polar(23, a)}A23 23 0 ${b - a > Math.PI ? 1 : 0} 1 ${polar(23, b)}`;
  }
  function knob(u, k) {
    const name = KINDS[u.kind].name, box = document.createElement('div');
    box.className = 'fx-knob';
    box.innerHTML = '<div class="fx-dial" role="slider" tabindex="0"><svg viewBox="0 0 52 52" aria-hidden="true"><path class="well"/><path class="val"/><circle class="rim" cx="26" cy="26" r="18"/><circle class="cap" cx="26" cy="26" r="15"/><path class="mark" d="M26 21V12"/></svg></div><span class="fx-lab"></span><button type="button" class="fx-num mono"></button>';
    const dial = box.firstChild, num = box.lastChild, val = box.querySelector('.val'), mark = box.querySelector('.mark');
    box.querySelector('.well').setAttribute('d', arc(0, 1));
    box.children[1].textContent = k.label;
    dial.dataset.knob = k.key;
    dial.setAttribute('aria-label', `${name} ${k.label.toLowerCase()}`);
    dial.setAttribute('aria-valuemin', k.min);
    dial.setAttribute('aria-valuemax', k.max);
    dial.setAttribute('aria-orientation', 'vertical');
    const words = v => `${k.show(v)}${k.unit === '/s' ? ` ${KINDS[u.kind].say}` : k.unit}`;
    const draw = () => {
      const v = u[k.key], p = k.at(v);
      val.setAttribute('d', arc(k.min < 0 ? 0.5 : 0, p));
      mark.setAttribute('transform', `rotate(${(angle(p) * 180 / Math.PI).toFixed(1)} 26 26)`);
      dial.setAttribute('aria-valuenow', v);
      dial.setAttribute('aria-valuetext', words(v));
      text(num, k.show(v) + k.unit);
      num.setAttribute('aria-label', `Type ${name.toLowerCase()} ${k.label.toLowerCase()}, now ${words(v)}`);
    };
    const set = v => {
      let to = Number((Math.round(clamp(v, k.min, k.max) / k.step) * k.step).toFixed(3)) || 0;
      // Smallest and Largest stop at each other instead of trading places.
      if (u.kind === 'scale' && k.key === 'min') to = Math.min(to, u.max);
      if (u.kind === 'scale' && k.key === 'max') to = Math.max(to, u.min);
      if (to === u[k.key]) return;
      u[k.key] = to;
      draw();
      changed();
    };
    dial.addEventListener('pointerdown', e => {
      if (e.button || held) return;
      e.preventDefault();
      dial.focus({ preventScroll: true });
      dial.setPointerCapture(e.pointerId);
      let y = e.clientY, p = k.at(u[k.key]);
      const move = m => {
        if (m.pointerId !== e.pointerId) return;
        p = clamp(p + (y - m.clientY) / (m.shiftKey ? 2000 : 200), 0, 1);
        y = m.clientY;
        set(k.from(p));
      };
      const stop = () => {
        held = null;
        box.classList.remove('held');
        dial.removeEventListener('pointermove', move);
        for (const t of ['pointerup', 'pointercancel', 'lostpointercapture']) dial.removeEventListener(t, end);
      };
      const end = m => { if (m.pointerId !== e.pointerId) return; stop(); if (dirty) flush(); };
      held = { stop };
      box.classList.add('held');
      dial.addEventListener('pointermove', move);
      for (const t of ['pointerup', 'pointercancel', 'lostpointercapture']) dial.addEventListener(t, end);
    });
    dial.addEventListener('dblclick', () => set(k.def));
    dial.addEventListener('keydown', e => {
      if (e.ctrlKey || e.metaKey || e.altKey) return;
      const small = e.shiftKey ? k.step : k.small;
      const to = { ArrowUp: u[k.key] + small, ArrowRight: u[k.key] + small, ArrowDown: u[k.key] - small, ArrowLeft: u[k.key] - small, PageUp: u[k.key] + k.big, PageDown: u[k.key] - k.big, Home: k.min, End: k.max }[e.key];
      if (to === undefined) return;
      e.preventDefault();
      e.stopPropagation();
      set(to);
    });
    // A number field, so Space in it is still Blackout.
    num.onclick = () => {
      const f = document.createElement('input'), by = k.scale || 1;
      f.type = 'number';
      f.className = 'fx-type mono';
      f.min = k.min * by; f.max = k.max * by; f.step = 'any';
      f.value = k.show(u[k.key]);
      f.setAttribute('aria-label', `${name} ${k.label.toLowerCase()}${k.unit ? `, ${k.unit === '%' ? 'percent' : KINDS[u.kind].say}` : ''}`);
      let done = false;
      const close = (use, focus) => {
        if (done) return;
        done = true;
        window.removeEventListener('keydown', esc, true);
        const v = f.value.trim() === '' ? NaN : Number(f.value) / by;
        f.replaceWith(num);
        if (use && Number.isFinite(v)) set(v);
        if (focus) num.focus({ preventScroll: true });
      };
      const esc = e => { if (e.key === 'Escape') close(false, true); }; // and Blackout
      window.addEventListener('keydown', esc, true);
      f.onkeydown = e => { if (e.key === 'Enter') { e.preventDefault(); close(true, true); } };
      f.onblur = () => close(true, false);
      num.replaceWith(f);
      f.focus({ preventScroll: true });
      f.select();
    };
    box.draw = draw;
    draw();
    return box;
  }

  // ---------- Units ----------
  const shape = () => JSON.stringify(units.map(u => [u.key, u.kind]));
  let built = '';
  function build() {
    // Same units in the same places: only their values changed, so keep the focus.
    if (built === shape()) {
      units.forEach((u, i) => list.children[i].fill(u));
      return;
    }
    built = shape();
    const at = document.activeElement, was = list.contains(at) ? { key: at.closest('.fx-unit').dataset.key, sel: at.dataset.a ? `[data-a="${at.dataset.a}"]` : at.dataset.knob ? `[data-knob="${at.dataset.knob}"]` : '' } : null;
    list.replaceChildren(...units.map(unit));
    if (was && was.sel) focusOn(was.key, was.sel);
  }
  function focusOn(key, sel) {
    const e = list.querySelector(`[data-key="${key}"] ${sel}`);
    if (e) e.focus({ preventScroll: true });
  }
  function unit(src, i) {
    const u = {}, kind = KINDS[src.kind], e = document.createElement('li');
    e.className = 'fx-unit';
    e.dataset.key = src.key;
    e.style.setProperty('--c', kind.color);
    e.setAttribute('aria-label', kind.name);
    e.innerHTML = `<div class="fx-head"><span class="fx-grip" title="Drag to change the order" aria-hidden="true"><svg viewBox="0 0 10 16"><path d="M3 3v.01M7 3v.01M3 8v.01M7 8v.01M3 13v.01M7 13v.01"/></svg></span><b></b>
      <button type="button" data-a="on"></button><button type="button" data-a="up"><svg viewBox="0 0 16 16" aria-hidden="true"><path d="M3 10l5-5 5 5"/></svg></button><button type="button" data-a="down"><svg viewBox="0 0 16 16" aria-hidden="true"><path d="M3 6l5 5 5-5"/></svg></button><button type="button" data-a="remove"><svg viewBox="0 0 16 16" aria-hidden="true"><path d="M4 4l8 8M12 4l-8 8"/></svg></button></div>
      <div class="fx-knobs"></div><p class="fx-left" hidden>Not drawn: this would pass 1,250 points</p>`;
    e.querySelector('b').textContent = kind.name;
    const b = a => e.querySelector(`[data-a="${a}"]`);
    b('on').setAttribute('aria-label', `${kind.name} on`);
    b('up').setAttribute('aria-label', `Move ${kind.name} up`);
    b('down').setAttribute('aria-label', `Move ${kind.name} down`);
    b('remove').setAttribute('aria-label', `Remove ${kind.name}`);
    b('up').disabled = i === 0;
    b('down').disabled = i === units.length - 1;
    const mine = () => units.findIndex(x => String(x.key) === e.dataset.key);
    b('on').onclick = () => { const x = units[mine()]; if (isOn(x)) x.on = false; else delete x.on; e.fill(x); changed(); };
    b('up').onclick = () => shift(mine(), mine() - 1, 'up');
    b('down').onclick = () => shift(mine(), mine() + 1, 'down');
    b('remove').onclick = () => {
      const j = mine();
      units.splice(j, 1);
      build();
      changed();
      say(`${kind.name} removed`);
      const n = units[Math.min(j, units.length - 1)];
      if (n) focusOn(n.key, '[data-a="remove"]'); else $('fxAdd').focus({ preventScroll: true });
    };
    e.querySelector('.fx-grip').addEventListener('pointerdown', ev => drag(ev, e));
    const box = e.querySelector('.fx-knobs');
    let draws = [];
    if (src.kind === 'mirror') {
      box.className = 'fx-axis';
      box.setAttribute('role', 'group');
      box.setAttribute('aria-label', 'Mirror');
      for (const [v, label] of AXES) {
        const a = document.createElement('button');
        a.type = 'button';
        a.dataset.a = `axis-${v}`;
        a.textContent = label;
        a.onclick = () => { const x = units[mine()]; if (x.axis === v) return; x.axis = v; e.fill(x); changed(); };
        box.append(a);
      }
    }
    // The knobs read and write `u`, which always stands for this unit's entry.
    e.fill = x => {
      for (const k of kind.knobs) Object.defineProperty(u, k.key, { configurable: true, enumerable: true, get: () => x[k.key], set: v => { x[k.key] = v; } });
      u.kind = x.kind;
      if (!draws.length && kind.knobs.length) { const ks = kind.knobs.map(k => knob(u, k)); box.append(...ks); draws = ks.map(k => k.draw); }
      draws.forEach(d => d());
      e.classList.toggle('bypassed', !isOn(x));
      b('on').setAttribute('aria-pressed', String(isOn(x)));
      text(b('on'), isOn(x) ? 'On' : 'Off');
      if (x.kind === 'mirror') for (const [v] of AXES) b(`axis-${v}`).setAttribute('aria-pressed', String((x.axis || 'x') === v));
    };
    e.fill(src);
    return e;
  }

  // ---------- Order ----------
  function shift(from, to, by) {
    if (from === to || to < 0 || to >= units.length) return;
    const [u] = units.splice(from, 1);
    units.splice(to, 0, u);
    build();
    changed();
    say(`${KINDS[u.kind].name} is now ${to + 1} of ${units.length}`);
    if (by) focusOn(u.key, `[data-a="${by}"]:not(:disabled)`);
    if (by && !list.contains(document.activeElement)) focusOn(u.key, `[data-a="${by === 'up' ? 'down' : 'up'}"]`);
  }
  function drag(e, row) {
    if (e.button || held || units.length < 2) return;
    e.preventDefault();
    const grip = e.currentTarget, from = [...list.children].indexOf(row), scroller = root.parentElement;
    let to = from;
    grip.setPointerCapture(e.pointerId);
    row.classList.add('held');
    const move = m => {
      if (m.pointerId !== e.pointerId) return;
      const rows = [...list.children], view = scroller.getBoundingClientRect();
      if (m.clientY < view.top + 24) scroller.scrollTop -= 12;
      if (m.clientY > view.bottom - 24) scroller.scrollTop += 12;
      const over = rows.filter((r, i) => i !== from && m.clientY > r.getBoundingClientRect().top + r.offsetHeight / 2).length;
      to = over;
      rows.forEach((r, i) => {
        r.classList.toggle('drop-over', to < from && i === to);
        r.classList.toggle('drop-under', to > from && i === to);
      });
    };
    const stop = () => {
      held = null;
      for (const r of list.children) r.classList.remove('held', 'drop-over', 'drop-under');
      grip.removeEventListener('pointermove', move);
      for (const t of ['pointerup', 'pointercancel', 'lostpointercapture']) grip.removeEventListener(t, end);
    };
    const end = m => { if (m.pointerId !== e.pointerId) return; stop(); if (m.type === 'pointerup') shift(from, to); };
    held = { stop };
    grip.addEventListener('pointermove', move);
    for (const t of ['pointerup', 'pointercancel', 'lostpointercapture']) grip.addEventListener(t, end);
  }

  // ---------- The bar over the units ----------
  $('fxAdd').onclick = () => LCMenu.open($('fxAdd'), Object.keys(KINDS).map(kind => ({
    id: `fx:${kind}`, label: KINDS[kind].name,
    run: () => {
      if (units.length >= MAX || forge()) return;
      units.push({ ...fresh(kind), key: nextKey++ });
      build();
      changed();
      say(`${KINDS[kind].name} added, ${units.length} of ${MAX}`);
      list.lastChild.scrollIntoView({ block: 'nearest' });
    },
  })), { left: true });
  $('fxClear').onclick = () => {
    const back = cleared;
    cleared = back ? null : units;
    units = back || [];
    say(back ? 'Effects are back' : 'Effects cleared. Undo brings them back.');
    build();
    changed(true);
  };
  $('fxFollow').onclick = () => {
    pinned = pinned === null ? cueId : null;
    if (state) render(state, true);
  };
  // From a pad's menu. The pad is not fired.
  function edit(id) {
    pinned = id;
    LCPanels.front('effects');
    if (state) render(state, true);
  }

  window.LCEffects = { render, edit };
})();

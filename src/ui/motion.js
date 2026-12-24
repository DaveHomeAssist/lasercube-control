// Motion editor (T205, media spec v2 section 5.7): an SVG drawing and a list of
// changes over time become a clip any pad can play.
//
// The engine draws every frame (src/motion.rs, POST /api/motion); this page
// edits the recipe and plays what comes back, so the preview is what the pad
// will play. A finished motion is a new item in the media library: pads keep
// the one they have until they are pointed at the new one.
//
// Nothing here changes the output. Space and Esc are BLACKOUT everywhere in
// here, the name field included. P plays, [ and ] step one frame.
(function () {
  'use strict';
  const $ = id => document.getElementById(id);
  const pop = document.documentElement.dataset.pop;
  const chan = 'BroadcastChannel' in window ? new BroadcastChannel('lc-motion') : null;

  const KIND = { draw_on: 'Draw on', draw_off: 'Draw off', trace: 'Trace', transform: 'Move', fade: 'Fade', color: 'Color', visible: 'Show' };
  const EASE = [['linear', 'Even'], ['ease_in', 'Start slow'], ['ease_out', 'End slow'], ['ease_in_out', 'Slow at both ends'], ['step', 'Jump at the end'], ['curve', 'Own curve']];
  const ORDER = [['document', 'As drawn'], ['nearest', 'Beam order'], ['reverse', 'Last first']];
  const RUN = 25;          // frames per request while playing (the engine's limit)
  const MAX_S = 60;

  let source = null;       // { id } of a library item, or { file: { name, data } }
  let item = null;         // the library item this came from
  let look = null;         // the engine's answer about the drawing
  let recipe = null;
  let saved = '';          // the recipe as it is in the library
  let sel = 0, key = 0;    // selected track, and its key or window
  let frames = new Map();  // drawn frames of this recipe, by number
  let about = null;        // { total, duration_s, fps, pps, warnings }
  let rev = 0;             // counts changes to the recipe or the view
  let bad = -1;            // the change the engine refused
  let asking = false, timer = 0;
  let at = 0, shown = '';  // frame at the playhead, and what the canvas holds
  let playing = false, t0 = 0;
  let visible = false, busy = false, opening = 0, dragging = null;

  async function call(body) {
    const res = await fetch('/api/motion', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ ...source, ...body }) });
    const j = await res.json().catch(() => ({}));
    if (!res.ok) throw new Error(j.error || `The engine answered ${res.status}`);
    return j;
  }
  // Written only when it changes: WebKit (the Mac app) drops a click if a label
  // is written again between press and release, even with the same words.
  const put = (el, v) => { if (el.textContent !== v) el.textContent = v; };
  function status(text, kind) {
    put($('moStatus'), text);
    $('moStatus').dataset.kind = kind || '';
  }
  const dirty = () => !!recipe && JSON.stringify(recipe) !== saved;
  const length = () => (about ? about.duration_s : recipe && recipe.duration_s) || 1;
  const round = v => Math.round(v * 1000) / 1000;
  /// A moment on the grid of the frames.
  const snap = s => round(Math.round(s * recipe.fps) / recipe.fps);

  // ---------- Shapes that are left out ----------
  // The recipe has no list of them: a shape that is never shown is a "visible"
  // track with no time in it.
  const isOff = t => t.kind === 'visible' && t.windows.length === 1 && t.windows[0][0] === 0 && t.windows[0][1] === 0;
  const offTrack = id => recipe.tracks.findIndex(t => isOff(t) && t.target === `#${id}`);
  const times = t => (t.keys ? t.keys.map(k => k.t) : t.windows ? t.windows.flat() : [t.from_s, t.to_s]);

  // ---------- Preview ----------
  function changed(quiet) {
    rev++;
    frames = new Map();
    if (!quiet) drawTimeline();
    buttons();
    clearTimeout(timer);
    timer = setTimeout(pump, 30);
  }
  /// One request at a time, always for the newest recipe.
  async function pump() {
    if (asking || !visible || !recipe || bad === rev) return;
    let from = at;
    if (playing && about) {
      // Fetch ahead of the playhead, around the end of the motion too.
      let n = 0;
      while (n < Math.min(about.total, 2 * RUN) && frames.has(from)) { from = (from + 1) % about.total; n++; }
      if (frames.has(from)) return;
    } else if (frames.has(from)) return;
    asking = true;
    const mine = rev, filtered = $('moView').value === 'filtered';
    try {
      const r = await call({ action: 'play', recipe, from, count: playing ? RUN : 1, filtered });
      if (mine !== rev) return;
      about = r;
      r.frames.forEach((f, i) => frames.set(r.from + i, { points: f, count: r.counts[i] }));
      if (at >= r.total) at = r.total - 1;
      const say = [...new Set([...look.warnings, ...r.warnings])];
      if (!busy && $('moStatus').dataset.kind !== 'good') status(say.join(' · '), say.length ? 'warn' : '');
      drawTimeline();
    } catch (e) {
      if (mine !== rev) return;
      bad = rev;
      about = null;
      status(e.message, 'bad');
    } finally {
      asking = false;
      buttons();
      if (mine !== rev || (visible && bad !== rev)) setTimeout(pump, 0);
    }
  }
  const points = f => f.map(([x, y, c]) => ({ x: x / 1000, y: y / 1000, lit: c >= 0, r: c >> 16 & 255, g: c >> 8 & 255, b: c & 255 }));

  let liveAt = 0, lookAt = 0, filterKey = '';
  function tick(now) {
    if (!visible) return;
    requestAnimationFrame(tick);
    const cv = $('moOut'), dpr = window.devicePixelRatio || 1;
    const w = Math.round(cv.clientWidth * dpr), h = Math.round(cv.clientHeight * dpr);
    if (w && h && (cv.width !== w || cv.height !== h)) { cv.width = w; cv.height = h; shown = ''; }
    if (playing && about) {
      const n = Math.floor((now - t0) / 1000 * about.fps);
      if (n >= about.total && !$('moLoop').checked) { at = about.total - 1; play(false); }
      // A frame that is not here yet holds the clock instead of being skipped.
      else if (frames.has(n % about.total)) at = n % about.total;
      else t0 = now - at / about.fps * 1000;
      pump();
    }
    const f = frames.get(at), k = `${rev} ${at} ${!!f}`;
    if (k !== shown && (f || bad === rev)) {
      shown = k;
      window.LCMedia.plot(cv, f ? points(f.points) : []);
      const c = cv.getContext('2d'), s = Math.min(cv.width, cv.height);
      c.strokeStyle = getComputedStyle(cv).getPropertyValue('--av-stage-line') || 'gray';
      c.lineWidth = dpr;
      c.strokeRect((cv.width - s) / 2 + 1, (cv.height - s) / 2 + 1, s - 2, s - 2); // what the laser can reach
      playhead();
    }
    const st = typeof state !== 'undefined' && state;
    // New zones or a new dimmer change what the filter lets through.
    if (now - lookAt > 400 && $('moView').value === 'filtered' && st) {
      lookAt = now;
      const fk = JSON.stringify([st.safety, st.pps]);
      if (filterKey && fk !== filterKey) changed(true);
      filterKey = fk;
    }
    // While the laser is on, the real output stays in view over the editor.
    const on = st && st.output_state === 'laser_on';
    $('moLive').hidden = !on;
    if (on && now - liveAt >= 60) { liveAt = now; window.LCMedia.plot($('moLive'), st.preview || []); }
  }
  function play(on) {
    playing = on;
    if (on) {
      if (about && at >= about.total - 1) at = 0;
      t0 = performance.now() - at / (about ? about.fps : recipe.fps) * 1000;
    }
    put($('moPlay'), on ? 'Pause' : 'Play');
    pump();
  }
  function seek(frame) {
    if (playing) play(false);
    at = Math.max(0, Math.min(frame, about ? about.total - 1 : 0));
    playhead();
    pump();
  }

  // ---------- Timeline ----------
  const place = s => `${Math.max(0, Math.min(1, s / (dragging ? dragging.len : length()))) * 100}%`;
  function playhead() {
    if (!recipe) return;
    const x = place(at / (about ? about.fps : recipe.fps));
    for (const n of $('moTime').querySelectorAll('.mo-now')) n.style.left = x;
    const f = frames.get(at);
    put($('moRead'), about ? [`frame ${at + 1} of ${about.total}`, `${(at / about.fps).toFixed(2)} / ${about.duration_s.toFixed(2)} s`,
      f && `${f.count} points`, f && f.count > 0 && `${Math.round(about.pps / f.count)} redraws/s`, about.warnings.length && `${about.warnings.length} warning${about.warnings.length > 1 ? 's' : ''}`].filter(Boolean).join(' · ') : '');
    const s = $('moScrub');
    s.setAttribute('aria-valuemax', length().toFixed(2));
    s.setAttribute('aria-valuenow', (at / recipe.fps).toFixed(2));
    s.setAttribute('aria-valuetext', `${(at / recipe.fps).toFixed(2)} seconds`);
  }
  const make = (tag, cls, props) => Object.assign(document.createElement(tag), { className: cls || '' }, props);
  function drawTimeline() {
    if (!recipe) return;
    const len = dragging ? dragging.len : length();
    const step = [0.1, 0.2, 0.5, 1, 2, 5, 10].find(s => len / s <= 12) || 10;
    const ticks = [];
    for (let s = 0; s <= len + 1e-6; s += step) {
      const u = make('u');
      u.dataset.s = String(round(s));
      u.style.left = place(s);
      ticks.push(u);
    }
    $('moScrub').replaceChildren(...ticks, make('i', 'mo-now'));
    const rows = [];
    recipe.tracks.forEach((t, i) => {
      if (isOff(t)) return;
      const row = make('div', 'mo-line'), name = make('button', '', { type: 'button', textContent: `${KIND[t.kind]}: ${t.target === '*' ? 'all' : t.target}` });
      row.dataset.on = i === sel ? '1' : '';
      row.dataset.track = i;
      name.setAttribute('aria-pressed', String(i === sel));
      name.onclick = () => select(i, 0);
      const rail = make('div', 'mo-rail'), ts = times(t);
      for (let k = 0; k + 1 < ts.length; k += t.keys ? 1 : 2) {
        const bar = make('i', 'mo-span');
        bar.style.left = place(ts[k]);
        bar.style.right = `calc(100% - ${place(ts[k + 1])})`;
        rail.append(bar);
      }
      ts.forEach((s, k) => {
        const d = make('b', 'mo-key', { title: `${s} s` });
        d.style.left = place(s);
        d.dataset.k = k;
        d.dataset.on = i === sel && (t.keys ? k === key : t.windows ? k >> 1 === key : false) ? '1' : '';
        rail.append(d);
      });
      rail.append(make('i', 'mo-now'));
      row.append(name, rail);
      rows.push(row);
    });
    $('moTracks').replaceChildren(...rows);
    playhead();
  }
  /// Move one time of a track, kept in order with the ones beside it.
  function setTime(t, k, s) {
    const ts = times(t);
    // Windows may touch, and their starts only have to stay in order.
    const v = Math.min(k + 1 < ts.length ? ts[k + 1] : MAX_S, Math.max(k ? ts[k - 1] : 0, s));
    if (t.keys) t.keys[k].t = v;
    else if (t.windows) t.windows[k >> 1][k & 1] = v;
    else t[k ? 'to_s' : 'from_s'] = v;
  }
  function wireTimeline() {
    const box = $('moTime');
    const secs = (e, rail) => {
      const r = rail.getBoundingClientRect();
      return Math.max(0, Math.min(1, (e.clientX - r.left) / r.width)) * dragging.len;
    };
    box.addEventListener('pointerdown', e => {
      const rail = e.target.closest('.mo-rail');
      if (!rail || e.button !== 0) return;
      const row = rail.closest('.mo-line'), dot = e.target.closest('.mo-key');
      dragging = { len: length(), x: e.clientX, moved: false, pointer: e.pointerId, rail: rail.id ? null : Number(row.dataset.track) };
      if (dot) {
        const i = Number(row.dataset.track), k = Number(dot.dataset.k);
        dragging.track = i; dragging.k = k;
        select(i, recipe.tracks[i].windows ? k >> 1 : recipe.tracks[i].keys ? k : 0);
      } else seek(Math.round(secs(e, rail) * recipe.fps));
      box.setPointerCapture(e.pointerId); // the rows are drawn again while a key moves
      e.preventDefault();
    });
    box.addEventListener('pointermove', e => {
      if (!dragging || e.pointerId !== dragging.pointer) return;
      if (!dragging.moved && Math.abs(e.clientX - dragging.x) < 3) return;
      dragging.moved = true;
      const s = secs(e, $('moScrub')); // every rail has the same width
      if (dragging.track === undefined) { seek(Math.round(s * recipe.fps)); return; }
      setTime(recipe.tracks[dragging.track], dragging.k, snap(s));
      syncFields();
      changed();
    });
    const end = e => {
      if (!dragging || e.pointerId !== dragging.pointer) return;
      dragging = null;
      drawTimeline();
    };
    box.addEventListener('pointerup', end);
    box.addEventListener('pointercancel', end);
    $('moScrub').addEventListener('keydown', e => {
      const go = { ArrowLeft: at - 1, ArrowRight: at + 1, Home: 0, End: about ? about.total - 1 : 0 }[e.key];
      if (go !== undefined) { e.preventDefault(); seek(go); }
    });
  }

  // ---------- Settings ----------
  let fields = [];         // [element, value from the recipe]
  function syncFields() {
    for (const [el, get] of fields) {
      const v = String(get() ?? '');
      if (document.activeElement !== el && el.value !== v) el.value = v;
    }
  }
  function field(box, name, get, set, o = {}) {
    const l = make('label', o.wide ? 'wide' : '');
    l.append(name);
    let el;
    if (o.options) {
      el = document.createElement('select');
      el.append(...o.options.map(([v, t]) => new Option(t, v)));
      el.id = `mo-${o.id}`;
      l.htmlFor = el.id;
    } else {
      el = Object.assign(document.createElement('input'), { type: o.type || 'number', step: o.step || 'any' });
      if (o.min !== undefined) el.min = o.min;
      if (o.max !== undefined) el.max = o.max;
      if (o.empty) el.placeholder = 'not set';
    }
    if (o.title) el.title = o.title;
    el.value = String(get() ?? '');
    const take = () => {
      let v = el.value;
      if (el.type === 'number') {
        v = v.trim() === '' ? null : Number(v);
        const wrong = v === null ? !o.empty || el.validity.badInput : !(v >= (o.min ?? -Infinity) && v <= (o.max ?? Infinity));
        el.setAttribute('aria-invalid', String(wrong));
        if (wrong) return;
      }
      set(v);
      status('');
      changed();
      if (o.redraw) drawTrack();
    };
    el.addEventListener(o.options ? 'change' : 'input', take);
    // Leaving a field with something unusable in it brings the real value back.
    if (!o.options) el.addEventListener('blur', () => { el.removeAttribute('aria-invalid'); el.value = String(get() ?? ''); });
    fields.push([el, get]);
    l.append(el);
    box.append(l);
    return el;
  }
  function easing(box, o) {
    const own = () => typeof o.easing === 'object';
    field(box, 'Speed', () => own() ? 'curve' : o.easing || 'linear', v => { o.easing = v === 'curve' ? { cubic_bezier: [0.4, 0, 0.2, 1] } : v; }, { id: 'ease', options: EASE, wide: true, redraw: true });
    if (own()) ['X1', 'Y1', 'X2', 'Y2'].forEach((n, i) => field(box, `Curve ${n}`, () => round(o.easing.cubic_bezier[i]), v => { o.easing.cubic_bezier[i] = v; }, i % 2 ? { step: 0.05, min: -10, max: 10 } : { step: 0.05, min: 0, max: 1 }));
  }
  function button(name, run, title) {
    const b = make('button', '', { type: 'button', textContent: name, title: title || '' });
    b.onclick = run;
    return b;
  }
  /// A value that only one key has holds for the whole track. Setting it on a
  /// later key means a change, so the first key gets the resting value.
  function start0(k, name, rest) {
    const keys = recipe.tracks[sel].keys;
    if (keys[0] !== k && !keys.some(x => x[name] !== undefined && x[name] !== null)) keys[0][name] = rest;
  }
  const part = (k, name, scale = 1, rest = 0) => [() => k[name] === undefined || k[name] === null ? null : round(k[name] * scale), v => {
    if (v === null) { delete k[name]; return; }
    start0(k, name, rest);
    k[name] = v / scale;
  }];
  const pair = (k, name, i, rest) => [() => k[name] ? round(k[name][i]) : null, v => {
    if (v === null) { delete k[name]; return; }
    start0(k, name, [rest, rest]);
    if (!k[name]) k[name] = [rest, rest];
    k[name][i] = v;
  }];

  function drawTrack() {
    fields = fields.filter(f => !$('moTrack').contains(f[0]));
    const box = $('moTrack'), t = recipe.tracks[sel];
    // The keyboard stays at the same place in the fields that replace these.
    // Later, because pick.js adds its buttons after this.
    const stops = () => [...box.querySelectorAll('button, input')], had = stops().indexOf(document.activeElement);
    if (had >= 0) setTimeout(() => { const n = stops()[had]; if (n && document.activeElement === document.body) n.focus({ preventScroll: true }); }, 0);
    box.replaceChildren();
    if (!t || isOff(t)) return;
    const h = make('h3', '', { textContent: KIND[t.kind] });
    h.append(button('Remove track', () => {
      recipe.tracks.splice(sel, 1);
      const left = recipe.tracks.map((x, i) => isOff(x) ? -1 : i).filter(i => i >= 0);
      select(left.find(i => i >= sel) ?? left[left.length - 1] ?? 0, 0);
      changed();
    }));
    box.append(h);
    const grid = make('div', 'mo-fields');
    const ids = [...new Set(look.elements.filter(e => e.id).map(e => `#${e.id}`))];
    if (t.target !== '*' && !ids.includes(t.target)) ids.push(t.target);
    field(grid, 'Changes', () => t.target, v => { t.target = v; }, { id: 'target', options: [['*', 'Everything'], ...ids.map(i => [i, i])], wide: true });
    const time = (name, k) => field(grid, name, () => times(t)[k], v => setTime(t, k, v), { step: 0.1, min: 0, max: MAX_S });

    if (t.keys || t.windows) {
      const list = t.keys || t.windows;
      key = Math.min(key, list.length - 1);
      const bar = make('div', 'mo-keys');
      list.forEach((k, i) => {
        const b = button(t.keys ? `Key ${i + 1}` : `Part ${i + 1}`, () => { select(sel, i); if (t.keys) seek(Math.round(k.t * recipe.fps)); });
        b.setAttribute('aria-pressed', String(i === key));
        bar.append(b);
      });
      bar.append(button('Add at playhead', addKey), button('Remove', () => { list.splice(key, 1); select(sel, Math.max(0, key - 1)); changed(); }, 'Remove the selected one'));
      bar.lastChild.disabled = list.length < 2;
      box.append(bar);
    }
    if (t.windows) {
      time('Show from (s)', key * 2);
      time('Until (s)', key * 2 + 1);
    } else if (t.keys) {
      const k = t.keys[key], opt = { empty: true };
      time('At (s)', key);
      if (t.kind === 'transform') {
        if (k.scale_xy) {
          field(grid, 'Width (x)', ...pair(k, 'scale_xy', 0, 1), { ...opt, step: 0.05, min: -100, max: 100 });
          field(grid, 'Height (x)', ...pair(k, 'scale_xy', 1, 1), { ...opt, step: 0.05, min: -100, max: 100 });
        } else field(grid, 'Size (%)', ...part(k, 'scale', 100, 1), { ...opt, step: 5, min: -10000, max: 10000 });
        field(grid, 'Turn (degrees)', ...part(k, 'rotate_deg'), { ...opt, step: 5, title: 'Positive turns left' });
        field(grid, 'Lean (degrees)', ...part(k, 'skew_deg'), { ...opt, step: 5, min: -80, max: 80 });
        field(grid, 'Move X', ...pair(k, 'translate', 0, 0), { ...opt, step: 0.05, min: -100, max: 100, title: 'The laser reaches from -1 to 1' });
        field(grid, 'Move Y', ...pair(k, 'translate', 1, 0), { ...opt, step: 0.05, min: -100, max: 100, title: 'The laser reaches from -1 to 1' });
        field(grid, 'Center X', () => round(t.pivot[0]), v => { t.pivot[0] = v; }, { step: 0.05, min: -100, max: 100, title: 'Turns and sizes around this point, for every key' });
        field(grid, 'Center Y', () => round(t.pivot[1]), v => { t.pivot[1] = v; }, { step: 0.05, min: -100, max: 100, title: 'Turns and sizes around this point, for every key' });
      } else if (t.kind === 'fade') field(grid, 'Brightness (%)', ...part(k, 'opacity', 100), { step: 5, min: 0, max: 100 });
      else field(grid, 'Color', () => hex(k.stroke), v => { k.stroke = v; }, { type: 'color' });
      if (key > 0) easing(grid, k);
    } else {
      time('From (s)', 0);
      time('To (s)', 1);
      if (t.kind === 'trace') field(grid, 'Lit piece (%)', ...part(t, 'window', 100), { step: 5, min: 1, max: 100 });
      field(grid, 'Wait per shape (s)', () => t.stagger_s || 0, v => { t.stagger_s = v; }, { step: 0.05, min: 0, max: MAX_S, title: 'Each shape starts this much after the one before' });
      field(grid, 'Order', () => t.order || 'document', v => { t.order = v; }, { id: 'order', options: ORDER });
      easing(grid, t);
    }
    box.append(grid);
  }
  /// Any color the engine reads, as the color field wants it.
  function hex(c) {
    const cv = document.createElement('canvas').getContext('2d');
    cv.fillStyle = '#ffffff';
    cv.fillStyle = c;
    return /^#[0-9a-f]{6}$/.test(cv.fillStyle) ? cv.fillStyle : '#ffffff';
  }
  function select(i, k) {
    sel = i; key = k;
    drawTrack();
    drawTimeline();
  }
  /// A new key takes the values of the one before it.
  function addKey() {
    const t = recipe.tracks[sel], now = snap(at / recipe.fps);
    if (t.windows) {
      const last = t.windows[t.windows.length - 1][1];
      const from = Math.max(now, last);
      t.windows.push([from, Math.min(MAX_S, round(from + 0.5))]);
      select(sel, t.windows.length - 1);
    } else {
      let i = t.keys.findIndex(k => k.t > now);
      if (i < 0) i = t.keys.length;
      t.keys.splice(i, 0, { ...structuredClone(t.keys[Math.max(0, i - 1)]), t: now, easing: 'linear' });
      select(sel, i);
    }
    status('');
    changed();
  }
  function addTrack() {
    const kind = $('moKind').value, end = round(length()), now = snap(at / recipe.fps);
    const from = now < end - 0.1 ? now : 0;
    const t = { target: '*', kind };
    if (kind === 'transform') Object.assign(t, { pivot: [0, 0], keys: [{ t: from, scale: 1, rotate_deg: 0, easing: 'linear' }, { t: end, scale: 1.2, rotate_deg: 15, easing: 'ease_in_out' }] });
    else if (kind === 'fade') t.keys = [{ t: from, opacity: 1, easing: 'linear' }, { t: end, opacity: 0, easing: 'linear' }];
    else if (kind === 'color') t.keys = [{ t: from, stroke: '#00ff50', easing: 'linear' }, { t: end, stroke: '#ff00ff', easing: 'linear' }];
    else if (kind === 'visible') t.windows = [[from, end]];
    else Object.assign(t, { from_s: from, to_s: end, easing: 'linear', stagger_s: 0, order: 'document' }, kind === 'trace' && { window: 0.2 });
    recipe.tracks.push(t);
    status('');
    select(recipe.tracks.length - 1, t.keys ? 1 : 0);
    changed();
  }

  function drawShapes() {
    put($('moShapeCount'), String(look.elements.length));
    $('moShapeList').replaceChildren(...look.elements.map(e => {
      const l = make('label'), box = make('input', '', { type: 'checkbox' }), name = make('span', '', { textContent: `${e.tag}${e.id ? ` #${e.id}` : ''}` });
      l.style.paddingLeft = `${8 + 12 * Math.min(6, e.depth)}px`;
      box.checked = !e.id || offTrack(e.id) < 0;
      l.dataset.off = box.checked ? '' : '1';
      // Only a shape with an id can be told apart in the recipe.
      box.disabled = !e.id;
      if (!e.id) l.title = 'This shape has no id in the SVG, so it can only change together with everything.';
      box.onchange = () => {
        const i = offTrack(e.id);
        if (box.checked && i >= 0) { recipe.tracks.splice(i, 1); if (sel > i) sel--; }
        // Last in the list, so the other tracks keep their places.
        else if (!box.checked && i < 0) recipe.tracks.push({ target: `#${e.id}`, kind: 'visible', windows: [[0, 0]] });
        l.dataset.off = box.checked ? '' : '1';
        status('');
        changed();
      };
      box.onkeydown = x => { if (x.key === 'Enter') { x.preventDefault(); box.click(); } };
      l.append(box, name, make('small', '', { textContent: e.has_animation ? 'moves' : '' }));
      return l;
    }));
  }
  function drawAll() {
    fields = [];
    const set = (id, get, put_) => {
      const el = $(id);
      el.value = String(get() ?? '');
      el.removeAttribute('aria-invalid');
      el.oninput = () => {
        const v = el.value.trim() === '' ? null : Number(el.value);
        const wrong = v === null ? id !== 'moLen' || el.validity.badInput : !(v >= Number(el.min) && v <= Number(el.max));
        el.setAttribute('aria-invalid', String(wrong));
        if (wrong) return;
        put_(v);
        status('');
        changed();
      };
      el.onblur = () => { el.removeAttribute('aria-invalid'); el.value = String(get() ?? ''); };
      fields.push([el, get]);
    };
    set('moLen', () => recipe.duration_s, v => { if (v === null) delete recipe.duration_s; else recipe.duration_s = v; });
    set('moFps', () => recipe.fps, v => { const s = at / recipe.fps; recipe.fps = Math.round(v); at = Math.round(s * recipe.fps); if (playing) play(true); });
    set('moPts', () => recipe.points_per_frame, v => { recipe.points_per_frame = Math.round(v); });
    $('moPlayback').value = recipe.playback;
    drawShapes();
    sel = Math.max(0, recipe.tracks.findIndex(t => !isOff(t)));
    select(sel, 0);
  }
  function buttons() {
    const no = busy || !recipe || !about || bad === rev;
    for (const id of ['moSave', 'moPad']) $(id).disabled = no;
  }

  // ---------- Saving ----------
  async function save() {
    if (busy || $('moSave').disabled) return null;
    // Unchanged since it was saved: there is nothing to make again.
    if (item && !dirty()) { status(`“${item.name}” is in Clips.`, 'good'); return item; }
    busy = true; buttons();
    const mine = JSON.stringify(recipe), from = opening;
    status('Drawing every frame…');
    try {
      const made = await call({ action: source.id ? 'rebake' : 'bake', recipe: JSON.parse(mine), name: $('moName').value });
      if (from === opening) { item = made; saved = mine; put($('moFile'), title()); }
      await window.LCMedia.added(made.id);
      const n = made.warnings.length;
      status([`“${made.name}” is in Clips. ${made.frames} frames, up to ${made.max_points} points.`, ...made.warnings].join(' · '), n ? 'warn' : 'good');
      return made;
    } catch (e) {
      status(e.message, 'bad');
      return null;
    } finally {
      busy = false; buttons();
    }
  }

  // ---------- Opening ----------
  const title = () => `${look.file}${item && item.kind === 'Motion' ? ` · ${item.name}` : ''}${look.animations.length ? ` · ${look.animations.length} of its own animation${look.animations.length > 1 ? 's' : ''}` : ''}`;
  function show(on) {
    if (visible === on) return;
    visible = on;
    $('motionEd').hidden = !on;
    document.body.dataset.studio = on || !$('studio').hidden || !$('textEd').hidden ? 'on' : '';
    if (on) { shown = ''; requestAnimationFrame(tick); } else if (playing) play(false);
  }
  /// Another editor takes the place. What is here stays for the next time.
  function hide() { if (!pop) show(false); }
  async function mayLeave(what) {
    if (!dirty()) return true;
    return await ask('This motion is not in Clips', `${what} drops the changes. Nothing on a pad or on air changes.`, [
      { label: 'Keep editing', value: 'no', focus: true }, { label: 'Drop changes', value: 'yes', cls: 'danger' }]) === 'yes';
  }
  /// Open a drawing: a library item (SVG or Motion), or an SVG file.
  async function open(it, file) {
    if (pop) { if (chan) chan.postMessage({ item: it || null, file: file || null }); return; }
    if (!await mayLeave('Opening another drawing')) { front(); return; }
    const mine = ++opening;
    let from, next;
    try {
      if (it) from = { id: it.id };
      else {
        if (file.size > 25 * 1024 * 1024) throw new Error('That SVG is larger than 25 MB.');
        const url = await new Promise((ok, no) => { const r = new FileReader(); r.onload = () => ok(r.result); r.onerror = () => no(new Error('That file could not be read.')); r.readAsDataURL(file); });
        from = { file: { name: file.name, data: url.slice(url.indexOf(',') + 1) } };
      }
      const res = await fetch('/api/motion', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ action: 'inspect', ...from }) });
      next = await res.json().catch(() => ({}));
      if (!res.ok) throw new Error(next.error || `The engine answered ${res.status}`);
    } catch (e) {
      if (mine !== opening) return;
      if (visible) status(e.message, 'bad'); else window.LCMedia.say(e.message);
      return;
    }
    if (mine !== opening) return;
    source = from; item = it || null; look = next; recipe = next.recipe;
    for (const t of recipe.tracks) if (t.kind === 'transform' && !t.pivot) t.pivot = [0, 0];
    saved = it && it.kind === 'Motion' ? JSON.stringify(recipe) : '';
    // A still drawing starts with something to see. One with motion of its own
    // plays that.
    if (!saved && !recipe.tracks.length && !look.animations.length) {
      recipe.duration_s = 3;
      recipe.tracks.push({ target: '*', kind: 'draw_on', from_s: 0, to_s: 1.5, easing: 'ease_out', stagger_s: 0, order: 'document' });
    }
    // Opened and closed again without a change is not a loss.
    if (!saved) saved = JSON.stringify(recipe), item = null;
    about = null; at = 0; bad = -1;
    $('moName').value = it ? it.name : file.name.replace(/\.svg$/i, '').slice(0, 40);
    put($('moFile'), title());
    status('');
    front();
    drawAll();
    changed();
    play(!reduceMotion.matches);
    $('moPlay').focus({ preventScroll: true });
  }
  function front() {
    window.LCText.close();
    if (!$('studio').hidden) $('vsClose').click();
    if (!$('mediaBrowser').hidden) $('mbClose').click();
    show(true);
    pump();
  }
  /// From the Add menu: the motion left unfinished, or a drawing to choose.
  function start() {
    if (!pop && !visible && dirty()) { front(); return; }
    $('moPick').click();
  }
  async function close() {
    if (pop || !visible || !await mayLeave('Closing')) return;
    saved = JSON.stringify(recipe);
    show(false);
    $('btnMediaAdd').focus({ preventScroll: true });
  }

  window.LCMotion = { open, start, hide };
  $('moPick').onchange = e => {
    const f = e.target.files && e.target.files[0];
    e.target.value = '';
    if (f) open(null, f);
  };
  if (pop) return;

  wireTimeline();
  $('moOpen').onclick = () => $('moPick').click();
  $('moClose').onclick = close;
  $('moPlay').onclick = () => play(!playing);
  $('moAdd').onclick = addTrack;
  $('moView').addEventListener('change', () => {
    put($('moTag'), $('moView').value === 'filtered' ? 'Through the output filter, as the settings are now' : 'Source, before the output filter');
    filterKey = '';
    changed(true);
  });
  $('moPlayback').addEventListener('change', e => { if (!recipe) return; recipe.playback = e.target.value; status(''); changed(); });
  $('moSave').onclick = save;
  $('moPad').onclick = async () => {
    const made = await save();
    if (made) { show(false); window.LCMedia.assignItem(made.id); }
  };
  window.addEventListener('keydown', e => {
    if (!visible || e.ctrlKey || e.metaKey || e.altKey || document.body.dataset.asking || LCSetup.page) return;
    const el = document.activeElement;
    if (isTextEntry(el) && el.type !== 'number' || $('pickList') && !$('pickList').hidden) return;
    if ((e.key === 'p' || e.key === 'P') && !e.repeat) play(!playing);
    else if (e.key === '[') seek(at - 1);
    else if (e.key === ']') seek(at + 1);
    else return;
    e.preventDefault();
  });
  if (chan) chan.onmessage = e => { if (e.data && (e.data.item || e.data.file)) open(e.data.item, e.data.file); };
})();

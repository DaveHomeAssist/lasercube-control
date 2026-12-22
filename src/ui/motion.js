// Motion editor (T205, media spec v2 5.7).
// Stage becomes the editor canvas; live output stays in the PiP. Space and Esc
// stay Blackout. P plays, [ and ] step one frame. Nothing here arms.
(function () {
  'use strict';
  const $ = id => document.getElementById(id);
  const SVG_FIXTURE_HINT = 'Choose an SVG to start a motion clip';

  let open = false;
  let dirty = false;
  let svgText = '';
  let fileName = 'motion.svg';
  let fileB64 = '';
  let recipe = null;
  let inspect = null;
  let t = 0;
  let playing = false;
  let filtered = false;
  let selectedTrack = 0;
  let previewTimer = 0;
  let playTimer = 0;
  let lastItem = null;

  const defaultRecipe = () => ({
    format: 'lasercube-motion', version: 1,
    duration_s: 2, fps: 25, playback: 'loop', points_per_frame: 500,
    tracks: [
      { target: '*', kind: 'draw_on', from_s: 0, to_s: 1, easing: 'ease_out', stagger_s: 0, order: 'document' },
      { target: '*', kind: 'transform', pivot: [0, 0], keys: [
        { t: 1, scale: 1, rotate_deg: 0 },
        { t: 2, scale: 1.1, rotate_deg: 12, easing: 'ease_in_out' },
      ] },
    ],
  });

  async function call(body) {
    const res = await fetch('/api/motion', {
      method: 'POST', headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(body),
    });
    const j = await res.json().catch(() => ({}));
    if (!res.ok) throw new Error(j.error || `motion ${res.status}`);
    return j;
  }
  function note(msg, bad) {
    const el = $('motionNote');
    if (!el) return;
    el.textContent = msg || '';
    el.dataset.bad = bad ? '1' : '';
  }
  function b64(buf) {
    const u = new Uint8Array(buf);
    let s = '';
    for (let i = 0; i < u.length; i++) s += String.fromCharCode(u[i]);
    return btoa(s);
  }
  function filePayload() {
    return { name: fileName, data: fileB64 };
  }

  function setOpen(on) {
    open = on;
    document.body.dataset.motion = on ? 'on' : 'off';
    $('motionTimeline').hidden = !on;
    $('motionScope').hidden = !on;
    $('liveMini').hidden = !on && !(typeof state !== 'undefined' && state && state.blind);
    $('motionPanel').hidden = !on;
    if (on) {
      rackTab = 'clips';
      if (typeof render === 'function') render();
    }
  }

  async function startFromFile(file) {
    const buf = await file.arrayBuffer();
    fileName = file.name || 'motion.svg';
    fileB64 = b64(buf);
    svgText = new TextDecoder().decode(buf);
    recipe = defaultRecipe();
    inspect = await call({ action: 'inspect', file: filePayload() });
    dirty = true;
    t = recipe.duration_s;
    selectedTrack = 0;
    setOpen(true);
    drawPanel();
    drawTimeline();
    schedulePreview();
    note(inspect.warnings && inspect.warnings.length ? inspect.warnings.join(' · ') : '');
  }

  async function startFromItem(id) {
    inspect = await call({ action: 'inspect', id });
    svgText = inspect.svg || '';
    fileName = (inspect.elements && inspect.elements[0] && inspect.elements[0].id) ? `${inspect.elements[0].id}.svg` : 'motion.svg';
    fileB64 = btoa(unescape(encodeURIComponent(svgText)));
    recipe = inspect.recipe || defaultRecipe();
    dirty = false;
    t = recipe.duration_s;
    setOpen(true);
    drawPanel();
    drawTimeline();
    schedulePreview();
  }

  function drawPanel() {
    if (!open) return;
    const els = (inspect && inspect.elements) || [];
    $('motionElements').replaceChildren(...els.map(e => {
      const row = document.createElement('label');
      row.className = 'motion-el';
      const cb = document.createElement('input');
      cb.type = 'checkbox';
      cb.checked = true;
      cb.dataset.id = e.id || '';
      const span = document.createElement('span');
      span.textContent = `${e.tag}${e.id ? ' #' + e.id : ''} · ${Number(e.path_length || 0).toFixed(1)}`;
      row.append(cb, span);
      return row;
    }));
    $('motionTrackList').replaceChildren(...recipe.tracks.map((tr, i) => {
      const b = document.createElement('button');
      b.type = 'button';
      b.textContent = `${tr.kind} ${tr.target}`;
      b.setAttribute('aria-pressed', String(i === selectedTrack));
      b.onclick = () => { selectedTrack = i; drawPanel(); drawTimeline(); };
      return b;
    }));
    const tr = recipe.tracks[selectedTrack];
    $('motionKind').value = tr ? tr.kind : 'draw_on';
    $('motionTarget').value = tr ? tr.target : '*';
    $('motionFrom').value = tr ? (tr.from_s || 0) : 0;
    $('motionTo').value = tr ? (tr.to_s || recipe.duration_s) : recipe.duration_s;
    $('motionEase').value = tr && typeof tr.easing === 'string' ? tr.easing : 'linear';
    $('motionDur').value = recipe.duration_s;
    $('motionFps').value = recipe.fps;
  }

  function drawTimeline() {
    if (!open) return;
    const dur = Math.max(0.04, recipe.duration_s);
    const rows = recipe.tracks.map((tr, i) => {
      const row = document.createElement('div');
      row.className = 'mt-row';
      const lab = document.createElement('span');
      lab.textContent = tr.kind;
      const rail = document.createElement('div');
      rail.className = 'mt-rail';
      const keys = (tr.keys && tr.keys.length) ? tr.keys.map(k => k.t) : [tr.from_s || 0, tr.to_s || dur];
      for (const kt of keys) {
        const d = document.createElement('i');
        d.className = 'mt-key';
        d.style.left = `${(kt / dur) * 100}%`;
        rail.append(d);
      }
      const head = document.createElement('b');
      head.className = 'mt-head';
      head.style.left = `${(t / dur) * 100}%`;
      rail.append(head);
      row.append(lab, rail);
      row.onclick = () => { selectedTrack = i; drawPanel(); };
      return row;
    });
    $('motionTracks').replaceChildren(...rows);
    const frames = Math.round(recipe.duration_s * recipe.fps);
    $('motionRead').textContent = `${frames} fr · ${recipe.duration_s.toFixed(2)} s · ${recipe.fps} fps · t ${t.toFixed(2)}`;
    $('btnMotionPlay').textContent = playing ? 'Pause' : 'Play';
  }

  function drawPoints(pts) {
    const cv = $('motionScope');
    const ctx = cv.getContext('2d');
    const W = cv.width, H = cv.height;
    ctx.fillStyle = getComputedStyle(document.documentElement).getPropertyValue('--av-stage-bg') || '#06080c';
    ctx.fillRect(0, 0, W, H);
    if (!pts || pts.length < 2) return;
    ctx.lineCap = 'round';
    ctx.lineJoin = 'round';
    ctx.lineWidth = 2;
    for (let i = 1; i < pts.length; i++) {
      const a = pts[i - 1], b = pts[i];
      if (!b.lit) continue;
      ctx.strokeStyle = `rgb(${b.r},${b.g},${b.b})`;
      ctx.beginPath();
      ctx.moveTo((a.x + 1) * 0.5 * W, (1 - (a.y + 1) * 0.5) * H);
      ctx.lineTo((b.x + 1) * 0.5 * W, (1 - (b.y + 1) * 0.5) * H);
      ctx.stroke();
    }
  }

  function schedulePreview() {
    clearTimeout(previewTimer);
    previewTimer = setTimeout(runPreview, 30);
  }
  async function runPreview() {
    if (!open || !recipe) return;
    try {
      const body = { action: 'preview', recipe, t, filtered };
      if (fileB64) body.file = filePayload();
      const j = await call(body);
      drawPoints(j.points || []);
      note('');
    } catch (e) {
      note(e.message, true);
    }
    drawTimeline();
  }

  function step(dir) {
    const dt = 1 / Math.max(1, recipe.fps);
    t = Math.min(recipe.duration_s, Math.max(0, t + dir * dt));
    schedulePreview();
  }
  function togglePlay() {
    playing = !playing;
    clearInterval(playTimer);
    if (playing) {
      playTimer = setInterval(() => {
        t += 1 / recipe.fps;
        if (t >= recipe.duration_s) t = $('motionLoop').checked ? 0 : recipe.duration_s;
        if (t >= recipe.duration_s && !$('motionLoop').checked) { playing = false; clearInterval(playTimer); }
        schedulePreview();
      }, 1000 / recipe.fps);
    }
    drawTimeline();
  }

  function applyFields() {
    const tr = recipe.tracks[selectedTrack];
    if (tr) {
      tr.kind = $('motionKind').value;
      tr.target = $('motionTarget').value || '*';
      tr.from_s = Number($('motionFrom').value) || 0;
      tr.to_s = Number($('motionTo').value) || recipe.duration_s;
      tr.easing = $('motionEase').value;
    }
    recipe.duration_s = Math.min(60, Math.max(0.04, Number($('motionDur').value) || 2));
    recipe.fps = Math.min(60, Math.max(1, Number($('motionFps').value) || 25));
    dirty = true;
    schedulePreview();
    drawTimeline();
  }

  function addTrack() {
    const kind = $('motionAddKind').value;
    const tr = { target: '*', kind, from_s: 0, to_s: recipe.duration_s, easing: 'linear' };
    if (kind === 'transform' || kind === 'fade' || kind === 'color' || kind === 'visible') {
      tr.keys = [{ t: 0, scale: 1, rotate_deg: 0, opacity: 1, stroke: '#ffffff' }, { t: recipe.duration_s, scale: 1, rotate_deg: 0, opacity: 1, stroke: '#ffffff' }];
    }
    if (kind === 'trace') tr.window = 0.2;
    recipe.tracks.push(tr);
    selectedTrack = recipe.tracks.length - 1;
    dirty = true;
    drawPanel();
    drawTimeline();
    schedulePreview();
  }

  async function bake() {
    try {
      const name = ($('motionName').value || fileName.replace(/\.svg$/i, '')).slice(0, 40);
      const item = await call({ action: 'bake', file: filePayload(), recipe, name });
      lastItem = item;
      dirty = false;
      note(`Baked ${item.name}`);
      if (window.LCMedia && LCMedia.render) { /* picker refresh via render hook */ }
      if (typeof window.LCMediaReload === 'function') await window.LCMediaReload();
      close(true);
      if (window.LCMedia && window.LCMedia.select) window.LCMedia.select(item.id);
    } catch (e) {
      note(e.message, true);
    }
  }

  function close(force) {
    if (!force && dirty) {
      $('motionCloseAsk').hidden = false;
      return;
    }
    playing = false;
    clearInterval(playTimer);
    $('motionCloseAsk').hidden = true;
    setOpen(false);
    dirty = false;
  }

  function wire() {
    if (!$('btnMotionNew')) return;
    $('btnMotionNew').onclick = () => $('motionFile').click();
    $('motionFile').onchange = async e => {
      const f = e.target.files && e.target.files[0];
      e.target.value = '';
      if (f) try { await startFromFile(f); } catch (err) { note(err.message, true); }
    };
    $('btnMotionEdit').onclick = async () => {
      const id = window.LCMedia && window.LCMedia.selectedId && window.LCMedia.selectedId();
      if (!id) { note('Select a motion or SVG item first', true); return; }
      try { await startFromItem(id); } catch (e) { note(e.message, true); }
    };
    $('btnMotionPlay').onclick = togglePlay;
    $('btnMotionBake').onclick = bake;
    $('btnMotionClose').onclick = () => close(false);
    $('motionCloseYes').onclick = () => close(true);
    $('motionCloseNo').onclick = () => { $('motionCloseAsk').hidden = true; };
    $('btnMotionAdd').onclick = addTrack;
    $('motionFilter').onchange = () => { filtered = $('motionFilter').value === 'filtered'; schedulePreview(); };
    for (const id of ['motionKind', 'motionTarget', 'motionFrom', 'motionTo', 'motionEase', 'motionDur', 'motionFps']) {
      $(id).addEventListener('change', applyFields);
    }
    window.addEventListener('keydown', e => {
      if (!open) return;
      if (e.key === 'p' || e.key === 'P') { e.preventDefault(); togglePlay(); }
      if (e.key === '[') { e.preventDefault(); step(-1); }
      if (e.key === ']') { e.preventDefault(); step(1); }
    });
  }

  document.body.dataset.motion = 'off';
  wire();
  window.LCMotion = {
    open: () => open,
    startFromFile,
    startFromItem,
    lastItem: () => lastItem,
    recipe: () => recipe,
  };
})();

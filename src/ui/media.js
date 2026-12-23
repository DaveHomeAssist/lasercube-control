// Media picker in the Clips tab (T201, media spec v2 section 4.6).
//
// Browses the media library (GET /api/media), previews an item's source
// frames, and points cue pads at items (POST /api/cue_media). Assigning never
// changes the output: a pad plays its new item from its next fire. Only Play
// and Stop change what is on air, the way pressing a pad does.
//
// Space and Esc stay BLACKOUT in here, the search field included, so search
// ignores spaces instead of needing them. No picker action uses either key.
(function () {
  'use strict';

  const $ = id => document.getElementById(id);
  const CHUNK = 50;        // frames per preview request (the server's limit)
  const MAX_BODY = 40 * 1024 * 1024;
  const MOVIE = /\.(mp4|mov|m4v|webm|mkv|avi|mpe?g|wmv|gif|ogv|3gp)$/i;
  const isMovie = f => MOVIE.test(f.name) || /^video\//.test(f.type);
  const KINDS = {
    All: () => true,
    ILD: i => i.kind === 'Ild',
    SVG: i => i.kind === 'Svg',
    Seq: i => i.kind === 'IldSeq' || i.kind === 'SvgSeq',
    Video: i => i.kind === 'Video',
    Text: i => i.kind === 'Text',
  };
  const KIND_LABEL = { Ild: 'ILD', IldSeq: 'ILD sequence', Svg: 'SVG', SvgSeq: 'SVG sequence', Video: 'Video', Text: 'Text' };
  const MODE_LABEL = { loop: 'Loop', once: 'Once', hold: 'Hold', ping_pong: 'Ping-pong' };

  let lib = { items: [], used_bytes: 0, limit_bytes: 0 };
  let loaded = false;
  let kind = 'All';
  let selected = null;     // item id
  let target = null;       // pad number the picker was opened for
  let assigning = null;    // item waiting for a pad to be clicked
  let visible = false;
  let seenRev = -1;
  let refreshing = false;
  let shownKey = '';

  async function call(url, body) {
    const res = await fetch(url, body === undefined ? {} : {
      method: 'POST', headers: { 'Content-Type': 'application/json' },
      body: typeof body === 'string' ? body : JSON.stringify(body),
    });
    const j = await res.json().catch(() => ({}));
    if (!res.ok) throw new Error(j.error || `${url}: ${res.status}`);
    return j;
  }
  function note(msg, bad) {
    const el = $('mediaNote');
    el.textContent = msg || '';
    el.dataset.bad = bad ? '1' : '';
  }
  // Run one action; say what went wrong instead of throwing it away.
  async function attempt(fn) {
    try { note(''); return await fn(); } catch (e) { note(e.message, true); return null; }
  }
  const item = id => lib.items.find(i => i.id === id) || null;
  const mib = n => (n / 1048576).toFixed(n < 10 * 1048576 ? 1 : 0);

  async function refresh() {
    if (refreshing) return;
    refreshing = true;
    try {
      lib = await call('/api/media');
      loaded = true;
    } catch (e) {
      note(e.message, true);
    } finally {
      refreshing = false;
    }
    if (selected && !item(selected)) selected = null;
    drawList();
    if (typeof state !== 'undefined' && state) render();
  }

  // ---------- List ----------
  const squash = s => s.toLowerCase().replace(/\s+/g, '');
  function shown() {
    const q = squash($('mediaSearch').value);
    return lib.items.filter(i => KINDS[kind](i) && (!q || [i.name, ...i.files].some(n => squash(n).includes(q))));
  }
  const meta = i => `${i.frames} fr · ${Math.round(i.fps)} fps · ${i.max_points} pts · ${MODE_LABEL[i.playback] || i.playback}`;

  function drawList() {
    const items = shown();
    if (!selected && items.length) selected = items[0].id;
    const key = JSON.stringify([items, selected]);
    $('mediaCount').textContent = `${lib.items.length} · ${mib(lib.used_bytes)}/${mib(lib.limit_bytes)} MiB`;
    $('mediaCount').title = `${lib.items.length} item${lib.items.length === 1 ? '' : 's'}, space used of the library limit`;
    $('mediaEmpty').hidden = !loaded || items.length > 0;
    $('mediaEmpty').textContent = lib.items.length ? 'Nothing matches.' : 'No media yet. Drop files here, or press Import. A movie opens the Video studio.';
    if (key === shownKey) return;
    shownKey = key;
    const list = $('mediaList');
    list.hidden = items.length === 0;
    const keep = list.scrollTop;
    list.replaceChildren(...items.map(i => {
      const row = document.createElement('div');
      row.className = 'media-row';
      row.id = 'media-' + i.id;
      row.setAttribute('role', 'option');
      row.setAttribute('aria-selected', String(i.id === selected));
      const thumb = document.createElement('canvas');
      thumb.className = 'media-thumb';
      thumb.width = thumb.height = 96;
      thumb.dataset.id = i.id;
      thumb.dataset.key = `${i.id} ${i.rev}`;
      const text = document.createElement('div');
      text.className = 'media-text';
      const name = document.createElement('div');
      name.className = 'media-name';
      name.textContent = i.name;
      const sub = document.createElement('div');
      sub.className = 'media-meta mono';
      sub.textContent = meta(i);
      text.append(name, sub);
      const side = document.createElement('div');
      side.className = 'media-side';
      side.textContent = KIND_LABEL[i.kind] || i.kind;
      if (i.warnings.length) {
        const w = document.createElement('span');
        w.className = 'media-warn';
        w.textContent = `⚠ ${i.warnings.length}`;
        w.title = i.warnings.join('\n');
        w.setAttribute('aria-label', `${i.warnings.length} warning${i.warnings.length === 1 ? '' : 's'}`);
        side.append(w);
      }
      row.append(thumb, text, side);
      row.onclick = () => select(i.id);
      row.ondblclick = () => startAssign();
      thumbs.observe(thumb);
      return row;
    }));
    list.scrollTop = keep;
    if (selected) list.setAttribute('aria-activedescendant', 'media-' + selected);
  }

  // Scroll the list only: scrollIntoView would also move the pane around it.
  function reveal(id) {
    const list = $('mediaList'), row = $('media-' + id);
    if (!row) return;
    const r = row.getBoundingClientRect(), l = list.getBoundingClientRect();
    if (r.top < l.top) list.scrollTop -= l.top - r.top;
    else if (r.bottom > l.bottom) list.scrollTop += r.bottom - l.bottom;
  }

  function select(id) {
    if (id === selected) return;
    selected = id;
    confirmDelete(false);
    rename(false);
    drawList();
    reveal(id);
    if (state) render();
  }

  // ---------- Drawing ----------
  function plot(cv, points) {
    const c = cv.getContext('2d');
    const W = cv.width, H = cv.height, S = Math.min(W, H);
    c.globalCompositeOperation = 'source-over';
    c.globalAlpha = 1;
    c.fillStyle = stagePaint('--av-stage-bg');
    c.fillRect(0, 0, W, H);
    c.globalCompositeOperation = 'lighter';
    c.lineCap = 'round';
    c.lineWidth = Math.max(1.5, S / 110);
    const px = p => [W / 2 + p.x * S / 2, H / 2 - p.y * S / 2];
    for (let i = 1; i < points.length; i++) {
      const b = points[i];
      if (!b.lit) continue;
      c.strokeStyle = beamColor(b);
      c.beginPath();
      c.moveTo(...px(points[i - 1]));
      c.lineTo(...px(b));
      c.stroke();
    }
    c.globalCompositeOperation = 'source-over';
  }
  const previewUrl = (id, frame, count) => `/api/media/preview?id=${id}&frame=${frame}&count=${count}&max=200`;

  // Thumbnails: the first frame, one request at a time, only for rows in view.
  const thumbPoints = new Map();
  let thumbChain = Promise.resolve();
  const thumbs = new IntersectionObserver(entries => {
    for (const e of entries.filter(x => x.isIntersecting)) {
      thumbs.unobserve(e.target);
      const cv = e.target, { id, key } = cv.dataset;
      thumbChain = thumbChain.then(async () => {
        if (!cv.isConnected) return;
        if (!thumbPoints.has(key)) thumbPoints.set(key, (await call(previewUrl(id, item(id).kind === 'Text' ? item(id).frames >> 1 : 0, 1))).frames[0] || []);
        plot(cv, thumbPoints.get(key));
      }).catch(() => {});
    }
  });

  // Selected preview: plays the source frames at the item's rate and mode.
  // Long items stream in chunks; only the last few are kept.
  const reel = { id: null, chunks: new Map(), waiting: false, t0: 0, last: -1, mode: '' };
  function slot(i, secs) {
    const n = i.frames, step = Math.floor(secs * i.fps);
    if (i.playback === 'once' || i.playback === 'hold') {
      // Shown again after a second, so a one-shot can still be looked at.
      const lap = step % (n + Math.ceil(i.fps));
      return lap < n ? lap : i.playback === 'hold' ? n - 1 : -1;
    }
    if (i.playback === 'ping_pong' && n > 1) {
      const k = step % (2 * n - 2);
      return k < n ? k : 2 * n - 2 - k;
    }
    return step % n;
  }
  async function fetchChunk(id, k) {
    if (reel.waiting) return;
    const rev = reel.rev;
    reel.waiting = true;
    try {
      const p = await call(previewUrl(id, k * CHUNK, CHUNK));
      if (reel.id !== id || reel.rev !== rev) return;
      reel.chunks.set(k, p.frames);
      while (reel.chunks.size > 4) reel.chunks.delete(reel.chunks.keys().next().value);
    } catch (e) {
      if (reel.id === id) { reel.chunks.set(k, []); note(e.message, true); }
    } finally {
      reel.waiting = false;
    }
  }
  function tickPreview() {
    requestAnimationFrame(tickPreview);
    const i = visible && item(selected);
    if (!i || document.hidden) return;
    const cv = $('mediaPreview');
    const dpr = window.devicePixelRatio || 1;
    const w = Math.round(cv.clientWidth * dpr), h = Math.round(cv.clientHeight * dpr);
    if (!w || !h) return;
    if (cv.width !== w || cv.height !== h) { cv.width = w; cv.height = h; reel.last = -2; }
    const mode = `${i.fps} ${i.playback}`;
    if (reel.id !== i.id || reel.rev !== i.rev || reel.mode !== mode) {
      if (reel.id !== i.id || reel.rev !== i.rev) reel.chunks.clear();
      Object.assign(reel, { id: i.id, rev: i.rev, mode, t0: performance.now(), last: -2 });
    }
    const f = reduceMotion.matches ? 0 : slot(i, (performance.now() - reel.t0) / 1000);
    if (f === reel.last) return;
    if (f < 0) { plot(cv, []); reel.last = f; return; }
    const k = Math.floor(f / CHUNK);
    const have = reel.chunks.get(k);
    if (!have) { fetchChunk(i.id, k); return; }
    const next = (k + 1) * CHUNK < i.frames ? k + 1 : 0;
    if (f % CHUNK > CHUNK / 2 && !reel.chunks.has(next)) fetchChunk(i.id, next);
    plot(cv, have[f % CHUNK] || []);
    reel.last = f;
  }

  // ---------- Import ----------
  // Files that share a name and differ in their last number are one sequence;
  // everything else is an item of its own.
  function groups(files) {
    const by = new Map();
    for (const f of files) {
      const m = /^(.*?)(\d+)(\D*)$/.exec(f.name.replace(/\.[^.]*$/, ''));
      const ext = (/\.[^.]*$/.exec(f.name) || [''])[0].toLowerCase();
      const video = ext === '.llvclip' || ext === '.preview';
      const key = m && !video ? `${m[1]}#${m[3]}${ext}`.toLowerCase() : `=${f.name}`;
      if (!by.has(key)) by.set(key, []);
      by.get(key).push(f);
    }
    return [...by.values()];
  }
  /// Any mix of files, from the Import button or dropped on the console.
  /// Movies go to the Video studio, everything else straight to the library.
  async function take(files) {
    const movies = files.filter(isMovie), rest = files.filter(f => !isMovie(f));
    if (rest.length) {
      showClips();
      await importFiles(rest);
    }
    if (movies.length) { window.LCText.close(); window.LCStudio.open(movies); }
  }
  function showClips() {
    if (assigning !== null || target !== null) return;
    rackTab = 'clips';
    if (state) render();
  }
  /// The Video studio or the text editor saved a clip: show it, ready to go on a pad.
  async function added(id) {
    selected = id;
    kind = 'All'; $('mediaSearch').value = ''; drawChips();
    showClips();
    await refresh();
    reveal(id);
  }
  function assignItem(id) {
    selected = id;
    startAssign();
  }
  async function importFiles(files) {
    const before = new Set(lib.items.map(i => i.id));
    const failed = [];
    let added = 0, known = 0, last = null;
    note(`Reading ${files.length} file${files.length === 1 ? '' : 's'}…`);
    for (const group of groups(files)) {
      try {
        const body = JSON.stringify({
          action: 'import', framing: $('clipFraming').value,
          files: await Promise.all(group.map(async f => ({ name: f.name, data: await fileToBase64(f) }))),
        });
        if (body.length > MAX_BODY) throw new Error(`${group[0].name}: too large, one import takes about 30 MB of files`);
        last = await call('/api/media', body);
        if (before.has(last.id)) known++; else added++;
      } catch (e) {
        failed.push(e.message);
      }
    }
    if (last) {
      // Show what was just imported, whatever the filter was.
      kind = 'All'; $('mediaSearch').value = ''; drawChips();
      selected = last.id;
    }
    await refresh();
    if (last) reveal(last.id);
    const said = [];
    if (added) said.push(`${added} imported`);
    if (known) said.push(`${known} already in the library`);
    note(said.concat(failed).join(' · '), failed.length > 0);
  }

  // ---------- Assign ----------
  async function assignTo(pad, id) {
    const next = await attempt(() => call('/api/cue_media', { cue: pad, media: id }));
    if (!next) { rackTab = 'clips'; render(); return; }
    assigning = null; target = null;
    state = next;
    rackTab = 'cues';
    render();
  }
  function startAssign() {
    const i = item(selected);
    if (!i) return;
    if (target !== null) { assignTo(target, i.id); return; }
    assigning = i.id;
    rackTab = 'cues';
    render();
    $('assignCancel').focus({ preventScroll: true });
  }
  function cancelAssign() {
    const back = assigning !== null;
    assigning = null; target = null;
    if (back) rackTab = 'clips';
    render();
  }
  /// A pad was clicked. True when that click chose the pad for an item.
  function padClicked(pad) {
    if (assigning === null) return false;
    assignTo(pad, assigning);
    return true;
  }
  /// An empty pad was clicked: open the picker for it.
  function pickFor(pad) {
    if (padClicked(pad)) return;
    target = pad;
    rackTab = 'clips';
    refresh();
    render();
    $('mediaList').focus({ preventScroll: true });
  }

  // ---------- Selected item ----------
  function rename(on) {
    $('mediaRenameForm').hidden = !on;
    $('mediaActions').hidden = on;
    if (on) { $('mediaName').value = item(selected).name; $('mediaName').select(); }
  }
  function confirmDelete(on) {
    $('mediaDeleteConfirm').hidden = !on;
    $('mediaActions').hidden = on;
    if (on) $('mediaDeleteNo').focus({ preventScroll: true });
  }
  // One queue per item and setting: a newer rate replaces an older one that is
  // still waiting, never another item's change.
  const queues = new Map();
  async function setting(body) {
    const id = selected;
    if (!id) return;
    const key = `${id} ${body.action}`;
    if (!queues.has(key)) queues.set(key, orderedPoster('/api/media'));
    const done = await attempt(() => queues.get(key)(Object.assign({ id }, body)));
    const at = lib.items.findIndex(i => i.id === id);
    if (done && at >= 0) { lib.items[at] = done; drawList(); }
  }

  function render_(s, isVisible) {
    if (assigning !== null && rackTab !== 'cues') assigning = null;
    if (target !== null && rackTab !== 'clips') target = null;
    if (isVisible && (!visible || s.events_rev !== seenRev)) {
      // Another window or an import elsewhere may have changed the library.
      seenRev = s.events_rev;
      refresh();
    }
    visible = isVisible;
    const wait = item(assigning);
    $('assignBar').hidden = assigning === null;
    $('cueGrid').classList.toggle('assigning', assigning !== null);
    if (assigning !== null) $('assignText').textContent = `Choose a pad for ${wait ? wait.name : 'the item'}. The output does not change.`;
    $('pickBar').hidden = target === null;
    if (target !== null) $('pickText').textContent = `Choose media for pad ${target}`;

    const i = item(selected);
    $('mediaSelected').hidden = !i;
    if (!i) return;
    $('btnMediaEdit').hidden = i.kind !== 'Text';
    $('btnMediaAssign').textContent = target === null ? 'Assign to pad…' : `Assign to pad ${target}`;
    if (dragging !== 'clipFps' && document.activeElement !== $('clipFpsNum')) {
      $('clipFps').value = $('clipFpsNum').value = String(Math.round(i.fps));
    }
    if (document.activeElement !== $('clipPlayback')) $('clipPlayback').value = i.playback;
    const m = s.media || {};
    const on = m.playing && m.playing.id === i.id ? m.playing : null;
    const waits = m.pending && m.pending.id === i.id && !s.blind ? m.pending : null;
    const pads = edited(s).cues.filter(c => c.media && c.media.id === i.id).map(c => c.id);
    const parts = [i.name, `${i.frames} fr`, `≤${i.max_points} pts`];
    if (on) parts.push(on.done ? 'done, blank' : `▶ ${on.frame + 1}/${on.frames}`);
    if (pads.length) parts.push(`on pad ${pads.join(', ')}`);
    $('clipInfo').textContent = parts.join(' · ');
    $('mediaNext').hidden = !waits;
    if (waits) $('mediaNext').textContent = `Pad ${waits.cue} · Next fire: ${waits.next}`;
    $('btnClipStop').disabled = !on;
    const w = $('mediaWarnings');
    w.hidden = i.warnings.length === 0;
    if (w.dataset.key !== i.id + i.warnings.length) {
      w.dataset.key = i.id + i.warnings.length;
      w.open = false;
      w.firstElementChild.textContent = `Warnings (${i.warnings.length})`;
      w.lastElementChild.replaceChildren(...i.warnings.map(t => {
        const li = document.createElement('li');
        li.textContent = t;
        return li;
      }));
    }
  }

  function drawChips() {
    $('mediaKinds').replaceChildren(...Object.keys(KINDS).map(k => {
      const b = document.createElement('button');
      b.type = 'button';
      b.className = 'media-chip';
      b.textContent = k;
      b.setAttribute('aria-pressed', String(k === kind));
      b.onclick = () => { kind = k; drawChips(); drawList(); render(); };
      return b;
    }));
  }

  // ---------- Wiring ----------
  $('btnMediaImport').onclick = () => $('clipFiles').click();
  $('clipFiles').onchange = async e => {
    const files = Array.from(e.target.files || []);
    e.target.value = '';
    if (files.length) await take(files);
  };
  $('mediaSearch').addEventListener('input', () => { drawList(); render(); });
  $('mediaList').addEventListener('keydown', e => {
    const items = shown();
    const at = items.findIndex(i => i.id === selected);
    const go = { ArrowDown: at + 1, ArrowUp: at - 1, Home: 0, End: items.length - 1 }[e.key];
    if (e.key === 'Enter') startAssign();
    else if (go === undefined) return;
    else if (items[go]) select(items[go].id);
    e.preventDefault();
  });
  $('mediaSearch').addEventListener('keydown', e => {
    if (e.key === 'ArrowDown') { e.preventDefault(); $('mediaList').focus(); }
  });
  $('btnMediaAssign').onclick = startAssign;
  $('assignCancel').onclick = cancelAssign;
  $('pickCancel').onclick = cancelAssign;
  $('btnClipPlay').onclick = async () => {
    const next = await attempt(() => call('/api/media', { action: 'assign', id: selected }));
    if (next) { state = next; render(); }
  };
  $('btnClipStop').onclick = async () => {
    const pads = edited(state).cues;
    const blank = pads.find(c => c.pattern === 'blank') || pads.find(c => c.id === 9);
    const next = blank && await attempt(() => call('/api/cue', { id: blank.id }));
    if (next) { state = next; render(); }
  };
  $('btnMediaRename').onclick = () => rename(true);
  $('mediaRenameNo').onclick = () => rename(false);
  $('mediaRenameForm').onsubmit = async e => {
    e.preventDefault();
    const done = await attempt(() => call('/api/media', { action: 'rename', id: selected, name: $('mediaName').value }));
    if (done) { rename(false); await refresh(); }
  };
  $('btnMediaDelete').onclick = () => confirmDelete(true);
  $('mediaDeleteNo').onclick = () => confirmDelete(false);
  $('mediaDeleteYes').onclick = async () => {
    confirmDelete(false);
    const next = await attempt(() => call('/api/media', { action: 'delete', id: selected }));
    if (next) { state = next; await refresh(); }
  };
  $('clipFps').addEventListener('input', () => {
    $('clipFpsNum').value = $('clipFps').value;
    setting({ action: 'set_fps', fps: Number($('clipFps').value) });
  });
  $('clipFpsNum').addEventListener('change', () => {
    const fps = Math.min(60, Math.max(1, Math.round(Number($('clipFpsNum').value)) || 25));
    $('clipFps').value = $('clipFpsNum').value = String(fps);
    setting({ action: 'set_fps', fps });
  });
  $('clipPlayback').addEventListener('change', e => setting({ action: 'set_playback', playback: e.target.value }));

  drawChips();
  requestAnimationFrame(tickPreview);
  $('btnVideo').onclick = () => { window.LCText.close(); window.LCStudio.open([]); };
  $('btnText').onclick = () => window.LCText.open();
  $('btnMediaEdit').onclick = () => window.LCText.open(item(selected));

  // Drop files anywhere. Without this a dropped file would replace the
  // console page, and an armed cube would lose its heartbeat.
  let depth = 0;
  const hasFiles = e => e.dataTransfer && Array.from(e.dataTransfer.types).includes('Files');
  const dropping = on => { if (!on) depth = 0; document.body.classList.toggle('dropping', on); };
  window.addEventListener('dragenter', e => { if (hasFiles(e)) { e.preventDefault(); depth++; dropping(true); } });
  window.addEventListener('dragover', e => { if (hasFiles(e)) { e.preventDefault(); e.dataTransfer.dropEffect = 'copy'; } });
  window.addEventListener('dragleave', e => { if (hasFiles(e) && --depth <= 0) dropping(false); });
  window.addEventListener('drop', e => {
    if (!hasFiles(e)) return;
    e.preventDefault();
    dropping(false);
    const files = Array.from(e.dataTransfer.files);
    if (files.length) take(files);
  });

  window.LCMedia = { render: render_, padClicked, pickFor, added, assignItem, plot, say: msg => note(msg, true) };
})();

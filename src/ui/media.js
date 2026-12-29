// Media picker in the Clips tab (T201, media spec v2 section 4.6).
//
// Browses the media library (GET /api/media), previews an item's source
// frames, and points cue pads at items (POST /api/cue_media). Assigning never
// changes the output: a pad plays its new item from its next fire. Only Play
// and Stop change what is on air, the way pressing a pad does.
//
// Space and Esc stay BLACKOUT in here, the search field included, so search
// ignores spaces instead of needing them. No picker action uses either key.
//
// The same list, tabs and search open large over the preview as the media
// browser (T259). They are moved there, not copied, so there is one picker.
(function () {
  'use strict';

  const $ = id => document.getElementById(id);
  const CHUNK = 50;        // frames per preview request (the server's limit)
  const MAX_BODY = 40 * 1024 * 1024;
  const MOVIE = /\.(mp4|mov|m4v|webm|mkv|avi|mpe?g|wmv|ogv|3gp)$/i;
  const IMAGE = /\.(png|jpe?g|gif|webp|bmp|avif|heic|heif|tiff?)$/i;
  const VECTOR = /\.(ild|svg|llvclip|preview)$/i;
  const isMovie = f => MOVIE.test(f.name) || /^video\//.test(f.type);
  const isImage = f => IMAGE.test(f.name);
  const FOLDER_MAX = 500;  // files one folder may bring in
  // Content made for a scanner, and content traced from pictures (T257). A
  // kind this list does not know is scanner content.
  const traced = i => i.kind === 'Video';
  const still = i => traced(i) && i.frames === 1;
  const TABS = {
    scanner: { name: 'Scanner', has: i => !traced(i), kinds: {
      All: () => true,
      ILD: i => i.kind === 'Ild',
      SVG: i => i.kind === 'Svg',
      Seq: i => i.kind === 'IldSeq' || i.kind === 'SvgSeq',
      Text: i => i.kind === 'Text',
      Motion: i => i.kind === 'Motion',
      'Built-in': i => !!i.pattern,
    } },
    picture: { name: 'Images & video', has: traced, kinds: {
      All: () => true,
      Video: i => !still(i),
      Images: still,
    } },
  };
  // The engine draws these itself (PatternKind::built_in_name).
  const PATTERNS = [
    ['test_grid', 'Test Grid'], ['circle', 'RGB Circle'], ['horizon_fan', 'Horizon Fan'], ['tunnel', 'Tunnel'],
    ['liquid_sheet', 'Liquid Sheet'], ['polygon', 'Polygon'], ['rgb_bars', 'RGB Bars'], ['vector_text', 'LASER Text'], ['ilda_test', 'ILDA Test'],
  ].map(([pattern, name]) => ({
    id: `pattern-${pattern}`, pattern, name, kind: 'Pattern', files: [], frames: 100, fps: 25, playback: 'loop', warnings: [],
  }));
  const KIND_LABEL = { Ild: 'ILD', IldSeq: 'ILD sequence', Svg: 'SVG', SvgSeq: 'SVG sequence', Video: 'Video', Text: 'Text', Motion: 'Motion', Pattern: 'Built-in' };
  const kindLabel = i => still(i) ? 'Image' : KIND_LABEL[i.kind] || i.kind;
  const MODE_LABEL = { loop: 'Loop', once: 'Once', hold: 'Hold', ping_pong: 'Ping-pong' };

  let lib = { items: [], used_bytes: 0, limit_bytes: 0 };
  let loaded = false;
  let tab = 'scanner';
  let kind = 'All';
  let browsing = false;    // the list is open large, over the preview
  let selected = null;     // item id
  let target = null;       // pad number the picker was opened for
  let assigning = null;    // item waiting for a pad to be clicked
  let visible = false;
  let seenRev = -1;
  let refreshing = null;   // the library read under way
  let waiting = null;      // the one after it
  let shownKey = '';

  async function call(url, body) {
    const sent = LCLink.sending();
    const res = await fetch(url, body === undefined ? {} : {
      method: 'POST', headers: { 'Content-Type': 'application/json' },
      body: typeof body === 'string' ? body : JSON.stringify(body),
    });
    const j = await res.json().catch(() => ({}));
    if (!res.ok) throw new Error(j.error || `${url}: ${res.status}`);
    return inOrder(j, sent);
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
  const all = () => lib.items.concat(PATTERNS);
  const item = id => all().find(i => i.id === id) || null;
  const mib = n => (n / 1048576).toFixed(n < 10 * 1048576 ? 1 : 0);

  /// Read the library again. A read already under way may be older than the
  /// change the caller just made, so the caller waits for one that starts now.
  function refresh() {
    if (!waiting) {
      waiting = (refreshing || Promise.resolve()).then(() => {
        waiting = null;
        refreshing = reload().finally(() => { refreshing = null; });
        return refreshing;
      });
    }
    return waiting;
  }
  async function reload() {
    try {
      lib = await call('/api/media');
      loaded = true;
    } catch (e) {
      note(e.message, true);
    }
    if (selected && !item(selected)) selected = null;
    drawList();
    if (typeof state !== 'undefined' && state) render();
  }

  // ---------- List ----------
  const squash = s => s.toLowerCase().replace(/\s+/g, '');
  function shown() {
    const q = squash($('mediaSearch').value);
    const list = all().filter(i => TABS[tab].has(i) && TABS[tab].kinds[kind](i) && (!q || [i.name, ...i.files].some(n => squash(n).includes(q))));
    const by = $('mediaSort').value;
    // Built-in patterns stay behind the operator's own media.
    const own = (a, b) => !!a.pattern - !!b.pattern;
    if (by === 'name') list.sort((a, b) => own(a, b) || a.name.localeCompare(b.name, undefined, { numeric: true }));
    // The library keeps items in the order they came in.
    if (by === 'new') list.reverse().sort(own);
    return list;
  }
  const meta = i => i.pattern ? 'Drawn by Laser Live' : still(i) ? `${i.max_points} pts` : `${i.frames} fr · ${Math.round(i.fps)} fps · ${i.max_points} pts · ${MODE_LABEL[i.playback] || i.playback}`;

  function drawList() {
    const items = shown();
    const first = items.find(i => !i.pattern);
    if (!selected && first) selected = first.id;
    const key = JSON.stringify([items, browsing]);
    $('mediaCount').textContent = `${lib.items.length} · ${mib(lib.used_bytes)}/${mib(lib.limit_bytes)} MiB`;
    $('mediaCount').title = `${lib.items.length} item${lib.items.length === 1 ? '' : 's'}, space used of the library limit`;
    const none = !lib.items.some(TABS[tab].has), asked = kind !== 'All' || $('mediaSearch').value;
    $('mediaEmpty').hidden = !loaded || (items.length > 0 && (!none || !!asked));
    $('mediaEmpty').textContent = lib.items.length && (asked || !none) ? 'Nothing matches.'
      : tab === 'picture' ? 'No images or video yet. Import a PNG or JPG, or a movie, which opens the Video studio.'
      : 'No media yet. Drop files here or press Add.';
    const list = $('mediaList');
    // Rows stay in the page while they can: a drag ends if its row goes away.
    const mark = () => {
      for (const r of list.children) r.setAttribute('aria-selected', String(r.id === 'media-' + selected));
      if (items.some(i => i.id === selected)) list.setAttribute('aria-activedescendant', 'media-' + selected);
      else list.removeAttribute('aria-activedescendant');
    };
    if (key === shownKey) { mark(); return; }
    shownKey = key;
    list.hidden = items.length === 0;
    const keep = list.scrollTop;
    list.replaceChildren(...items.map(i => {
      const row = document.createElement('div');
      row.className = 'media-row';
      row.id = 'media-' + i.id;
      row.setAttribute('role', 'option');
      const thumb = document.createElement('canvas');
      thumb.className = 'media-thumb';
      thumb.width = thumb.height = browsing ? 320 : 96;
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
      side.textContent = kindLabel(i);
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
      row.onpointerenter = () => play(i, thumb);
      row.onpointerleave = () => play(null);
      thumbs.observe(thumb);
      return row;
    }));
    list.scrollTop = keep;
    mark();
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
    if (assigning !== null) assigning = id;
    // The details are in the Clips panel, next to the browser.
    else if (browsing && !LCPanels.visible('clips')) { LCPanels.front('clips'); if (state) render(); }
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
  const previewUrl = (id, frame, count) => `/api/media/preview?${id.startsWith('pattern-') ? `pattern=${id.slice(8)}` : `id=${id}`}&frame=${frame}&count=${count}&max=200`;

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

  // The thumbnail under the pointer moves: the first few seconds of the item.
  let hover = null;
  async function play(i, cv) {
    if (hover) plot(hover.cv, thumbPoints.get(hover.cv.dataset.key) || []);
    hover = null;
    if (!i || i.frames < 2 || reduceMotion.matches) return;
    const mine = hover = { id: i.id, fps: i.fps, cv, frames: [], t0: 0, last: -1 };
    await new Promise(r => setTimeout(r, 120));   // passing over a tile loads nothing
    try {
      for (let at = 0; at < Math.min(i.frames, 2 * CHUNK) && hover === mine; at += CHUNK) {
        mine.frames = mine.frames.concat((await call(previewUrl(i.id, at, CHUNK))).frames);
      }
      mine.t0 = performance.now();
    } catch { /* the still thumbnail stays */ }
  }
  function tickHover() {
    if (!hover || !hover.t0 || !hover.cv.isConnected) return;
    const f = Math.floor((performance.now() - hover.t0) / 1000 * hover.fps) % hover.frames.length;
    if (f === hover.last) return;
    hover.last = f;
    plot(hover.cv, hover.frames[f] || []);
  }
  // While the laser is on, the real output stays in view over the browser.
  let liveAt = 0;
  function tickLive() {
    const on = browsing && typeof state !== 'undefined' && !!state && state.output_state === 'laser_on';
    $('mbLive').hidden = !on;
    if (!on || performance.now() - liveAt < 60) return;
    liveAt = performance.now();
    plot($('mbLive'), state.preview || []);
  }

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
    tickHover();
    tickLive();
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
  const dirs = new WeakMap();   // the folder a file came from
  function groups(files) {
    const by = new Map();
    for (const f of files) {
      const m = /^(.*?)(\d+)(\D*)$/.exec(f.name.replace(/\.[^.]*$/, ''));
      const ext = (/\.[^.]*$/.exec(f.name) || [''])[0].toLowerCase();
      const video = ext === '.llvclip' || ext === '.preview';
      const dir = dirs.get(f) || '';
      const key = m && !video ? `${dir}/${m[1]}#${m[3]}${ext}`.toLowerCase() : `=${dir}/${f.name}`;
      if (!by.has(key)) by.set(key, []);
      by.get(key).push(f);
    }
    return [...by.values()];
  }
  /// Any mix of files, from the Import button or dropped on the console.
  /// Movies go to the Video studio, everything else straight to the library.
  async function take(files) {
    const movies = files.filter(isMovie), images = files.filter(f => !isMovie(f) && isImage(f));
    const rest = files.filter(f => !isMovie(f) && !isImage(f));
    if (rest.length || images.length) {
      showClips();
      await importFiles(rest, images);
    }
    if (movies.length) { window.LCText.close(); window.LCMotion.hide(); window.LCStudio.open(movies); }
  }
  /// Everything usable in a folder. The rest (notes, system files) is left out.
  async function takeFolder(files) {
    const use = files.filter(f => !f.name.startsWith('.') && (VECTOR.test(f.name) || isMovie(f) || isImage(f)));
    showClips();
    if (!use.length) { note('No laser files, images or movies in that folder.', true); return; }
    if (use.length > FOLDER_MAX) { note(`That folder holds ${use.length} files. Import up to ${FOLDER_MAX} at a time.`, true); return; }
    use.sort((a, b) => ((dirs.get(a) || '') + '/' + a.name).localeCompare((dirs.get(b) || '') + '/' + b.name, undefined, { numeric: true }));
    await take(use);
    const left = files.filter(f => !f.name.startsWith('.')).length - use.length;
    if (left) note([$('mediaNote').textContent, `${left} other file${left === 1 ? '' : 's'} left out`].filter(Boolean).join(' · '), $('mediaNote').dataset.bad === '1');
  }
  /// The files under dropped folders and files (FileSystemEntry).
  async function walk(entries) {
    const out = [];
    const visit = async (entry, dir) => {
      if (out.length > 5000) return;
      if (entry.isFile) {
        const f = await new Promise((ok, bad) => entry.file(ok, bad));
        dirs.set(f, dir);
        out.push(f);
        return;
      }
      const reader = entry.createReader();
      for (;;) {
        // One read returns at most 100 names; an empty one is the end.
        const some = await new Promise((ok, bad) => reader.readEntries(ok, bad));
        if (!some.length) break;
        for (const e of some) await visit(e, `${dir}/${entry.name}`);
      }
    };
    for (const e of entries) await visit(e, '');
    return out;
  }

  // A picture, scaled onto the 320 x 180 canvas the tracer reads.
  const SW = 320, SH = 180;
  async function importImage(file) {
    const url = URL.createObjectURL(file);
    const img = new Image();
    try {
      img.src = url;
      await img.decode();
    } catch {
      throw new Error(`${file.name} can't be read here. Save it as a PNG or JPG and try again.`);
    } finally {
      URL.revokeObjectURL(url);
    }
    const iw = img.naturalWidth || SW, ih = img.naturalHeight || SH;
    const s = Math.min(SW / iw, SH / ih);
    const w = Math.max(16, Math.round(iw * s)), h = Math.max(16, Math.round(ih * s));
    const x = (SW - w) >> 1, y = (SH - h) >> 1;
    const cv = document.createElement('canvas');
    cv.width = SW; cv.height = SH;
    const c = cv.getContext('2d', { willReadFrequently: true });
    c.imageSmoothingQuality = 'high';
    c.drawImage(img, x, y, w, h);
    const px = c.getImageData(0, 0, SW, SH).data;
    // Dark art on a clear background would vanish on black, so it goes on white.
    let clear = false, light = 0, weight = 0;
    for (let j = y; j < y + h; j++) {
      for (let i = x; i < x + w; i++) {
        const k = 4 * (j * SW + i), a = px[k + 3];
        if (a < 128) clear = true;
        light += a * (0.3 * px[k] + 0.59 * px[k + 1] + 0.11 * px[k + 2]);
        weight += a;
      }
    }
    const back = clear && weight && light / weight < 60 ? 255 : 0;
    const rgb = new Uint8Array(SW * SH * 3);
    for (let k = 0, n = 0; n < rgb.length; k += 4) {
      const p = k / 4, inside = p % SW >= x && p % SW < x + w && p >= y * SW && p < (y + h) * SW;
      const a = px[k + 3] / 255, under = inside ? back : 0;
      for (let ch = 0; ch < 3; ch++) rgb[n++] = Math.round(px[k + ch] * a + under * (1 - a));
    }
    const name = file.name.replace(/\.[^.]*$/, '').replace(/[\u0000-\u001f]/g, '').trim().slice(0, 40) || 'Image';
    const res = await fetch(`/api/video/still?name=${encodeURIComponent(name)}&x=${x}&y=${y}&w=${w}&h=${h}`, {
      method: 'POST', headers: { 'Content-Type': 'application/octet-stream' }, body: rgb,
    });
    const j = await res.json().catch(() => ({}));
    if (!res.ok) throw new Error(`${file.name}: ${j.error || res.status}`);
    return j;
  }
  function showClips() {
    if (assigning !== null || target !== null) return;
    LCPanels.front('clips');
    if (state) render();
  }
  /// The Video studio, the text or the motion editor saved a clip: show it, ready to go on a pad.
  async function added(id) {
    selected = id;
    showClips();
    await refresh();
    showItem(id);
    reveal(id);
  }
  /// Open the tab that holds an item, with no filter in its way.
  function showItem(id) {
    const i = item(id);
    if (!i) return;
    tab = TABS.scanner.has(i) ? 'scanner' : 'picture';
    kind = 'All'; $('mediaSearch').value = '';
    drawChips();
    drawList();
  }
  function assignItem(id) {
    selected = id;
    startAssign();
  }
  async function importFiles(files, images) {
    const before = new Set(lib.items.map(i => i.id));
    const failed = [];
    let added = 0, known = 0, last = null;
    const count = files.length + images.length;
    note(`Reading ${count} file${count === 1 ? '' : 's'}…`);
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
    for (const [n, file] of images.entries()) {
      if (images.length > 1) note(`Tracing image ${n + 1} of ${images.length}…`);
      try {
        last = await importImage(file);
        if (before.has(last.id)) known++; else added++;
        before.add(last.id);
      } catch (e) {
        failed.push(e.message);
      }
    }
    if (last) selected = last.id;
    await refresh();
    // Show what was just imported, whatever the filter was.
    if (last) { showItem(last.id); reveal(last.id); }
    const said = [];
    if (added) said.push(`${added} imported`);
    if (known) said.push(`${known} already in the library`);
    const bad = failed.length > 3 ? failed.slice(0, 3).concat(`${failed.length - 3} more could not be read`) : failed;
    note(said.concat(bad).join(' · '), failed.length > 0);
  }

  // ---------- Assign ----------
  async function assignTo(pad, id) {
    const next = await attempt(() => call('/api/cue_media', item(id) && item(id).pattern ? { cue: pad, pattern: item(id).pattern } : { cue: pad, media: id }));
    if (!next) { assigning = null; LCPanels.front('clips'); render(); return; }
    assigning = null; target = null;
    state = next;
    LCPanels.front('cues');
    render();
  }
  function startAssign() {
    const i = item(selected);
    if (!i) return;
    if (target !== null) { assignTo(target, i.id); return; }
    assigning = i.id;
    LCPanels.front('cues');
    render();
    $('assignCancel').focus({ preventScroll: true });
  }
  function cancelAssign() {
    const back = assigning !== null;
    assigning = null; target = null;
    if (back) LCPanels.front('clips');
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
    LCPanels.front('clips');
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
    if (browsing && s.op_mode === 'burn') browse(false);
    if (assigning !== null && !LCPanels.visible('cues')) assigning = null;
    if (target !== null && !LCPanels.visible('clips')) target = null;
    const shows = isVisible || browsing;
    if (shows && (!visible || s.events_rev !== seenRev)) {
      // Another window or an import elsewhere may have changed the library.
      seenRev = s.events_rev;
      refresh();
    }
    visible = shows;
    const wait = item(assigning);
    $('assignBar').hidden = assigning === null;
    $('cueGrid').classList.toggle('assigning', assigning !== null);
    if (assigning !== null) $('assignText').textContent = `Choose a pad for ${wait ? wait.name : 'the item'}. The output does not change.`;
    $('pickBar').hidden = target === null;
    if (target !== null) $('pickText').textContent = `Choose media for pad ${target}`;

    const i = item(selected);
    $('mediaSelected').hidden = !i;
    if (!i) return;
    const edit = { Text: ['Edit', 'Change the words, color or motion'], Motion: ['Edit', 'Change how it moves'], Svg: ['Animate', 'Make a moving clip from this drawing'] }[i.kind];
    $('btnMediaEdit').hidden = !edit;
    // Only when it changes: WebKit (the Mac app) drops a click if the label is
    // written again between press and release, even with the same words.
    if (edit && $('btnMediaEdit').textContent !== edit[0]) $('btnMediaEdit').textContent = edit[0];
    if (edit) $('btnMediaEdit').title = edit[1];
    const label = target === null ? 'Assign to pad…' : `Assign to pad ${target}`;
    if ($('btnMediaAssign').textContent !== label) $('btnMediaAssign').textContent = label;
    if (dragging !== 'clipFps' && document.activeElement !== $('clipFpsNum')) {
      $('clipFps').value = $('clipFpsNum').value = String(Math.round(i.fps));
    }
    if (!pickBusy($('clipPlayback'))) $('clipPlayback').value = i.playback;
    const m = s.media || {};
    const live = i.pattern && s.pattern === i.pattern;
    const on = m.playing && m.playing.id === i.id ? m.playing : null;
    // A built-in pattern has no rate, name or file of its own, and an image has
    // one frame, so those controls would do nothing.
    $('mediaActions').dataset.pattern = i.pattern ? '1' : '';
    $('mediaTiming').hidden = !!i.pattern || still(i);
    const waits = m.pending && m.pending.id === i.id && !s.blind ? m.pending : null;
    const pads = edited(s).cues.filter(c => i.pattern ? c.pattern === i.pattern : c.media && c.media.id === i.id).map(c => c.id);
    const parts = i.pattern ? [i.name, 'built in'] : [i.name, still(i) ? 'image' : `${i.frames} fr`, `≤${i.max_points} pts`];
    if (live) parts.push('▶ on air');
    if (on) parts.push(on.done ? 'done, blank' : `▶ ${on.frame + 1}/${on.frames}`);
    if (pads.length) parts.push(`on pad ${pads.join(', ')}`);
    $('clipInfo').textContent = parts.join(' · ');
    // Take it off a pad again. The pad goes blank from its next fire (T248);
    // what is on air stays. A built-in pattern is replaced, never taken off.
    const off = $('mediaPads'), held = i.pattern ? [] : pads;
    off.hidden = !held.length;
    if (off.dataset.key !== `${i.id} ${held}`) {
      off.dataset.key = `${i.id} ${held}`;
      off.replaceChildren(...held.map(n => {
        const b = document.createElement('button');
        b.type = 'button';
        b.textContent = `Take off pad ${n}`;
        b.title = 'The pad is blank from its next fire. What is on air does not change.';
        b.onclick = async () => {
          const next = await attempt(() => call('/api/cue_media', { cue: n, media: null }));
          if (next) { state = next; render(); $('mediaList').focus({ preventScroll: true }); }
        };
        return b;
      }));
    }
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
    for (const b of $('mediaTabs').children) {
      b.setAttribute('aria-selected', String(b.dataset.tab === tab));
      b.tabIndex = b.dataset.tab === tab ? 0 : -1;
    }
    $('mediaKinds').replaceChildren(...Object.keys(TABS[tab].kinds).map(k => {
      const b = document.createElement('button');
      b.type = 'button';
      b.className = 'media-chip';
      b.textContent = k;
      b.setAttribute('aria-pressed', String(k === kind));
      b.onclick = () => { kind = k; drawChips(); drawList(); render(); };
      return b;
    }));
  }

  function setTab(t) {
    if (t === tab) return;
    tab = t; kind = 'All';
    drawChips(); drawList(); render();
  }
  $('mediaTabs').replaceChildren(...Object.entries(TABS).map(([t, { name }]) => {
    const b = document.createElement('button');
    b.type = 'button';
    b.className = 'media-tab';
    b.dataset.tab = t;
    b.setAttribute('role', 'tab');
    b.setAttribute('aria-controls', 'mediaList');
    b.textContent = name;
    b.onclick = () => setTab(t);
    return b;
  }));
  $('mediaTabs').addEventListener('keydown', e => {
    if (e.key !== 'ArrowLeft' && e.key !== 'ArrowRight') return;
    e.preventDefault();
    setTab(tab === 'scanner' ? 'picture' : 'scanner');
    $('mediaTabs').querySelector('[aria-selected="true"]').focus();
  });

  // ---------- Browser ----------
  // The finder (tabs, search, list) moves over the preview and timeline. The
  // side panel keeps the selected item, or the pads while one is being chosen.
  function browse(on) {
    if (on === browsing) return;
    browsing = on;
    play(null);
    if (on) $('mbBody').append($('mediaFind')); else $('mediaHome').after($('mediaFind'));
    $('mediaBrowser').hidden = !on;
    document.body.dataset.browser = on ? 'on' : '';
    drawList();
    if (selected) reveal(selected);
    if (state) render();
    (on ? $('mediaList') : $('btnMediaBrowse')).focus({ preventScroll: true });
  }
  $('btnMediaBrowse').onclick = () => browse(true);
  $('mbClose').onclick = () => browse(false);
  // A narrow window has no room beside the pads for it.
  const narrow = matchMedia('(max-width: 899px), (orientation: portrait) and (max-width: 1100px)');
  narrow.addEventListener('change', () => { if (narrow.matches) browse(false); });

  // Drag a tile to a pad. This follows the pointer itself: the web view's own
  // drag differs between systems and takes the keyboard, so Space and Esc would
  // not reach Blackout until the drag ends. A finger scrolls the tiles instead.
  let drag = null;         // { id, x, y, ghost, pointer }
  const padAt = e => {
    const el = document.elementFromPoint(e.clientX, e.clientY);
    return el && el.closest('#cueGrid > *');
  };
  const mark = pad => { for (const p of $('cueGrid').children) p.classList.toggle('drop', p === pad); };
  function endDrag(pad) {
    const d = drag;
    drag = null;
    if (!d || !d.ghost) return;
    d.ghost.remove();
    const n = pad ? [...$('cueGrid').children].indexOf(pad) + 1 : 0;
    mark(null);
    document.body.classList.remove('dragging-tile');
    if (n) assignTo(n, d.id); else cancelAssign();
  }
  $('mediaList').addEventListener('pointerdown', e => {
    const row = e.target.closest('.media-row');
    if (!row || !browsing || e.button !== 0 || e.pointerType === 'touch') return;
    drag = { id: row.id.slice(6), x: e.clientX, y: e.clientY, ghost: null, pointer: e.pointerId };
  });
  window.addEventListener('pointermove', e => {
    if (!drag || e.pointerId !== drag.pointer) return;
    if (!(e.buttons & 1)) { endDrag(null); return; }   // released outside the window
    if (!drag.ghost) {
      if (Math.hypot(e.clientX - drag.x, e.clientY - drag.y) < 6) return;
      const from = $('media-' + drag.id);
      if (!from) { drag = null; return; }
      const ghost = document.createElement('canvas');
      ghost.className = 'media-ghost';
      ghost.width = ghost.height = 192;
      ghost.getContext('2d').drawImage(from.querySelector('canvas'), 0, 0, 192, 192);
      document.body.append(ghost);
      document.body.classList.add('dragging-tile');
      drag.ghost = ghost;
      $('mediaList').setPointerCapture(e.pointerId);
      selected = assigning = drag.id; target = null;
      LCPanels.front('cues');
      drawList(); render();
    }
    drag.ghost.style.transform = `translate(${e.clientX - 48}px, ${e.clientY - 48}px)`;
    mark(padAt(e));
  });
  window.addEventListener('pointerup', e => {
    if (!drag || e.pointerId !== drag.pointer) return;
    if (drag.ghost) {
      // The click that follows belongs to the drag, not to a tile or a pad.
      const eat = c => { c.stopPropagation(); c.preventDefault(); };
      window.addEventListener('click', eat, { capture: true, once: true });
      setTimeout(() => window.removeEventListener('click', eat, true), 0);
    }
    endDrag(padAt(e));
  });
  window.addEventListener('pointercancel', () => endDrag(null));
  window.addEventListener('blur', () => endDrag(null));

  // ---------- Wiring ----------
  const menu = on => {
    $('mediaAdd').classList.toggle('open', on);
    $('btnMediaAdd').setAttribute('aria-expanded', String(on));
  };
  $('btnMediaAdd').onclick = () => menu(!$('mediaAdd').classList.contains('open'));
  // Any press closes it: a choice, or a press somewhere else.
  document.addEventListener('click', e => { if (!e.composedPath().some(x => x.matches && x.matches('#btnMediaAdd, .media-frame, .pick-list'))) menu(false); });
  $('btnMediaImport').onclick = () => $('clipFiles').click();
  $('clipFiles').onchange = async e => {
    const files = Array.from(e.target.files || []);
    e.target.value = '';
    if (files.length) await take(files);
  };
  $('btnMediaFolder').onclick = () => $('clipFolder').click();
  $('clipFolder').onchange = async e => {
    const files = Array.from(e.target.files || []);
    e.target.value = '';
    for (const f of files) dirs.set(f, f.webkitRelativePath.replace(/\/?[^/]*$/, ''));
    if (files.length) await takeFolder(files);
  };
  $('mediaSort').addEventListener('change', drawList);
  $('mediaSearch').addEventListener('input', () => { drawList(); render(); });
  $('mediaList').addEventListener('keydown', e => {
    const items = shown();
    const at = items.findIndex(i => i.id === selected);
    // Tiles per line in the browser; the panel has one.
    const wide = browsing ? getComputedStyle($('mediaList')).gridTemplateColumns.split(' ').length : 1;
    const go = { ArrowDown: at + wide, ArrowUp: at - wide, ...(browsing && { ArrowRight: at + 1, ArrowLeft: at - 1 }), Home: 0, End: items.length - 1 }[e.key];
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
  $('btnVideo').onclick = () => { window.LCText.close(); window.LCMotion.hide(); window.LCStudio.open([]); };
  $('btnText').onclick = () => window.LCText.open();
  $('btnMotion').onclick = () => window.LCMotion.start();
  $('btnMediaEdit').onclick = () => {
    const i = item(selected);
    if (i) (i.kind === 'Text' ? window.LCText : window.LCMotion).open(i);
  };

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
    // Entries are gone once this handler returns, so they are read now.
    const entries = Array.from(e.dataTransfer.items || []).map(i => i.webkitGetAsEntry && i.webkitGetAsEntry()).filter(Boolean);
    const files = Array.from(e.dataTransfer.files);
    if (entries.some(x => x.isDirectory)) walk(entries).then(takeFolder).catch(() => note('That folder could not be read.', true));
    else if (files.length) take(files);
  });

  window.LCMedia = { render: render_, padClicked, pickFor, added, assignItem, plot, say: msg => note(msg, true) };
})();

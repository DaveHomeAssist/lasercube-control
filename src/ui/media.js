// The browser owns this session. Source requests never load the clip player.
(() => {
  const byId = id => document.getElementById(id);
  const picker = byId('mediaPicker'), list = byId('mediaList'), search = byId('mediaSearch');
  const input = byId('mediaFiles'), message = byId('mediaMessage'), draw = byId('mediaDraw');
  const canvas = byId('mediaCanvas'), pause = byId('mediaPause');
  const items = new Map();
  let kind = 'All', selected, animation, started, index = -1, paused = false;
  let used = 0, points = 0, busy = false;

  function paint(target, frame) {
    const ctx = target.getContext('2d');
    const w = target.width, h = target.height, scale = Math.min(w, h) * 0.88;
    ctx.clearRect(0, 0, w, h);
    ctx.lineWidth = 1.6;
    ctx.lineCap = 'round';
    let prev;
    for (const p of frame) {
      if (!p.lit) { prev = null; continue; }
      const x = w / 2 + p.x * scale, y = h / 2 - p.y * scale;
      ctx.strokeStyle = 'rgb(' + [p.r, p.g, p.b].join(',') + ')';
      ctx.beginPath();
      ctx.moveTo(prev ? prev.x : x, prev ? prev.y : y);
      ctx.lineTo(x, y);
      ctx.stroke();
      prev = {x, y};
    }
  }

  function tick() {
    cancelAnimationFrame(animation);
    if (!selected || !picker.open || !picker.getClientRects().length) return;
    const {frames, clip} = selected;
    const next = paused ? Math.max(0, index) : Math.floor((performance.now() - started) * clip.fps / 1000) % frames.length;
    if (index !== next) {
      index = next;
      paint(canvas, frames[index]);
      byId('mediaFrame').textContent = (index + 1) + ' / ' + frames.length;
    }
    if (!paused && frames.length > 1) animation = requestAnimationFrame(tick);
  }
  picker.ontoggle = tick;
  new ResizeObserver(tick).observe(picker);
  pause.onclick = () => {
    paused = !paused;
    started = performance.now() - 1000 * index / selected.clip.fps;
    pause.textContent = paused ? 'Resume' : 'Pause';
    tick();
  };

  function select(item) {
    selected = item;
    for (const row of list.children) row.setAttribute('aria-pressed', String(row.dataset.id === item?.id));
    byId('mediaSelected').hidden = !item;
    if (!item) { tick(); return; }
    byId('mediaName').textContent = item.name;
    byId('mediaWarnings').textContent = item.clip.warnings.join(' · ');
    draw.hidden = item.type !== 'SVG' || item.files.length !== 1;
    pause.hidden = item.frames.length < 2;
    pause.textContent = 'Pause';
    paused = false;
    started = performance.now();
    index = -1;
    tick();
  }

  function renderList() {
    const query = search.value.trim().toLowerCase();
    const filtered = [...items.values()].filter(item =>
      (kind === 'All' || kind === item.type || (kind === 'Seq' && item.files.length > 1)) &&
      item.search.includes(query));
    byId('mediaCount').textContent = filtered.length + ' of ' + items.size + ' · ' +
      (used / 1048576).toFixed(2) + ' / 64 MiB';
    for (const chip of byId('mediaKinds').children) chip.setAttribute('aria-pressed', String(kind === chip.textContent));
    list.replaceChildren();
    if (!filtered.length) list.textContent = items.size ? 'No matching media' : 'Import SVG or ILD files to preview them here.';
    for (const item of filtered) {
      const {clip, frames} = item;
      const row = document.createElement('button');
      row.type = 'button';
      row.dataset.id = item.id;
      const thumb = document.createElement('canvas');
      thumb.width = thumb.height = 48;
      paint(thumb, item.type === 'Motion' ? frames.at(-1) : frames[0]);
      const text = document.createElement('span'), meta = document.createElement('small');
      text.textContent = item.name;
      meta.textContent = [item.type, clip.frames + ' fr', clip.fps + ' fps', clip.max_points + ' pts', 'Loop'].join(' · ');
      text.append(meta);
      row.append(thumb, text);
      if (clip.warnings.length) {
        const badge = document.createElement('strong');
        badge.textContent = '⚠ ' + clip.warnings.length;
        row.append(badge);
      }
      row.onclick = () => select(item);
      list.append(row);
    }
    select(filtered.includes(selected) ? selected : filtered[0]);
  }
  for (const label of ['All', 'ILD', 'SVG', 'Seq', 'Motion']) {
    const chip = document.createElement('button');
    chip.type = 'button';
    chip.textContent = label;
    chip.onclick = () => { kind = label; renderList(); };
    byId('mediaKinds').append(chip);
  }
  search.oninput = renderList;

  // Frame names and lengths make the sequence input unambiguous. For a
  // single file hash exactly its bytes. Keep the full digest for collisions.
  async function digest(files, motion) {
    const parts = files.flatMap(f => files.length === 1 ? [f] : [JSON.stringify([f.name, f.size]), f]);
    if (motion) parts.push('draw_on:linear:document:2s:25fps:v1');
    const bytes = await new Blob(parts).arrayBuffer();
    const hash = await crypto.subtle.digest('SHA-256', bytes);
    return Array.from(new Uint8Array(hash), b => b.toString(16).padStart(2, '0')).join('');
  }
  async function add(files, motion) {
    const bytes = files.reduce((n, f) => n + f.size, 0);
    if (bytes > 6 * 1048576 || files.length > 256) throw Error('Preview accepts up to 256 files and 8 MiB encoded per request.');
    files.sort((a,b) => a.name.localeCompare(b.name, 'en', {numeric:true}) || a.name.localeCompare(b.name, 'en'));
    const hash = await digest(files, motion), id = hash.slice(0, 12);
    const existing = items.get(id);
    if (existing && existing.hash !== hash) throw Error('Media ID collision. Import refused.');
    if (existing) return existing;
    if (items.size >= 512 || used + bytes > 64 * 1048576) throw Error('Session limit is 512 items or 64 MiB of source.');
    const body = JSON.stringify({files: await Promise.all(files.map(async f => ({name:f.name, data:await fileToBase64(f)}))), draw_on:motion});
    if (new Blob([body]).size > 8 * 1048576) throw Error('Encoded request exceeds 8 MiB.');
    const res = await fetch('/api/media/preview', {method:'POST', headers:{'Content-Type':'application/json'}, body});
    const {clip, frames, error} = await res.json();
    if (!res.ok) throw Error(error || 'Preview refused');
    const count = frames.reduce((n, f) => n + f.length, 0);
    if (points + count > 500000) throw Error('Session preview limit is 500000 points.');
    const type = motion ? 'Motion' : files[0].name.split('.').pop().toUpperCase();
    const name = files[0].name + (motion ? ' · Draw-on' : files.length > 1 ? ' +' + (files.length - 1) : '');
    const item = {name, id, hash, files, type, clip, frames, search:[name, ...files.map(f => f.name)].join(' ').toLowerCase()};
    used += bytes;
    points += count;
    items.set(id, item);
    return item;
  }
  async function importGroups(groups, motion = false) {
    if (busy) return;
    busy = draw.disabled = byId('mediaImport').disabled = true;
    message.textContent = 'Reading source…';
    try {
      for (const files of groups) selected = await add(files, motion);
      message.textContent = motion ? 'Draw-on · 2 s · linear · preview only' : '';
    } catch (err) {
      message.textContent = err.message;
    } finally {
      busy = draw.disabled = byId('mediaImport').disabled = false;
      kind = 'All';
      search.value = '';
      renderList();
    }
  }
  byId('mediaImport').onclick = () => input.click();
  input.onchange = () => {
    const groups = new Map();
    for (const f of input.files) {
      const key = f.name.replace(/\d+(?=\.(?:ild|svg)$)/i, '#').toLowerCase();
      if (!groups.has(key)) groups.set(key, []);
      groups.get(key).push(f);
    }
    input.value = '';
    if (groups.size) importGroups(groups.values());
  };
  draw.onclick = () => importGroups([selected.files.slice()], true);
  renderList();
})();

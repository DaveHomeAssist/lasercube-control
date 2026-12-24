// Show timeline panel: the deck under the preview, its own window when popped
// out, or a rack tab on narrow screens (panels.js decides).
//
// Plays the engine's one cue list (the timecode cue stack saved in .lcc as
// timecode_cues) with an internal clock: Play / Pause / Stop, GO / BACK,
// click-to-seek on the strip, loop and length, and per-entry "Hold for GO".
// Every transport call goes to POST /api/timeline; the engine never arms from
// it. There are no keyboard shortcuts here on purpose: Space and Esc stay
// BLACKOUT everywhere (a QLab habit of Space = GO must never fire here).
(function () {
  'use strict';

  let built = false;
  let draft = null;        // local edit copy of the entries
  let dirty = false;
  let loadedRev = -1;
  let lastSnap = null;     // last /api/state.timeline block
  let pads = [];           // [{id,label}] from /api/state.cues
  let busy = false;
  let zoom = 1;            // 1 = whole show; higher zooms in around the playhead
  let viewStart = 0;       // ms at the left edge of the strip
  let drag = null;         // the entry under the pointer, and where it was

  const $ = id => document.getElementById(id);
  const fmt = ms => {
    const t = Math.max(0, Math.round(ms / 100));
    const m = Math.floor(t / 600), s = Math.floor((t % 600) / 10), d = t % 10;
    return `${m}:${String(s).padStart(2, '0')}.${d}`;
  };
  const css = name => getComputedStyle(document.documentElement).getPropertyValue(name).trim() || '#888';

  async function call(url, body) {
    const res = await fetch(url, {
      method: body === undefined ? 'GET' : 'POST',
      headers: body === undefined ? {} : { 'Content-Type': 'application/json' },
      body: body === undefined ? undefined : JSON.stringify(body),
    });
    const j = await res.json().catch(() => ({}));
    if (!res.ok) throw new Error(j.error || `${url}: ${res.status}`);
    return j;
  }

  function note(msg, bad) {
    const el = $('tlNote');
    el.textContent = msg || '';
    el.dataset.bad = bad ? '1' : '';
  }

  // A setting just changed here. State answers from before the engine took it
  // would flip the control back (WebKit gives a clicked checkbox no focus).
  const held = {};
  async function setting(id, key, value) {
    const mine = held[id] = { key, value, until: Infinity };
    await transport('settings', { [key]: value });
    mine.until = performance.now() + 1000;
  }
  function holding(id, t) {
    const h = held[id];
    if (!h) return false;
    if (performance.now() < h.until && t[h.key] !== h.value) return true;
    delete held[id];
    return false;
  }

  async function transport(action, extra) {
    // A double press is dropped, but a setting must never be: it waits its turn.
    while (busy && action === 'settings') await new Promise(r => setTimeout(r, 20));
    if (busy) return;
    busy = true;
    try {
      await call('/api/timeline', Object.assign({ action }, extra || {}));
      note('');
    } catch (e) {
      note(e.message, true);
    } finally {
      busy = false;
    }
  }

  function entryList(full) {
    // GET /api/timeline omits `entries` when the list is empty
    // (`skip_serializing_if = "Vec::is_empty"`). Treat that as no rows.
    return Array.isArray(full && full.entries) ? full.entries : [];
  }

  async function loadEntries() {
    try {
      const full = await call('/api/timeline');
      draft = entryList(full).map(e => Object.assign({ label: '', wait_for_go: false, crossfade_ms: 0 }, e));
      loadedRev = full.entries_rev;
      setDirty(false);
      renderRows();
      note('');
    } catch (e) {
      note(e.message, true);
    }
  }

  function build(panel) {
    panel.innerHTML = `
      <div class="tl-bar">
        <div class="btn-row tl-transport">
          <button id="tlBack" type="button" title="Cut to the previous entry and pause">BACK</button>
          <button id="tlPlay" type="button">Play</button>
          <button id="tlStop" type="button" title="Rewind to 0 and fire the Blank pad (9). Pause keeps the current look.">Stop</button>
          <button id="tlGo" class="tl-go" type="button" title="Fire the next entry (or release a hold) and play on">GO</button>
        </div>
        <div class="tl-status">
          <span class="tl-state" id="tlState">Stopped</span>
          <span class="mono" id="tlPos">0:00.0 / 0:10.0</span>
          <span class="tl-clock" id="tlClock">internal clock</span>
        </div>
        <div class="tl-opts">
          <label class="tl-inline"><input id="tlLoop" type="checkbox" /> Loop</label>
          <label class="tl-inline" for="tlLen">Length (s)</label>
          <input id="tlLen" type="number" min="1" step="0.5" placeholder="auto" aria-label="Timeline length in seconds, empty for automatic" />
          <div class="tl-zoom" role="group" aria-label="Timeline strip zoom">
            <button id="tlZoomOut" type="button" title="Zoom out">−</button>
            <span class="mono" id="tlZoomLbl">1×</span>
            <button id="tlZoomIn" type="button" title="Zoom in">+</button>
            <button id="tlZoomFit" type="button" title="Show the whole timeline">Fit</button>
          </div>
        </div>
      </div>
      <p class="hint" id="tlNote" role="status"></p>
      <canvas id="tlStrip" class="tl-strip" aria-label="Timeline strip: click to move the playhead, drag an entry to change its start"></canvas>
      <div class="tl-entries">
        <div class="tl-head">
          <span>Entries</span><span class="hint" id="tlDirty"></span>
          <div class="tl-edit">
            <button id="tlAdd" type="button">Add at playhead</button>
            <button id="tlSave" type="button" disabled>Save entries</button>
            <button id="tlRevert" type="button" disabled>Revert</button>
          </div>
        </div>
        <div class="tl-table-wrap">
          <table class="tl-table" aria-label="Timeline entries">
            <thead><tr><th>#</th><th>Start s</th><th>Cue</th><th>Fade ms</th><th title="Hold for GO">Hold</th><th>Label</th><th></th></tr></thead>
            <tbody id="tlRows"></tbody>
          </table>
          <p class="hint">Entries, loop and length are saved in the .lcc show file. External timecode (--timecode) and this clock never run at once. Blackout keeps the timeline running dark (Laser on relights in sync); Disarm pauses it. The timeline never arms.</p>
        </div>
      </div>`;

    $('tlBack').onclick = () => transport('back');
    $('tlPlay').onclick = () => transport(lastSnap && lastSnap.state === 'playing' ? 'pause' : 'play');
    $('tlStop').onclick = () => transport('stop');
    $('tlGo').onclick = () => transport('go');
    $('tlLoop').onchange = e => setting('tlLoop', 'loop', e.target.checked);
    $('tlLen').onchange = e => {
      const v = parseFloat(e.target.value);
      transport('settings', { length_ms: Number.isFinite(v) && v > 0 ? Math.round(v * 1000) : 0 });
    };
    $('tlZoomIn').onclick = () => setZoom(Math.min(32, zoom * 2));
    $('tlZoomOut').onclick = () => setZoom(Math.max(1, zoom / 2));
    $('tlZoomFit').onclick = () => setZoom(1);
    zoomLabel();
    bindStrip($('tlStrip'));
    $('tlAdd').onclick = () => {
      if (!draft) draft = [];
      const at = lastSnap ? lastSnap.position_ms : 0;
      draft.push({ start_ms: at, cue_id: (pads[0] || { id: 1 }).id, crossfade_ms: 0, wait_for_go: false, label: '' });
      draft.sort((a, b) => a.start_ms - b.start_ms);
      setDirty(true);
      renderRows();
    };
    $('tlSave').onclick = () => saveEntries('Entries saved. Save the show (.lcc) to keep them.');
    $('tlRevert').onclick = () => loadEntries();
    new ResizeObserver(() => paintStrip()).observe($('tlStrip'));
    built = true;
  }

  async function saveEntries(done, undo) {
    try {
      const full = await call('/api/timeline/entries', { entries: draft });
      draft = entryList(full).map(e => Object.assign({ label: '', wait_for_go: false }, e));
      loadedRev = full.entries_rev;
      setDirty(false);
      renderRows();
      note(done);
    } catch (e) {
      if (undo) await loadEntries(); // a refused drag goes back
      note(e.message, true);
    }
  }

  function setDirty(d) {
    dirty = d;
    $('tlSave').disabled = !d;
    $('tlRevert').disabled = !d;
    $('tlDirty').textContent = d ? 'unsaved edits' : '';
  }

  function renderRows() {
    const body = $('tlRows');
    body.innerHTML = '';
    (draft || []).forEach((e, i) => {
      const tr = document.createElement('tr');
      tr.dataset.index = String(i);
      const cell = el => { const td = document.createElement('td'); td.appendChild(el); tr.appendChild(td); return el; };
      const num = document.createElement('span');
      num.textContent = String(i + 1);
      cell(num);
      const start = cell(Object.assign(document.createElement('input'), { type: 'number', min: '0', step: '0.1', value: (e.start_ms / 1000).toFixed(1) }));
      start.setAttribute('aria-label', `Entry ${i + 1} start seconds`);
      start.onchange = () => { e.start_ms = Math.max(0, Math.round(parseFloat(start.value || '0') * 1000)); setDirty(true); };
      const sel = cell(document.createElement('select'));
      sel.setAttribute('aria-label', `Entry ${i + 1} cue pad`);
      for (const p of pads) {
        const o = document.createElement('option');
        o.value = String(p.id);
        o.textContent = `${p.id} ${p.label}`;
        sel.appendChild(o);
      }
      sel.value = String(e.cue_id);
      sel.onchange = () => { e.cue_id = Number(sel.value); setDirty(true); };
      const fade = cell(Object.assign(document.createElement('input'), { type: 'number', min: '0', max: '10000', step: '100', value: String(e.crossfade_ms || 0) }));
      fade.setAttribute('aria-label', `Entry ${i + 1} fade milliseconds`);
      fade.onchange = () => { e.crossfade_ms = Math.max(0, Math.round(Number(fade.value) || 0)); setDirty(true); };
      const hold = cell(Object.assign(document.createElement('input'), { type: 'checkbox', checked: !!e.wait_for_go }));
      hold.setAttribute('aria-label', `Entry ${i + 1} hold for GO`);
      hold.onchange = () => { e.wait_for_go = hold.checked; setDirty(true); };
      const label = cell(Object.assign(document.createElement('input'), { type: 'text', maxLength: 40, value: e.label || '' }));
      label.setAttribute('aria-label', `Entry ${i + 1} label`);
      label.oninput = () => { e.label = label.value; setDirty(true); };
      const del = cell(Object.assign(document.createElement('button'), { type: 'button', textContent: '✕', title: 'Remove entry' }));
      del.className = 'tl-del';
      del.onclick = () => { draft.splice(i, 1); setDirty(true); renderRows(); };
      body.appendChild(tr);
    });
    paintStrip();
  }

  const total = () => (lastSnap ? Math.max(1, lastSnap.length_ms) : 1);
  const visibleLen = () => Math.max(1, total() / zoom);

  function pan(ms) {
    viewStart = Math.max(0, Math.min(ms, total() - visibleLen()));
  }

  /// Zoom keeps the playhead in the middle.
  function setZoom(z) {
    zoom = z;
    pan((lastSnap ? lastSnap.position_ms : 0) - visibleLen() / 2);
    zoomLabel();
    paintStrip();
  }
  function zoomLabel() {
    const l = `${zoom}×`;
    if ($('tlZoomLbl').textContent !== l) $('tlZoomLbl').textContent = l;
    $('tlZoomOut').disabled = $('tlZoomFit').disabled = zoom <= 1;
    $('tlZoomIn').disabled = zoom >= 32;
  }

  function msAt(cv, clientX) {
    const r = cv.getBoundingClientRect();
    const x = Math.min(Math.max(clientX - r.left, 0), r.width);
    return Math.round(viewStart + (x / r.width) * visibleLen());
  }

  /// The entry whose block covers this moment.
  function entryAt(ms) {
    let hit = null;
    for (const e of draft || []) if (ms >= e.start_ms && (!hit || e.start_ms >= hit.start_ms)) hit = e;
    return hit;
  }

  function bindStrip(cv) {
    const seek = ms => { if (!lastSnap.blocked) transport('seek', { position_ms: Math.max(0, Math.min(ms, lastSnap.length_ms)) }); };
    cv.addEventListener('pointerdown', ev => {
      if (!lastSnap || drag || ev.button !== 0) return;
      const entry = entryAt(msAt(cv, ev.clientX));
      if (!entry) { seek(msAt(cv, ev.clientX)); return; }
      drag = { entry, pointer: ev.pointerId, startX: ev.clientX, from: entry.start_ms, moved: false, wasDirty: dirty };
      cv.setPointerCapture(ev.pointerId);
      ev.preventDefault();
    });
    cv.addEventListener('pointermove', ev => {
      if (!drag || ev.pointerId !== drag.pointer) return;
      const dx = ev.clientX - drag.startX;
      if (!drag.moved) {
        if (Math.abs(dx) <= 3) return;
        if (document.body.dataset.blind === 'on') { drag = null; note('Leave Blind before moving an entry.', true); return; }
        drag.moved = true;
        setDirty(true); // a poll must not load the entries again under the pointer
      }
      const ms = drag.from + (dx / cv.getBoundingClientRect().width) * visibleLen();
      drag.entry.start_ms = Math.max(0, Math.round(ms / 10) * 10);
      note(`Start ${(drag.entry.start_ms / 1000).toFixed(2)} s`);
      paintStrip();
    });
    cv.addEventListener('pointerup', ev => {
      if (!drag || ev.pointerId !== drag.pointer) return;
      const d = drag;
      drag = null;
      if (!d.moved) { seek(msAt(cv, ev.clientX)); return; }
      draft.sort((a, b) => a.start_ms - b.start_ms);
      renderRows();
      // Other edits that are not saved yet are not the drag's to save.
      if (d.wasDirty) note('Entry moved. Press Save entries to keep all your edits.');
      else saveEntries('Entry moved. Save the show (.lcc) to keep it.', true);
    });
    // The browser took the pointer away: nothing was dropped, so nothing moves.
    cv.addEventListener('pointercancel', ev => {
      if (!drag || ev.pointerId !== drag.pointer) return;
      drag.entry.start_ms = drag.from;
      if (drag.moved) { setDirty(drag.wasDirty); note(''); }
      drag = null;
      paintStrip();
    });
    cv.addEventListener('wheel', ev => {
      if (zoom <= 1) return;
      ev.preventDefault();
      pan(viewStart + (ev.deltaX || ev.deltaY) / cv.clientWidth * visibleLen());
      paintStrip();
    }, { passive: false });
  }

  function paintStrip() {
    const cv = $('tlStrip');
    if (!cv || !lastSnap) return;
    const dpr = window.devicePixelRatio || 1;
    const w = Math.max(1, cv.clientWidth), h = Math.max(1, cv.clientHeight);
    const top = 18, bh = Math.max(20, h - 26), bot = top + bh; // entry blocks
    if (cv.width !== Math.round(w * dpr) || cv.height !== Math.round(h * dpr)) { cv.width = Math.round(w * dpr); cv.height = Math.round(h * dpr); }
    const g = cv.getContext('2d');
    g.setTransform(dpr, 0, 0, dpr, 0, 0);
    g.clearRect(0, 0, w, h);
    const len = Math.max(1, lastSnap.length_ms);
    const vis = visibleLen(), at = lastSnap.position_ms;
    // Playing: the view turns the page when the playhead runs out of it.
    if (lastSnap.state === 'playing' && !drag && (at < viewStart || at > viewStart + vis)) pan(at);
    else pan(viewStart);
    const X = ms => ((ms - viewStart) / vis) * w;
    g.fillStyle = css('--av-surface-2');
    g.fillRect(0, 0, w, h);
    // Ruler: a tick per step, labelled.
    const steps = [1e2, 2e2, 5e2, 1e3, 2e3, 5e3, 1e4, 3e4, 6e4, 3e5, 6e5];
    const step = steps.find(s => (s / vis) * w >= 48) || 6e5;
    g.strokeStyle = css('--av-line');
    g.fillStyle = css('--av-muted');
    g.font = '10px ' + (css('--av-font-mono') || 'monospace');
    g.lineWidth = 1;
    const t0 = Math.floor(viewStart / step) * step;
    for (let t = t0; t <= viewStart + vis && t <= len; t += step) {
      if (t < viewStart) continue;
      const x = Math.round(X(t)) + 0.5;
      g.beginPath(); g.moveTo(x, 0); g.lineTo(x, 12); g.stroke();
      g.fillText(step < 1000 ? fmt(t) : fmt(t).replace(/\.\d$/, ''), x + 2, 10);
    }
    // Entries: block from start to the next start, fade ramp, hold flag.
    const entries = [...(draft || [])].sort((a, b) => a.start_ms - b.start_ms);
    const accent = css('--mode') || css('--av-accent');
    entries.forEach((e, i) => {
      const x0 = X(e.start_ms);
      const x1 = i + 1 < entries.length ? X(entries[i + 1].start_ms) : X(len);
      if (x1 < 0 || x0 > w) return;
      const active = !dirty && lastSnap.active_index === i;
      g.globalAlpha = active ? 0.55 : 0.22;
      g.fillStyle = active ? accent : css('--av-info');
      g.fillRect(x0, top, Math.max(2, x1 - x0), bh);
      g.globalAlpha = 1;
      if (e.crossfade_ms > 0) {
        g.strokeStyle = css('--av-text-2');
        g.beginPath(); g.moveTo(x0, bot); g.lineTo(Math.min(x1, X(e.start_ms + e.crossfade_ms)), top); g.stroke();
      }
      g.fillStyle = css('--av-text');
      g.fillRect(x0, top, 2, bh);
      const pad = pads.find(p => p.id === e.cue_id);
      g.font = '11px ' + (css('--av-font-ui') || 'sans-serif');
      // The name stays in view when its block starts left of the strip.
      const tx = Math.max(x0, 0) + 5;
      g.fillText(e.label || (pad ? pad.label : `Cue ${e.cue_id}`), tx, 34, Math.max(0, x1 - tx - 3));
      if (e.wait_for_go) {
        g.fillStyle = css('--av-warning');
        g.fillRect(x0 + 5, 40, 22, 12);
        g.fillStyle = css('--av-surface');
        g.font = 'bold 9px ' + (css('--av-font-ui') || 'sans-serif');
        g.fillText('GO', x0 + 9, 49);
      }
    });
    // Playhead.
    const px = Math.round(X(lastSnap.position_ms)) + 0.5;
    g.strokeStyle = lastSnap.state === 'holding' ? css('--av-warning') : css('--av-danger');
    g.lineWidth = 2;
    g.beginPath(); g.moveTo(px, 0); g.lineTo(px, h); g.stroke();
    g.fillStyle = css('--av-muted');
    g.font = '10px ' + (css('--av-font-ui') || 'sans-serif');
    if (!entries.length) g.fillText('No entries. Add one at the playhead, then Save.', 8, 66);
  }

  const STATE_LABEL = { stopped: 'Stopped', playing: 'Playing', paused: 'Paused', holding: 'Holding for GO' };

  // Called from the console's render() on every state poll.
  function render(s, visible) {
    const panel = $('panelTimeline');
    if (!panel || !s || !s.timeline) return;
    lastSnap = s.timeline;
    pads = (s.cues || []).map(c => ({ id: c.id, label: c.label }));
    if (!visible) return;
    if (!built) build(panel);
    if (lastSnap.entries_rev !== loadedRev && !dirty) loadEntries();
    const t = lastSnap;
    $('tlState').textContent = STATE_LABEL[t.state] || t.state;
    $('tlState').dataset.state = t.state;
    $('tlPos').textContent = `${fmt(t.position_ms)} / ${fmt(t.length_ms)}`;
    $('tlClock').textContent = t.clock === 'external' ? 'external timecode' : 'internal clock';
    // Only when it changes: WebKit (the Mac app) drops a click if the label is
    // written again between press and release, even with the same words.
    const label = t.state === 'playing' ? 'Pause' : 'Play';
    if ($('tlPlay').textContent !== label) $('tlPlay').textContent = label;
    const blocked = !!t.blocked;
    for (const id of ['tlPlay', 'tlGo', 'tlBack']) $(id).disabled = blocked && !(id === 'tlPlay' && t.state === 'playing');
    $('tlGo').disabled = blocked || t.next_index === null;
    $('tlBack').disabled = blocked || !t.active_index;
    if (blocked) note(`Timeline off: ${t.blocked}.`, true);
    else if ($('tlNote').textContent.startsWith('Timeline off')) note('');
    if (document.activeElement !== $('tlLoop') && !holding('tlLoop', { loop: t.loop_enabled })) $('tlLoop').checked = t.loop_enabled;
    if (document.activeElement !== $('tlLen')) $('tlLen').value = t.length_auto ? '' : String(t.length_ms / 1000);
    paintStrip();
  }

  window.LCTimeline = { render, note: (m, bad) => { if (built) note(m, bad); }, dirty: () => dirty };
})();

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
      dirty = false;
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
        </div>
      </div>
      <p class="hint" id="tlNote" role="status"></p>
      <canvas id="tlStrip" class="tl-strip" aria-label="Timeline strip: click to move the playhead"></canvas>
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
          <p class="hint">Entries, loop and length are saved in the .lcc show file. External timecode (--timecode) and this clock never run at once. Blackout keeps the timeline running dark (LASER ON relights in sync); Disarm pauses it. The timeline never arms.</p>
        </div>
      </div>`;

    $('tlBack').onclick = () => transport('back');
    $('tlPlay').onclick = () => transport(lastSnap && lastSnap.state === 'playing' ? 'pause' : 'play');
    $('tlStop').onclick = () => transport('stop');
    $('tlGo').onclick = () => transport('go');
    $('tlLoop').onchange = e => transport('settings', { loop: e.target.checked });
    $('tlLen').onchange = e => {
      const v = parseFloat(e.target.value);
      transport('settings', { length_ms: Number.isFinite(v) && v > 0 ? Math.round(v * 1000) : 0 });
    };
    $('tlStrip').onclick = ev => {
      if (!lastSnap || lastSnap.blocked) return;
      const r = ev.currentTarget.getBoundingClientRect();
      const x = Math.min(Math.max(ev.clientX - r.left, 0), r.width);
      transport('seek', { position_ms: Math.round((x / r.width) * lastSnap.length_ms) });
    };
    $('tlAdd').onclick = () => {
      if (!draft) draft = [];
      const at = lastSnap ? lastSnap.position_ms : 0;
      draft.push({ start_ms: at, cue_id: (pads[0] || { id: 1 }).id, crossfade_ms: 0, wait_for_go: false, label: '' });
      draft.sort((a, b) => a.start_ms - b.start_ms);
      setDirty(true);
      renderRows();
    };
    $('tlSave').onclick = async () => {
      try {
        const full = await call('/api/timeline/entries', { entries: draft });
        draft = entryList(full).map(e => Object.assign({ label: '', wait_for_go: false }, e));
        loadedRev = full.entries_rev;
        setDirty(false);
        renderRows();
        note('Entries saved. Save the show (.lcc) to keep them.');
      } catch (e) {
        note(e.message, true);
      }
    };
    $('tlRevert').onclick = () => loadEntries();
    new ResizeObserver(() => paintStrip()).observe($('tlStrip'));
    built = true;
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
    const X = ms => (Math.min(ms, len) / len) * w;
    g.fillStyle = css('--av-surface-2');
    g.fillRect(0, 0, w, h);
    // Ruler: a tick per step, labelled.
    const steps = [1e3, 2e3, 5e3, 1e4, 3e4, 6e4, 3e5, 6e5];
    const step = steps.find(s => (s / len) * w >= 48) || 6e5;
    g.strokeStyle = css('--av-line');
    g.fillStyle = css('--av-muted');
    g.font = '10px ' + (css('--av-font-mono') || 'monospace');
    g.lineWidth = 1;
    for (let t = 0; t <= len; t += step) {
      const x = Math.round(X(t)) + 0.5;
      g.beginPath(); g.moveTo(x, 0); g.lineTo(x, 12); g.stroke();
      g.fillText(fmt(t).replace(/\.\d$/, ''), x + 2, 10);
    }
    // Entries: block from start to the next start, fade ramp, hold flag.
    const entries = draft || [];
    const accent = css('--mode') || css('--av-accent');
    entries.forEach((e, i) => {
      const x0 = X(e.start_ms);
      const x1 = i + 1 < entries.length ? X(entries[i + 1].start_ms) : X(len);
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
      g.fillText(e.label || (pad ? pad.label : `Cue ${e.cue_id}`), x0 + 5, 34, Math.max(0, x1 - x0 - 8));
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
    if (blocked) note(`Transport off: ${t.blocked}`, true);
    else if ($('tlNote').textContent.startsWith('Transport off')) note('');
    if (document.activeElement !== $('tlLoop')) $('tlLoop').checked = t.loop_enabled;
    if (document.activeElement !== $('tlLen')) $('tlLen').value = t.length_auto ? '' : String(t.length_ms / 1000);
    paintStrip();
  }

  window.LCTimeline = { render, note: (m, bad) => { if (built) note(m, bad); }, dirty: () => dirty };
})();

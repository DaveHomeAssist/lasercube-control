// Text clips (T256): type words, get a clip any pad can play.
//
// The engine draws the letters (src/text_clip.rs); this page sends the recipe
// and plays what comes back, so the preview is what the pad will play. The
// clip is saved in the media library with its recipe and can be changed later.
//
// Nothing here changes the output: a changed clip plays from the next fire of
// its pad. Esc is BLACKOUT everywhere, Space only outside the text fields.
(function () {
  'use strict';
  const $ = id => document.getElementById(id);
  const pop = document.documentElement.dataset.pop;
  const chan = 'BroadcastChannel' in window ? new BroadcastChannel('lc-text') : null;

  const FONTS = [['plain', 'Plain'], ['script', 'Script']];
  const MOTIONS = [
    ['still', 'Still', 'Stands still'],
    ['scroll', 'Scroll', 'Runs from right to left. Takes long text'],
    ['words', 'Words', 'One word at a time'],
    ['type', 'Type', 'Letters appear one by one'],
    ['write', 'Write', 'The beam writes every stroke'],
    ['wave', 'Wave', 'Letters ride a wave'],
    ['spin', 'Spin', 'Turns like a sign'],
    ['pulse', 'Pulse', 'Grows and shrinks'],
  ];
  const COLOURS = [
    ['#00ff50', 'Laser green'], ['#ffffff', 'White'], ['#ff0000', 'Red'], ['#ffb000', 'Amber'],
    ['#00ffff', 'Cyan'], ['#0040ff', 'Blue'], ['#ff00ff', 'Magenta'],
    ['rainbow', 'Rainbow', 'A color for each letter'], ['rainbow_move', 'Rainbow, moving', 'The colors run through the letters'],
  ];
  const START = { text: 'LASER', font: 'plain', color: '#00ff50', size: 0.8, motion: 'still', secs: 3 };

  let recipe = { ...START };
  let item = null;        // the clip being changed; null for a new one
  let ownSecs = false;    // the operator set the time
  let baked = null;       // the engine's answer for `recipe`
  let asked = 0;          // newest preview request
  let visible = false;
  let busy = false;
  let opening = 0;        // newest request to open a clip
  let t0 = 0, shown = -1;

  async function call(url, body) {
    const res = await fetch(url, body === undefined ? {} : {
      method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body),
    });
    const j = await res.json().catch(() => ({}));
    if (!res.ok) throw new Error(j.error || `The engine answered ${res.status}`);
    return j;
  }
  function status(text, kind) {
    $('txStatus').textContent = text;
    $('txStatus').dataset.kind = kind || '';
  }

  // A time that suits the words, until the operator picks one.
  function goodSecs() {
    const letters = recipe.text.replace(/\s/g, '').length, words = recipe.text.split(/\s+/).filter(Boolean).length;
    const s = {
      scroll: 2.5 + 0.22 * recipe.text.length, words: 0.7 * words, type: 1.5 + 0.15 * letters,
      write: 2 + 0.15 * letters, wave: 2.5, spin: 4, pulse: 2,
    }[recipe.motion] || 3;
    return Math.min(30, Math.max(0.5, Math.round(s * 2) / 2));
  }

  // ---------- Preview ----------
  let timer = 0;
  function changed() {
    if (!ownSecs) recipe.secs = goodSecs();
    draw();
    baked = null;          // nothing is saved that was not seen
    buttons();
    clearTimeout(timer);
    timer = setTimeout(preview, 60);
  }
  async function preview() {
    const mine = ++asked;
    try {
      const b = await call('/api/text/preview', recipe);
      if (mine !== asked) return;
      baked = b;
      shown = -1;
      $('txInfo').textContent = `${b.max_points} points` + (b.frames.length > 1 ? ` · ${(b.frames.length / b.fps).toFixed(1)} s` : '');
      status(b.warnings.join(' · '), b.warnings.length ? 'warn' : '');
    } catch (e) {
      if (mine !== asked) return;
      window.LCMedia.plot($('txOut'), []);
      $('txInfo').textContent = '';
      status(e.message, recipe.text.trim() ? 'bad' : '');
    }
    buttons();
  }
  // Drawn large: the text field is the middle half of what the laser reaches.
  const points = f => f.map(([x, y, c]) => ({ x: x / 550, y: y / 550, lit: c >= 0, r: c >> 16 & 255, g: c >> 8 & 255, b: c & 255 }));

  let liveAt = 0;
  function tick(now) {
    if (!visible) return;
    requestAnimationFrame(tick);
    const cv = $('txOut'), dpr = window.devicePixelRatio || 1;
    const w = Math.round(cv.clientWidth * dpr), h = Math.round(cv.clientHeight * dpr);
    if (w && h && (cv.width !== w || cv.height !== h)) { cv.width = w; cv.height = h; shown = -1; }
    if (baked) {
      const n = baked.frames.length;
      const k = reduceMotion.matches ? n >> 1 : Math.floor(Math.max(0, now - t0) / 1000 * baked.fps) % n;
      if (k !== shown) { shown = k; window.LCMedia.plot(cv, points(baked.frames[k])); }
    }
    // While the laser is on, the real output stays in view over the editor.
    const on = typeof state !== 'undefined' && state && state.output_state === 'laser_on';
    $('txLive').hidden = !on;
    if (on && now - liveAt >= 60) { liveAt = now; window.LCMedia.plot($('txLive'), state.preview || []); }
  }

  // ---------- Controls ----------
  function choice(box, name, hint, pick) {
    const b = document.createElement('button');
    b.type = 'button';
    b.setAttribute('role', 'radio');
    b.textContent = name;
    if (hint) b.title = hint;
    b.onclick = pick;
    box.append(b);
    return b;
  }
  const mark = [];         // sets aria-checked on every choice
  function build() {
    const group = (box, list, key) => list.forEach(([id, name, hint]) => {
      const b = choice(box, name, hint, () => { recipe[key] = id; changed(); });
      b.dataset.v = id;
      if (key === 'color' && id[0] === '#') {
        b.textContent = '';
        b.className = 'vs-swatch';
        b.style.setProperty('--c', id);
        b.title = name;
        b.setAttribute('aria-label', name);
      } else if (key === 'color') b.className = 'tx-rainbow';
      mark.push(() => b.setAttribute('aria-checked', String(recipe[key] === id)));
    });
    group($('txFonts'), FONTS, 'font');
    group($('txMotions'), MOTIONS, 'motion');
    group($('txColours'), COLOURS, 'color');
    const own = document.createElement('input');
    own.type = 'color'; own.id = 'txOwn'; own.value = '#ff6000'; own.title = 'Any color';
    own.setAttribute('aria-label', 'Any color');
    own.oninput = () => { recipe.color = own.value; changed(); };
    $('txColours').append(own);
    mark.push(() => {
      const mine = !COLOURS.some(c => c[0] === recipe.color);
      own.dataset.on = mine ? '1' : '';
      if (mine) own.value = recipe.color;
    });
  }
  function draw() {
    mark.forEach(f => f());
    if ($('txText').value !== recipe.text) $('txText').value = recipe.text;
    $('txSize').value = Math.round(recipe.size * 100);
    $('txSizeVal').textContent = `${Math.round(recipe.size * 100)}%`;
    $('txSecs').value = recipe.secs;
    $('txSecsVal').textContent = `${recipe.secs} s`;
    $('txSecsRow').hidden = recipe.motion === 'still' && recipe.color !== 'rainbow_move';
    $('txTitle').textContent = item ? `Text clip: ${item.name}` : 'Text clip';
    $('txCopy').hidden = !item;
    $('txSave').textContent = item ? 'Save' : 'Add to Clips';
  }
  function buttons() {
    for (const id of ['txSave', 'txCopy', 'txPad']) $(id).disabled = busy || !baked;
  }

  // ---------- Saving ----------
  async function save(asNew) {
    if (!baked || busy) return null;
    busy = true; buttons();
    const old = asNew ? null : item;
    try {
      const saved = await call('/api/text/save', { id: old && old.id, name: $('txName').value, recipe });
      item = saved;
      draw();
      await window.LCMedia.added(saved.id);
      const m = typeof state !== 'undefined' && state && state.media || {};
      const lit = old && m.playing && m.playing.id === saved.id;
      status(lit ? `“${saved.name}” is saved. It is playing now: fire its pad again to show the change.`
        : old ? `“${saved.name}” is saved. Every pad that holds it has the change.`
          : `“${saved.name}” is in Clips.`, 'good');
      return saved;
    } catch (e) {
      status(e.message, 'bad');
      return null;
    } finally {
      busy = false; buttons();
    }
  }

  // ---------- Opening ----------
  function show(on) {
    if (visible === on) return;
    visible = on;
    $('textEd').hidden = !on;
    document.body.dataset.studio = on || !$('studio').hidden || !$('motionEd').hidden ? 'on' : '';
    if (on) { t0 = performance.now(); requestAnimationFrame(tick); }
  }
  /// With an item: change that clip. Without: carry on with the last text.
  async function open(it) {
    if (pop) { if (chan) chan.postMessage({ item: it || null }); return; }
    window.LCMotion.hide();
    show(true);
    const mine = ++opening;
    if (it) {
      // Nothing can be typed or saved until the clip is here: its words would
      // replace what was typed.
      clearTimeout(timer);
      asked++;
      baked = null;
      buttons();
      $('txWork').inert = true;
      let problem = '';
      try {
        const r = await call(`/api/text?id=${it.id}`);
        if (mine !== opening) return;
        item = it;
        recipe = { ...START, ...r.recipe };
        ownSecs = true;
        // A name that was only the words follows them.
        $('txName').value = it.name === recipe.text.trim().split(/\s+/).join(' ').slice(0, 40).trim() ? '' : it.name;
      } catch (e) {
        if (mine !== opening) return;
        problem = e.message;
      }
      $('txWork').inert = false;
      // The clip could not be read: do not show the last text as if it were it.
      if (problem) { show(false); window.LCMedia.say(problem); return; }
    }
    $('txWork').inert = false;
    changed();
    $('txText').focus({ preventScroll: true });
    $('txText').select();
  }
  function fresh() {
    opening++;
    $('txWork').inert = false;
    // The look stays: the next text usually goes with the last one.
    item = null;
    recipe.text = '';
    ownSecs = false;
    $('txName').value = '';
    changed();
    $('txText').focus({ preventScroll: true });
  }
  function close() {
    if (pop || !visible) return;
    show(false);
    $('btnText').focus({ preventScroll: true });
  }

  window.LCText = { open, close };
  if (pop) return;

  build();
  draw();
  $('txText').addEventListener('input', () => { recipe.text = $('txText').value; changed(); });
  $('txSize').addEventListener('input', () => { recipe.size = Number($('txSize').value) / 100; changed(); });
  $('txSecs').addEventListener('input', () => { recipe.secs = Number($('txSecs').value); ownSecs = true; changed(); });
  $('txSave').onclick = () => save(false);
  $('txCopy').onclick = () => save(true);
  $('txPad').onclick = async () => {
    const saved = await save(false);
    if (saved) { close(); window.LCMedia.assignItem(saved.id); }
  };
  $('txNew').onclick = fresh;
  $('txClose').onclick = close;
  if (chan) chan.onmessage = e => { if (e.data) open(e.data.item || undefined); };
})();

// Video studio: a movie in, a laser clip in the media library out.
//
// The web view decodes the movie with its own player. Each sampled frame is
// scaled to 320 x 180 and sent to the engine once (POST /api/video/frames);
// the engine traces it (src/video_studio.rs). So a new look never reads the
// movie again, and nothing has to be installed next to Laser Live.
//
// Export… saves the same clip as a file, .ild for other laser software or
// .llvclip, where the operator says (T287).
//
// Nothing here changes the output. Add to Clips makes a library item, and it
// plays only when the operator fires a pad that holds it. Space and Esc stay
// BLACKOUT in here; no studio action uses either key.
(function () {
  'use strict';
  const $ = id => document.getElementById(id);
  const W = 320, H = 180, FRAME = W * H * 3;
  const MAX_SECS = 30, DEFAULT_SECS = 10;
  const pop = document.documentElement.dataset.pop;
  const chan = 'BroadcastChannel' in window ? new BroadcastChannel('lc-studio') : null;

  const LOOKS = [
    { id: 'outline', name: 'Outline', hint: 'Edges and inner detail. Best for logos, faces and animation.',
      recipe: { look: 'Colour Outline', blur: 1, detail: 1.25, clean: 14, stability: 0.25 } },
    { id: 'shape', name: 'Shape', hint: 'The border of the bright areas. Best for a bright subject on a dark background.',
      recipe: { look: 'Stable Colour', blur: 1, detail: 1.25, clean: 20, stability: 0.25 } },
    { id: 'moving', name: 'Moving', hint: 'Only what moves, over a still background. Best for people filmed with a fixed camera.',
      recipe: { look: 'Stable Colour', moving: true, blur: 1.4, detail: 1.25, clean: 24, stability: 0.25 } },
  ];
  const COLOURS = [
    ['vivid', 'Vivid', 'The movie\'s hues at full laser drive'], ['source', 'Movie', 'The movie\'s own colors. Dark areas draw dim'],
    ['#ffffff', 'White'], ['#ff0000', 'Red'], ['#ffb000', 'Amber'], ['#00ff00', 'Green'], ['#00ffff', 'Cyan'], ['#0040ff', 'Blue'], ['#ff00ff', 'Magenta'],
  ];

  const video = $('vsVideo');
  let run = 0;             // bumps when the movie or its trim changes; old work stops
  let movie = null;        // { file, url, duration, queue }
  let queue = [];
  let clip = null;         // { job, total, fps, in, out, ready }
  let content = { x: 0, y: 0, w: W, h: H };
  let look = LOOKS[0];
  let recipes = {};        // per look id
  let tuned = {};          // looks whose level the operator moved
  let baked = null;        // { id, frames: [], done }
  let single = null;       // one frame of the current settings, ahead of the bake
  let trim = { in: 0, out: DEFAULT_SECS };
  let playing = false;
  let saved = null;
  let visible = false;

  // ---------- Requests ----------
  async function call(url, body) {
    const raw = body instanceof Uint8Array;
    const res = await fetch(url, body === undefined ? {} : {
      method: 'POST',
      headers: { 'Content-Type': raw ? 'application/octet-stream' : 'application/json' },
      body: raw ? body : JSON.stringify(body),
    });
    const j = await res.json().catch(() => ({}));
    if (!res.ok) throw new Error(j.error || `The engine answered ${res.status}`);
    return j;
  }
  /// The finished clip as a file: raw bytes, not JSON.
  async function file(body) {
    const res = await fetch('/api/video/export', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
    if (!res.ok) throw new Error((await res.json().catch(() => ({}))).error || `The engine answered ${res.status}`);
    return new Uint8Array(await res.arrayBuffer());
  }
  class Stopped extends Error {}
  const still = mine => { if (mine !== run) throw new Stopped(); };
  const sleep = ms => new Promise(r => setTimeout(r, ms));
  const clamp = (v, lo, hi) => Math.min(hi, Math.max(lo, v));
  const secs = t => `${Math.floor(t / 60)}:${(t % 60).toFixed(1).padStart(4, '0')}`;

  function status(text, kind) {
    const el = $('vsStatus');
    if (el.textContent !== text) el.textContent = text;
    el.dataset.kind = kind || '';
  }
  function progress(part) {
    const el = $('vsProgress');
    el.dataset.on = part === null ? '' : '1';
    if (part !== null) el.firstElementChild.style.transform = `scaleX(${clamp(part, 0, 1).toFixed(3)})`;
  }
  function fail(message) {
    $('vsError').textContent = message;
    $('vsError').hidden = !message;
  }

  // ---------- Opening ----------
  function show(on) {
    visible = on;
    $('studio').hidden = !on;
    document.body.dataset.studio = on ? 'on' : '';
  }
  function open(files) {
    if (pop) {
      // This window is the popped-out side panel; the studio lives in the main one.
      if (chan) chan.postMessage({ files });
      return;
    }
    show(true);
    if (!files.length) {
      if (!movie) { screen('drop'); $('vsPick').focus({ preventScroll: true }); }
      return;
    }
    queue = files.slice(1);
    load(files[0]);
  }
  function screen(name) {
    $('vsDrop').hidden = name !== 'drop';
    $('vsWork').hidden = name !== 'work';
    $('vsQueue').hidden = !queue.length;
    $('vsQueue').textContent = `${queue.length} more waiting`;
    $('vsNext').textContent = queue.length ? `Next movie (${queue.length})` : 'Another movie…';
  }
  function release() {
    run++;
    playing = false;
    video.pause();
    if (clip) call('/api/video/close', { job: clip.job }).catch(() => {});
    if (movie) { video.removeAttribute('src'); video.load(); URL.revokeObjectURL(movie.url); }
    clip = movie = baked = single = saved = null;
    ready(false);
    progress(null);
    note('');
  }
  function close() {
    queue = [];
    release();
    fail('');
    $('vsFile').textContent = '';
    show(false);
    ($('btnVideo').offsetParent ? $('btnVideo') : $('btnMediaAdd')).focus({ preventScroll: true });
  }

  /// Resolve on an event of a media element, reject on its error or a timeout.
  function once(el, type, ms) {
    return new Promise((resolve, reject) => {
      const done = (fn, v) => { clearTimeout(t); el.removeEventListener(type, ok); el.removeEventListener('error', bad); fn(v); };
      const ok = () => done(resolve);
      const bad = () => done(reject, new Error('decode'));
      const t = setTimeout(() => done(reject, new Error('timeout')), ms);
      el.addEventListener(type, ok);
      el.addEventListener('error', bad);
    });
  }

  async function load(file) {
    release();
    const mine = run;
    fail('');
    const url = URL.createObjectURL(file);
    movie = { file, url, duration: 0 };
    $('vsFile').textContent = file.name;
    screen('drop');
    $('vsDrop').dataset.busy = '1';
    try {
      const ready = once(video, 'loadeddata', 20000);
      video.src = url;
      await ready;
      still(mine);
      if (!video.videoWidth) throw new Error('This file has sound but no picture.');
      let d = video.duration;
      if (!Number.isFinite(d)) {
        // Screen recordings often carry no length. Seeking past the end finds it.
        const end = once(video, 'seeked', 15000);
        video.currentTime = 1e7;
        await end;
        still(mine);
        d = video.currentTime;
      }
      if (!(d > 0.05)) throw new Error('This movie is too short to use.');
      movie.duration = d;
      trim = { in: 0, out: Math.min(DEFAULT_SECS, d) };
      recipes = Object.fromEntries(LOOKS.map(l => [l.id, Object.assign({ width: W, threshold: 200, colour: 'vivid' }, l.recipe)]));
      tuned = {};
      $('vsFps').value = '25';
      look = LOOKS[0];
      $('vsName').value = file.name.replace(/\.[^.]*$/, '').replace(/[\u0000-\u001f]/g, '').trim().slice(0, 40).replace(/[\ud800-\udbff]$/, '') || 'Movie'; // never half an emoji: the engine refuses it
      $('vsSrcInfo').textContent = `${video.videoWidth} × ${video.videoHeight} · ${secs(d)}`;
      $('vsFilm').width = 1;
      drawLooks(); drawColours(); syncTune(); syncTrim();
      screen('work');
      await read();
    } catch (e) {
      if (e instanceof Stopped || mine !== run) return;
      release();
      screen('drop');
      const unread = e.message === 'decode' || e.message === 'timeout';
      fail(unread
        ? `${file.name} can't be read here. Save it as an MP4 (H.264) and try again.`
        : `${file.name}: ${e.message}`);
    } finally {
      delete $('vsDrop').dataset.busy;
    }
  }

  // ---------- Reading the movie ----------
  function box() {
    const s = Math.min(W / video.videoWidth, H / video.videoHeight);
    const w = Math.max(16, Math.round(video.videoWidth * s)), h = Math.max(16, Math.round(video.videoHeight * s));
    return { x: (W - w) >> 1, y: (H - h) >> 1, w, h };
  }
  /// The picture as W x H RGB, letterboxed in box b. This runs in the worker,
  /// and in the page only where a web view is too old for that.
  function pixels(cx, picture, b, w, h) {
    cx.fillStyle = '#000';
    cx.fillRect(0, 0, w, h);
    cx.imageSmoothingQuality = 'high';
    cx.drawImage(picture, b.x, b.y, b.w, b.h);
    const px = cx.getImageData(0, 0, w, h).data, rgb = new Uint8Array(w * h * 3);
    for (let i = 0, j = 0; j < rgb.length; i += 4) { rgb[j++] = px[i]; rgb[j++] = px[i + 1]; rgb[j++] = px[i + 2]; }
    return rgb;
  }
  // Reading a canvas waits until the graphics process has caught up. In WebKit
  // on a busy Mac that took more than a second, and the whole page waited with
  // it, heartbeat and all (T273). So the page only hands the player's picture
  // to a worker, which takes about a millisecond, and the worker does the
  // waiting. Handing over an ImageBitmap instead does not help: the page then
  // waits while it is packed.
  const READER = `${pixels}
    let cx = null;
    onmessage = ({ data: { id, picture, b } }) => {
      try {
        cx = cx || new OffscreenCanvas(${W}, ${H}).getContext('2d', { willReadFrequently: true });
        const rgb = pixels(cx, picture, b, ${W}, ${H});
        picture.close();
        postMessage({ id, rgb }, [rgb.buffer]);
      } catch (e) { postMessage({ id }); }
    };`;
  let reader = null;       // false where the web view can't do this
  function startReader() {
    if (!('VideoFrame' in window && 'OffscreenCanvas' in window)) return false;
    const worker = new Worker(URL.createObjectURL(new Blob([READER], { type: 'text/javascript' })));
    const waiting = new Map();
    let last = 0;
    worker.onmessage = ({ data }) => { waiting.get(data.id)(data.rgb); waiting.delete(data.id); };
    worker.onerror = () => { for (const done of waiting.values()) done(null); waiting.clear(); };
    return (b, v) => new Promise(done => {
      const picture = new VideoFrame(v, { timestamp: 0 }), id = ++last;
      waiting.set(id, done);
      worker.postMessage({ id, picture, b }, [picture]);
    });
  }
  let pad = null;
  /// What player v shows now.
  async function grab(b, v) {
    try {
      if (reader === null) reader = startReader();
      const rgb = reader && await reader(b, v);
      if (rgb) return rgb;
    } catch (e) { /* read it here instead */ }
    reader = false;
    if (!pad) {
      const c = document.createElement('canvas');
      c.width = W; c.height = H;
      pad = c.getContext('2d', { willReadFrequently: true });
    }
    return pixels(pad, v, b, W, H);
  }
  /// Show the frame at time t in player v. The seek can finish before the
  /// picture is ready to copy, so wait for the picture too where the web view
  /// reports it.
  async function seek(v, t) {
    if (Math.abs(v.currentTime - t) < 1e-6 && !v.seeking) return;
    const done = once(v, 'seeked', 10000);
    let id = 0;
    const drawn = 'requestVideoFrameCallback' in v
      ? new Promise(r => { id = v.requestVideoFrameCallback(r); }) : null;
    v.currentTime = t;
    await done;
    if (drawn) {
      // The same movie frame again gives no new picture, so do not wait long.
      await Promise.race([drawn, sleep(60)]);
      v.cancelVideoFrameCallback(id);
    }
  }
  /// Wait until a new player has a picture to copy. "loadeddata" comes before
  /// that in WebKit, the engine of the Mac app, and copying too early freezes
  /// the whole page there for a second and then copies nothing. The heartbeat
  /// stops with the page, so one freeze could trip the watchdog (T273). The
  /// small seek is for web views that report a picture only after one.
  async function firstPicture(v) {
    const told = 'requestVideoFrameCallback' in v;
    const drawn = told ? new Promise(r => v.requestVideoFrameCallback(r)) : null;
    const done = once(v, 'seeked', 10000);
    v.currentTime = 0.0005;
    await done;
    await (told ? Promise.race([drawn, sleep(5000)]) : sleep(250));
  }
  /// A player that only seeks, for reading. It has to stay in the page: some
  /// web views do not draw one that is not.
  async function finder(url) {
    const v = document.createElement('video');
    v.muted = true; v.preload = 'auto'; v.playsInline = true;
    v.className = 'vs-finder';
    v.setAttribute('aria-hidden', 'true');
    video.after(v);
    const drop = () => { v.removeAttribute('src'); v.load(); v.remove(); };
    try {
      const got = once(v, 'loadeddata', 20000);
      v.src = url;
      await got;
      await firstPicture(v);
    } catch (e) { drop(); throw e; }
    return { v, drop };
  }

  const same = (a, b) => {
    if (!a || !b) return false;
    for (let i = 0; i < a.length; i++) if (a[i] !== b[i]) return false;
    return true;
  };

  /// The same movie frame, give or take rounding in the web view's colours.
  const near = (a, b) => {
    for (let i = 0; i < a.length; i++) if (Math.abs(a[i] - b[i]) > 4) return false;
    return true;
  };

  /// Send frames in runs, a few requests at a time.
  function sender(job, batch, mine) {
    const wait = new Map();
    let chain = Promise.resolve(), error = null, sent = 0;
    const flush = all => {
      const keys = [...wait.keys()].sort((a, b) => a - b);
      while (keys.length) {
        let n = 1;
        while (n < batch && keys[n] === keys[0] + n) n++;
        if (n < batch && !all) { keys.splice(0, n); continue; }
        const at = keys[0], body = new Uint8Array(n * FRAME);
        keys.splice(0, n).forEach((k, i) => { body.set(wait.get(k), i * FRAME); wait.delete(k); });
        chain = chain.then(async () => {
          if (error || mine !== run) return;
          await call(`/api/video/frames?job=${job}&at=${at}`, body);
          sent += n;
        }).catch(e => { error = e; });
      }
    };
    return {
      put(k, rgb) { wait.set(k, rgb); if (wait.size >= batch) flush(false); },
      async finish() { flush(true); await chain; if (error) throw error; return sent; },
      get error() { return error; },
    };
  }

  /// Sample k shows the last movie frame at or before in + k / fps. Every
  /// sample is fetched by seeking. Copying frames while the movie plays is
  /// quicker, but a busy computer then hands over pictures that do not belong
  /// to their time, and nothing it reports gives that away. A few players share
  /// the work instead, each with its own part of the clip.
  async function sample(c, mine) {
    const b = box();
    const at = k => Math.min(c.in + k / c.fps + 0.0005, movie.duration - 0.001);
    const end = Math.min(c.out, movie.duration) - 0.001, mid = (c.in + end) / 2;
    // Small sends: a big one holds up the heartbeat behind it.
    const out = sender(c.job, Math.min(c.batch, 10), mine);
    const crew = clamp(Math.min(Math.floor((navigator.hardwareConcurrency || 4) / 2), Math.floor(c.total / 20)), 1, 4);
    let count = 0, halt = false;
    const ok = () => {
      still(mine);
      if (halt) throw new Stopped();
      if (out.error) throw out.error;
    };
    // Reading must not starve the page: its heartbeat keeps an armed output
    // up. While armed or on, one player works and rests between frames.
    const armed = () => typeof state !== 'undefined' && state && state.output_state !== 'disarmed';
    const working = new Set(Array.from({ length: crew }, (_, n) => n));
    const turn = async n => {
      if (armed()) await sleep(40);
      while (armed() && n !== Math.min(...working)) { await sleep(100); ok(); }
      ok();
    };
    const part = async n => {
      await turn(n);
      const { v, drop } = await finder(movie.url);
      let last = null, lastAt = 0, marks = null;
      // Look until the picture passes, or the time is up.
      const until = async (pass, ms) => {
        const stop = performance.now() + ms;
        let rgb = await grab(b, v);
        while (!pass(rgb) && performance.now() < stop) { await sleep(20); ok(); rgb = await grab(b, v); }
        return rgb;
      };
      // Known pictures: the start, middle and end of the clip, each left up
      // until it has stopped changing.
      const learn = async () => {
        const list = [];
        for (const t of [c.in, mid, end]) {
          await seek(v, t);
          ok();
          let rgb = await grab(b, v), since = performance.now();
          while (performance.now() - since < 800) {
            await sleep(40);
            ok();
            const now = await grab(b, v);
            if (!same(now, rgb)) { rgb = now; since = performance.now(); }
          }
          list.push({ t, rgb });
        }
        // All alike is a still clip, or a player that has not woken up yet: a
        // slow computer can take seconds over the first seek. Give it time
        // before calling the clip still.
        if (list.every(m => near(m.rgb, list[0].rgb))) {
          const seen = await until(x => !near(x, list[0].rgb), 15000);
          if (!near(seen, list[0].rgb)) return learn();
        }
        return list;
      };
      // Wait until a known picture, and exactly that one, is up.
      const show = async mark => {
        await seek(v, mark.t);
        ok();
        return near(await until(x => near(x, mark.rgb), 4000), mark.rgb);
      };
      // A new player can be blank at first and then show its first picture
      // late, which looks like the answer to the next seek. So before the
      // first read, learn the known pictures and get each one back in the
      // opposite order: late pictures cannot fit both orders.
      const wake = async () => {
        for (let tries = 0; ; tries++) {
          marks = await learn();
          if (marks.every(m => near(m.rgb, marks[0].rgb))) break;
          let good = true;
          for (const m of [...marks].reverse()) if (good) good = await show(m);
          if (good) break;
          if (tries === 2) throw new Error('timeout');
        }
        last = marks[0].rgb; lastAt = marks[0].t;
      };
      try {
        await wake();
        // Hop between the two halves of the part. Neighbours are often the
        // same movie frame; pictures from far apart are not, so an old one
        // shows itself.
        const from = Math.round(n * c.total / crew), size = Math.round((n + 1) * c.total / crew) - from;
        const half = Math.ceil(size / 2);
        for (let i = 0; i < size; i++) {
          const k = from + (i >> 1) + (i % 2) * half;
          const t = at(k);
          await turn(n);
          await seek(v, t);
          ok();
          let rgb = await grab(b, v);
          // A slow computer can report the seek and still show the old picture,
          // so one that equals the last is either late or a real repeat.
          const other = () => marks.find(m => !near(m.rgb, last));
          if (same(rgb, last) && other()) rgb = await until(x => !same(x, last), 100);
          if (same(rgb, last)) {
            // Go to a known, different picture and wait until exactly that one
            // is up. Then nothing older is still on its way, and the next
            // change is this sample. With no different picture the clip is
            // still, and a late picture does no harm.
            // No change in time proves nothing: the sample can be that known
            // picture, or be later still (T276). So then clear with the last
            // sample instead, and take turns until a change does come.
            const before = { t: lastAt, rgb: last };
            let mark = other();
            for (let tries = 0; mark; tries++) {
              if (tries === 6) throw new Error('timeout');
              if (!await show(mark)) {
                // The known picture was itself a late one.
                marks = await learn();
                mark = other();
                continue;
              }
              await seek(v, t);
              ok();
              rgb = await until(x => !near(x, mark.rgb), 2000);
              if (!near(rgb, mark.rgb)) break;
              mark = mark === before ? other() : before;
            }
            if (!mark) {
              await seek(v, t);
              ok();
              rgb = await grab(b, v);
            }
          }
          last = rgb; lastAt = t;
          out.put(k, rgb);
          count++;
          progress(count / c.total);
          status(`Reading the movie… ${count} of ${c.total} frames`);
        }
      } finally { drop(); working.delete(n); }
    };
    const parts = Array.from({ length: crew }, (_, n) => part(n).catch(e => { halt = true; throw e; }));
    const done = await Promise.allSettled(parts);
    still(mine);
    const bad = done.filter(r => r.status === 'rejected').map(r => r.reason);
    if (bad.length) throw bad.find(e => !(e instanceof Stopped)) || bad[0];
    await out.finish();
    still(mine);
  }

  /// Read the trimmed part, find the levels, trace it.
  async function read() {
    const mine = ++run;
    playing = false; syncPlay();
    if (clip) call('/api/video/close', { job: clip.job }).catch(() => {});
    clip = null; baked = null; single = null;
    ready(false);
    const fps = Number($('vsFps').value);
    try {
      status('Reading the movie…');
      progress(0);
      const c = { fps, in: trim.in, out: trim.out };
      const r = await call('/api/video/open', {
        name: movie.file.name.slice(0, 200), fps, start_us: Math.round(c.in * 1e6), end_us: Math.round(c.out * 1e6), content: box(),
      });
      if (mine !== run) { call('/api/video/close', { job: r.job }).catch(() => {}); throw new Stopped(); }
      Object.assign(c, { job: r.job, total: r.total, batch: r.batch });
      clip = c;
      $('vsScrub').max = String(c.total - 1);
      await sample(c, mine);
      if (!movie.film) { movie.film = true; film(movie.url); }
      c.ready = true;
      status('Finding the levels…');
      await level(mine);
      setFrame(0);
      await bake();
      if (mine === run) { playing = !reduceMotion.matches; syncPlay(); }
    } catch (e) {
      if (e instanceof Stopped || mine !== run) return;
      progress(null);
      status(e.message === 'decode' || e.message === 'timeout'
        ? 'This part of the movie can\'t be read. Try another part, or save the movie as an MP4 (H.264).' : e.message, 'bad');
    }
  }
  async function level(mine) {
    const got = await call('/api/video/auto', { job: clip.job, recipes: LOOKS.map(l => recipes[l.id]) });
    still(mine);
    content = got.content;
    LOOKS.forEach((l, i) => { if (!tuned[l.id]) recipes[l.id].threshold = got.thresholds[i]; });
    syncTune();
    looks();
  }

  // ---------- Tracing ----------
  let bakeTurn = 0;
  async function bake() {
    if (!clip || !clip.ready) return;
    const mine = run, turn = ++bakeTurn, c = clip;
    ready(false);
    const keepOld = baked;
    try {
      const r = await call('/api/video/bake', { job: c.job, recipe: recipes[look.id] });
      if (mine !== run || turn !== bakeTurn) return;
      const b = { id: r.bake, frames: [], done: false, old: keepOld && keepOld.frames };
      baked = b;
      while (!b.done) {
        const got = await call(`/api/video/bake?job=${c.job}&bake=${b.id}&from=${b.frames.length}`);
        if (mine !== run || turn !== bakeTurn) return;
        b.frames.push(...got.frames);
        if (got.state === 'cancelled') return;
        b.done = got.state === 'ready' && b.frames.length === got.total;
        progress(b.frames.length / got.total);
        status(`Drawing the laser lines… ${b.frames.length} of ${got.total}`);
      }
      b.old = null; single = null;
      progress(null);
      summary();
      ready(b.frames.some(f => f.kept > 0));
    } catch (e) {
      if (mine !== run || turn !== bakeTurn) return;
      progress(null);
      status(e.message, 'bad');
    }
  }
  function summary() {
    const f = baked.frames, n = f.length;
    const blank = f.filter(x => x.kept === 0).length, cut = f.filter(x => x.warning).length;
    const length = `${n} frames, ${(n / clip.fps).toFixed(1)} s`;
    if (blank === n) return status(look.id === 'moving'
      ? 'Nothing moves enough to draw. Raise Sensitivity, or choose Outline.' : 'Nothing to draw. Raise Sensitivity, or choose another look.', 'warn');
    if (blank > n / 4) return status(`${length}. ${blank} are blank: raise Sensitivity to catch more.`, 'warn');
    if (cut > n / 4) return status(`${length}. Busy picture: the faintest lines are left out so the rest stay bright and steady.`);
    status(`${length}. Ready.`, 'good');
  }
  let finished = false, exporting = false;
  function ready(on) {
    finished = on;
    $('vsAdd').disabled = !on;
    $('vsExport').disabled = !on || exporting;
  }

  // The three look cards, drawn for the frame on screen. One request at a time.
  let lookBusy = false, lookAgain = false;
  async function looks() {
    if (!clip || !clip.ready) return;
    if (lookBusy) { lookAgain = true; return; }
    lookBusy = true;
    const mine = run;
    try {
      const got = await call('/api/video/looks', { job: clip.job, at: frameNow(), recipes: LOOKS.map(l => recipes[l.id]) });
      if (mine !== run) return;
      LOOKS.forEach((l, i) => plot($('vsLook-' + l.id).querySelector('canvas'), got.frames[i].points));
      if (!baked || !baked.done) single = { at: got.at, frame: got.frames[LOOKS.indexOf(look)] };
    } catch (e) { /* the bake reports what matters */ } finally {
      lookBusy = false;
      if (lookAgain) { lookAgain = false; looks(); }
    }
  }
  let later = 0;
  /// A setting moved: show this frame at once, trace the clip when it settles.
  function changed() {
    clearTimeout(later);
    bakeTurn++;
    ready(false);
    if (saved) back();
    if (baked) baked = { id: 0, frames: [], done: false, old: baked.done ? baked.frames : baked.old };
    looks();
    later = setTimeout(bake, 220);
  }

  // ---------- Drawing ----------
  /// Points of a traced frame, fitted so the picture fills the monitor.
  function plot(cv, pts) {
    const dpr = window.devicePixelRatio || 1;
    const w = Math.round(cv.clientWidth * dpr), h = Math.round(cv.clientHeight * dpr);
    if (!w || !h) return;
    if (cv.width !== w || cv.height !== h) { cv.width = w; cv.height = h; }
    const c = cv.getContext('2d');
    const big = Math.max(content.w, content.h);
    const s = Math.min(w * big / content.w, h * big / content.h) / 10000;
    c.globalCompositeOperation = 'source-over';
    c.fillStyle = stagePaint('--av-stage-bg');
    c.fillRect(0, 0, w, h);
    c.globalCompositeOperation = 'lighter';
    c.lineCap = c.lineJoin = 'round';
    // One stroke per run of one colour, first wide and faint, then the beam.
    const runs = [];
    let cur = null;
    for (let i = 1; i < pts.length; i++) {
      const p = pts[i], q = pts[i - 1];
      if (!p[5]) { cur = null; continue; }
      const key = (p[2] << 16) | (p[3] << 8) | p[4];
      if (!cur || cur.key !== key) {
        cur = { key, colour: beamColor({ r: p[2], g: p[3], b: p[4] }), path: new Path2D() };
        cur.path.moveTo(w / 2 + q[0] * s, h / 2 - q[1] * s);
        runs.push(cur);
      }
      cur.path.lineTo(w / 2 + p[0] * s, h / 2 - p[1] * s);
    }
    const beam = Math.max(1.2, h / 230);
    for (const [width, alpha] of [[beam * 5, 0.13], [beam, 1]]) {
      c.lineWidth = width; c.globalAlpha = alpha;
      for (const r of runs) { c.strokeStyle = r.colour; c.stroke(r.path); }
    }
    c.globalAlpha = 1;
    c.globalCompositeOperation = 'source-over';
  }
  const frameNow = () => Number($('vsScrub').value);
  function setFrame(k) {
    const el = $('vsScrub');
    if (Number(el.value) !== k) el.value = String(k);
    el.setAttribute('aria-valuetext', clip ? `Frame ${k + 1} of ${clip.total}` : '');
    if (clip) el.style.setProperty('--fill', `${(100 * k / Math.max(1, clip.total - 1)).toFixed(1)}%`);
  }
  let shown = null, lastCards = 0;
  function tick() {
    requestAnimationFrame(tick);
    if (!visible || !movie || document.hidden) return;
    const c = clip;
    if (c && c.ready) {
      if (playing) {
        // The movie is the clock, so both pictures always match.
        if (video.ended || video.currentTime >= c.out - 0.002 || video.currentTime < c.in - 0.1) {
          if (!video.seeking) video.currentTime = c.in + 0.0005;
        }
        if (video.paused && !video.seeking) video.play().catch(() => { playing = false; syncPlay(); });
        if (!video.seeking) setFrame(clamp(Math.floor((video.currentTime - c.in) * c.fps + 0.01), 0, c.total - 1));
      }
      const k = frameNow();
      let f = baked && baked.frames[k];
      if (!f && single && single.at === k) f = single.frame;
      if (!f && baked && baked.old) f = baked.old[k];
      if (f && f !== shown) {
        shown = f;
        plot($('vsOut'), f.points);
        $('vsOutInfo').textContent = `${k + 1}/${c.total} · ${f.points.length} points`;
      }
      const now = performance.now();
      if (playing && baked && baked.done && now - lastCards > 400) { lastCards = now; looks(); }
    }
    const t = video.currentTime, d = movie.duration || 1;
    $('vsLine').style.left = `${(100 * clamp(t / d, 0, 1)).toFixed(2)}%`;
    live();
  }
  // While the laser is on, the real output stays in view over the studio.
  let liveAt = 0;
  function live() {
    const on = typeof state !== 'undefined' && state && state.output_state === 'laser_on';
    $('vsLive').hidden = !on;
    if (!on || performance.now() - liveAt < 60) return;
    liveAt = performance.now();
    window.LCMedia.plot($('vsLive'), state.preview || []);
  }

  // Thumbnails across the whole movie, from a second player. They wait until
  // the clip is read, so the two never fight over the decoder.
  async function film(url) {
    const cv = $('vsFilm');
    const c = cv.getContext('2d');
    cv.width = Math.max(1, cv.clientWidth * 2); cv.height = Math.max(1, cv.clientHeight * 2);
    c.clearRect(0, 0, cv.width, cv.height);
    const v = document.createElement('video');
    v.muted = true; v.preload = 'auto'; v.playsInline = true;
    const opened = movie;
    try {
      const got = once(v, 'loadeddata', 20000);
      v.src = url;
      await got;
      const w = Math.max(40, Math.round(cv.height * v.videoWidth / v.videoHeight));
      const n = Math.min(24, Math.ceil(cv.width / w));
      for (let i = 0; i < n; i++) {
        const done = once(v, 'seeked', 8000);
        v.currentTime = Math.max(0.001, (i + 0.5) / n * opened.duration);
        await done;
        if (movie !== opened) return;
        const cell = cv.width / n, s = Math.max(cell / v.videoWidth, cv.height / v.videoHeight);
        const sw = cell / s, sh = cv.height / s;
        c.drawImage(v, (v.videoWidth - sw) / 2, (v.videoHeight - sh) / 2, sw, sh, i * cell, 0, cell, cv.height);
      }
    } catch (e) { /* the strip is a guide; the clip does not need it */ } finally {
      v.removeAttribute('src'); v.load();
    }
  }

  // ---------- Trim ----------
  function syncTrim() {
    const d = movie.duration;
    $('vsTrim').style.left = `${100 * trim.in / d}%`;
    $('vsTrim').style.right = `${100 * (1 - trim.out / d)}%`;
    const set = (id, v) => { if (document.activeElement !== $(id)) $(id).value = String(Math.round(v * 100) / 100); };
    set('vsStart', trim.in);
    set('vsLen', trim.out - trim.in);
    $('vsStart').max = d.toFixed(2);
    for (const [id, v] of [['vsIn', trim.in], ['vsOutH', trim.out]]) {
      $(id).setAttribute('aria-valuemin', '0');
      $(id).setAttribute('aria-valuemax', d.toFixed(1));
      $(id).setAttribute('aria-valuenow', v.toFixed(1));
    }
  }
  /// Move one end, or both. The part stays 0.1 to 30 s long, inside the movie.
  function moveTrim(which, t) {
    const d = movie.duration, min = Math.min(0.1, d), len = trim.out - trim.in;
    if (which === 'in') {
      trim.in = clamp(t, 0, d - min);
      trim.out = clamp(trim.out, trim.in + min, Math.min(d, trim.in + MAX_SECS));
    } else if (which === 'out') {
      trim.out = clamp(t, min, d);
      trim.in = clamp(trim.in, Math.max(0, trim.out - MAX_SECS), trim.out - min);
    } else {
      trim.in = clamp(t, 0, d - len);
      trim.out = trim.in + len;
    }
    syncTrim();
  }
  let trimLater = 0;
  function trimmed() {
    clearTimeout(trimLater);
    if (saved) back();
    ready(false);
    trimLater = setTimeout(() => { if (movie) read(); }, 250);
  }
  function wireTrim() {
    const strip = $('vsStrip');
    let grab = null;
    const time = e => { const r = strip.getBoundingClientRect(); return (e.clientX - r.left) / r.width * movie.duration; };
    strip.addEventListener('pointerdown', e => {
      if (!movie || e.button !== 0) return;
      const t = time(e);
      const which = e.target.id === 'vsIn' ? 'in' : e.target.id === 'vsOutH' ? 'out' : 'both';
      // Pressing outside the marked part brings it there.
      const held = which !== 'both' || (t >= trim.in && t <= trim.out);
      if (!held) moveTrim('both', t - (trim.out - trim.in) / 2);
      grab = { which, off: t - (which === 'out' ? trim.out : trim.in), was: held ? `${trim.in} ${trim.out}` : '' };
      strip.setPointerCapture(e.pointerId);
      if (which === 'both') e.preventDefault();
    });
    strip.addEventListener('pointermove', e => {
      if (!grab) return;
      moveTrim(grab.which, time(e) - grab.off);
    });
    const end = () => {
      if (!grab) return;
      const moved = grab.was !== `${trim.in} ${trim.out}`;
      grab = null;
      if (moved) trimmed();
    };
    strip.addEventListener('pointerup', end);
    strip.addEventListener('pointercancel', end);
    for (const [id, which] of [['vsIn', 'in'], ['vsOutH', 'out']]) {
      $(id).addEventListener('keydown', e => {
        const by = { ArrowLeft: -0.1, ArrowDown: -0.1, ArrowRight: 0.1, ArrowUp: 0.1, PageDown: -1, PageUp: 1 }[e.key];
        if (!by) return;
        e.preventDefault();
        moveTrim(which, trim[which] + by);
        trimmed();
      });
    }
    const typed = () => {
      const a = Number($('vsStart').value), n = Number($('vsLen').value);
      if (!movie || !Number.isFinite(a) || !(n > 0)) { if (movie) syncTrim(); return; }
      const start = clamp(a, 0, Math.max(0, movie.duration - 0.1));
      trim = { in: start, out: Math.min(movie.duration, start + clamp(n, 0.1, MAX_SECS)) };
      $('vsStart').value = String(Math.round(trim.in * 100) / 100);
      $('vsLen').value = String(Math.round((trim.out - trim.in) * 100) / 100);
      syncTrim();
      trimmed();
    };
    $('vsStart').addEventListener('change', typed);
    $('vsLen').addEventListener('change', typed);
    $('vsFps').addEventListener('change', trimmed);
  }

  // ---------- Look controls ----------
  const fill = () => recipes[look.id].look === 'Stable Colour';
  // Sensitivity 0 to 100. Outlines need a log scale: edge strength spans 20 to 1000.
  const toLevel = s => fill() ? Math.round(250 - 2.4 * s) : Math.round(1000 * Math.pow(0.02, s / 100));
  const toSens = t => Math.round(clamp(fill() ? (250 - t) / 2.4 : 100 * Math.log(t / 1000) / Math.log(0.02), 0, 100));
  const SLIDERS = [['vsBlur', 'blur', v => v.toFixed(1)], ['vsDetail', 'detail', v => v.toFixed(2)], ['vsClean', 'clean', v => `${v} px`], ['vsSteady', 'stability', v => `${Math.round(v * 100)}%`]];
  function paintRange(el) {
    const lo = Number(el.min), hi = Number(el.max);
    el.style.setProperty('--fill', `${(100 * (Number(el.value) - lo) / (hi - lo)).toFixed(1)}%`);
  }
  function syncTune() {
    const r = recipes[look.id];
    $('vsSens').value = String(toSens(r.threshold));
    $('vsSensVal').textContent = `${toSens(r.threshold)}`;
    paintRange($('vsSens'));
    for (const [id, key, text] of SLIDERS) {
      $(id).value = String(r[key]);
      $(id + 'Val').textContent = text(r[key]);
      paintRange($(id));
    }
    LOOKS.forEach(l => { const el = $('vsLook-' + l.id); if (el) { el.setAttribute('aria-checked', String(l === look)); el.tabIndex = l === look ? 0 : -1; } });
    document.querySelectorAll('#vsColours button').forEach(b => { const on = b.dataset.colour === r.colour; b.setAttribute('aria-checked', String(on)); b.tabIndex = on ? 0 : -1; });
  }
  /// Arrow keys move inside a group of choices, as in any radio group.
  function arrows(group) {
    group.addEventListener('keydown', e => {
      const by = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 }[e.key];
      if (!by) return;
      e.preventDefault();
      const all = [...group.querySelectorAll('[role="radio"]')];
      const next = all[(all.indexOf(document.activeElement) + by + all.length) % all.length];
      next.focus(); next.click();
    });
  }
  function drawLooks() {
    if ($('vsLooks').children.length) return;
    $('vsLooks').replaceChildren(...LOOKS.map(l => {
      const b = document.createElement('button');
      b.type = 'button'; b.id = 'vsLook-' + l.id; b.className = 'vs-look';
      b.setAttribute('role', 'radio'); b.title = l.hint;
      const cv = document.createElement('canvas');
      cv.setAttribute('aria-hidden', 'true');
      const name = document.createElement('span');
      name.textContent = l.name;
      b.append(cv, name);
      b.onclick = () => { if (look === l) return; look = l; syncTune(); changed(); };
      return b;
    }));
  }
  function drawColours() {
    if ($('vsColours').children.length) return;
    $('vsColours').replaceChildren(...COLOURS.map(([value, name, hint]) => {
      const b = document.createElement('button');
      b.type = 'button'; b.dataset.colour = value; b.title = hint || `Draw every line in ${name.toLowerCase()}`;
      b.setAttribute('role', 'radio'); b.setAttribute('aria-label', name);
      if (value[0] === '#') { b.className = 'vs-swatch'; b.style.setProperty('--c', value); } else b.textContent = name;
      // One colour choice for every look: it is about the show, not the tracing.
      b.onclick = () => { LOOKS.forEach(l => { recipes[l.id].colour = value; }); syncTune(); changed(); };
      return b;
    }));
  }
  function wireTune() {
    $('vsSens').addEventListener('input', e => {
      recipes[look.id].threshold = toLevel(Number(e.target.value));
      $('vsSensVal').textContent = e.target.value;
      tuned[look.id] = true;
      paintRange(e.target); changed();
    });
    for (const [id, key, text] of SLIDERS) {
      $(id).addEventListener('input', e => {
        recipes[look.id][key] = Number(e.target.value);
        $(id + 'Val').textContent = text(Number(e.target.value));
        paintRange(e.target); changed();
      });
    }
    $('vsAuto').onclick = async () => {
      if (!clip || !clip.ready) return;
      const colour = recipes[look.id].colour;
      recipes[look.id] = Object.assign({ width: W, threshold: 200, colour }, look.recipe);
      delete tuned[look.id];
      try { await level(run); changed(); } catch (e) { if (!(e instanceof Stopped)) status(e.message, 'bad'); }
    };
    arrows($('vsLooks'));
    arrows($('vsColours'));
  }

  // ---------- Transport ----------
  function syncPlay() {
    $('vsPlay').textContent = playing ? 'Pause' : 'Play';
    $('vsPlay').setAttribute('aria-pressed', String(playing));
    if (!playing) video.pause();
  }
  function wireTransport() {
    $('vsPlay').onclick = () => { if (clip && clip.ready) { playing = !playing; syncPlay(); if (!playing) looks(); } };
    $('vsScrub').addEventListener('input', () => {
      if (!clip || !clip.ready) return;
      playing = false; syncPlay();
      const k = frameNow();
      setFrame(k);
      video.currentTime = Math.min(clip.in + k / clip.fps + 0.0005, movie.duration);
      looks();
    });
  }

  // ---------- Saving ----------
  function back() {
    saved = null;
    $('vsDone').hidden = true;
    $('vsFoot').hidden = false;
  }
  async function add() {
    if (!baked || !baked.done) return;
    const b = $('vsAdd');
    ready(false);
    b.textContent = 'Adding…';
    try {
      const item = await call('/api/video/save', { job: clip.job, bake: baked.id, name: $('vsName').value.trim() || 'Movie', playback: $('vsPlayback').value });
      saved = item;
      $('vsDoneText').textContent = `“${item.name}” is in Clips.`;
      $('vsFoot').hidden = true;
      $('vsDone').hidden = false;
      $('vsPad').focus({ preventScroll: true });
      await window.LCMedia.added(item.id);
    } catch (e) {
      status(e.message, 'bad');
    } finally {
      b.textContent = 'Add to Clips';
      ready(!!(baked && baked.done));
    }
  }

  // ---------- Exporting ----------
  function note(text, kind) {
    $('vsExportNote').textContent = text;
    $('vsExportNote').dataset.kind = kind || '';
  }
  const KINDS = { ild: 'ILDA file', llvclip: 'Laser Live clip' };
  const shellAsks = new Map();
  let shellAsk = 0;
  /// The answer from the native app's save window.
  function savedByShell(r) {
    const done = shellAsks.get(r.id);
    shellAsks.delete(r.id);
    if (done) done(r);
  }
  /// Ask where the file goes and write it there. Resolves to the place, or to
  /// null when the operator cancels. The file is finished before anyone is
  /// asked, so a clip that can't be written never empties an older file.
  async function store(name, kind, bytes) {
    if (window.LCShellSaves && window.ipc) {
      // The native app has a save window of its own; the Mac's web view has none.
      let text = '';
      for (let i = 0; i < bytes.length; i += 0x8000) text += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
      const id = ++shellAsk;
      const answer = new Promise(r => shellAsks.set(id, r));
      window.ipc.postMessage('save:' + JSON.stringify({ id, name, kind, data: btoa(text) }));
      const r = await answer;
      if (r.error) throw new Error(r.error);
      return r.cancelled ? null : r.path;
    }
    const full = `${name}.${kind}`;
    if (window.showSaveFilePicker) {
      let handle;
      try {
        handle = await window.showSaveFilePicker({ suggestedName: full, types: [{ description: KINDS[kind], accept: { 'application/octet-stream': ['.' + kind] } }] });
      } catch (e) {
        if (e.name === 'AbortError') return null;
        throw e;
      }
      const out = await handle.createWritable();
      try {
        await out.write(bytes);
        await out.close();
      } catch (e) {
        await out.abort().catch(() => {});
        throw e;
      }
      return handle.name;
    }
    // This browser can't ask. It saves to its downloads folder, and never over another file.
    const a = document.createElement('a');
    a.href = URL.createObjectURL(new Blob([bytes], { type: 'application/octet-stream' }));
    a.download = full;
    document.body.append(a);
    a.click();
    a.remove();
    setTimeout(() => URL.revokeObjectURL(a.href), 60000);
    return `${full} to your browser's downloads folder`;
  }
  async function exportClip() {
    if (!finished || exporting) return;
    const b = $('vsExport'), kind = $('vsFormat').value, fps = clip.fps, total = clip.total;
    const name = $('vsName').value.trim() || 'Movie', focused = document.activeElement === b;
    exporting = true;
    b.disabled = true;
    b.textContent = 'Exporting…';
    note('Choose where the file goes.');
    try {
      const bytes = await file({ job: clip.job, bake: baked.id, name, playback: $('vsPlayback').value, format: kind });
      // Signs no file name may hold on Windows or the Mac.
      const where = await store(name.replace(/[\\/:*?"<>|\u0000-\u001f]/g, '_'), kind, bytes);
      if (where === null) note('Export cancelled. No file was saved.');
      else note(`Saved ${where}. ${total} frames${kind === 'ild' ? `. ILDA files hold no speed: play it at ${fps} fps` : ''}.`, 'good');
    } catch (e) {
      note(`Export failed: ${e.message.replace(/\.$/, '')}.`, 'bad');
    } finally {
      exporting = false;
      b.textContent = 'Export…';
      ready(finished);
      // A disabled button loses the keyboard focus. Give it back unless it moved on.
      if (focused && document.activeElement === document.body) b.focus({ preventScroll: true });
    }
  }
  function wireSave() {
    $('vsAdd').onclick = add;
    $('vsExport').onclick = exportClip;
    $('vsName').addEventListener('keydown', e => { if (e.key === 'Enter' && !$('vsAdd').disabled) add(); });
    $('vsAgain').onclick = back;
    $('vsPad').onclick = () => {
      const id = saved && saved.id;
      if (!id) return;
      const more = queue;
      close();
      back();
      if (more.length) { queue = more; }
      window.LCMedia.assignItem(id);
    };
    $('vsNext').onclick = () => {
      back();
      if (queue.length) { const next = queue; open(next); } else $('vsPickFile').click();
    };
  }

  if (pop) { window.LCStudio = { open }; return; }

  const pick = document.createElement('input');
  pick.type = 'file'; pick.id = 'vsPickFile'; pick.hidden = true; pick.multiple = true;
  pick.accept = 'video/*,.mp4,.mov,.m4v,.webm';
  pick.setAttribute('aria-label', 'Choose movies');
  $('studio').append(pick);
  pick.onchange = () => { const files = Array.from(pick.files); pick.value = ''; if (files.length) { back(); open(files); } };
  $('vsPick').onclick = $('vsOpen').onclick = () => pick.click();
  $('vsClose').onclick = () => { back(); close(); };
  if (chan) chan.onmessage = e => { if (e.data && Array.isArray(e.data.files)) open(e.data.files); };
  window.addEventListener('pagehide', () => {
    if (clip) fetch('/api/video/close', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ job: clip.job }), keepalive: true });
  });
  wireTrim(); wireTune(); wireTransport(); wireSave();
  requestAnimationFrame(tick);
  window.LCStudio = { open, close, saved: savedByShell };
})();

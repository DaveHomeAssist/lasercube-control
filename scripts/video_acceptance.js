#!/usr/bin/env node
// Headless acceptance checks for the Video studio (simulator only).
//
// Usage: cargo build && node scripts/video_acceptance.js [screenshot dir]
// Starts the engine on spare ports (never --allow-usb), opens movies in the
// studio with Playwright, reads the frames the page sends to the engine, and
// follows a clip from the movie to a pad and the simulated output.
// Env: LC_VID_PORT (28815), LC_VID_OSC_PORT (29815), LC_BIN (engine to run),
// LC_BROWSER (chromium, or webkit for the engine family of the Mac app).

const { spawn } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');
const playwright = require('playwright');
// Input settings saved on this computer must not change the run.
process.env.LASERCUBE_INPUTS_FILE = require('path').join(require('os').tmpdir(), `lc-inputs-${process.pid}.json`);

const PORT = Number(process.env.LC_VID_PORT || 28815);
const OSC_PORT = Number(process.env.LC_VID_OSC_PORT || 29815);
const BASE = `http://127.0.0.1:${PORT}`;
const BIN = process.env.LC_BIN || path.join(__dirname, '..', 'target', 'debug', 'lasercube-control');
const BROWSER = process.env.LC_BROWSER || 'chromium';
const SHOTS = process.argv[2] || '';
const FIX = path.join(__dirname, '..', 'tests', 'fixtures', 'video');
const FRAME = 320 * 180 * 3;

let failed = 0, passed = 0;
function check(name, ok, detail = '') {
  ok ? passed++ : failed++;
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail !== '' ? '  (' + detail + ')' : ''}`);
}
/// A reader of its own for Format 5 ILDA files, from IDTF revision 011, so the
/// engine's writer is not checked with the engine's reader.
function readIlda(b) {
  const frames = [];
  let at = 0;
  for (;;) {
    if (at + 32 > b.length || b.toString('latin1', at, at + 4) !== 'ILDA') throw new Error(`no section header at byte ${at}`);
    const records = b.readUInt16BE(at + 24), head = { format: b[at + 7], name: b.toString('latin1', at + 8, at + 16).trim(), number: b.readUInt16BE(at + 26), total: b.readUInt16BE(at + 28) };
    at += 32;
    if (!records) return { frames, rest: b.length - at };
    if (head.format !== 5) throw new Error(`format ${head.format}`);
    const points = [];
    for (let i = 0; i < records; i++, at += 8) points.push({ x: b.readInt16BE(at), y: b.readInt16BE(at + 2), status: b[at + 4], b: b[at + 5], g: b[at + 6], r: b[at + 7] });
    frames.push({ ...head, points });
  }
}
/// What is wrong with an exported file, against the frames the engine traced.
function ildaFaults(file, want) {
  const bad = [];
  if (file.rest) bad.push(`${file.rest} bytes after the end`);
  if (file.frames.length !== want.length) bad.push(`${file.frames.length} frames for ${want.length}`);
  file.frames.forEach((f, k) => {
    const pts = (want[k] || { points: [] }).points;
    if (f.number !== k || f.total !== want.length) bad.push(`frame ${k} is numbered ${f.number} of ${f.total}`);
    if (f.points.length !== (pts.length || 1)) return bad.push(`frame ${k}: ${f.points.length} points for ${pts.length}`);
    f.points.forEach((p, i) => {
      const [x, y, r, g, b, on] = pts[i] || [0, 0, 0, 0, 0, 0], lit = on && (r || g || b);
      const ok = Math.round(p.x * 10000 / 32767) === x && Math.round(p.y * 10000 / 32767) === y
        && !(p.status & 0x40) === !!lit && (lit ? p.r === r && p.g === g && p.b === b : !(p.r || p.g || p.b))
        && !!(p.status & 0x80) === (i === f.points.length - 1) && !(p.status & 0x3f);
      if (!ok) bad.push(`frame ${k} point ${i}: ${JSON.stringify(p)} for ${JSON.stringify(pts[i])}`);
    });
  });
  return bad;
}
const sleep = ms => new Promise(r => setTimeout(r, ms));

(async () => {
  const mediaDir = fs.mkdtempSync(path.join(os.tmpdir(), 'lc-video-'));
  const server = spawn(BIN, ['serve', '--port', String(PORT), '--osc-port', String(OSC_PORT), '--media-dir', mediaDir], { stdio: 'ignore', env: { ...process.env, RUST_LOG: 'warn' } });
  let browser;
  try {
    for (let i = 0; i < 100; i++) { try { await fetch(`${BASE}/api/state`); break; } catch { await sleep(100); } }
    browser = await playwright[BROWSER].launch();
    const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
    const page = await context.newPage();
    const errors = [];
    page.on('pageerror', e => errors.push(e.message));
    page.on('dialog', d => { errors.push(`dialog: ${d.message()}`); d.dismiss(); });

    // The frames the page sends, by sample number.
    let sent = new Map(), opened = null;
    page.on('request', r => {
      if (r.url().endsWith('/api/video/open')) { opened = r.postDataJSON(); sent = new Map(); }
      const m = /\/api\/video\/frames\?job=\d+&at=(\d+)/.exec(r.url());
      if (!m) return;
      const b = r.postDataBuffer();
      for (let i = 0; b && i < b.length / FRAME; i++) sent.set(Number(m[1]) + i, b.subarray(i * FRAME, (i + 1) * FRAME));
    });
    // The frame number written along the bottom of the test movies.
    const code = rgb => {
      let n = 0;
      for (let bit = 0; bit < 8; bit++) if (rgb[(150 * 320 + bit * 40 + 20) * 3] > 128) n |= 1 << bit;
      return n;
    };
    const codes = () => [...sent.keys()].sort((a, b) => a - b).map(k => code(sent.get(k)));

    // The same number, read back from the laser lines of the last tracing.
    let traced = [];
    page.on('response', async r => {
      const m = /\/api\/video\/bake\?job=\d+&bake=\d+&from=(\d+)/.exec(r.url());
      if (!m) return;
      const j = await r.json().catch(() => null);
      if (!j || !j.frames) return;
      if (m[1] === '0') traced = [];
      traced.push(...j.frames);
    });
    const drawnCode = f => {
      let n = 0;
      for (const [x, y, , , , lit] of f.points) {
        const px = 160 + x * 160 / 5000, py = 90 - y * 160 / 5000, bit = Math.floor(px / 40);
        if (lit && py > 122 && py < 178 && px % 40 > 2 && px % 40 < 38) n |= 1 << bit;
      }
      return n;
    };

    const api = (method, url, body) => page.evaluate(async ([m, u, b]) => {
      const res = await fetch(u, m === 'GET' ? {} : { method: m, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(b || {}) });
      return { status: res.status, json: await res.json().catch(() => null) };
    }, [method, url, body]);
    const state = async () => (await api('GET', '/api/state')).json;
    const until = async (pred, ms = 4000) => {
      const t = Date.now();
      let s;
      do { s = await state(); if (pred(s)) return s; await sleep(40); } while (Date.now() - t < ms);
      return s;
    };
    const ready = ms => page.waitForFunction(() => !document.getElementById('vsAdd').disabled, null, { timeout: ms || 150000 });
    const open = async (files, ms) => {
      await page.setInputFiles('#clipFiles', files);
      await page.waitForFunction(() => document.getElementById('vsAdd').disabled || !document.getElementById('vsError').hidden, null, { timeout: 5000 }).catch(() => {});
      await ready(ms);
    };
    const shot = async name => { if (SHOTS) await page.screenshot({ path: path.join(SHOTS, `${name}.png`) }); };
    const noScroll = () => page.evaluate(() => {
      const d = document.documentElement;
      return d.scrollHeight <= innerHeight && d.scrollWidth <= innerWidth && scrollY === 0;
    });

    await page.goto(BASE);
    await page.waitForFunction(() => window.LCStudio && window.LCMedia);
    await page.click('#tabClips');
    const ext = await page.evaluate(() => document.createElement('video').canPlayType('video/mp4; codecs="avc1.42E01E"')) ? 'mp4' : 'webm';
    console.log(`      ${BROWSER}, test movies as .${ext}`);

    // ---- Opening ----
    await page.click('#btnMediaAdd');
    await page.click('#btnVideo');
    check('Video opens the studio with one clear thing to do', await page.isVisible('#vsPick') && !(await page.isVisible('#vsWork')));
    check('Arm and Blackout stay on screen beside the studio', await page.isVisible('#btnBlackout') && await page.isVisible('#btnArm'));
    await shot('empty');
    await page.click('#vsClose');
    check('Close brings the preview back', !(await page.isVisible('#studio')) && await page.isVisible('.stage'));

    // ---- A movie through the Import button, frame by frame ----
    await open(path.join(FIX, `coded.${ext}`));
    let got = codes();
    check('Import takes a movie and opens it in the studio', await page.isVisible('#vsWork'));
    check('Every movie frame arrives once, in order', got.length === 100 && got.every((n, k) => n === k), `${got.length} frames, first wrong at ${got.findIndex((n, k) => n !== k)}`);
    const drawn = traced.map(drawnCode), ghosts = drawn.map((n, k) => (n === k ? '' : `${k} draws ${n}`)).filter(Boolean);
    check('The laser lines of every frame show that frame and nothing older', drawn.length === 100 && !ghosts.length, `${drawn.length} frames, ${ghosts.length} wrong ${ghosts.slice(0, 4).join(', ')}`);
    check('The clip is named after the movie', await page.inputValue('#vsName') === 'coded');
    check('No page scroll at 1440 x 900', await noScroll());
    const inked = id => page.evaluate(i => {
      const c = document.querySelector(i), d = c.getContext('2d').getImageData(0, 0, c.width, c.height).data;
      let n = 0;
      for (let j = 0; j < d.length; j += 4) if (d[j] + d[j + 1] + d[j + 2] > 300) n++;
      return n;
    }, id);
    await sleep(500);
    check('The laser monitor and all three look cards show lines', await inked('#vsOut') > 200 && await inked('#vsLook-outline canvas') > 50 && await inked('#vsLook-shape canvas') > 50 && await inked('#vsLook-moving canvas') > 50);
    let s = await state();
    check('Opening and tracing leaves the output alone', s.output_state === 'disarmed' && s.active_cue === 1, `${s.output_state}, cue ${s.active_cue}`);
    await shot('coded');

    // ---- Trim ----
    const retrim = async (start, len, fps) => {
      opened = null;
      if (fps) await page.selectOption('#vsFps', fps, { force: true });
      await page.fill('#vsStart', String(start)); await page.press('#vsStart', 'Tab');
      await page.fill('#vsLen', String(len)); await page.press('#vsLen', 'Tab');
      for (let i = 0; i < 100 && !(opened && Math.abs(opened.start_us - start * 1e6) < 2 && Math.abs(opened.end_us - (start + len) * 1e6) < 2); i++) await sleep(50);
      await ready();
      got = codes();
    };
    await retrim(1.2, 2);
    check('A trimmed part starts and ends on the right frames', got.length === 50 && got.every((n, k) => n === 30 + k), `${got.length} frames from ${got[0]} to ${got.at(-1)}`);
    await retrim(1, 2, '10');
    check('A slower rate picks evenly spaced frames', got.length === 20 && got.every((n, k) => n === Math.floor(25 + 2.5 * k + 0.02)), got.join(' '));
    await retrim(0, 1, '30');
    check('A faster rate repeats frames where the movie has none', got.length === 30 && got.every((n, k) => n === Math.floor(k * 25 / 30 + 0.02)), got.join(' '));
    // Drag the marked part along the strip.
    opened = null;
    const box = await page.locator('#vsTrim').boundingBox();
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
    await page.mouse.down();
    await page.mouse.move(box.x + box.width * 1.5, box.y + box.height / 2, { steps: 5 });
    await page.mouse.up();
    for (let i = 0; i < 60 && !opened; i++) await sleep(50);
    await ready();
    const moved = Number(await page.inputValue('#vsStart'));
    check('Dragging the marked part moves it', moved > 0.8 && moved < 1.2 && Math.abs(Number(await page.inputValue('#vsLen')) - 1) < 0.02, `start ${moved}`);
    await page.focus('#vsOutH');
    opened = null;
    await page.keyboard.press('ArrowRight');
    for (let i = 0; i < 60 && !opened; i++) await sleep(50);
    await ready();
    check('Arrow keys move a trim handle', Math.abs(Number(await page.inputValue('#vsLen')) - 1.1) < 0.02, await page.inputValue('#vsLen'));

    // ---- Uneven frame times and sideways phone video ----
    await open(path.join(FIX, `uneven.${ext}`));
    got = codes();
    const want = got.map((n, k) => (k % 3 === 2 ? k - 1 : k));
    check('Uneven frame times keep the movie in time', got.length >= 98 && got.every((n, k) => n === want[k]), `wrong: ${got.map((n, k) => (n === want[k] ? '' : `${k} shows ${n}`)).filter(Boolean).join(', ') || 'none'}`);
    // A busy computer: the picture trails the seeks, so several old pictures
    // can still be on their way, in order. Each player is blank at
    // first, and its first real seek hangs for three seconds. So do its first
    // three seeks that leave the start of the clip for a sample: the reader
    // goes to the start to clear out old pictures, and must not take that
    // picture for the sample when the sample is late (T276).
    await page.evaluate(() => {
      const proto = CanvasRenderingContext2D.prototype, draw = proto.drawImage, Frame = window.VideoFrame, players = new WeakMap();
      let seed = 7;
      const random = () => (seed = seed * 16807 % 2147483647) / 2147483647;
      window.unstick = () => { proto.drawImage = draw; if (Frame) window.VideoFrame = Frame; };
      // What the busy player shows now, or null.
      const late = v => {
        const now = performance.now();
        let p = players.get(v);
        if (!p) { p = { queue: [], shown: null, t: -1, due: 0, seeks: 0, hangs: 0 }; players.set(v, p); }
        if (v.currentTime !== p.t) {
          const c = document.createElement('canvas');
          c.width = v.videoWidth; c.height = v.videoHeight;
          draw.call(c.getContext('2d'), v, 0, 0);
          const cleared = p.t === 0 && p.seeks > 6 && p.hangs < 3;
          if (cleared) { p.hangs++; window.hung = (window.hung || 0) + 1; }
          p.due = p.t < 0 ? now + 250 : Math.max(p.due, now + (++p.seeks === 1 || cleared ? 3000 : random() < 0.3 ? random() * 700 : 0));
          p.queue.push({ c, due: p.due });
          p.t = v.currentTime;
        }
        while (p.queue.length && p.queue[0].due <= now) p.shown = p.queue.shift().c;
        return p.shown;
      };
      proto.drawImage = function (v, ...rest) {
        const seen = v.className === 'vs-finder' ? late(v) : v;
        if (seen) draw.call(this, seen, ...rest);
      };
      if (Frame) window.VideoFrame = function (v, init) {
        let seen = v.className === 'vs-finder' ? late(v) : v;
        if (!seen) {
          seen = document.createElement('canvas');
          seen.width = v.videoWidth; seen.height = v.videoHeight;
          seen.getContext('2d').fillRect(0, 0, seen.width, seen.height);
        }
        return new Frame(seen, init);
      };
    });
    await open(path.join(FIX, `coded.${ext}`));
    const hung = await page.evaluate(() => { window.unstick(); return window.hung || 0; });
    got = codes();
    // Frame 0 has the code of a black picture, so look for its light too.
    const blank = [...sent.values()].filter(x => !x.some(v => v >= 100)).length;
    check('A player that starts blank puts no blank frame in the clip', blank === 0, `blank: ${blank}`);
    check('Pictures that trail the seeks put no wrong frame in the clip', got.length === 100 && got.every((n, k) => n === k), `wrong: ${got.map((n, k) => (n === k ? '' : `${k} shows ${n}`)).filter(Boolean).join(', ') || 'none'}; ${hung} held back`);
    check('Samples were held back after a clearing picture', hung > 0, `${hung}`);
    if (ext === 'mp4') {
      await open(path.join(FIX, 'turned.mp4'));
      check('A phone video filmed upright stays upright', opened.content.h === 180 && opened.content.w < 110, JSON.stringify(opened.content));
      // The frame the engine got, beside the same frame as a page shows it. The
      // studio's own player is running, so this uses another one.
      const at = 12;
      const seen = await page.evaluate(async ([b, t]) => {
        const v = document.createElement('video'), event = type => new Promise(r => v.addEventListener(type, r, { once: true }));
        v.muted = true;
        document.body.append(v);
        const there = event('loadeddata').then(() => { v.currentTime = t; return event('seeked'); });
        v.src = document.getElementById('vsVideo').src;
        await there;
        await new Promise(r => setTimeout(r, 500));
        const c = document.createElement('canvas');
        c.width = 320; c.height = 180;
        const x = c.getContext('2d');
        x.imageSmoothingQuality = 'high';
        x.drawImage(v, b.x, b.y, b.w, b.h);
        v.remove();
        return [...x.getImageData(0, 0, 320, 180).data].filter((_, i) => i % 4 < 3);
      }, [opened.content, at / opened.fps + 0.0005]);
      const mine = sent.get(at);
      const off = seen.reduce((n, x, i) => n + Math.abs(x - mine[i]), 0) / FRAME, lit = seen.reduce((n, x) => n + x, 0) / FRAME;
      check('Its picture arrives the way the page shows it', lit > 2 && off < 1, `mean difference ${off.toFixed(2)} of ${lit.toFixed(1)}`);
    }

    // ---- Looks ----
    await open(path.join(FIX, `coded.${ext}`));
    const bakeAfter = async act => {
      const baked = page.waitForRequest(r => r.url().endsWith('/api/video/bake') && r.method() === 'POST', { timeout: 8000 });
      await act();
      const recipe = (await baked).postDataJSON().recipe;
      await ready();
      return recipe;
    };
    let recipe = await bakeAfter(() => page.click('#vsLook-moving'));
    check('A look card changes the tracing', recipe.moving === true && await page.getAttribute('#vsLook-moving', 'aria-checked') === 'true');
    recipe = await bakeAfter(() => page.click('#vsColours [aria-label="Cyan"]'));
    check('A colour applies', recipe.colour === '#00ffff');
    recipe = await bakeAfter(() => page.locator('#vsSens').fill('70'));
    check('Sensitivity applies', recipe.threshold === Math.round(250 - 2.4 * 70), `level ${recipe.threshold}`);
    recipe = await bakeAfter(() => page.click('#vsAuto'));
    check('Auto finds the levels again and keeps the colour', recipe.threshold !== 82 && recipe.colour === '#00ffff', `level ${recipe.threshold}`);
    recipe = await bakeAfter(() => page.click('#vsLook-outline'));

    // ---- Out to a file (T287) ----
    const said = async want => {
      await page.waitForFunction(() => !/^(Choose where|$)/.test(document.getElementById('vsExportNote').textContent) && !document.getElementById('vsExport').disabled, null, { timeout: 10000 }).catch(() => {});
      const text = await page.textContent('#vsExportNote');
      return { text, ok: want.test(text) };
    };
    const clearNote = () => page.evaluate(() => { document.getElementById('vsExportNote').textContent = ''; });
    const exportAs = async kind => { await clearNote(); await page.selectOption('#vsFormat', kind, { force: true }); await page.click('#vsExport'); };
    const before = (await api('GET', '/api/media')).json.items.length;
    await page.fill('#vsName', 'Eye: take 1/2');
    // Every hue the movie has, not one fixed colour.
    await bakeAfter(() => page.click('#vsColours button >> nth=0'));
    const shape = traced.map(f => f.points.length);
    check('The clip to export has light, dark moves and frames of different sizes', new Set(shape).size > 5 && traced.some(f => f.points.some(p => p[5])) && traced.some(f => f.points.some(p => !p[5])));

    // A browser that can't ask downloads the file.
    await page.evaluate(() => { window.realPicker = window.showSaveFilePicker; delete window.showSaveFilePicker; window.showSaveFilePicker = undefined; });
    let downloading = page.waitForEvent('download', { timeout: 10000 });
    await exportAs('ild');
    let download = await downloading;
    const ildBytes = fs.readFileSync(await download.path());
    let faults;
    try { faults = ildaFaults(readIlda(ildBytes), traced); } catch (e) { faults = [e.message]; }
    check('The .ild holds every frame, point, color, dark move and last point flag', faults.length === 0, faults.slice(0, 3).join('; ') || `${traced.length} frames, ${shape.reduce((a, n) => a + n, 0)} points, ${ildBytes.length} bytes`);
    check('Its name is safe for Windows and the Mac', download.suggestedFilename() === 'Eye_ take 1_2.ild', download.suggestedFilename());
    let told = await said(/^Saved Eye_ take 1_2\.ild to your browser's downloads folder\. 100 frames\. ILDA files hold no speed: play it at 25 fps\.$/);
    check('The studio says where it went, and the speed the file cannot hold', told.ok, told.text);
    downloading = page.waitForEvent('download', { timeout: 10000 });
    await exportAs('llvclip');
    download = await downloading;
    const llv = JSON.parse(fs.readFileSync(await download.path(), 'utf8'));
    check('The .llvclip export is the clip file Laser Live reads', download.suggestedFilename() === 'Eye_ take 1_2.llvclip' && llv.format === 'lasercube-video-clip' && llv.version === 2 && llv.name === 'Eye: take 1/2' && JSON.stringify(llv.frames.map(f => f.points)) === JSON.stringify(traced.map(f => f.points)));

    // A browser that asks. Real file handles, in the page's private folder, stand
    // in for the save window, which no test can press.
    const picker = mode => page.evaluate(m => {
      window.asked = null;
      window.showSaveFilePicker = async o => {
        window.asked = o;
        if (m === 'cancel') throw new DOMException('The user aborted a request.', 'AbortError');
        if (m === 'full') return { name: 'full.ild', createWritable: async () => ({ write: async () => { throw new DOMException('Not enough space', 'QuotaExceededError'); }, close: async () => {}, abort: async () => { window.aborted = true; } }) };
        return (await navigator.storage.getDirectory()).getFileHandle('picked.ild', { create: true });
      };
    }, mode);
    if (BROWSER === 'chromium') {
      check('This browser has a save window', await page.evaluate(() => typeof window.realPicker === 'function'));
      await page.evaluate(async () => {
        const h = await (await navigator.storage.getDirectory()).getFileHandle('picked.ild', { create: true }), w = await h.createWritable();
        await w.write(new Uint8Array(3000000).fill(65)); await w.close();
      });
      await picker('ok');
      await exportAs('ild');
      told = await said(/^Saved picked\.ild\. 100 frames/);
      const put = Buffer.from(await page.evaluate(async () => {
        const f = await (await (await navigator.storage.getDirectory()).getFileHandle('picked.ild')).getFile(), b = new Uint8Array(await f.arrayBuffer());
        let t = ''; for (const x of b) t += String.fromCharCode(x);
        return btoa(t);
      }), 'base64');
      const asked = await page.evaluate(() => window.asked);
      check('The chosen file is written, and a longer old one is fully replaced', told.ok && put.equals(ildBytes) && asked.suggestedName === 'Eye_ take 1_2.ild' && asked.types[0].accept['application/octet-stream'][0] === '.ild', told.text);
    }
    await picker('cancel');
    await exportAs('ild');
    told = await said(/^Export cancelled\. No file was saved\.$/);
    check('Cancel saves nothing and says so', told.ok, told.text);
    await picker('full');
    await exportAs('ild');
    told = await said(/^Export failed: Not enough space\.$/);
    check('A failed write says so and drops the half-written file', told.ok && await page.evaluate(() => window.aborted === true && !document.getElementById('vsExport').disabled), told.text);
    await page.route('**/api/video/export', r => r.fulfill({ status: 400, contentType: 'application/json', body: '{"error":"a newer look replaced this one"}' }));
    await picker('ok');
    await exportAs('ild');
    told = await said(/^Export failed: a newer look replaced this one\.$/);
    check('A refused export never asks for a place', told.ok && await page.evaluate(() => window.asked === null), told.text);
    await page.unroute('**/api/video/export');

    // The native apps: the page hands the finished file to the shell.
    const shell = answer => page.evaluate(a => {
      window.LCShellSaves = true;
      window.ipc = { postMessage: m => { window.toShell = m; const { id } = JSON.parse(m.slice(5)); setTimeout(() => LCStudio.saved({ id, ...a }), 50); } };
    }, answer);
    await shell({ path: 'C:\\Users\\nick\\Desktop\\eye.ild' });
    await exportAs('ild');
    told = await said(/^Saved C:\\Users\\nick\\Desktop\\eye\.ild\. 100 frames/);
    const ask = await page.evaluate(() => window.toShell);
    const msg = JSON.parse(ask.slice(5));
    check('In the native app the shell gets the same bytes and its path is shown', told.ok && ask.startsWith('save:{') && msg.kind === 'ild' && msg.name === 'Eye_ take 1_2' && Buffer.from(msg.data, 'base64').equals(ildBytes), told.text);
    await shell({ cancelled: true });
    await clearNote();
    await page.focus('#vsExport');
    await page.keyboard.press('Enter');
    await said(/./);
    check('The Export button keeps the keyboard focus', await page.evaluate(() => document.activeElement.id === 'vsExport'), await page.evaluate(() => document.activeElement.tagName));
    await exportAs('ild');
    told = await said(/^Export cancelled/);
    check('Cancel in the native save window says so', told.ok, told.text);
    await shell({ error: 'could not write D:\\eye.ild: Access is denied. (os error 5)' });
    await exportAs('ild');
    told = await said(/^Export failed: could not write D:\\eye\.ild: Access is denied/);
    check('A write error in the native app is shown', told.ok, told.text);
    await shot('export');
    await page.evaluate(() => { delete window.LCShellSaves; delete window.ipc; window.showSaveFilePicker = window.realPicker; });
    s = await state();
    check('Exporting changes nothing on air and adds nothing to Clips', s.output_state === 'disarmed' && s.active_cue === 1 && (await api('GET', '/api/media')).json.items.length === before);
    // Laser Live reads its own .ild back, as another laser app would.
    const back = await api('POST', '/api/media', { action: 'import', files: [{ name: 'round.ild', data: ildBytes.toString('base64') }] });
    const shownBack = back.json && back.json.id && (await api('GET', `/api/media/preview?id=${back.json.id}&frame=57&max=500`)).json;
    check('The file imports into Laser Live as a scanner clip', back.status === 200 && back.json.frames === 100 && !!shownBack, JSON.stringify(back.json).slice(0, 160));
    if (back.json && back.json.id) await api('POST', '/api/media', { action: 'delete', id: back.json.id });

    // ---- Into the library and onto a pad ----
    await page.fill('#vsName', 'My first movie');
    await page.click('#vsAdd');
    await page.waitForSelector('#vsDone:not([hidden])', { timeout: 10000 });
    let items = (await api('GET', '/api/media')).json.items;
    const item = items.find(i => i.name === 'My first movie');
    check('Add to Clips saves the clip', !!item && item.kind === 'Video' && item.frames === 100, item ? `${item.frames} frames` : 'missing');
    check('The new clip is selected in the library', await page.evaluate(() => document.querySelector('.media-row[aria-selected="true"] .media-name')?.textContent) === 'My first movie');
    s = await state();
    check('Saving does not play or arm anything', s.output_state === 'disarmed' && s.active_cue === 1);
    await shot('added');
    await page.click('#vsPad');
    check('Put on a pad closes the studio and shows the pads', !(await page.isVisible('#studio')) && await page.isVisible('#cue-5'));
    await page.click('#cue-5');
    await sleep(300);
    await api('POST', '/api/cue', { id: 5 });
    s = await until(x => x.active_cue === 5 && x.pattern === 'media');
    const pad = s.cues.find(c => c.id === 5);
    check('The pad plays the movie and says so', /My first movie/.test(await page.textContent('#cue-5 .cue-name')) && s.pattern === 'media' && pad.media && pad.media.name === 'My first movie', pad.media && pad.media.name);

    // ---- Laser on in the simulator while a second movie is converted ----
    await page.click('#btnArm');
    s = await until(x => x.output_state === 'armed');
    await page.click('#btnLaserOn');
    s = await until(x => x.output_state === 'laser_on' && (x.preview || []).some(p => p.lit));
    check('The movie reaches the simulated output', s.output_state === 'laser_on' && s.preview.some(p => p.lit), `${s.preview.length} points`);
    const inside = s.preview.every(p => !p.lit || (Math.abs(p.x) <= 0.62 && Math.abs(p.y) <= 0.52));
    check('Lit points stay in the default safety zone', inside);
    // Time every step that takes a picture out of a player or a canvas. In
    // WebKit each could freeze the page for a second or more (T273).
    await page.evaluate(() => {
      const back = [];
      window.copies = { n: 0, longest: 0 };
      const timed = f => {
        const t = performance.now();
        try { return f(); } finally {
          window.copies.n++;
          window.copies.longest = Math.max(window.copies.longest, performance.now() - t);
        }
      };
      const wrap = (proto, name, counts) => {
        const own = proto[name];
        back.push(() => { proto[name] = own; });
        proto[name] = function (...a) { return counts(a[0]) ? timed(() => own.apply(this, a)) : own.apply(this, a); };
      };
      wrap(CanvasRenderingContext2D.prototype, 'drawImage', x => x instanceof HTMLVideoElement);
      wrap(CanvasRenderingContext2D.prototype, 'getImageData', () => true);
      wrap(Worker.prototype, 'postMessage', () => true);
      const Frame = window.VideoFrame;
      if (Frame) {
        back.push(() => { window.VideoFrame = Frame; });
        window.VideoFrame = function (...a) { return timed(() => new Frame(...a)); };
      }
      window.untime = () => { back.forEach(f => f()); return window.copies; };
    });
    // Watched from outside the page, for the whole conversion: a page too busy
    // to send its heartbeat would trip the watchdog.
    let dropped = '', converting = true, age = 0;
    const began = Date.now();
    const watch = (async () => {
      while (converting && !dropped) {
        const x = await (await fetch(`${BASE}/api/state`)).json();
        age = Math.max(age, x.heartbeat_age_ms || 0);
        if (x.output_state !== 'laser_on') dropped = `${x.output_state} after ${Date.now() - began} ms`;
        await sleep(50);
      }
    })();
    await open(path.join(FIX, `uneven.${ext}`));
    converting = false;
    await watch;
    check('Converting a movie keeps the show running', dropped === '', `${dropped || 'on throughout'}, oldest heartbeat ${age} ms`);
    const copies = await page.evaluate(() => window.untime());
    check('Copying the pictures never freezes the page', copies.n > 90 && copies.longest < 500, `${copies.n} copies, longest ${Math.round(copies.longest)} ms`);
    check('The live output shows over the studio', await page.isVisible('#vsLive') && await inked('#vsLive') > 20);
    await shot('laser-on');
    await page.focus('#vsSens');
    await page.keyboard.press('Space');
    s = await until(x => x.output_state !== 'laser_on', 1500);
    check('Space blacks out from the studio sliders', s.output_state !== 'laser_on', s.output_state);
    await page.click('#btnLaserOn');
    await until(x => x.output_state === 'laser_on');
    await page.focus('#vsName');
    await page.keyboard.press('Escape');
    s = await until(x => x.output_state !== 'laser_on', 1500);
    check('Esc blacks out from the name field', s.output_state !== 'laser_on' && await page.isVisible('#studio'), s.output_state);
    await api('POST', '/api/disarm');

    // ---- Dropped files ----
    const drop = async list => {
      const files = list.map(f => ({ name: path.basename(f), b64: fs.readFileSync(f).toString('base64') }));
      const dt = await page.evaluateHandle(fs => {
        const d = new DataTransfer();
        for (const f of fs) d.items.add(new File([Uint8Array.from(atob(f.b64), c => c.charCodeAt(0))], f.name));
        return d;
      }, files);
      await page.dispatchEvent('body', 'dragenter', { dataTransfer: dt });
      const hint = await page.evaluate(() => document.body.classList.contains('dropping'));
      await page.dispatchEvent('body', 'drop', { dataTransfer: dt });
      return hint;
    };
    await page.click('#vsClose');
    const svg = path.join(mediaDir, 'star.svg');
    fs.writeFileSync(svg, '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><path d="M1 1L9 1L5 9Z" stroke="#0f0" fill="none"/></svg>');
    const hinted = await drop([svg, path.join(FIX, `coded.${ext}`), path.join(FIX, `uneven.${ext}`)]);
    await page.waitForFunction(() => /coded/.test(document.getElementById('vsFile').textContent), null, { timeout: 15000 });
    await ready();
    for (let i = 0; i < 40 && !(items = (await api('GET', '/api/media')).json.items).some(x => x.name.startsWith('star')); i++) await sleep(50);
    check('Dropping a mix sorts itself: art to Clips, movies to the studio', hinted && items.some(i => i.name.startsWith('star')) && /coded/.test(await page.textContent('#vsFile')) && /1 more/.test(await page.textContent('#vsQueue')));
    check('The page is still the console after a drop', page.url().startsWith(BASE));
    await page.click('#vsAdd');
    await page.waitForSelector('#vsDone:not([hidden])');
    await page.click('#vsNext');
    await page.waitForFunction(() => /uneven/.test(document.getElementById('vsFile').textContent), null, { timeout: 5000 }).catch(() => {});
    await ready();
    check('Next movie opens the waiting one', /uneven/.test(await page.textContent('#vsFile')) && !(await page.isVisible('#vsQueue')));

    // ---- What goes wrong ----
    await page.setInputFiles('#vsPickFile', { name: 'broken.mp4', mimeType: 'video/mp4', buffer: Buffer.from('this is not a movie') });
    await page.waitForSelector('#vsError:not([hidden])', { timeout: 25000 }).catch(() => {});
    check('A broken movie gets a plain message and a way on', /broken\.mp4/.test(await page.textContent('#vsError')) && await page.isVisible('#vsPick'), await page.textContent('#vsError'));
    await shot('broken');
    await open(path.join(FIX, `coded.${ext}`));
    check('The next movie opens after a broken one', codes().length === 100 && !(await page.isVisible('#vsError')));
    // 39 letters and a picture sign: the 40 unit cut falls inside the sign.
    await page.setInputFiles('#vsPickFile', { name: `${'n'.repeat(39)}\u{1F3AC} take.${ext}`, mimeType: `video/${ext}`, buffer: fs.readFileSync(path.join(FIX, `coded.${ext}`)) });
    await page.waitForFunction(() => /take/.test(document.getElementById('vsFile').textContent), null, { timeout: 15000 });
    await ready();
    const cut = await page.evaluate(() => { window.LCShellSaves = true; window.ipc = { postMessage: m => setTimeout(() => LCStudio.saved({ id: JSON.parse(m.slice(5)).id, path: 'x.ild' }), 0) }; return document.getElementById('vsName').value; });
    await exportAs('ild');
    told = await said(/^Saved x\.ild/);
    check('A long movie name cut inside an emoji still exports', told.ok && cut === 'n'.repeat(39), told.text);
    await page.evaluate(() => { delete window.LCShellSaves; delete window.ipc; });
    // Two changes of mind in a row: only the last one counts.
    page.setInputFiles('#vsPickFile', path.join(FIX, `uneven.${ext}`));
    await sleep(120);
    await page.setInputFiles('#vsPickFile', path.join(FIX, `coded.${ext}`));
    await sleep(300);
    await ready();
    got = codes();
    check('Opening another movie halfway leaves no mix of the two', got.length === 100 && got.every((n, k) => n === k), `${got.length} frames`);

    // ---- Layout: light theme, laptop, phone, ultrawide ----
    await page.evaluate(() => applyTheme('light'));
    await shot('light');
    for (const [w, h] of [[1280, 720], [1024, 768], [960, 640], [375, 812], [3840, 1080]]) {
      await page.setViewportSize({ width: w, height: h });
      await sleep(250);
      const add = await page.locator('#vsAdd');
      await add.scrollIntoViewIfNeeded();
      const seen = await page.evaluate(() => ['vsAdd', 'vsExport', 'btnBlackout'].every(id => {
        const r = document.getElementById(id).getBoundingClientRect();
        const el = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2);
        return el && !!el.closest('#' + id);
      }));
      check(`Fits ${w} x ${h} with Add to Clips, Export and Blackout in reach`, await noScroll() && seen);
      await shot(`light-${w}`);
    }
    await page.setViewportSize({ width: 1440, height: 900 });

    // ---- Closing ----
    await page.click('#vsClose');
    const reopened = await api('POST', '/api/video/open', { name: 'x', fps: 10, start_us: 0, end_us: 1000000, content: { x: 0, y: 0, w: 320, h: 180 } });
    check('Closing the studio frees the engine for the next one', reopened.status === 200, `HTTP ${reopened.status}`);
    check('No page errors and no blocking dialogs', errors.length === 0, errors.join('; '));
  } catch (e) {
    check('The run finished', false, e.stack);
  } finally {
    if (browser) await browser.close();
    server.kill();
    fs.rmSync(mediaDir, { recursive: true, force: true });
  }
  console.log(`\n${passed}/${passed + failed} passed`);
  process.exit(failed ? 1 : 0);
})();

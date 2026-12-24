#!/usr/bin/env node
// Headless acceptance checks for the SVG motion editor (T205, simulator only).
//
// Usage: cargo build && node scripts/motion_acceptance.js [screenshot dir]
// Starts the engine on spare ports (never --allow-usb) and follows an SVG
// drawing from the editor to a pad and the simulated output, then changes it.
// Env: LC_MOTION_PORT (28875), LC_MOTION_OSC_PORT (29875), LC_BIN, LC_BROWSER.

const { spawn } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');
const playwright = require('playwright');
// Input settings saved on this computer must not change the run.
process.env.LASERCUBE_INPUTS_FILE = require('path').join(require('os').tmpdir(), `lc-inputs-${process.pid}.json`);

const PORT = Number(process.env.LC_MOTION_PORT || 28875);
const OSC_PORT = Number(process.env.LC_MOTION_OSC_PORT || 29875);
const BASE = `http://127.0.0.1:${PORT}`;
const BIN = process.env.LC_BIN || path.join(__dirname, '..', 'target', 'debug', 'lasercube-control');
const SHOTS = process.argv[2] || '';

let failed = 0, passed = 0;
function check(name, ok, detail = '') {
  ok ? passed++ : failed++;
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail !== '' ? '  (' + detail + ')' : ''}`);
}
// Three shapes: two that can be changed on their own and one without an id.
const SVG = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 200">
<rect id="box" x="30" y="30" width="60" height="60" fill="none" stroke="#ff0000"/>
<circle id="ring" cx="140" cy="140" r="30" fill="none" stroke="#00ff00"/>
<path d="M20 180 L90 180" fill="none" stroke="#0000ff"/></svg>`;
const MOVING = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 200">
<rect id="spinner" x="70" y="70" width="60" height="60" fill="none" stroke="#ffffff">
<animateTransform attributeName="transform" type="rotate" from="0 100 100" to="360 100 100" dur="2s" repeatCount="indefinite"/></rect></svg>`;
const sleep = ms => new Promise(r => setTimeout(r, ms));

(async () => {
  const mediaDir = fs.mkdtempSync(path.join(os.tmpdir(), 'lc-motion-'));
  const server = spawn(BIN, ['serve', '--port', String(PORT), '--osc-port', String(OSC_PORT), '--media-dir', mediaDir], { stdio: 'ignore', env: { ...process.env, RUST_LOG: 'warn' } });
  let browser;
  try {
    for (let i = 0; i < 100; i++) { try { await fetch(`${BASE}/api/state`); break; } catch { await sleep(100); } }
    browser = await playwright[process.env.LC_BROWSER || 'chromium'].launch();
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
    const errors = [];
    page.on('pageerror', e => errors.push(e.message));
    page.on('dialog', d => { errors.push(`dialog: ${d.message()}`); d.dismiss(); });
    const state = () => page.evaluate(async () => (await fetch('/api/state')).json());
    const items = () => page.evaluate(async () => (await (await fetch('/api/media')).json()).items);
    const until = async (pred, ms = 4000) => {
      const t = Date.now();
      let s;
      do { s = await state(); if (pred(s)) return s; await sleep(40); } while (Date.now() - t < ms);
      return s;
    };
    const lit = s => s.preview.filter(p => p.lit);
    const shot = async name => { if (SHOTS) await page.screenshot({ path: path.join(SHOTS, `${name}.png`) }); };
    const read = () => page.textContent('#moRead');
    const status = () => page.textContent('#moStatus');
    const post = (u, b) => page.evaluate(async ([x, y]) => (await fetch(x, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(y) })).json(), [u, b || {}]);
    const pick = (name, text) => ({ name: `${name}.svg`, mimeType: 'image/svg+xml', buffer: Buffer.from(text) });
    // The last recipe sent for drawing, and an answer to it.
    let last = null, answers = 0;
    page.on('response', async r => {
      if (!r.url().endsWith('/api/motion') || r.status() !== 200) return;
      const b = r.request().postDataJSON();
      if (b.action === 'play') { last = b; answers++; }
    });
    const drawn = async () => { await sleep(120); await page.waitForFunction(() => !document.getElementById('moSave').disabled, null, { timeout: 5000 }); await sleep(120); };
    const field = name => page.locator('#moTrack label', { hasText: name }).locator('input');
    const set = async (name, v) => { await field(name).fill(String(v)); await drawn(); };
    // A native value and its change event: the drop-down itself is tested in pick_acceptance.
    const choose = async (id, v) => { await page.evaluate(([i, x]) => { const s = document.getElementById(i); s.value = x; s.dispatchEvent(new Event('change', { bubbles: true })); }, [id, v]); await drawn(); };
    const frame = async () => Number(/frame (\d+)/.exec(await read())?.[1]);
    const seekTo = async part => { const r = await page.locator('#moScrub').boundingBox(); await page.mouse.click(r.x + r.width * Math.min(0.998, Math.max(0.002, part)), r.y + 6); await drawn(); };
    // Lit pixels of the preview and the middle of them.
    const ink = () => page.evaluate(() => {
      const cv = document.getElementById('moOut'), s = Math.min(cv.width, cv.height) - 12;
      const d = cv.getContext('2d').getImageData((cv.width - s) / 2, (cv.height - s) / 2, s, s).data;
      let n = 0, x = 0, r = 0, g = 0, b = 0;
      for (let i = 0; i < d.length; i += 4) if (Math.max(d[i], d[i + 1], d[i + 2]) > 120) {
        n++; x += i / 4 % s;
        if (d[i] > 120 && d[i + 1] < 90) r++; else if (d[i + 1] > 120 && d[i] < 90) g++; else if (d[i + 2] > 120) b++;
      }
      return { n, x: n ? x / n / s : 0, r, g, b };
    });
    const noScroll = () => page.evaluate(() => {
      const d = document.documentElement;
      return d.scrollHeight <= innerHeight && d.scrollWidth <= innerWidth && scrollY === 0;
    });
    const inView = () => page.evaluate(() => ['moOut', 'moPlay', 'moScrub', 'moName', 'moSave', 'moPad', 'moClose', 'moOpen'].filter(id => {
      const r = document.getElementById(id).getBoundingClientRect();
      return r.width < 1 || r.height < 1 || r.left < 0 || r.top < 0 || r.right > innerWidth || r.bottom > innerHeight;
    }));

    await page.goto(BASE);
    await page.waitForFunction(() => window.LCMotion && window.LCMedia);
    await page.click('#tabClips');
    const before = await state();
    const config = () => page.evaluate(async () => (await fetch('/api/config')).json());
    const safety = await config();

    // Open a still drawing.
    await page.click('#btnMediaAdd');
    const [chooser] = await Promise.all([page.waitForEvent('filechooser'), page.click('#btnMotion')]);
    await chooser.setFiles(pick('logo', SVG));
    await page.waitForSelector('#motionEd:not([hidden])');
    await drawn();
    check('an SVG opens with its three shapes', await page.textContent('#moShapeCount') === '3', await page.textContent('#moFile'));
    const a = await frame(); await sleep(400); const b = await frame();
    check('the preview plays by itself', a !== b, `frame ${a}, then ${b}`);
    check('the readout has points, redraws and time', /points/.test(await read()) && /redraws\/s/.test(await read()) && /3\.00 s/.test(await read()), await read());
    await seekTo(0.1); const early = await ink();
    await seekTo(0.8); const late = await ink();
    check('Draw on draws the lines over time', early.n > 0 && late.n > early.n * 1.3, `${early.n} px, then ${late.n} px`);
    await shot('1-draw-on');
    check('opening saves nothing', (await items()).length === 0);

    // Keys.
    await page.evaluate(() => document.activeElement.blur());
    const k0 = await frame();
    await page.keyboard.press(']'); await drawn(); const k1 = await frame();
    await page.keyboard.press('['); await page.keyboard.press('['); await drawn(); const k2 = await frame();
    check('[ and ] step one frame', k1 === k0 + 1 && k2 === k0 - 1, `${k0} ${k1} ${k2}`);
    await page.keyboard.press('p');
    check('P plays', await page.textContent('#moPlay') === 'Pause');
    await page.keyboard.press('p');
    check('P pauses', await page.textContent('#moPlay') === 'Play');
    await page.fill('#moName', '');
    await page.type('#moName', 'p[]');
    check('the name field keeps its letters', await page.inputValue('#moName') === 'p[]' && await page.textContent('#moPlay') === 'Play');
    await page.fill('#moName', 'Logo-in');

    // Move it.
    await page.click('#moTracks .mo-line button');
    await page.click('#moTrack h3 button');
    await drawn();
    check('Remove track empties the timeline', await page.locator('#moTracks .mo-line').count() === 0);
    await seekTo(0);
    await choose('moKind', 'transform');
    await page.click('#moAdd');
    await drawn();
    await set('Move X', 0.4);
    await set('Turn', 90);
    await seekTo(0); const left = await ink();
    await seekTo(1); const right = await ink();
    check('a Move track moves the drawing', right.x > left.x + 0.1, `${left.x.toFixed(2)} to ${right.x.toFixed(2)}`);
    // Drag the first key, then try to drag it past the second.
    const keys = page.locator('#moTracks .mo-key');
    const drag = async (n, part) => {
      const k = await keys.nth(n).boundingBox(), r = await page.locator('#moScrub').boundingBox();
      await page.mouse.move(k.x + k.width / 2, k.y + k.height / 2);
      await page.mouse.down();
      await page.mouse.move(r.x + r.width * part, k.y + 5, { steps: 6 });
      await page.mouse.up(); await drawn();
    };
    await drag(0, 1 / 3);
    const moved = last.recipe.tracks[0].keys[0].t;
    check('dragging a key changes its time', Math.abs(moved - 1) < 0.08, `${moved} s`);
    await drag(1, 0.05);
    const [t0, t1] = last.recipe.tracks[0].keys.map(k => k.t);
    check('a key cannot pass the one before it', t1 >= t0, `${t0} and ${t1}`);
    await set('At (s)', 3);
    await seekTo(0.7);
    await page.click('#moTrack .mo-keys button:has-text("Add at playhead")');
    await drawn();
    check('Add at playhead adds a key', await keys.count() === 3);
    await shot('2-move-track');

    // Leave a shape out.
    await seekTo(0);
    const all = await ink();
    await page.locator('#moShapeList label', { hasText: '#ring' }).locator('input').uncheck();
    await drawn();
    const without = await ink();
    check('an unticked shape is not drawn', all.g > 20 && without.g === 0 && without.r > 20, `green ${all.g} to ${without.g}`);
    check('a shape with no id cannot be unticked', await page.locator('#moShapeList input:disabled').count() === 1);
    await page.locator('#moShapeList label', { hasText: '#ring' }).locator('input').check();
    await drawn();

    // Every other kind of track is accepted by the engine.
    for (const kind of ['draw_off', 'trace', 'fade', 'color', 'visible']) {
      await choose('moKind', kind);
      await page.click('#moAdd');
      await drawn();
      check(`${kind} is accepted`, last.recipe.tracks.at(-1).kind === kind && await page.getAttribute('#moStatus', 'data-kind') !== 'bad', await status());
      await page.click('#moTrack h3 button');
      await drawn();
    }

    // Through the filter: the dimmer shows, the source does not change.
    await seekTo(0);
    await choose('moView', 'filtered');
    check('Through output filter asks the engine for filtered frames', last.filtered === true && /output filter/.test(await page.textContent('#moTag')));
    const full = (await ink()).n;
    await post('/api/config', { safety: { ...safety.safety, scale_x: safety.safety.scale_x / 2, scale_y: safety.safety.scale_y / 2 } });
    await sleep(1200);
    const small = (await ink()).n;
    check('a new output size shows in the filtered preview', small < full * 0.8, `${full} px, then ${small} px`);
    await choose('moView', 'source');
    check('and leaves the source as it was', (await ink()).n > small * 1.2);
    await post('/api/config', { safety: safety.safety });

    // A length the engine refuses.
    await page.fill('#moLen', '60'); await page.fill('#moFps', '60');
    await page.waitForFunction(() => document.getElementById('moStatus').dataset.kind === 'bad', null, { timeout: 4000 }).catch(() => {});
    check('too many frames is refused in words and cannot be saved', await page.getAttribute('#moStatus', 'data-kind') === 'bad' && await page.isDisabled('#moSave'), await status());
    await page.fill('#moLen', '3'); await page.fill('#moFps', '25');
    await drawn();

    // Save, put it on a pad, play it.
    await page.click('#moSave');
    await page.waitForFunction(() => /is in Clips/.test(document.getElementById('moStatus').textContent));
    const [it, ...none] = await items();
    check('saved in the library as a Motion item', it && it.kind === 'Motion' && it.name === 'Logo-in' && it.frames === 75 && !none.length, JSON.stringify(it && [it.kind, it.name, it.frames]));
    let now = await state();
    check('nothing changed on air or on a pad', now.output_state === before.output_state && now.active_cue === before.active_cue && JSON.stringify(now.cues) === JSON.stringify(before.cues));
    await page.click('#moPad');
    await page.waitForSelector('#assignBar:not([hidden])');
    check('Put on a pad closes the editor and saves no second clip', await page.isHidden('#motionEd') && (await items()).length === 1);
    await page.evaluate(() => document.querySelectorAll('#cueGrid .cue')[3].click());
    now = await until(s => s.cues.some(c => c.media && c.media.id === it.id));
    const pad = now.cues.find(c => c.media && c.media.id === it.id);
    check('the pad holds the clip', !!pad, pad && `pad ${pad.id}`);
    await post('/api/cue', { id: pad.id });
    await post('/api/arm_step'); await post('/api/laser_on');
    now = await until(s => s.output_state === 'laser_on' && lit(s).length > 50);
    check('the simulator plays it', now.output_state === 'laser_on' && lit(now).length > 50, `${lit(now).length} lit`);

    // Edit it while it plays.
    await page.click('#tabClips');
    check('Clips offers Edit for a motion', await page.textContent('#btnMediaEdit') === 'Edit');
    await page.click('#btnMediaEdit');
    await page.waitForSelector('#motionEd:not([hidden])');
    await drawn();
    check('Edit brings the tracks back', await keys.count() === 3 && await page.inputValue('#moName') === 'Logo-in');
    check('the live output stays in view', await page.waitForSelector('#moLive', { timeout: 4000 }).then(() => true, () => false));
    await page.click('#moSave');
    await sleep(200);
    check('saving without a change makes no second clip', (await items()).length === 1, await status());
    await choose('moKind', 'fade');
    await page.click('#moAdd');
    await drawn();
    now = await state();
    check('editing leaves the output alone', now.output_state === 'laser_on' && now.active_cue === pad.id);
    await shot('3-on-air');
    for (const [key, sel] of [['Space', '#moName'], ['Escape', '#moName'], ['Space', '#moPlay'], ['Space', '#moScrub'], ['Escape', '#moLen'], ['Space', '#moShapeList input']]) {
      await post('/api/arm_step'); await post('/api/laser_on');
      await until(s => s.output_state === 'laser_on');
      await page.focus(sel);
      const value = await page.inputValue('#moName');
      await page.keyboard.press(key);
      now = await until(s => s.output_state !== 'laser_on');
      check(`${key} in ${sel} is Blackout`, now.output_state === 'armed' && await page.inputValue('#moName') === value && await page.isVisible('#motionEd'), now.output_state);
    }
    await post('/api/disarm');

    // Unsaved changes.
    await page.click('#moClose');
    await page.click('button:has-text("Keep editing")');
    check('Close asks first, and Keep editing keeps it', await page.isVisible('#motionEd'));
    await page.click('#moSave');
    await page.waitForFunction(() => /is in Clips/.test(document.getElementById('moStatus').textContent));
    check('a changed motion is a new clip', (await items()).length === 2);
    await page.click('#moClose');
    check('a saved motion closes without a question', await page.isHidden('#motionEd'));
    await sleep(300);
    await shot('4-clips');

    // A drawing with motion of its own.
    await page.setInputFiles('#moPick', pick('spinner', MOVING));
    await page.waitForSelector('#motionEd:not([hidden])');
    await drawn();
    check('an SVG that moves by itself keeps its own motion', await keys.count() === 0 && /animation/.test(await page.textContent('#moFile')), await page.textContent('#moFile'));
    await page.setInputFiles('#moPick', { name: 'bad.svg', mimeType: 'image/svg+xml', buffer: Buffer.from('not a drawing') });
    await page.waitForFunction(() => document.getElementById('moStatus').dataset.kind === 'bad');
    check('a broken file is refused and the open one stays', /spinner/.test(await page.textContent('#moFile')), await status());

    // Layout, light and dark.
    await choose('moKind', 'transform');
    await page.click('#moAdd');
    await drawn();
    for (const [w, h] of [[1440, 900], [1920, 1080], [2560, 720], [1180, 820], [390, 844]]) {
      await page.setViewportSize({ width: w, height: h });
      await sleep(250);
      const out = await inView();
      check(`no page scroll, controls in view at ${w}x${h}`, await noScroll() && out.length === 0, out.join(' '));
      await shot(`layout-${w}`);
    }
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.evaluate(() => applyTheme('light'));
    await sleep(300);
    await shot('light');
    // The Text editor takes the place; the unfinished motion waits.
    await page.evaluate(() => document.getElementById('btnText').click());
    check('another editor takes the place', await page.isHidden('#motionEd') && await page.isVisible('#textEd'));
    await page.evaluate(() => document.getElementById('btnMotion').click());
    check('and the unfinished motion comes back', await page.isVisible('#motionEd') && await page.isHidden('#textEd') && await keys.count() === 2);
    await page.click('#moClose');
    await page.click('button:has-text("Drop changes")');
    check('Drop changes brings the console back', await page.isHidden('#motionEd') && await page.isVisible('.stage'));
    check('no page errors', errors.length === 0, errors.join(' | '));
  } catch (e) {
    check('run finished', false, e.stack);
  } finally {
    if (browser) await browser.close();
    server.kill();
    fs.rmSync(mediaDir, { recursive: true, force: true });
  }
  console.log(`\n${passed} passed, ${failed} failed`);
  process.exit(failed ? 1 : 0);
})();

#!/usr/bin/env node
// Armed reminder (T280) and rotate control (T281), against the simulator.
// Usage: node scripts/armed_rotate_acceptance.js [engine binary]
// Env: LC_PORT (32100), LC_OSC_PORT (32110), LC_BROWSER (chromium, or webkit
// for the Mac app's engine), LC_SHOTS (a folder for screenshots).
const { spawn } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');
const playwright = require('playwright');

const ROOT = path.join(__dirname, '..');
const BIN = process.argv[2] || process.env.LC_BIN || path.join(ROOT, 'target', 'debug', 'lasercube-control');
const PORT = Number(process.env.LC_PORT || 32100);
const OSC_PORT = Number(process.env.LC_OSC_PORT || 32110);
const BASE = `http://127.0.0.1:${PORT}`;
const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'lc-armed-'));
const sleep = ms => new Promise(r => setTimeout(r, ms));
let passed = 0, failed = 0;
function check(name, ok, got) {
  if (ok) passed++; else { failed++; console.log(`FAIL ${name}${got === undefined ? '' : ` (got ${JSON.stringify(got)})`}`); }
}
const api = async (p, body) => (await fetch(BASE + p, body === undefined ? {} : { method: 'POST', headers: { 'Content-Type': 'application/json', Origin: BASE }, body: JSON.stringify(body) })).json();
const st = () => api('/api/state');
async function until(ok, ms = 2500) {
  let s;
  for (const t = Date.now(); Date.now() - t < ms; await sleep(25)) { s = await st(); if (ok(s)) return s; }
  return s;
}
const out = want => until(s => s.output_state === want);

(async () => {
  const server = spawn(BIN, ['serve', '--port', String(PORT), '--osc-port', String(OSC_PORT), '--media-dir', path.join(dir, 'media')],
    { stdio: 'ignore', env: { ...process.env, RUST_LOG: 'warn', LASERCUBE_INPUTS_FILE: path.join(dir, 'inputs.json') } });
  let browser;
  try {
    for (let i = 0; i < 80; i++) { try { await st(); break; } catch (_) { await sleep(100); } }
    browser = await playwright[process.env.LC_BROWSER || 'chromium'].launch();
    const ctx = await browser.newContext({ viewport: { width: 1440, height: 900 } });
    const page = await ctx.newPage();
    page.setDefaultTimeout(8000);
    const errors = [], posts = [];
    page.on('pageerror', e => errors.push(e.message));
    page.on('request', r => { if (r.method() === 'POST') posts.push(r.url().slice(BASE.length)); });
    const shot = async name => { if (process.env.LC_SHOTS) await page.screenshot({ path: path.join(process.env.LC_SHOTS, name + '.png') }); };
    await page.goto(BASE);
    await page.waitForSelector('#cue-1', { state: 'attached' });
    await page.waitForFunction(() => window.LCSetup && window.LCRemind && state);
    const shown = id => page.isVisible('#' + id);
    const text = id => page.textContent('#' + id);
    const noteUp = () => page.waitForSelector('#armedNote', { state: 'visible', timeout: 4000 }).then(() => true, () => false);
    const noteDown = () => page.waitForSelector('#armedNote', { state: 'hidden', timeout: 2000 }).then(() => true, () => false);
    // Only what the operator did: the page also sends heartbeats.
    const orders = () => posts.filter(p => p !== '/api/heartbeat');

    // ---------- Armed reminder ----------
    check('The reminder waits 5 minutes', await page.evaluate(() => LCRemind.after) === 300000);
    check('Disarmed: no timer, no reminder', !await shown('armedFor') && !await shown('armedNote'));
    await page.click('#btnArm');
    await out('armed');
    await page.waitForSelector('#armedFor', { state: 'visible' });
    check('Armed: the timer starts at 0', /^0:0[0-2]$/.test(await text('armedFor')), await text('armedFor'));
    check('The state pill still says only Armed', await text('statePill') === 'Armed');
    await page.click('#btnLaserOn');
    await out('laser_on');
    await page.waitForSelector('#armedFor', { state: 'hidden' });
    check('Laser on: the timer goes away', true);

    await page.evaluate(() => { LCRemind.after = 2500; });
    await sleep(3000);
    check('No reminder while the laser is on', !await shown('armedNote'));
    await page.keyboard.press('Space');
    let s = await out('armed');
    check('Blackout keeps it armed, and the dark time starts over', s.output_state === 'armed' && s.output_state_ms < 1500, s.output_state_ms);
    await sleep(600);
    check('The reminder does not come at once', !await shown('armedNote'));
    await page.keyboard.press('Space'); // a second Blackout is no news
    posts.length = 0;
    check('The reminder comes up while still armed and off', await noteUp());
    check('A second Blackout did not restart the time', (await st()).output_state_ms < 4500, (await st()).output_state_ms);
    check('It says what is going on', /^Still armed\. Laser off for less than a minute\.$/.test(await text('armedNoteText')), await text('armedNoteText'));
    await shot('armed-reminder');
    const clear = await page.evaluate(() => {
      const n = armedNote.getBoundingClientRect();
      const over = id => { const r = document.getElementById(id).getBoundingClientRect(); return !(r.right <= n.left || r.left >= n.right || r.bottom <= n.top || r.top >= n.bottom); };
      return { over: ['btnBlackout', 'btnDisarm', 'btnArm', 'btnLaserOn', 'statePill'].filter(over), focus: document.activeElement.id, scroll: document.documentElement.scrollHeight > innerHeight + 1 };
    });
    check('It covers no output button, takes no focus and adds no scroll', !clear.over.length && !/^armedNote/.test(clear.focus) && !clear.scroll, clear);
    await sleep(1200);
    s = await st();
    check('It sends nothing and changes nothing', !orders().length && s.output_state === 'armed', orders());
    await page.click('#btnLaserOn');
    s = await out('laser_on');
    check('Laser on works with the reminder up, and takes it down', s.output_state === 'laser_on' && await noteDown());
    await page.keyboard.press('Escape');
    s = await out('armed');
    check('Blackout works as before', s.output_state === 'armed');
    await noteUp();
    await page.keyboard.press('Space');
    await sleep(200);
    check('Blackout with the reminder up stays armed', (await st()).output_state === 'armed');
    await page.click('#armedNoteKeep');
    check('Keep armed puts it away and stays armed', await noteDown() && (await st()).output_state === 'armed');
    await sleep(1200);
    check('It stays away for a while', !await shown('armedNote'));
    check('and comes back if the laser stays armed and off', await noteUp());
    await page.click('#armedNoteDisarm');
    s = await out('disarmed');
    check('Its Disarm disarms', s.output_state === 'disarmed' && await noteDown() && !await shown('armedFor'));
    await page.click('#btnArm');
    await out('armed');
    await sleep(500);
    check('Arming again starts over', !await shown('armedNote') && /^0:0[0-2]$/.test(await text('armedFor')), await text('armedFor'));
    // Long times, from an engine answer made up here.
    await page.route('**/api/state', async r => { const a = await r.fetch(); const j = await a.json(); if (j.output_state === 'armed') j.output_state_ms = 3723000; await r.fulfill({ response: a, json: j }); });
    await page.waitForFunction(() => armedFor.textContent === '1:02:03');
    check('Over an hour reads 1:02:03, and in minutes', /for 62 minutes/.test(await text('armedNoteText')), await text('armedNoteText'));
    for (const [w, h] of [[1440, 900], [1100, 700], [390, 844]]) {
      await page.setViewportSize({ width: w, height: h });
      await sleep(400);
      const m = await page.evaluate(() => {
        const inside = id => { const r = document.getElementById(id).getBoundingClientRect(); return r.width > 0 && r.left >= 0 && r.right <= innerWidth && r.top >= 0 && r.bottom <= innerHeight; };
        const f = armedFor.getBoundingClientRect();
        const hit = document.elementFromPoint(f.x + f.width / 2, f.y + f.height / 2);
        const n = armedNote.getBoundingClientRect();
        return { inside: ['armedFor', 'armedNote', 'statePill', 'btnBlackout', 'armedNoteKeep', 'armedNoteDisarm'].filter(id => !inside(id)), timer: hit && hit.id, over: [btnBlackout, btnDisarm, btnArm, btnLaserOn, statePill, armedFor].filter(el => { const r = el.getBoundingClientRect(); return r.top < n.bottom && r.bottom > n.top && r.left < n.right && r.right > n.left; }).map(el => el.id) };
      });
      check(`Timer and reminder fit at ${w}x${h}`, !m.inside.length && m.timer === 'armedFor' && !m.over.length, m);
      await shot(`armed-${w}`);
    }
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.unroute('**/api/state');
    await page.evaluate(() => { LCRemind.after = 300000; });
    await page.waitForSelector('#armedNote', { state: 'hidden' });

    // ---------- Rotate ----------
    await page.click('#dockTabGeometry');
    await api('/api/cue', { id: 1 });
    await page.click('#btnLaserOn');
    await out('laser_on');
    const deg = want => until(s => Math.abs(s.safety.rotation_deg - want) < 0.05);
    const at = async (what, want) => { const s = await deg(want); check(what, Math.abs(s.safety.rotation_deg - want) < 0.05, s.safety.rotation_deg); return s; };
    // A lopsided picture would show the turn; this one is measured by its box.
    const box = async () => {
      await sleep(250);
      const q = (await st()).preview.filter(p => p.lit), xs = q.map(p => p.x), ys = q.map(p => p.y);
      return [Math.max(...xs) - Math.min(...xs), Math.max(...ys) - Math.min(...ys)];
    };
    const put = async (id, v) => { await page.fill('#' + id, String(v)); await page.dispatchEvent('#' + id, 'change'); await page.evaluate(() => document.activeElement.blur()); };
    await put('geoScaleX', 60);
    await put('geoScaleY', 30);
    await until(s => Math.abs(s.safety.scale_y - 0.3) < 1e-3);
    const flat = await box();
    await put('geoTurn', 90);
    await at('The number sets an exact angle', 90);
    const up = await box();
    check('A quarter turn swaps width and height of the output', flat[0] > flat[1] * 1.3 && Math.abs(up[0] - flat[1]) < 0.05 && Math.abs(up[1] - flat[0]) < 0.05, { flat, up });
    check('The readout says which way', await text('geoRotVal') === '90° left', await text('geoRotVal'));
    check('The slider follows', await page.inputValue('#geoRot') === '-90', await page.inputValue('#geoRot'));
    await put('geoTurn', 400);
    await at('Too far stops at half a turn', 180);
    await put('geoTurn', 0);
    await at('0 puts it back', 0);

    await page.focus('#geoRot');
    await page.keyboard.press('ArrowRight');
    await at('Arrow right on the slider turns one degree right', -1);
    check('and reads 1° right', await text('geoRotVal') === '1° right', await text('geoRotVal'));
    const b = await page.locator('#geoRot').boundingBox();
    const x = v => b.x + 8 + (b.width - 16) * (v + 180) / 360;
    await page.mouse.move(x(0), b.y + b.height / 2);
    await page.mouse.down();
    await page.mouse.move(x(45), b.y + b.height / 2, { steps: 4 });
    s = await until(s => s.safety.rotation_deg < -35);
    check('Dragging right turns right, live', s.safety.rotation_deg < -35 && s.safety.rotation_deg > -55, s.safety.rotation_deg);
    await page.mouse.move(x(88.5), b.y + b.height / 2, { steps: 4 });
    await page.mouse.up();
    await at('A drag stops at the quarter turn', -90);
    check('The laser stayed on through it all', (await st()).output_state === 'laser_on');

    // On screen, left is left with a flip on too.
    await page.check('#flipX');
    await until(s => s.safety.flip_x);
    await at('A flip leaves the engine angle alone', -90);
    await page.waitForFunction(() => geoRotVal.textContent === '90° left');
    check('and the readout tells what is seen', true);
    await put('geoTurn', 30);
    await at('With one flip on, 30° left on screen is -30 in the engine', -30);
    await page.uncheck('#flipX');
    await until(s => !s.safety.flip_x);
    await page.evaluate(() => { dockGeometry.scrollTop = 0; });
    await shot('rotate');

    // Beside Move and Size: the Move tool turns too.
    await put('geoTurn', 20);
    await deg(20);
    await page.click('#btnMove');
    await page.click('#btnTurnLeft');
    await at('Move tool: turn left goes to the next 15°', 30);
    check('Its readout shows the angle', /30° left/.test(await text('moveRead')), await text('moveRead'));
    await page.click('#btnTurnRight');
    await at('Turn right comes back a step', 15);
    await page.click('#btnTurnRight');
    await at('and to 0', 0);
    await put('geoTurn', 180);
    await deg(180);
    await page.click('#btnTurnLeft');
    await at('Left past half a turn goes on around', -165);
    await shot('move-tool');
    await page.setViewportSize({ width: 390, height: 844 });
    await sleep(400);
    const hud = await page.evaluate(() => { const r = moveHud.getBoundingClientRect(), f = document.querySelector('.frame').getBoundingClientRect(); return { left: r.left - f.left, right: f.right - r.right }; });
    check('The Move bar fits a phone', hud.left >= 0 && hud.right >= 0, hud);
    await shot('move-tool-phone');
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.keyboard.press('Space');
    s = await out('armed');
    check('Space is Blackout with the angle in use', s.output_state === 'armed');

    // Reset and its undo cover the angle.
    await page.click('#btnMoveReset');
    s = await until(s => s.safety.rotation_deg === 0 && s.safety.scale_x === 1);
    check('Reset takes the turn out', s.safety.rotation_deg === 0 && s.safety.scale_x === 1, s.safety);
    await page.waitForFunction(() => btnGeoReset.dataset.undo);
    await page.click('#btnMoveReset');
    await at('Undo reset puts it back', -165);

    // It is part of the show, and a show from before it loads straight.
    const show = await api('/api/show');
    const kept = JSON.stringify(show).includes('"rotation_deg":-165');
    check('The angle is saved with the show', kept);
    await page.reload();
    await page.waitForFunction(() => window.LCRemind && state && geoRotVal.textContent === '165° right');
    check('A reload shows the angle', true);
    check('No page errors', !errors.length, errors);
  } catch (e) {
    failed++;
    console.log('FAIL', e.stack || e);
  } finally {
    if (browser) await browser.close();
    server.kill();
    fs.rmSync(dir, { recursive: true, force: true });
  }
  console.log(`${passed} passed, ${failed} failed`);
  process.exit(failed ? 1 : 0);
})();

#!/usr/bin/env node
// The UX audit fixes (12-23), checked in a real browser on the simulator:
// a stopped or hung engine, unconfirmed Blackout and Disarm, Space in number
// fields, Blackout during a question, the next cue while dark, the preview
// zoom, the empty timeline and the Forge buttons.
//
// Usage: cargo build && node scripts/audit_fixes_acceptance.js [screenshot dir]
// Starts the engine on spare ports (never --allow-usb).
// Env: LC_AUDIT_PORT (28855), LC_AUDIT_OSC_PORT (29855), LC_BIN,
// LC_BROWSER (chromium, or webkit for the engine family of the Mac app).

const { spawn } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');
const playwright = require('playwright');

const PORT = Number(process.env.LC_AUDIT_PORT || 28855);
const OSC_PORT = Number(process.env.LC_AUDIT_OSC_PORT || 29855);
const BASE = `http://127.0.0.1:${PORT}`;
const BIN = process.env.LC_BIN || path.join(__dirname, '..', 'target', 'debug', 'lasercube-control');
const SHOTS = process.argv[2] || '';
const sleep = ms => new Promise(r => setTimeout(r, ms));

let failed = 0, passed = 0;
function check(name, ok, detail = '') {
  ok ? passed++ : failed++;
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail !== '' ? '  (' + detail + ')' : ''}`);
}

(async () => {
  const mediaDir = fs.mkdtempSync(path.join(os.tmpdir(), 'lc-audit-'));
  let server, browser;
  const start = async () => {
    server = spawn(BIN, ['serve', '--port', String(PORT), '--osc-port', String(OSC_PORT), '--media-dir', mediaDir], { stdio: 'ignore', env: { ...process.env, RUST_LOG: 'warn' } });
    for (let i = 0; i < 100; i++) { try { await fetch(`${BASE}/api/state`); break; } catch { await sleep(100); } }
  };
  const kill = () => new Promise(r => { if (server.exitCode !== null || server.signalCode) return r(); server.once('exit', r); server.kill('SIGKILL'); });
  try {
    await start();
    browser = await playwright[process.env.LC_BROWSER || 'chromium'].launch();
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 }, deviceScaleFactor: SHOTS ? 2 : 1 });
    const errors = [];
    page.on('pageerror', e => errors.push(e.message));
    const engine = async (url, body) => (await fetch(BASE + url, body === undefined ? {} : { method: 'POST', headers: { 'Content-Type': 'application/json', Origin: BASE }, body: JSON.stringify(body) })).json();
    const until = async (want, ms = 2000) => {
      const t = Date.now();
      let s;
      do { s = (await engine('/api/state')).output_state; if (s === want) break; await sleep(40); } while (Date.now() - t < ms);
      return s;
    };
    const light = async () => { await engine('/api/arm_step', {}); await engine('/api/laser_on', {}); return until('laser_on'); };
    const shot = async name => { if (SHOTS) await page.screenshot({ path: path.join(SHOTS, `${name}.png`) }); };
    const text = id => page.evaluate(id => document.getElementById(id).textContent.trim(), id);
    const seen = (want, id = 'linkWarn', ms = 4000) => page.waitForFunction(([id, want]) => { const e = document.getElementById(id); return !e.hidden && new RegExp(want).test(e.textContent); }, [id, want], { timeout: ms }).then(() => true, () => false);
    const gone = (ms = 3000) => page.waitForFunction(() => document.getElementById('linkWarn').hidden, null, { timeout: ms }).then(() => true, () => false);

    // What happens to the page's Blackout. The hook stays in place from the
    // start: one added just before the key press can come too late, and then
    // the Blackout reaches the engine and there is nothing to warn about.
    const pass = r => r.continue(), refuse = r => r.fulfill({ status: 500, body: 'no' });
    let onBlackout = pass;
    await page.route('**/api/blackout', r => onBlackout(r));
    await page.goto(BASE);
    await page.waitForSelector('#cue-1');

    // ---- Space in a number field ----
    await light();
    await page.click('#dockTabGeometry');
    await page.click('#geoOffX');
    await page.keyboard.press('Space');
    check('Space in a number field blacks out', await until('armed') === 'armed');
    await page.click('[data-menu="show"]');
    await page.click('[data-item="save"]');
    await page.fill('#showName', '');
    await light();
    await page.keyboard.type('a b');
    check('Space in a name field still types a space', await page.inputValue('#showName') === 'a b' && await until('laser_on', 200) === 'laser_on');
    await page.click('#btnShowSaveCancel');

    // ---- A question leaves Blackout and Disarm working ----
    await light();
    await page.click('#modeForge');
    await page.waitForSelector('#askDlg[open]');
    await shot('question');
    const during = await page.evaluate(() => {
      const hit = id => { const r = document.getElementById(id).getBoundingClientRect(); const el = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2); return !!el && !!el.closest('#' + id); };
      return { blackout: hit('btnBlackout'), disarm: hit('btnDisarm'), laserOn: hit('btnLaserOn'), arm: hit('btnArm'), cue: hit('cue-1'), focus: document.activeElement.dataset.v };
    });
    check('During a question only it, Blackout and Disarm take clicks', during.blackout && during.disarm && !during.laserOn && !during.arm && !during.cue && during.focus === 'stay', JSON.stringify(during));
    await page.click('#btnBlackout', { timeout: 2000 }).catch(() => {});
    check('Blackout button works while a question is open', await until('armed') === 'armed');
    await light();
    await page.keyboard.press('Escape');
    check('Esc works while a question is open, and answers Stay', await until('armed') === 'armed' && !(await page.isVisible('#askDlg')));
    await light();
    await page.click('#modeForge');
    await page.click('#btnDisarm', { timeout: 2000 }).catch(() => {});
    check('Disarm button works while a question is open', await until('disarmed') === 'disarmed');
    await page.click('#askDlg [data-v="stay"]');
    check('Answering gives the page back', await page.evaluate(() => !document.querySelector('[inert]:not(select)') && !document.getElementById('askDlg').open));
    await page.click('#cue-2');
    await sleep(150);
    check('Cues work again after the question', (await engine('/api/state')).active_cue === 2);

    // ---- The next cue while dark, the zoom and the zone outline ----
    await engine('/api/disarm', {});
    await until('disarmed');
    const box = await page.locator('#scope').boundingBox();
    // Brightest pixel in a small square around a field position, as drawn.
    const drawn = (x, y) => page.evaluate(([x, y]) => { const [px, py] = toPx(x, y); const d = ctx.getImageData(Math.round(px) - 6, Math.round(py) - 6, 13, 13).data; let m = 0; for (let i = 0; i < d.length; i += 4) m = Math.max(m, d[i], d[i + 1], d[i + 2]); return m; }, [x, y]);
    const s0 = await engine('/api/state');
    const lit = s0.next_preview.filter(p => p.lit);
    await sleep(600);
    const ring = await Promise.all(lit.filter((_, i) => i % Math.ceil(lit.length / 12) === 0).map(p => drawn(p.x, p.y)));
    check('The next cue is drawn while Disarmed, and nothing is sent', s0.preview.length === 0 && lit.length > 0 && ring.filter(v => v > 60).length >= ring.length / 2, ring.join(' '));
    check('It says it is not sent', /not sent/i.test(await text('stageMsgSub')), await text('stageMsgSub'));
    await shot('next-cue');
    const span = await page.evaluate(() => { const z = state.safety; const a = toPx(z.x_min, z.y_max), b = toPx(z.x_max, z.y_min); return Math.max(b[0] - a[0], b[1] - a[1]) / canvas.width; });
    check('The zone fills most of the preview', span > 0.8 && span <= 1, span.toFixed(2));
    await page.click('#dockTabZones');
    await page.check('#scopeFull');
    await sleep(100);
    check('Preview the whole field shows all of it', await page.evaluate(() => { const a = toPx(-1, 1), b = toPx(1, -1); return !a[0] && !a[1] && b[0] === canvas.width && b[1] === canvas.height; }));
    await page.uncheck('#scopeFull');
    for (const [w, h] of [[960, 640], [720, 450]]) {
      await page.setViewportSize({ width: w, height: h });
      await sleep(200);
      const thin = await page.evaluate(() => { drawScope(state); return ctx.lineWidth * canvas.clientWidth / canvas.width; });
      check(`Zone lines are at least 1.2 screen pixels at ${w}x${h}`, thin >= 1.2, thin.toFixed(2));
    }
    await shot('small-window');
    await page.setViewportSize({ width: 1440, height: 900 });

    // ---- Empty timeline ----
    // The deck comes back a moment after the window grows past the stacked layout.
    await page.waitForSelector('#deck #tlPlay', { state: 'visible', timeout: 2000 }).catch(() => {});
    check('An empty timeline starts collapsed', !(await page.isVisible('#tlStrip')) && await page.isVisible('#tlPlay') && await text('deckToggle') === 'Expand');
    check('so the preview gets the space', box.height > 560, `${Math.round(box.height)} px`);
    await engine('/api/timeline/entries', { entries: [{ start_ms: 0, cue_id: 1 }] });
    check('It opens when there are entries', await page.waitForSelector('#tlStrip', { state: 'visible', timeout: 2000 }).then(() => true, () => false));
    await page.click('#deckToggle');
    await page.reload();
    await page.waitForSelector('#cue-1');
    await sleep(300);
    check('The operator\'s own choice wins and is remembered', !(await page.isVisible('#tlStrip')));
    await engine('/api/timeline/entries', { entries: [] });

    // ---- Forge buttons ----
    for (const [w, h] of [[1440, 900], [1280, 720], [900, 640], [375, 812], [720, 450], [320, 568]]) {
      await page.setViewportSize({ width: w, height: h });
      await page.click('#modeForge');
      await page.waitForSelector('#btnBurnStop', { state: 'visible' });
      await sleep(200);
      const bad = await page.evaluate(() => {
        const out = id => { const r = document.getElementById(id).getBoundingClientRect(); const el = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2); return !el || !el.closest('#' + id); };
        const pane = document.getElementById('panelBurn').parentElement;
        const res = [];
        // Under 600 px high there is only room for the output bar.
        for (const at of innerHeight < 600 ? [] : [0, pane.scrollHeight]) { pane.scrollTop = at; res.push(...['btnFramePrev', 'btnBurnStart', 'btnBurnStop', 'burnStatus'].filter(out)); }
        pane.scrollTop = 0;
        for (const id of ['btnBlackout', 'btnDisarm', 'btnArm']) { const r = document.getElementById(id).getBoundingClientRect(); if (out(id) || r.bottom > innerHeight) res.push(id); }
        return res;
      });
      check(`Forge buttons, job status and the whole output bar stay in view at ${w}x${h}`, bad.length === 0, bad.join(' '));
      await shot(`forge-${w}`);
      await page.click('#modeLive');
      await page.waitForSelector('#cue-1', { state: 'visible' });
    }
    await page.setViewportSize({ width: 1440, height: 900 });

    // ---- Blackout that is not confirmed ----
    await light();
    onBlackout = refuse;
    await page.keyboard.press('Escape');
    check('A refused Blackout says so', await seen('Blackout not confirmed\\. Press the E-stop'), await text('linkWarn'));
    onBlackout = pass;
    await page.keyboard.press('Escape');
    check('The next Blackout that lands clears it', await until('armed') === 'armed' && await gone());
    // T270: a state answer from before the light went on, held back until the
    // Blackout has been refused, says "armed" and proves nothing.
    let caught;
    const poll = new Promise(r => { caught = r; });
    await page.route('**/api/state', async r => caught({ r, old: await engine('/api/state') }), { times: 1 });
    const { r: held, old } = await poll;
    await light();
    onBlackout = refuse;
    await page.keyboard.press('Escape');
    const warned = await seen('Blackout not confirmed');
    const arrives = page.waitForEvent('requestfinished', { predicate: q => q === held.request(), timeout: 2000 }).then(() => true, () => false);
    await held.fulfill({ contentType: 'application/json', body: JSON.stringify(old) });
    const arrived = await arrives;
    const fresh = await page.waitForFunction(() => document.body.dataset.state === 'laser_on', null, { timeout: 2000 }).then(() => true, () => false);
    const kept = await seen('Blackout not confirmed', 'linkWarn', 200);
    check('An older answer does not take the warning down while the laser is on', old.output_state === 'armed' && warned && arrived && fresh && kept, JSON.stringify({ old: old.output_state, warned, arrived, fresh, kept }));
    onBlackout = pass;
    await page.click('#btnDisarm');
    check('A Disarm that lands clears a refused Blackout', await until('disarmed') === 'disarmed' && await gone());
    await light();
    let release;
    const heldBack = new Promise(r => { release = r; });
    onBlackout = async r => { await heldBack; await r.continue(); };
    await page.click('#btnBlackout');
    check('A Blackout with no answer after 1 s says so', await seen('Blackout not confirmed'));
    release();
    check('It still lands when the engine answers, and the warning clears', await until('armed') === 'armed' && await gone());
    onBlackout = pass;

    // ---- A hung engine ----
    await light();
    await page.waitForFunction(() => document.body.dataset.state === 'laser_on');
    server.kill('SIGSTOP');
    check('A hung engine is reported', await seen('Engine not answering'));
    server.kill('SIGCONT');
    check('It clears when the engine answers again', await gone() && await text('statePill') !== 'No answer', await text('statePill'));

    // ---- A stopped engine ----
    await light();
    await page.waitForFunction(() => document.getElementById('statePill').textContent === 'Laser on');
    await kill();
    const t0 = Date.now();
    check('A stopped engine is reported', await seen('Engine not answering'), `${Date.now() - t0} ms`);
    await sleep(400);
    const dead = await page.evaluate(() => ({ pill: statePill.textContent, bar: sbEngine.textContent, wd: wdStat.textContent, scroll: document.documentElement.scrollHeight > innerHeight, blackout: btnBlackout.disabled }));
    check('Nothing still reads Laser on, Engine running or OK', dead.pill === 'No answer' && dead.bar === 'Engine not answering' && dead.wd === 'Unknown' && !dead.scroll && !dead.blackout, JSON.stringify(dead));
    await shot('engine-stopped');
    await page.keyboard.press('Space');
    check('Blackout with no engine says to press the E-stop', await seen('Blackout not confirmed\\. Press the E-stop'));
    await shot('blackout-not-confirmed');
    await start();
    check('A restarted engine clears every warning', await gone(6000));
    await page.waitForFunction(() => document.getElementById('sbEngine').textContent === 'Engine running', null, { timeout: 3000 }).catch(() => {});
    check('and comes back Disarmed', await text('statePill') === 'Disarmed' && await text('sbEngine') === 'Engine running', `${await text('statePill')}, ${await text('sbEngine')}`);

    check('No page errors', errors.length === 0, errors.join('; '));
  } catch (e) {
    failed++;
    console.log(`FAIL  stopped early: ${e.message}`);
  } finally {
    if (browser) await browser.close();
    if (server) await kill();
    fs.rmSync(mediaDir, { recursive: true, force: true });
  }
  console.log(`\n${passed}/${passed + failed} audit fix checks passed`);
  process.exit(failed ? 1 : 0);
})();

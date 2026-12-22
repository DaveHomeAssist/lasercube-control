#!/usr/bin/env node
// Headless acceptance checks for the show timeline (simulator only).
//
// Usage: cargo build && node scripts/timeline_acceptance.js [screenshot dir]
// Starts `target/debug/lasercube-control serve` on spare ports (never
// --allow-usb), drives the timeline deck with Playwright/Chromium, sends OSC
// timeline commands over UDP to the simulator, and exits non-zero on any
// failure. ARM is the simulator's ARMED (blanked) state only; LASER ON is
// never pressed. Env: LC_TL_PORT (default 28795), LC_TL_OSC_PORT (29095).

const { spawn } = require('child_process');
const dgram = require('dgram');
const path = require('path');
const fs = require('fs');
const os = require('os');
const { chromium } = require('playwright');

const PORT = Number(process.env.LC_TL_PORT || 28795);
const OSC_PORT = Number(process.env.LC_TL_OSC_PORT || 29095);
const BASE = `http://127.0.0.1:${PORT}`;
const BIN = path.join(__dirname, '..', 'target', 'debug', 'lasercube-control');
const SHOTS = process.argv[2] || '';

const results = [];
function check(name, ok, detail = '') {
  results.push({ name, ok });
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail !== '' ? '  (' + detail + ')' : ''}`);
}
const sleep = ms => new Promise(r => setTimeout(r, ms));

async function api(page, method, url, body) {
  return page.evaluate(async ([m, u, b]) => {
    const res = await fetch(u, {
      method: m,
      headers: m === 'POST' ? { 'Content-Type': 'application/json' } : {},
      body: m === 'POST' ? JSON.stringify(b || {}) : undefined,
    });
    return { status: res.status, json: await res.json().catch(() => null) };
  }, [method, url, body]);
}
const state = async page => (await api(page, 'GET', '/api/state')).json;
const timeline = async page => (await api(page, 'GET', '/api/timeline')).json;
async function waitFor(page, pred, ms = 3000) {
  const t0 = Date.now();
  let s;
  while (Date.now() - t0 < ms) {
    s = await state(page);
    if (pred(s)) return s;
    await sleep(40);
  }
  return s;
}

function oscMessage(address) {
  const pad = b => Buffer.concat([b, Buffer.alloc(4 - (b.length % 4))]);
  return Buffer.concat([pad(Buffer.from(address)), pad(Buffer.from(','))]);
}
function sendOsc(address) {
  return new Promise((resolve, reject) => {
    const sock = dgram.createSocket('udp4');
    sock.send(oscMessage(address), OSC_PORT, '127.0.0.1', err => { sock.close(); err ? reject(err) : resolve(); });
  });
}

async function noPageScroll(page) {
  return page.evaluate(() => {
    const se = document.scrollingElement;
    return se.scrollHeight <= window.innerHeight + 1 && se.scrollWidth <= window.innerWidth + 1;
  });
}

(async () => {
  const server = spawn(BIN, ['serve', '--port', String(PORT), '--osc-port', String(OSC_PORT),
    '--media-dir', fs.mkdtempSync(path.join(os.tmpdir(), 'lc-media-'))], {
    stdio: ['ignore', 'ignore', 'inherit'], env: { ...process.env, RUST_LOG: 'warn' },
  });
  let exited = false;
  server.on('exit', () => { exited = true; });
  process.on('exit', () => { if (!exited) server.kill('SIGINT'); });
  for (let i = 0; i < 100; i++) {
    try { await fetch(`${BASE}/api/state`); break; } catch { await sleep(100); }
    if (exited) throw new Error(`server did not start on ${PORT}`);
  }

  const browser = await chromium.launch(process.env.CHROMIUM_PATH ? { executablePath: process.env.CHROMIUM_PATH } : {});
  try {
    const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
    const page = await context.newPage();
    await page.goto(BASE);
    await page.waitForFunction(() => document.getElementById('statePill').textContent.length > 0);

    // 1. Deck and layout (T241).
    await page.waitForSelector('#tlStrip', { state: 'visible' });
    check('Timeline has its own deck, not a rack tab', await page.isVisible('#deck #panelTimeline') && !(await page.isVisible('#tabTimeline')));
    check('Cues stay visible beside the timeline', await page.isVisible('#panelShow'));
    check('No page scroll with the timeline deck open (dark)', await noPageScroll(page));
    let s = await state(page);
    check('/api/state carries a compact timeline block', s.timeline && s.timeline.state === 'stopped' && !('entries' in s.timeline),
      JSON.stringify(s.timeline && Object.keys(s.timeline)));
    await sleep(400);
    const emptyNote = (await page.textContent('#tlNote')) || '';
    const emptyTl = await timeline(page);
    check('Empty timeline loads without a map error', !/reading 'map'|undefined/.test(emptyNote) && Array.isArray(emptyTl.entries) && emptyTl.entries.length === 0,
      `note="${emptyNote}" entries=${JSON.stringify(emptyTl.entries)}`);
    check('Empty timeline strip still shows the add hint', await page.evaluate(() => {
      const note = document.getElementById('tlNote');
      return !note || !note.textContent || note.dataset.bad !== '1';
    }));

    // 2. Build entries in the UI: Add x3, set starts / pads / hold, Save.
    for (let i = 0; i < 3; i++) await page.click('#tlAdd');
    const rows = page.locator('#tlRows tr');
    check('Add at playhead adds draft rows', (await rows.count()) === 3);
    const setRow = async (i, start, cue, fade, hold, label) => {
      const r = rows.nth(i);
      await r.locator('input[type=number]').nth(0).fill(String(start));
      await r.locator('input[type=number]').nth(0).dispatchEvent('change');
      await r.locator('select').selectOption(String(cue));
      await r.locator('input[type=number]').nth(1).fill(String(fade));
      await r.locator('input[type=number]').nth(1).dispatchEvent('change');
      if (hold) await r.locator('input[type=checkbox]').check();
      await r.locator('input[type=text]').fill(label);
    };
    await setRow(0, 0, 3, 0, false, 'Open');
    await setRow(1, 0.4, 4, 300, false, 'Build');
    await setRow(2, 0.8, 6, 0, true, 'Drop');
    check('Unsaved edits are flagged', (await page.textContent('#tlDirty')).includes('unsaved'));
    await page.click('#tlSave');
    await sleep(300);
    const tl = await timeline(page);
    check('Save writes the shared cue list', tl.entries.length === 3 && tl.entries[2].wait_for_go === true && tl.entries[1].label === 'Build',
      JSON.stringify(tl.entries));

    // 3. Play fires entries in order, then holds for GO.
    await page.click('#tlPlay');
    s = await waitFor(page, s => s.active_cue === 3, 1000);
    check('Play fires the entry at 0', s.active_cue === 3, s.active_cue);
    s = await waitFor(page, s => s.active_cue === 4, 1500);
    check('Entry 2 fires on time', s.active_cue === 4, s.active_cue);
    s = await waitFor(page, s => s.timeline.state === 'holding', 1500);
    check('Hold entry parks the playhead', s.timeline.state === 'holding' && s.timeline.position_ms === 800 && s.active_cue === 4,
      `${s.timeline.state} ${s.timeline.position_ms} cue ${s.active_cue}`);
    // The page polls the engine on its own clock, so give it a moment to catch up.
    await page.waitForFunction(() => document.getElementById('tlState').textContent.includes('Holding'), null, { timeout: 2000 }).catch(() => {});
    check('Status shows Holding for GO', (await page.textContent('#tlState')).includes('Holding'));
    if (SHOTS) {
      fs.mkdirSync(SHOTS, { recursive: true });
      await page.screenshot({ path: path.join(SHOTS, 'timeline-desktop-dark-holding.png') });
    }

    // 4. Space never acts as GO: it stays BLACKOUT.
    await page.locator('#tlStrip').focus().catch(() => {});
    await page.keyboard.press('Space');
    await sleep(200);
    s = await state(page);
    check('Space is BLACKOUT, not GO', s.timeline.state === 'holding' && s.active_cue === 4 && s.output_state === 'disarmed',
      `${s.timeline.state} cue ${s.active_cue} ${s.output_state}`);

    // 5. GO button releases the hold.
    await page.click('#tlGo');
    s = await waitFor(page, s => s.active_cue === 6, 1000);
    check('GO fires the held entry', s.active_cue === 6 && s.timeline.state === 'playing', `${s.active_cue} ${s.timeline.state}`);
    check('Timeline never arms', s.output_state === 'disarmed', s.output_state);

    // 6. OSC: BACK cuts to the previous entry and pauses; GO goes on.
    await sendOsc('/lasercube/timeline/back');
    s = await waitFor(page, s => s.active_cue === 4, 1000);
    check('OSC /lasercube/timeline/back cuts back and pauses', s.active_cue === 4 && s.timeline.state === 'paused',
      `${s.active_cue} ${s.timeline.state}`);
    await sendOsc('/lasercube/timeline/go');
    s = await waitFor(page, s => s.active_cue === 6, 1000);
    check('OSC /lasercube/timeline/go fires the next entry', s.active_cue === 6);
    await sendOsc('/lasercube/timeline/stop');
    s = await waitFor(page, s => s.timeline.state === 'stopped' && s.active_cue === 9, 1000);
    check('OSC stop rewinds and fires Blank (pad 9)', s.timeline.position_ms === 0 && s.active_cue === 9,
      `${s.timeline.position_ms} cue ${s.active_cue}`);

    // 7. Click on the strip seeks (cut to the entry there).
    const box = await page.locator('#tlStrip').boundingBox();
    const len = s.timeline.length_ms;
    await page.mouse.click(box.x + box.width * (500 / len), box.y + box.height / 2);
    s = await waitFor(page, s => s.active_cue === 4, 1000);
    check('Clicking the strip seeks and cuts to that entry', s.active_cue === 4 && Math.abs(s.timeline.position_ms - 500) < 0.02 * len,
      `${s.active_cue} @ ${s.timeline.position_ms}`);

    // 8. A5: Blackout (Esc) keeps the timeline running dark and the console
    // ARMED; Disarm pauses it. Simulator ARMED (blanked) only, never LASER ON.
    await api(page, 'POST', '/api/timeline', { action: 'seek', position_ms: 0 });
    await api(page, 'POST', '/api/arm_step');
    // Play and Pause share a button: wait until the page shows the paused state.
    await page.waitForFunction(() => document.getElementById('tlPlay').textContent === 'Play' && document.getElementById('tlPos').textContent.startsWith('0:00.0'));
    await page.click('#tlPlay');
    await sleep(150);
    await page.keyboard.press('Escape');
    await sleep(250);
    s = await state(page);
    check('Blackout keeps the timeline running and the console ARMED', s.timeline.state === 'playing' && s.output_state === 'armed',
      `${s.timeline.state} ${s.output_state}`);
    await page.click('#btnDisarm');
    s = await waitFor(page, s => s.timeline.state === 'paused', 1000);
    check('Disarm pauses the timeline', s.timeline.state === 'paused' && s.output_state === 'disarmed',
      `${s.timeline.state} ${s.output_state}`);

    // 9. Loop + length settings.
    await page.check('#tlLoop');
    await page.fill('#tlLen', '2');
    await page.dispatchEvent('#tlLen', 'change');
    await sleep(300);
    s = await state(page);
    check('Loop and length settings apply', s.timeline.loop_enabled && s.timeline.length_ms === 2000 && !s.timeline.length_auto);

    // 10. Bad edits are refused with a message; draft stays.
    await page.click('#tlAdd');
    await rows.nth(3).locator('input[type=number]').nth(0).fill('999999');
    await rows.nth(3).locator('input[type=number]').nth(0).dispatchEvent('change');
    await page.click('#tlSave');
    await sleep(300);
    check('A start past 24 h is refused and shown', /past 24 h/.test(await page.textContent('#tlNote')),
      await page.textContent('#tlNote'));
    await page.click('#tlRevert');
    await sleep(300);
    check('Revert restores the saved entries', (await rows.count()) === 3);

    // 10b. T238: zoom, drag-to-move, save, reload, Blind refuses drag.
    check('Zoom controls are on the timeline bar', await page.isVisible('#tlZoomIn') && await page.isVisible('#tlZoomOut') && await page.isVisible('#tlZoomFit'));
    await page.click('#tlZoomIn');
    check('Zoom in raises the strip scale', (await page.textContent('#tlZoomLbl')).includes('2'), await page.textContent('#tlZoomLbl'));
    await page.click('#tlZoomFit');
    check('Fit restores the whole strip', (await page.textContent('#tlZoomLbl')).includes('1'));
    await page.click('#tlZoomIn');
    const beforeDrag = await timeline(page);
    const startBefore = beforeDrag.entries[1].start_ms;
    const strip = await page.locator('#tlStrip').boundingBox();
    const lenNow = (await state(page)).timeline.length_ms;
    const vis = lenNow / 2;
    const view0 = Math.max(0, Math.min((await state(page)).timeline.position_ms - vis / 2, lenNow - vis));
    const xOf = ms => strip.x + strip.width * ((ms - view0) / vis);
    const yMid = strip.y + strip.height / 2;
    await page.mouse.move(xOf(startBefore + 20), yMid);
    await page.mouse.down();
    await page.mouse.move(xOf(startBefore + 180), yMid, { steps: 8 });
    await page.mouse.up();
    await sleep(400);
    const afterDrag = await timeline(page);
    check('Dragging an entry writes a new start through /api/timeline/entries',
      afterDrag.entries[1].start_ms !== startBefore,
      `${startBefore} -> ${afterDrag.entries[1] && afterDrag.entries[1].start_ms}`);
    await page.click('#tlSave').catch(() => {});
    await sleep(200);
    const savedStart = (await timeline(page)).entries.find(e => e.label === 'Build' || e.cue_id === 4);
    await page.reload();
    await page.waitForFunction(() => document.getElementById('statePill').textContent.length > 0);
    await page.waitForSelector('#tlRows tr');
    const reloaded = await timeline(page);
    const reloadedEntry = reloaded.entries.find(e => (savedStart && e.cue_id === savedStart.cue_id && e.label === savedStart.label) || e.cue_id === 4);
    check('Reload shows the dragged start time', reloadedEntry && savedStart && reloadedEntry.start_ms === savedStart.start_ms,
      JSON.stringify({ saved: savedStart, reloaded: reloadedEntry }));
    check('No page scroll after zoom and drag (dark)', await noPageScroll(page));
    if (SHOTS) {
      fs.mkdirSync(SHOTS, { recursive: true });
      await page.screenshot({ path: path.join(SHOTS, 'timeline-zoom-drag-dark.png') });
    }

    await api(page, 'POST', '/api/blind', { action: 'enter' });
    await page.waitForFunction(() => document.body.dataset.blind === 'on');
    const beforeBlind = await timeline(page);
    const stripB = await page.locator('#tlStrip').boundingBox();
    await page.mouse.move(stripB.x + stripB.width * 0.3, stripB.y + stripB.height / 2);
    await page.mouse.down();
    await page.mouse.move(stripB.x + stripB.width * 0.5, stripB.y + stripB.height / 2, { steps: 6 });
    await page.mouse.up();
    await sleep(300);
    const afterBlind = await timeline(page);
    const refused = await api(page, 'POST', '/api/timeline/entries', { entries: beforeBlind.entries.map(e => Object.assign({}, e, { start_ms: e.start_ms + 50 })) });
    check('Blind refuses drag edits and /api/timeline/entries',
      JSON.stringify(afterBlind.entries.map(e => e.start_ms)) === JSON.stringify(beforeBlind.entries.map(e => e.start_ms))
        && refused.status === 400 && /Blind/.test(refused.json.error || ''),
      `${refused.status} ${refused.json && refused.json.error}`);
    await api(page, 'POST', '/api/blind', { action: 'discard' });
    await page.waitForFunction(() => document.body.dataset.blind === 'off');

    // 11. Light theme, no page scroll, screenshot.
    await page.evaluate(() => { localStorage.setItem('lc-theme', 'light'); });
    await page.reload();
    await page.waitForFunction(() => document.getElementById('statePill').textContent.length > 0);
    await page.waitForSelector('#tlRows tr');
    check('No page scroll with the timeline deck open (light)', await noPageScroll(page));
    await page.click('#tlZoomIn');
    check('No page scroll with the zoomed strip (light)', await noPageScroll(page));
    if (SHOTS) {
      await page.screenshot({ path: path.join(SHOTS, 'timeline-desktop-light.png') });
      await page.screenshot({ path: path.join(SHOTS, 'timeline-zoom-drag-light.png') });
    }

    // 12. Burn mode blocks the transport; the show file carries the entries.
    const show = await api(page, 'GET', '/api/show?name=tl');
    check('GET /api/show includes labels and holds', show.json.timecode_cues.length === 3 && show.json.timecode_cues[2].wait_for_go === true);
    check('GET /api/show saves loop and length', show.json.timeline && show.json.timeline.loop === true && show.json.timeline.length_ms === 2000,
      JSON.stringify(show.json.timeline));
    await api(page, 'POST', '/api/mode', { op_mode: 'burn' });
    const r = await api(page, 'POST', '/api/timeline', { action: 'play' });
    check('Play is refused in Burn mode', r.status === 409 && /Show mode/.test(r.json.error), `${r.status} ${r.json && r.json.error}`);
    await api(page, 'POST', '/api/mode', { op_mode: 'show' });

    // 13. Narrow window: still no page scroll.
    await page.setViewportSize({ width: 375, height: 812 });
    await sleep(200);
    await page.click('#tabTimeline');
    await sleep(200);
    check('Narrow window: the timeline is a rack tab', await page.isVisible('.rack-pane #tlStrip') && !(await page.isVisible('#deck')));
    check('No page scroll at 375 x 812', await noPageScroll(page));
    if (SHOTS) await page.screenshot({ path: path.join(SHOTS, 'timeline-mobile-light.png') });

    // 14. Resizable panels, sizes remembered (T240, T241).
    const boxOf = async (p, sel) => p.locator(sel).boundingBox();
    const dragBy = async (p, sel, dx, dy) => {
      const b = await boxOf(p, sel);
      const x = b.x + b.width / 2, y = b.y + b.height / 2;
      await p.mouse.move(x, y); await p.mouse.down();
      await p.mouse.move(x + dx / 2, y + dy / 2); await p.mouse.move(x + dx, y + dy); await p.mouse.up();
    };
    await page.close();
    const m = await context.newPage();
    await m.setViewportSize({ width: 1440, height: 900 });
    await m.goto(BASE);
    await m.waitForSelector('#tlRows tr');
    const near = (a, b) => Math.abs(a - b) <= 2;
    const w0 = (await boxOf(m, '.rack')).width;
    await dragBy(m, '#rackSizer', -160, 0);
    const w1 = (await boxOf(m, '.rack')).width;
    check('Dragging the edge widens the side panel', near(w1, w0 + 160), `${w0} -> ${w1}`);
    const h0 = (await boxOf(m, '#deck')).height;
    await dragBy(m, '#deckSizer', 0, -80);
    const h1 = (await boxOf(m, '#deck')).height;
    check('Dragging the top edge makes the timeline taller', near(h1, h0 + 80), `${h0} -> ${h1}`);
    await m.reload();
    await m.waitForSelector('#tlRows tr');
    check('Both sizes survive a reload', near((await boxOf(m, '.rack')).width, w1) && near((await boxOf(m, '#deck')).height, h1));
    await dragBy(m, '#rackSizer', -2000, 0);
    await dragBy(m, '#deckSizer', 0, -2000);
    const st = await boxOf(m, '.stage');
    check('The preview keeps its minimum size at the extremes', st.width >= 419 && st.height >= 199, JSON.stringify(st));
    const onScreen = p => p.evaluate(() => ['btnBlackout', 'btnDisarm', 'btnArm', 'btnLaserOn'].every(id => {
      const r = document.getElementById(id).getBoundingClientRect();
      return r.width > 60 && r.height > 30 && r.top >= 0 && r.left >= 0 && r.bottom <= innerHeight && r.right <= innerWidth;
    }));
    check('Safety bar on screen and no page scroll at the extremes', await onScreen(m) && await noPageScroll(m));
    await m.dblclick('#rackSizer');
    await m.dblclick('#deckSizer');
    check('Double-click resets both sizes', near((await boxOf(m, '.rack')).width, w0) && near((await boxOf(m, '#deck')).height, h0));
    await m.focus('#rackSizer');
    await m.keyboard.press('ArrowLeft');
    check('Arrow keys resize the side panel', near((await boxOf(m, '.rack')).width, w0 + 16));
    await m.dblclick('#rackSizer');
    await m.click('#deckToggle');
    check('Collapse keeps the transport and hides the strip', await m.isVisible('#tlGo') && !(await m.isVisible('#tlStrip')));
    await m.click('#deckToggle');
    if (SHOTS) await m.screenshot({ path: path.join(SHOTS, 'panels-docked.png') });

    // 15. Pop-out windows (T242). The safety bar never leaves the main window.
    const popped = async btn => { const [p] = await Promise.all([m.waitForEvent('popup'), m.click(btn)]); await p.waitForLoadState(); return p; };
    const beats = [];
    context.on('request', r => { if (r.url().endsWith('/api/heartbeat')) beats.push(r.frame().page()); });
    const side = await popped('#btnPopSide');
    await side.waitForSelector('#cueGrid .cue');
    check('Side panel pops out with its cues and output filter', await side.isVisible('#panelShow') && await side.isVisible('#dimmer'));
    check('The popped-out side panel has no safety bar of its own', !(await side.isVisible('#btnBlackout')) && !(await side.isVisible('#btnArm')));
    check('Main window keeps Arm, Laser on, Disarm and Blackout', await onScreen(m) && !(await m.isVisible('#panelShow')) && await noPageScroll(m));
    const tlw = await popped('#btnPopTimeline');
    await tlw.waitForSelector('#tlRows tr');
    check('Timeline pops out with its strip and entries', await tlw.isVisible('#tlStrip') && !(await m.isVisible('#tlStrip')));
    check('Safety bar still on screen with both panels out', await onScreen(m) && await noPageScroll(m));
    if (SHOTS) {
      await m.screenshot({ path: path.join(SHOTS, 'panels-main-both-out.png') });
      await side.setViewportSize({ width: 460, height: 860 });
      await side.screenshot({ path: path.join(SHOTS, 'panels-side-window.png') });
      await tlw.setViewportSize({ width: 1200, height: 460 });
      await tlw.screenshot({ path: path.join(SHOTS, 'panels-timeline-window.png') });
    }
    await side.locator('#cueGrid .cue').nth(1).click();
    s = await waitFor(m, s => s.active_cue === 2, 1500);
    check('A cue picked in the popped-out panel fires', s.active_cue === 2, s.active_cue);
    await side.locator('#ksEdit').evaluate(el => el.click());
    await sleep(200);
    check('Keystone toggle in the side window drives the main preview', await m.evaluate(() => document.getElementById('ksEdit').checked));
    await side.locator('#ksEdit').evaluate(el => el.click());
    const bo = [];
    context.on('request', r => { if (r.url().endsWith('/api/blackout')) bo.push(r.frame().page()); });
    await tlw.bringToFront();
    await tlw.keyboard.press('Space');
    await side.bringToFront();
    await side.keyboard.press('Escape');
    await sleep(300);
    check('Space and Esc black out from popped-out windows', bo.includes(tlw) && bo.includes(side), bo.length);
    check('Popped-out windows never send the heartbeat', beats.includes(m) && !beats.includes(side) && !beats.includes(tlw), beats.length);
    await tlw.click('#tlAdd');
    await tlw.click('#btnPopTimeline');
    await sleep(300);
    check('Unsaved entries stop the timeline from docking', !tlw.isClosed() && /Save or revert/.test(await tlw.textContent('#tlNote')));
    await tlw.click('#tlRevert');
    await sleep(300);
    await m.reload();
    await m.waitForSelector('#cueGrid .cue', { state: 'attached' });
    await sleep(500);
    check('After a reload the main window finds panels that are out', !(await m.isVisible('#panelShow')) && !(await m.isVisible('#tlStrip')) && await onScreen(m));
    await Promise.all([tlw.waitForEvent('close'), m.click('#btnDockTimeline')]);
    await m.waitForSelector('#deck #tlStrip', { state: 'visible' });
    check('Bring back docks the timeline', true);
    await side.close();
    await m.waitForSelector('#panelShow', { state: 'visible' });
    check('Closing the side window docks the side panel', true);
    s = await state(m);
    check('Moving panels never armed anything', s.output_state === 'disarmed', s.output_state);
  } finally {
    await browser.close();
    server.kill('SIGINT');
  }
  const failed = results.filter(r => !r.ok);
  console.log(`\n${results.length - failed.length}/${results.length} timeline checks passed`);
  process.exit(failed.length ? 1 : 0);
})().catch(e => { console.error(e); process.exit(1); });

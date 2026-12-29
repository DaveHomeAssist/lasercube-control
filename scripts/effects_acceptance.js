#!/usr/bin/env node
// The effect rack (T282, effect-rack-v1.md section 6, rows 7 to 11), on the
// simulator. Rows 1 to 6 are the t282 tests in cargo.
//
// Usage: cargo build && node scripts/effects_acceptance.js [screenshot dir]
// Env: LC_PORT (31700), LC_OSC_PORT (31710), LC_BIN, LC_BROWSER.
const { spawn } = require('child_process');
const dgram = require('dgram');
const fs = require('fs');
const os = require('os');
const path = require('path');
const playwright = require('playwright');

const PORT = Number(process.env.LC_PORT || 31700);
const OSC_PORT = Number(process.env.LC_OSC_PORT || 31710);
const BASE = `http://127.0.0.1:${PORT}`;
const BIN = process.env.LC_BIN || path.join(__dirname, '..', 'target', 'debug', 'lasercube-control');
const SHOTS = process.argv[2] || '';
const sleep = ms => new Promise(r => setTimeout(r, ms));
let passed = 0, failed = 0;
function check(name, ok, got) {
  if (process.env.LC_VERBOSE) console.log(ok ? 'ok   ' : 'no   ', name);
  if (ok) passed++; else { failed++; console.log(`FAIL  ${name}${got === undefined ? '' : `  (${JSON.stringify(got)})`}`); }
}

(async () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'lc-fx-'));
  const server = spawn(BIN, ['serve', '--port', String(PORT), '--osc-port', String(OSC_PORT), '--media-dir', path.join(dir, 'media')],
    { stdio: 'ignore', env: { ...process.env, RUST_LOG: 'warn', LASERCUBE_INPUTS_FILE: path.join(dir, 'inputs.json') } });
  let browser;
  const udp = dgram.createSocket('udp4');
  try {
    for (let i = 0; i < 100; i++) { try { await fetch(`${BASE}/api/state`); break; } catch (_) { await sleep(100); } }
    browser = await playwright[process.env.LC_BROWSER || 'chromium'].launch();
    const context = await browser.newContext({ viewport: { width: 1440, height: 900 }, deviceScaleFactor: SHOTS ? 2 : 1 });
    const errors = [], posts = [];
    context.on('request', r => {
      const at = r.url().slice(BASE.length);
      if (r.method() === 'POST' && at !== '/api/heartbeat') posts.push([at, r.postData() ? JSON.parse(r.postData()) : null]);
    });
    context.on('page', p => p.on('pageerror', e => errors.push(e.message)));
    const page = await context.newPage();
    page.setDefaultTimeout(5000);
    const api = async (url, body) => (await fetch(BASE + url, body === undefined ? {} : { method: 'POST', headers: { 'Content-Type': 'application/json', Origin: BASE }, body: JSON.stringify(body) })).json();
    const state = () => api('/api/state');
    const until = async f => { let v; for (let i = 0; i < 60; i++) { v = await f(); if (v) return v; await sleep(50); } return v; };
    const out = want => until(async () => (await state()).output_state === want);
    const light = async () => { await api('/api/arm_step', {}); await api('/api/laser_on', {}); return out('laser_on'); };
    const fx = async (id, blind) => { const s = await state(); return ((blind ? s.blind : s).cues.find(c => c.id === id).effects) || []; };
    const kinds = async (id, blind) => (await fx(id, blind)).map(u => u.kind + (u.on === false ? '-' : '')).join(' ');
    const sent = from => posts.slice(from).map(p => p[0]);
    const onlyFx = from => sent(from).every(u => u === '/api/cue_effects');
    // A request that never comes stops the run instead of hanging it.
    const within = p => Promise.race([p, sleep(5000).then(() => { throw new Error('no rack request came'); })]);
    const names = (p = page) => p.locator('.fx-unit .fx-head b').allInnerTexts();
    const shot = async (name, p = page) => { if (SHOTS) await p.screenshot({ path: path.join(SHOTS, `effects-${name}.png`) }); };
    const add = async kind => { await page.click('#fxAdd'); await page.click(`.lc-menu [data-item="fx:${kind}"]`); };
    const dial = (n, key, p = page) => p.locator('.fx-unit').nth(n).locator(`[data-knob="${key}"]`);
    const act = (n, a) => page.locator('.fx-unit').nth(n).locator(`[data-a="${a}"]`);
    const now = async (n, key, p = page) => Number(await dial(n, key, p).getAttribute('aria-valuenow'));
    const grab = async (loc, p = page) => { await loc.scrollIntoViewIfNeeded(); const b = await loc.boundingBox(); const x = b.x + b.width / 2, y = b.y + b.height / 2; await p.mouse.move(x, y); await p.mouse.down(); return [x, y]; };
    // What an effect must never move: the output state, dimmer, zones, masks, geometry, active cue.
    const rest = async () => { const s = await state(); return JSON.stringify([s.output_state, s.safety, s.active_cue, s.op_mode, s.pps]); };
    const scrolls = (p = page) => p.evaluate(() => document.scrollingElement.scrollHeight > innerHeight || document.scrollingElement.scrollWidth > innerWidth);

    await page.goto(BASE);
    await page.waitForSelector('#cue-1');
    await api('/api/cue', { id: 2 });
    await page.click('#tabEffects');
    check('The rack shows the active cue', await until(async () => /^Cue 2 · /.test(await page.innerText('#fxCue'))));
    check('It says there are no effects', await page.isVisible('#fxEmpty'));

    // ---- Each kind, its default, and what the engine then holds.
    let from = posts.length;
    const was = await rest();
    for (const k of ['rotate', 'scale', 'wave', 'mirror', 'colour_cycle']) await add(k);
    check('All five can be added, in order', await until(async () => await kinds(2) === 'rotate scale wave mirror colour_cycle'), await kinds(2));
    const five = await fx(2);
    check('With their defaults', five[0].speed === 0.25 && five[1].min === 0.6 && five[1].max === 1 && five[2].amplitude === 0.05 && five[2].frequency === 2 && five[3].axis === 'x' && five[4].speed === 0.5, five);
    check('Each has its own key', new Set(five.map(u => u.key)).size === 5 && five.every(u => u.key));
    check('The readout gives points and redraws', await until(async () => /^\d+ points · [\d.]+ redraws a second/.test(await page.innerText('#fxRead'))), await page.innerText('#fxRead'));
    await act(3, 'axis-y').click();
    check('The mirror has three choices', await until(async () => (await fx(2))[3].axis === 'y'));
    await act(1, 'on').click();
    check('Off keeps the settings', await until(async () => { const u = (await fx(2))[1]; return u.on === false && u.min === 0.6; }));
    check('Off is shown', await act(1, 'on').innerText() === 'Off' && await act(1, 'on').getAttribute('aria-pressed') === 'false');
    await shot('dark-1440');

    // ---- Order: buttons, then the grip.
    await act(0, 'down').click();
    check('A button moves a unit', await until(async () => await kinds(2) === 'scale- rotate wave mirror colour_cycle'), await kinds(2));
    check('and it keeps its key', (await fx(2))[1].key === five[0].key);
    check('The focus goes with it', await page.evaluate(() => document.activeElement.closest('.fx-unit').querySelector('b').textContent) === 'Rotate');
    await page.click('.pm[data-pm="effects"]'); await page.click('.lc-menu [data-item="fill"]');
    await page.waitForTimeout(100);
    await grab(page.locator('.fx-unit').nth(0).locator('.fx-grip'));
    const third = await page.locator('.fx-unit').nth(2).boundingBox();
    await page.mouse.move(third.x + 20, third.y + third.height / 2 + 10, { steps: 6 });
    await page.mouse.up();
    check('The grip moves a unit', await until(async () => await kinds(2) === 'rotate wave scale- mirror colour_cycle'), await kinds(2));

    // ---- One drag: in order, about 30 a second, ending on the value let go.
    await sleep(1700); // the log folds edits closer together than this
    const rev = (await api('/api/events')).events ? (await api('/api/events')).events.length : null;
    const start = posts.length, t0 = Date.now();
    let [x, y] = await grab(dial(0, 'speed'));
    for (let i = 1; i <= 60; i++) { await page.mouse.move(x, y - i); await sleep(8); }
    const last = await now(0, 'speed');
    await page.mouse.up();
    const took = Date.now() - t0;
    await until(async () => (await fx(2))[0].speed === last);
    const drag = posts.slice(start);
    const speeds = drag.map(p => p[1].effects[0].speed);
    check('The drag turned the knob up', last > 1, last);
    check('The engine ends on the value let go', (await fx(2))[0].speed === last && speeds[speeds.length - 1] === last, [last, speeds.slice(-3)]);
    check('Edits go out in order', speeds.every((v, i) => !i || v >= speeds[i - 1]), speeds);
    check('at no more than about 30 a second', drag.length > 3 && drag.length <= took / 33 + 3, [drag.length, took]);
    if (rev !== null) {
      const lines = (await api('/api/events')).events.slice(rev).filter(e => /effects/.test(e.message));
      check('One drag is one line in the session log', lines.length === 1, lines.map(e => e.message));
    } else check('The session log can be read', false);
    // Shift is fine: the same distance moves it a tenth as far.
    const v0 = await now(0, 'speed');
    [x, y] = await grab(dial(0, 'speed'));
    await page.keyboard.down('Shift');
    await page.mouse.move(x, y - 40, { steps: 5 });
    await page.keyboard.up('Shift');
    await page.mouse.up();
    check('Shift turns it finely', await now(0, 'speed') > v0 && await now(0, 'speed') < v0 + 0.3, [v0, await now(0, 'speed')]);
    await dial(0, 'speed').dblclick();
    check('A double click goes back to the default', await until(async () => (await fx(2))[0].speed === 0.25), await fx(2));
    const before = posts.length;
    await dial(0, 'speed').hover();
    await page.mouse.wheel(0, 240);
    await sleep(150);
    check('The wheel changes nothing', posts.length === before && await now(0, 'speed') === 0.25);

    // ---- Typing, and the full range.
    const type = async (n, i, v) => { await page.locator('.fx-unit').nth(n).locator('.fx-num').nth(i).click(); await page.keyboard.type(v); await page.keyboard.press('Enter'); };
    await type(0, 0, '-7.5');
    check('Typing reaches the full range', await until(async () => (await fx(2))[0].speed === -7.5));
    await type(0, 0, '99');
    check('and stops at the limit', await until(async () => (await fx(2))[0].speed === 10));
    await type(1, 0, '12');
    check('Percent is typed as percent', await until(async () => Math.abs((await fx(2))[1].amplitude - 0.12) < 1e-6));
    await type(2, 0, '120');
    check('Smallest stops at Largest', await until(async () => (await fx(2))[2].min === 1 && (await fx(2))[2].max === 1), await fx(2));

    // ---- Keyboard only, and what a screen reader is told.
    await type(0, 0, '0.25');
    await until(async () => (await fx(2))[0].speed === 0.25);
    await dial(0, 'speed').focus();
    await page.keyboard.press('ArrowUp');
    check('Arrow is a small step', await now(0, 'speed') === 0.3, await now(0, 'speed'));
    await page.keyboard.press('PageDown');
    check('Page Down is a large one', await now(0, 'speed') === -0.2, await now(0, 'speed'));
    const aria = await dial(0, 'speed').evaluate(e => ['role', 'aria-label', 'aria-valuemin', 'aria-valuemax', 'aria-valuetext', 'tabindex'].map(a => e.getAttribute(a)));
    check('A knob is a slider with a name and a value', JSON.stringify(aria) === JSON.stringify(['slider', 'Rotate speed', '-10', '10', '-0.20 turns a second', '0']), aria);
    check('Every button has a name', await page.locator('#panelEffects button').evaluateAll(l => l.every(b => (b.getAttribute('aria-label') || b.textContent).trim())));
    await act(0, 'down').focus();
    await page.keyboard.press('Enter');
    check('Order changes from the keyboard', await until(async () => /^wave rotate/.test(await kinds(2))));
    check('and is spoken', /^Rotate is now 2 of 5$/.test(await page.textContent('#fxSay')), await page.textContent('#fxSay'));
    await page.focus('#fxAdd');
    await page.keyboard.press('Enter');
    await page.keyboard.press('End');
    await page.keyboard.press('Enter');
    check('An effect is added from the keyboard', await until(async () => (await fx(2)).length === 6));
    await act(5, 'remove').focus();
    await page.keyboard.press('Enter');
    check('and removed', await until(async () => (await fx(2)).length === 5));

    // ---- Eight is the limit. Clear and Undo.
    for (let i = 0; i < 3; i++) await add('rotate');
    check('Eight is the most', await until(async () => (await fx(2)).length === 8) && await page.isDisabled('#fxAdd'));
    const full = await kinds(2);
    await page.click('#fxClear');
    check('Clear removes all', await until(async () => (await fx(2)).length === 0) && await page.innerText('#fxClear') === 'Undo');
    await page.click('#fxClear');
    check('Undo brings them back', await until(async () => await kinds(2) === full), await kinds(2));
    check('Undo is gone after that', await page.innerText('#fxClear') === 'Clear');

    // ---- A mirror without room.
    await api('/api/cue_effects', { id: 2, effects: [{ kind: 'mirror' }, { kind: 'mirror', axis: 'y' }, { kind: 'mirror', axis: 'xy' }] });
    await until(async () => (await names()).length === 3);
    const skip = (await state()).effects.skipped;
    check('The unit says when it is not drawn', skip.length > 0 && await until(() => page.locator('.fx-unit').nth(skip[0]).locator('.fx-left').isVisible()), skip);
    await act(0, 'on').click();
    check('and stops when there is room', await until(async () => (await page.locator('.fx-left:visible').count()) === 0));

    check('Nothing but the pad changed so far', await rest() === was && onlyFx(from), [...new Set(sent(from))]);
    await page.click('.pm[data-pm="effects"]'); await page.click('.lc-menu [data-item="back"]');

    // ---- Lit: Space and Esc in the middle of a drag.
    await page.click('#tabEffects');
    await api('/api/cue_effects', { id: 2, effects: [{ kind: 'rotate', speed: 0.1 }] });
    await until(async () => (await names()).join() === 'Rotate');
    for (const key of ['Space', 'Escape']) {
      await light();
      await until(() => page.evaluate(() => document.body.dataset.state === 'laser_on'));
      const lit = await rest();
      [x, y] = await grab(dial(0, 'speed'));
      await page.mouse.move(x, y - 20, { steps: 4 });
      await sleep(80);
      check(`${key}: a drag while lit changes only the effect`, await rest() === lit);
      from = posts.length;
      await page.keyboard.press(key);
      check(`${key} blacks out in the middle of a drag`, await out('armed'));
      await page.mouse.move(x, y - 60, { steps: 8 });
      await page.mouse.up();
      await sleep(150);
      check(`${key}: the rest of the drag does not relight`, (await state()).output_state === 'armed' && sent(from).every(u => u === '/api/blackout' || u === '/api/cue_effects'), sent(from));
    }
    // The number field and a pressed grip give Space up to Blackout too.
    await light();
    await page.locator('.fx-num').first().click();
    await page.keyboard.press('Space');
    check('Space blacks out from the number field', await out('armed'));
    await page.keyboard.press('Escape');
    await api('/api/disarm', {});

    // ---- A late rack answer, from before the light, never takes the lit state off the page.
    await api('/api/arm_step', {});
    await until(() => page.evaluate(() => document.body.dataset.state === 'armed' && !document.getElementById('btnLaserOn').disabled));
    let letGo; const wait = new Promise(r => { letGo = r; }); let caught;
    const got = new Promise(r => { caught = r; });
    await page.route('**/api/cue_effects', async r => { const res = await r.fetch(), body = await res.text(); caught(JSON.parse(body)); await wait; await r.fulfill({ response: res, body }); }, { times: 1 });
    await dial(0, 'speed').focus();
    await page.keyboard.press('ArrowDown');
    check('The held answer says armed', (await within(got)).output_state === 'armed');
    await page.click('#btnLaserOn');
    await until(() => page.evaluate(() => document.body.dataset.state === 'laser_on'));
    await page.evaluate(() => { window.__seen = []; new MutationObserver(() => window.__seen.push(document.body.dataset.state)).observe(document.body, { attributes: true, attributeFilter: ['data-state'] }); });
    letGo();
    await sleep(400);
    check('A late answer leaves the page lit', await page.evaluate(() => document.body.dataset.state === 'laser_on' && !window.__seen.some(s => s !== 'laser_on')), await page.evaluate(() => window.__seen));
    await api('/api/disarm', {});

    // ---- With the zones, a mask, the dimmer and the Geometry turn in use.
    const cfg = (await state()).safety;
    await api('/api/config', { safety: { ...cfg, brightness_cap: 0.2, y_min: 0, keep_out_masks: [{ label: 'M', x_min: -0.2, x_max: 0.2, y_min: 0.1, y_max: 0.6 }], rotation_deg: 30 } });
    await api('/api/cue_effects', { id: 2, effects: [{ kind: 'rotate', speed: 1.3 }, { kind: 'wave', amplitude: 0.25 }, { kind: 'scale', max: 1.25 }, { kind: 'mirror' }] });
    await light();
    const box0 = (await state()).safety;
    check('The turn of the whole output is on with the rack’s Rotate', Math.abs(box0.rotation_deg - 30) < 0.01, box0.rotation_deg);
    let seen = 0, bad = [];
    for (let i = 0; i < 25; i++) {
      for (const p of (await state()).preview || []) {
        const [px, py, r, g, b] = Array.isArray(p) ? p : [p.x, p.y, p.r, p.g, p.b];
        const top = Math.max(r, g, b) / (Math.max(r, g, b) > 1 ? 65535 : 1);
        if (!top) continue;
        seen++;
        if (py < -0.001 || (px > -0.199 && px < 0.199 && py > 0.101 && py < 0.599) || top > 0.205) bad.push([px, py, top]);
      }
      await sleep(20);
    }
    check('Zones, mask and dimmer hold with four effects running', seen > 500 && bad.length === 0, [seen, bad.slice(0, 3)]);
    await api('/api/disarm', {});
    await api('/api/config', { safety: cfg });

    // ---- Follow live, and a pinned pad.
    const osc = id => { const a = `/lasercube/cue/${id}`, pad = s => Buffer.concat([Buffer.from(s), Buffer.alloc(4 - (s.length % 4))]); udp.send(Buffer.concat([pad(a), pad(',')]), OSC_PORT, '127.0.0.1'); };
    osc(6);
    check('Follow live tracks a cue fired over OSC', await until(async () => /^Cue 6 · /.test(await page.innerText('#fxCue'))), await page.innerText('#fxCue'));
    check('with that cue’s own effects', (await names()).length === 0);
    await page.click('#tabShow');
    from = posts.length;
    await page.click('#cue-4', { button: 'right' });
    await page.click('.lc-menu [data-item="effects"]');
    check('Edit effects… opens the rack on that pad', await page.isVisible('#panelEffects') && /^Cue 4 · /.test(await page.innerText('#fxCue')) && await page.getAttribute('#fxFollow', 'aria-pressed') === 'false');
    check('and fires nothing', sent(from).length === 0 && (await state()).active_cue === 6, sent(from));
    osc(3);
    await until(async () => (await state()).active_cue === 3);
    await sleep(200);
    check('A pinned pad stays put', /^Cue 4 · /.test(await page.innerText('#fxCue')));
    await add('wave');
    check('An edit goes to the pinned pad only', await until(async () => await kinds(4) === 'wave') && await kinds(3) === '' && (await state()).active_cue === 3);
    check('It says the cue is not live', /^Not live now/.test(await page.innerText('#fxRead')));
    await page.click('#fxFollow');
    check('Follow live goes back to the active cue', /^Cue 3 · /.test(await page.innerText('#fxCue')));
    // The cue changes while a knob is held: the knob keeps its own cue.
    await add('rotate');
    await until(async () => await kinds(3) === 'rotate');
    [x, y] = await grab(dial(0, 'speed'));
    await page.mouse.move(x, y - 10, { steps: 3 });
    osc(6);
    await until(async () => (await state()).active_cue === 6);
    await page.mouse.move(x, y - 30, { steps: 5 });
    const mid = await now(0, 'speed');
    await page.mouse.up();
    check('A cue change in a drag leaves the edit on its cue', await until(async () => (await fx(3))[0].speed === mid) && await kinds(6) === '', [mid, await fx(3), await fx(6)]);
    check('then the rack follows', await until(async () => /^Cue 6 · /.test(await page.innerText('#fxCue'))));

    // ---- Blind: staged until Apply.
    await api('/api/cue', { id: 3 });
    await until(async () => /^Cue 3 · /.test(await page.innerText('#fxCue')));
    const liveFx = JSON.stringify(await fx(3));
    await api('/api/blind', { action: 'enter' });
    if (!(await state()).blind) check('Blind is on', false);
    await until(async () => /^Blind: staged/.test(await page.innerText('#fxRead')));
    await dial(0, 'speed').focus();
    await page.keyboard.press('PageUp');
    const staged = await now(0, 'speed');
    await add('mirror');
    check('Blind stages the edit', await until(async () => await kinds(3, true) === 'rotate mirror') && (await fx(3, true))[0].speed === staged);
    check('and the live cue is as it was', JSON.stringify(await fx(3)) === liveFx, await fx(3));
    // An edit still on its way when Blind goes off goes nowhere.
    let free; const hold = new Promise(r => { free = r; }); let there; const at = new Promise(r => { there = r; });
    await page.route('**/api/cue_effects', async r => { there(); await hold; await r.continue(); }, { times: 1 });
    await page.keyboard.press('Tab');
    await dial(0, 'speed').focus();
    await page.keyboard.press('PageDown');
    await within(at);
    await api('/api/blind', { action: 'discard' });
    free();
    await sleep(400);
    check('A staged edit that arrives after Blind is dropped', !(await state()).blind && JSON.stringify(await fx(3)) === liveFx, await fx(3));
    check('and the rack shows the live cue again', await until(async () => (await names()).join() === 'Rotate' && await now(0, 'speed') === mid), [await names(), mid]);
    await api('/api/blind', { action: 'enter' });
    await until(async () => /^Blind: staged/.test(await page.innerText('#fxRead')));
    await add('mirror');
    await until(async () => await kinds(3, true) === 'rotate mirror');
    await api('/api/blind', { action: 'apply' });
    check('Apply makes it live', await until(async () => await kinds(3) === 'rotate mirror'), await kinds(3));
    if ((await state()).blind) await api('/api/blind', { action: 'discard' });

    // ---- Its own window.
    await page.click('.pm[data-pm="effects"]');
    const [pop] = await Promise.all([context.waitForEvent('page'), page.click('.lc-menu [data-item="pop"]')]);
    await pop.waitForSelector('.fx-unit');
    await light();
    [x, y] = await grab(dial(0, 'speed', pop), pop);
    await pop.mouse.move(x, y - 15, { steps: 4 });
    await pop.keyboard.press('Space');
    check('Space blacks out in the middle of a drag in its own window', await out('armed'));
    await pop.mouse.up();
    check('No page scroll in its own window', !await scrolls(pop));
    await pop.close();
    await api('/api/disarm', {});
    await until(() => page.isVisible('#tabEffects'));

    // ---- Forge: nothing to change.
    await api('/api/mode', { op_mode: 'burn' });
    if ((await state()).op_mode === 'burn') {
      await until(() => page.evaluate(() => document.body.dataset.op === 'forge'));
      await page.click('#tabEffects');
      check('Forge: effects are for Live', await until(async () => await page.innerText('#fxRead') === 'Effects are for Live') && await page.isDisabled('#fxAdd') && await page.evaluate(() => document.getElementById('fxUnits').inert));
      await api('/api/mode', { op_mode: 'show' });
      await until(() => page.evaluate(() => document.body.dataset.op === 'live'));
    } else check('Forge can be opened', false, (await state()).op_mode);

    // ---- Both themes, three sizes.
    await api('/api/cue_effects', { id: 3, effects: [{ kind: 'rotate', speed: 0.1 }, { kind: 'wave' }, { kind: 'scale', on: false }, { kind: 'mirror' }, { kind: 'colour_cycle' }] });
    await page.click('#tabEffects');
    await until(async () => (await names()).length === 5);
    for (const [w, h] of [[1440, 900], [1920, 1080], [390, 844]]) for (const theme of ['dark', 'light']) {
      await page.setViewportSize({ width: w, height: h });
      await page.evaluate(t => applyTheme(t), theme);
      await sleep(120);
      if (w < 900) await page.click('#tabEffects');
      check(`${w} ${theme}: no page scroll`, !await scrolls());
      const cut = await page.evaluate(() => {
        const p = document.getElementById('panelEffects'), r = p.getBoundingClientRect(), bad = [];
        for (const e of p.querySelectorAll('button, .fx-dial, .fx-lab')) { const b = e.getBoundingClientRect(); if (b.width && (b.right > r.right + 1 || b.left < r.left - 1 || e.scrollWidth > e.clientWidth + 1)) bad.push(e.className || e.textContent); }
        const d = p.querySelector('.fx-dial').getBoundingClientRect();
        if (d.width < 44 || d.height < 44) bad.push('dial');
        return bad;
      });
      check(`${w} ${theme}: nothing is cut off, knobs are 44 px`, cut.length === 0, cut);
      check(`${w} ${theme}: the output bar is whole`, await page.evaluate(() => ['btnArm', 'btnLaserOn', 'btnDisarm', 'btnBlackout'].every(id => { const b = document.getElementById(id), r = b.getBoundingClientRect(), e = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2); return r.bottom <= innerHeight + 0.5 && e && b.contains(e); })));
      await shot(`${theme}-${w}`);
    }

    // ---- A layout kept from before the rack.
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.evaluate(() => { const m = JSON.parse(localStorage.getItem('lc-layout')); m.name = 'Show'; for (const c of m.cols) for (const s of c.stacks) s.tabs = s.tabs.filter(t => t !== 'effects'); localStorage.setItem('lc-layout', JSON.stringify(m)); });
    await page.reload();
    await page.waitForSelector('#cue-1');
    check('A kept built-in layout gets the new tab', await page.isVisible('#tabEffects'));

    const armers = posts.filter(p => ['/api/arm_step', '/api/cue', '/api/config'].includes(p[0]));
    check('The page never armed, fired a cue or changed the settings', armers.length === 0, armers.map(p => p[0]));
    check('No page errors', errors.length === 0, errors);
  } catch (e) {
    failed++;
    console.log(`FAIL  stopped: ${e.message.split('\n')[0]} ${(e.stack.match(/effects_acceptance\.js:\d+/) || [''])[0]}`);
  } finally {
    udp.close();
    if (browser) await browser.close();
    server.kill();
    fs.rmSync(dir, { recursive: true, force: true });
  }
  console.log(`${passed} passed, ${failed} failed`);
  process.exit(failed ? 1 : 0);
})();

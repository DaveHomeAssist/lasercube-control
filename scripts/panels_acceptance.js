#!/usr/bin/env node
// Panels (T269, menu system spec "Panels", S7 to S10), on the simulator: every
// row of the Today and New table, every row of Moving a panel, and the twelve
// rules. It replaces the panel checks (T240 to T242) that were at the end of
// timeline_acceptance.js: each has a namesake here.
//
// Usage: cargo build && node scripts/panels_acceptance.js [screenshot dir]
// Env: LC_PORT (31500), LC_OSC_PORT (31510), LC_BIN, LC_BROWSER (chromium, or
// webkit for the engine family of the Mac app).
const { spawn } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');
const playwright = require('playwright');

const PORT = Number(process.env.LC_PORT || 31500);
const OSC_PORT = Number(process.env.LC_OSC_PORT || 31510);
const BASE = `http://127.0.0.1:${PORT}`;
const BIN = process.env.LC_BIN || path.join(__dirname, '..', 'target', 'debug', 'lasercube-control');
const SHOTS = process.argv[2] || '';
const sleep = ms => new Promise(r => setTimeout(r, ms));
let passed = 0, failed = 0;
function check(name, ok, got) {
  if (ok) passed++; else { failed++; console.log(`FAIL  ${name}${got === undefined ? '' : `  (${JSON.stringify(got)})`}`); }
}

(async () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'lc-panels-'));
  const server = spawn(BIN, ['serve', '--port', String(PORT), '--osc-port', String(OSC_PORT), '--media-dir', path.join(dir, 'media')],
    { stdio: 'ignore', env: { ...process.env, RUST_LOG: 'warn', LASERCUBE_INPUTS_FILE: path.join(dir, 'inputs.json') } });
  let browser;
  try {
    for (let i = 0; i < 100; i++) { try { await fetch(`${BASE}/api/state`); break; } catch (_) { await sleep(100); } }
    browser = await playwright[process.env.LC_BROWSER || 'chromium'].launch();
    const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
    const errors = [], posts = [], beats = [];
    context.on('request', r => {
      if (r.method() !== 'POST') return;
      const at = r.url().slice(BASE.length);
      if (at === '/api/heartbeat') beats.push(r.frame().page()); else posts.push([at, r.frame().page()]);
    });
    const page = await context.newPage();
    page.on('pageerror', e => errors.push(e.message));
    const api = async (url, body) => (await fetch(BASE + url, body === undefined ? {} : { method: 'POST', headers: { 'Content-Type': 'application/json', Origin: BASE }, body: JSON.stringify(body) })).json();
    const state = () => api('/api/state');
    const until = async f => { let v; for (let i = 0; i < 60; i++) { v = await f(); if (v) return v; await sleep(50); } return v; };
    const out = want => until(async () => (await state()).output_state === want);
    const light = async () => { await api('/api/arm_step', {}); await api('/api/laser_on', {}); return out('laser_on'); };
    const shot = async (name, p = page) => { if (SHOTS) await p.screenshot({ path: path.join(SHOTS, `panels-${name}.png`) }); };

    // The layout as drawn: columns of stacks of tab names, "*" for the tab in front.
    const map = (p = page) => p.evaluate(() => [...document.querySelectorAll('#ws > :is(.col, .rack)')].map(c =>
      [...c.querySelectorAll('.stk')].map(k => [...k.querySelectorAll('.strip [data-tab]')].map(t => t.dataset.tab + (t.getAttribute('aria-selected') === 'true' ? '*' : '')).join('+')).join(' / ') + (c.matches('.rack') ? ' | out' : '')));
    const is = async (name, want) => { const got = await map(); check(name, JSON.stringify(got) === JSON.stringify(want), got); };
    const SHOW = ['preview* / timeline*', 'cues*+clips+effects / master* / level*+geometry+zones+color+log | out'];
    const pick = async item => { await page.click('#btnLayout'); await page.click(`.lc-menu [data-item="${item}"]`); };
    const own = async (id, item) => { await page.click(`.pm[data-pm="${id}"]`); await page.click(`.lc-menu [data-item="${item}"]`); };
    const reset = async () => { await pick('use:Show'); await page.click('[data-tab="cues"]'); await page.click('[data-tab="level"]'); };
    const box = (sel, p = page) => p.locator(sel).boundingBox();
    const pn = id => `.stk:has(> .stk-body > .pn[data-panel="${id}"])`;
    // The whole output bar is on screen, nothing lies on it, and nothing scrolls.
    const safe = (p = page) => p.evaluate(() => {
      const bad = [];
      for (const id of ['btnArm', 'btnLaserOn', 'btnDisarm', 'btnBlackout']) {
        const b = document.getElementById(id), r = b.getBoundingClientRect(), e = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2);
        if (r.width < 60 || r.height < 30 || r.left < 0 || r.top < 0 || r.right > innerWidth + 0.5 || r.bottom > innerHeight + 0.5 || !e || !b.contains(e)) bad.push(id);
      }
      const d = document.scrollingElement;
      if (d.scrollHeight > innerHeight || d.scrollWidth > innerWidth) bad.push('page scrolls');
      return bad;
    });
    const isSafe = async (name, p) => { const bad = await safe(p); check(`${name}: output bar whole, no page scroll`, bad.length === 0, bad); };
    const start = async (id, x, y) => {
      const t = await box(`[data-tab="${id}"]`);
      await page.mouse.move(t.x + 20, t.y + t.height / 2);
      await page.mouse.down();
      await page.mouse.move((t.x + 20 + x) / 2, (t.y + y) / 2, { steps: 3 });
      await page.mouse.move(x, y, { steps: 3 });
    };
    const at = async (id, u, v) => { const r = await box(pn(id)); return [r.x + r.width * u, r.y + (v < 0 ? 16 : r.height * v)]; };
    const drag = async (id, x, y) => { await start(id, x, y); const label = await page.evaluate(() => { const z = document.querySelector('.drop-zone'); return z.hidden ? '' : z.textContent; }); await page.mouse.up(); return label; };

    // ---- First run: sizes from the two-panel version carry over.
    await page.addInitScript(() => { if (!sessionStorage.getItem('seeded')) { sessionStorage.setItem('seeded', '1'); localStorage.setItem('lc-rack-w', '460'); localStorage.setItem('lc-deck-h', '300'); localStorage.setItem('lc-deck-open', '1'); } });
    await page.goto(BASE);
    await page.waitForSelector('#cue-1');
    await is('It starts with the Show layout', SHOW);
    check('The old side panel width and timeline height carry over', Math.abs((await box('.rack')).width - 460) < 3 && Math.abs((await box(pn('timeline'))).height - 300) < 3, [(await box('.rack')).width, (await box(pn('timeline'))).height]);
    await isSafe('Show');
    await reset();
    await shot('show');

    // ---- Twelve panels, each reachable.
    await page.click('#btnLayout');
    check('The Layout menu lists the twelve panels', await page.locator('.lc-menu [data-item^="show:"]').count() === 12);
    check('A check marks the ones in the layout', await page.locator('.lc-menu [data-item^="show:"][aria-checked="true"]').count() === 11);
    await shot('menu');
    await page.keyboard.press('Tab');
    check('Tab closes a menu', await page.locator('.lc-menu').count() === 0);

    // ---- Resizing: every column, every panel, keys, double-click, limits.
    const near = (a, b) => Math.abs(a - b) <= 2;
    const pull = async (sel, dx, dy) => { const b = await box(sel), x = b.x + b.width / 2, y = b.y + b.height / 2; await page.mouse.move(x, y); await page.mouse.down(); await page.mouse.move(x + dx / 2, y + dy / 2); await page.mouse.move(x + dx, y + dy); await page.mouse.up(); };
    const V = '#ws > .bar-v', H = '#ws > .col > .bar-h';
    let a = (await box('.rack')).width;
    await pull(V, -160, 0);
    let b = (await box('.rack')).width;
    check('Dragging the edge widens the side panel', near(b, a + 160), [a, b]);
    const h0 = (await box(pn('timeline'))).height;
    await pull(H, 0, -80);
    const h1 = (await box(pn('timeline'))).height;
    check('Dragging the top edge makes the timeline taller', near(h1, h0 + 80), [h0, h1]);
    const m0 = (await box(pn('master'))).height, c0 = (await box(pn('cues'))).height, t0 = (await box(pn('level'))).height;
    await pull('.stacks > .bar-h >> nth=0', 0, 40);
    check('A panel inside a column resizes, and only its neighbor changes', near((await box(pn('cues'))).height, c0 + 40) && near((await box(pn('master'))).height, m0 - 40) && near((await box(pn('level'))).height, t0), [c0, m0, t0]);
    await page.reload();
    await page.waitForSelector('#cue-1');
    check('Both sizes survive a reload', near((await box('.rack')).width, b) && near((await box(pn('timeline'))).height, h1), [(await box('.rack')).width, b]);
    await page.focus(V);
    await page.keyboard.press('ArrowLeft');
    check('Arrow keys resize the side panel', near((await box('.rack')).width, b + 16));
    await page.keyboard.press('Shift+ArrowRight');
    check('Shift makes a bigger step', near((await box('.rack')).width, b - 48));
    await pull(V, -2000, 0);
    check('A column keeps its smallest width', near((await box('#ws > .col')).width, 210), (await box('#ws > .col')).width);
    await isSafe('Side panel at its widest');
    await pull(V, 2000, 0);
    check('The output column keeps 330 px', near((await box('.rack')).width, 330), (await box('.rack')).width);
    await pull(H, 0, 2000);
    check('A panel keeps 72 px', near((await box(pn('timeline'))).height, 72), (await box(pn('timeline'))).height);
    await isSafe('Smallest sizes');
    await page.dblclick(H);
    check('Double-click evens two panels out', near((await box(pn('timeline'))).height, (await box(pn('preview'))).height));
    await page.dblclick(V);
    check('Double-click evens two columns out', near((await box('.rack')).width, (await box('#ws > .col')).width));
    await reset();

    // ---- Moving a panel: every drop place, with its words.
    let said = await drag('clips', ...await at('preview', 0.5, 0.5));
    await is('Middle of a panel: joins it as a tab', ['preview+clips* / timeline*', 'cues*+effects / master* / level*+geometry+zones+color+log | out']);
    check('It says so first', said === 'Add as a tab', said);
    await pick('undo');
    await is('Undo puts it back', SHOW);
    await drag('clips', ...await at('timeline', 0.5, -1));
    await is('A tab strip: joins it as a tab', ['preview* / timeline+clips*', 'cues*+effects / master* / level*+geometry+zones+color+log | out']);
    await reset();
    said = await drag('geometry', ...await at('preview', 0.5, 0.2));
    await is('Top third: its own panel above', ['geometry* / preview* / timeline*', 'cues*+clips+effects / master* / level*+zones+color+log | out']);
    check('It says so first', said === 'Place above', said);
    await reset();
    said = await drag('geometry', ...await at('preview', 0.5, 0.85));
    await is('Bottom third: its own panel below', ['preview* / geometry* / timeline*', 'cues*+clips+effects / master* / level*+zones+color+log | out']);
    check('It says so first', said === 'Place below', said);
    await reset();
    said = await drag('clips', ...await at('preview', 0.05, 0.5));
    await is('Left edge: a new column', ['clips*', 'preview* / timeline*', 'cues*+effects / master* / level*+geometry+zones+color+log | out']);
    check('It says so first', said === 'New column', said);
    await isSafe('Three columns');
    await drag('zones', ...await at('cues', 0.97, 0.5));
    await is('Right edge of the output column: the bar can sit in the middle', ['clips*', 'preview* / timeline*', 'cues*+effects / master* / level*+geometry+color+log | out', 'zones*']);
    await isSafe('Output bar in the middle');
    await shot('four-columns');
    await reset();
    const bar = await box('#btnBlackout');
    await drag('clips', bar.x + 50, bar.y + 30);
    await is('On the output bar: nothing happens', SHOW);
    await page.click('[data-tab="clips"]');
    await is('A click on a tab brings it to the front', [SHOW[0], SHOW[1].replace('cues*+clips+effects', 'cues+clips*+effects')]);
    await page.focus('[data-tab="clips"]');
    await page.keyboard.press('ArrowLeft');
    await is('Arrow keys move between tabs', SHOW);

    // ---- The panel menu: the same without a drag.
    await own('cues', 'down');
    await is('Move down', [SHOW[0], 'clips*+effects / cues* / master* / level*+geometry+zones+color+log | out']);
    await own('cues', 'up');
    await is('Move up', [SHOW[0], 'cues* / clips*+effects / master* / level*+geometry+zones+color+log | out']);
    await own('cues', 'left');
    await is('Move left', ['preview* / timeline* / cues*', 'clips*+effects / master* / level*+geometry+zones+color+log | out']);
    await own('cues', 'right');
    await is('Move right', [SHOW[0], 'clips*+effects / master* / level*+geometry+zones+color+log / cues* | out']);
    await reset();
    await own('preview', 'fill');
    await is('Fill the workspace', ['preview*', SHOW[1]]);
    await isSafe('One panel fills it');
    await own('preview', 'back');
    await is('Back to layout', SHOW);
    await own('timeline', 'hide');
    await is('Hide', ['preview*', SHOW[1]]);
    await pick('show:timeline');
    await is('The Layout menu brings it back', ['preview*', 'cues*+clips+effects / master* / level+geometry+zones+color+log+timeline* | out']);

    // ---- Layouts: four built in, any number saved.
    for (const n of ['Program', 'Big preview', 'Inputs watch', 'Show']) {
      await pick(`use:${n}`);
      await isSafe(`Layout ${n}`);
      await shot(n.toLowerCase().replace(' ', '-'));
    }
    await pick('use:Big preview');
    await pick('save');
    await pick('use:Program');
    await pick('save');
    await pick('use:My layout 1');
    await is('A saved layout comes back', ['preview*', 'cues*+clips+effects+timeline / master* | out']);
    await page.reload();
    await page.waitForSelector('#cue-1');
    await page.click('#btnLayout');
    check('Saved layouts survive a reload', await page.locator('.lc-menu [data-item^="use:My layout"]').count() === 2 && await page.getAttribute('[data-item="use:My layout 1"]', 'aria-checked') === 'true');
    await page.click('[data-item="delete"]');
    await page.click('#btnLayout');
    check('A saved layout can be deleted, a built in one cannot', await page.locator('.lc-menu [data-item^="use:"]').count() === 5 && await page.locator('[data-item="delete"]').count() === 0);
    await page.keyboard.press('Tab');
    await page.evaluate(() => localStorage.setItem('lc-layout', '{"cols":[{"stacks":[{"tabs":["preview","gone"]}]}]}'));
    await page.reload();
    await page.waitForSelector('#cue-1');
    await is('A layout that does not load falls back to Show', SHOW);

    // ---- Lock: stops drags and resizing, and nothing else.
    await pick('lock');
    await drag('clips', ...await at('preview', 0.5, 0.5));
    const w = (await box('.rack')).width;
    await page.mouse.move(1036, 450); await page.mouse.down(); await page.mouse.move(800, 450); await page.mouse.up();
    await page.click('[data-tab="cues"]');
    await is('Locked: a drag does nothing', SHOW);
    check('Locked: the size stays', near((await box('.rack')).width, w));
    check('Locked: Arm still arms', (await page.click('#btnArm'), await out('armed')));
    await page.click('#btnDisarm');
    await out('disarmed');
    await pick('lock');

    // ---- Blackout in the middle of a drag, a resize and a menu.
    for (const key of ['Space', 'Escape']) {
      await light();
      await start('clips', ...await at('preview', 0.5, 0.5));
      await page.keyboard.press(key);
      check(`${key} during a drag is Blackout`, await out('armed'));
      check(`${key} during a drag: the drag ${key === 'Space' ? 'goes on' : 'is dropped'}`, await page.locator('.drop-ghost').isVisible() === (key === 'Space'));
      await page.mouse.up();
      if (key === 'Space') await pick('undo'); else await is('Esc leaves the layout as it was', SHOW);
      await light();
      const v = await box(V);
      await page.mouse.move(v.x + 3, 450); await page.mouse.down(); await page.mouse.move(v.x - 60, 450);
      await page.keyboard.press(key);
      check(`${key} during a resize is Blackout`, await out('armed'));
      await page.mouse.up();
      await reset();
      await light();
      await page.click('#btnLayout');
      await page.keyboard.press(key);
      check(`${key} with a menu open is Blackout`, await out('armed'));
      check(`${key}: the menu ${key === 'Space' ? 'chose nothing' : 'closes'}`, key === 'Space' ? JSON.stringify(await map()) === JSON.stringify(SHOW) : await page.locator('.lc-menu').count() === 0);
      if (key === 'Space') await page.keyboard.press('Tab');
    }
    await api('/api/disarm', {});

    // ---- A menu never covers the output bar.
    await page.setViewportSize({ width: 1000, height: 640 });
    for (const id of ['master', 'level']) {
      await page.click(`.pm[data-pm="${id}"]`);
      await isSafe(`Menu of ${id} in a small window`);
      await page.keyboard.press('Tab');
    }
    await page.click('#btnLayout');
    await isSafe('Layout menu in a small window');
    await page.keyboard.press('Tab');
    await pick('use:Program');
    await isSafe('Three columns at 1000 x 640');
    await page.setViewportSize({ width: 1440, height: 900 });
    await reset();

    // ---- Hiding turns nothing off, and says why the output is dark.
    await pick('use:Inputs watch');
    await api('/api/inputs', { input: 'dmx', enabled: true, network: '127.0.0.1' });
    await until(async () => /Waiting/.test(await page.innerText('#panelInputs')));
    check('The Inputs panel shows each state', /Listening/.test(await page.innerText('[data-in="osc"]')) && /Waiting for signal/.test(await page.innerText('[data-in="dmx"]')) && /Off/.test(await page.innerText('[data-in="midi"]')));
    await own('inputs', 'hide');
    check('Hiding Inputs leaves DMX running', (await state()).inputs.dmx.enabled);
    await own('master', 'hide');
    await light();
    check('Master hidden: the preview still says why it is dark', await page.waitForSelector('#darkWhy:visible', { timeout: 3000 }).then(() => true, () => false) && /Waiting for DMX/.test(await page.innerText('#darkWhy')));
    await api('/api/disarm', {});
    await api('/api/inputs', { input: 'dmx', enabled: false });
    await reset();

    // ---- Forge: the Cues tab becomes the job and comes to the front.
    await page.click('[data-tab="clips"]');
    await page.click('#modeForge');
    await page.waitForSelector('#burnGate');
    check('Choosing Forge shows Forge job', await until(async () => await page.isVisible('#btnBurnStop')) && await page.innerText('#tabShow') === 'Forge job');
    await is('The timeline steps aside in Forge', ['preview*', SHOW[1]]);
    await page.click('[data-tab="clips"]');
    await sleep(250);
    check('A tab does not change the mode', (await state()).op_mode === 'burn' && await page.isVisible('#panelClips'));
    await page.click('#modeLive');
    await until(async () => (await state()).op_mode === 'show' && await page.isVisible('#cueGrid'));
    await is('Live puts the cues and the timeline back', SHOW);
    await own('cues', 'hide');
    await page.click('#modeForge');
    check('A hidden Cues panel comes back for Forge', await until(() => page.isVisible('#btnBurnStop')));
    await page.click('#modeLive');
    await until(async () => (await state()).op_mode === 'show');
    await reset();

    // ---- Browse covers the preview. Cues and Clips come to the bar's column for the job.
    await drag('cues', ...await at('preview', 0.05, 0.5));
    await page.setInputFiles('#clipFiles', [{ name: 'square.svg', mimeType: 'image/svg+xml', buffer: Buffer.from('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 9 9"><path d="M1 1h7v7h-7z" fill="none" stroke="#0f0"/></svg>') }]);
    await page.waitForSelector('.media-row', { state: 'attached' });
    await page.click('[data-tab="clips"]');
    const before = await map();
    await page.click('#btnMediaBrowse');
    await isSafe('Browse open');
    await page.click('.media-row');
    await page.click('#btnMediaAssign');
    check('Assign brings the pads within reach', await until(() => page.evaluate(() => { const r = document.getElementById('cue-5').getBoundingClientRect(), e = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2); return !!e && !!e.closest('#cue-5'); })));
    await page.click('#cue-5');
    await until(async () => (await state()).cues.find(c => c.id === 5).name === 'square');
    await page.click('#mbClose');
    await sleep(100);
    check('Closing Browse puts the panels back', JSON.stringify(await map()) === JSON.stringify(before), await map());
    await reset();

    // ---- Own windows. The output bar never leaves the main window.
    const popped = async f => { const [p] = await Promise.all([page.waitForEvent('popup'), f()]); p.on('pageerror', e => errors.push(e.message)); await p.waitForLoadState(); await p.waitForSelector('.pn:visible'); return p; };
    const CONTENT = { preview: '#scope', timeline: '#tlGo', cues: '#cueGrid .cue', clips: '#mediaList', master: '#dimmer', level: '#pps', geometry: '#posPad', zones: '#ymin', color: '#cbGrid, .cb-grid', inputs: '#panelInputs button', log: '#logList' };
    await pick('show:inputs');
    for (const id of Object.keys(CONTENT)) {
      await page.click(`[data-tab="${id}"]`);
      const p = await popped(() => own(id, 'pop'));
      const inside = await p.waitForSelector(CONTENT[id], { timeout: 3000 }).then(() => true, () => false);
      const bare = !(await p.isVisible('#btnBlackout')) && !(await p.isVisible('#btnArm'));
      const gone = await until(async () => !JSON.stringify(await map()).includes(id));
      const ok = (await safe()).length === 0;
      if (id === 'master' || id === 'preview') await shot(`own-${id}`, p);
      await Promise.all([p.waitForEvent('close'), p.click('.dock-back').catch(() => {})]);
      const back = await until(async () => JSON.stringify(await map()).includes(id));
      check(`${id} pops out, has no output bar, and docks where it was`, inside && bare && gone && ok && !!back, { inside, bare, gone, ok, back: !!back });
    }
    await reset();
    const r0 = await box(pn('preview'));
    await page.setViewportSize({ width: 1440, height: 900 });
    const cues = await popped(async () => { await start('cues', r0.x + 300, 20); await page.mouse.up(); });
    check('Dropping a tab outside the workspace pops it out', await cues.isVisible('#cueGrid .cue') && !(await page.isVisible('#cueGrid')));
    const tl = await popped(() => own('timeline', 'pop'));
    await isSafe('Two panels out');
    await cues.locator('#cue-2').click();
    check('A cue picked in the popped-out panel fires', await until(async () => (await state()).active_cue === 2));
    const geo = (await page.click('[data-tab="geometry"]'), await popped(() => own('geometry', 'pop')));
    await geo.locator('#ksEdit').evaluate(e => e.click());
    check('Keystone toggle in its own window drives the main preview', await until(() => page.evaluate(() => document.getElementById('ksEdit').checked)));
    await geo.locator('#ksEdit').evaluate(e => e.click());
    await geo.close();
    for (const [p, key] of [[tl, 'Space'], [cues, 'Escape']]) {
      await light();
      await p.bringToFront();
      await p.keyboard.press(key);
      check(`${key} blacks out from a popped-out window`, await out('armed') && posts.some(([u, w]) => u === '/api/blackout' && w === p));
    }
    await api('/api/disarm', {});
    check('Popped-out windows never send the heartbeat', beats.includes(page) && !beats.includes(cues) && !beats.includes(tl));
    await tl.click('#tlAdd');
    await tl.click('.dock-back');
    await sleep(300);
    check('Unsaved entries stop the timeline from docking', !tl.isClosed() && /Save or revert/.test(await tl.textContent('#tlNote')));
    await tl.click('#tlRevert');
    await page.reload();
    await page.waitForSelector('#cueGrid', { state: 'attached' });
    check('After a reload the main window finds panels that are out', await until(async () => { const m = JSON.stringify(await map()); return !m.includes('cues') && !m.includes('timeline'); }));
    await isSafe('After a reload with two out');
    await Promise.all([tl.waitForEvent('close'), pick('use:Show')]);
    check('Choosing a layout docks them', await until(async () => JSON.stringify(await map()) === JSON.stringify(SHOW)), await map());
    await page.click('#tlAdd').catch(async () => { await page.click('#deckToggle'); await page.click('#tlAdd'); });
    await page.click('.pm[data-pm="timeline"]');
    await page.click('[data-item="pop"]');
    await sleep(200);
    await is('Unsaved entries stop the timeline from popping out', SHOW);
    await page.click('#tlRevert');

    // ---- Collapse, and the empty timeline.
    if (await page.innerText('#deckToggle') === 'Expand') await page.click('#deckToggle');
    await page.click('#deckToggle');
    check('Collapse keeps the transport and hides the strip', await page.isVisible('#tlGo') && !(await page.isVisible('#tlStrip')) && (await box(pn('timeline'))).height < 120);
    await page.click('#deckToggle');

    // ---- Below 900 px: fixed tabs, and the layout waits.
    await pick('use:Program');
    const wide = await map();
    await page.setViewportSize({ width: 390, height: 844 });
    await sleep(150);
    check('Phone: fixed tabs', await page.isVisible('.rack .tabs #tabClips') && !(await page.isVisible('#ws')) && !(await page.isVisible('#btnLayout')));
    await isSafe('Phone');
    await page.click('#tabTimeline');
    check('Phone: Timeline is a tab', await page.isVisible('.rack-pane #tlStrip'));
    await page.click('#dockTabGeometry');
    check('Phone: a filter tab takes the cue area', await page.isVisible('#posPad') && !(await page.isVisible('#tlStrip')));
    await page.click('#dockTabGeometry');
    await shot('phone');
    await page.setViewportSize({ width: 1440, height: 900 });
    await sleep(150);
    check('Wide again: the layout is as it was left', JSON.stringify(await map()) === JSON.stringify(wide), await map());

    const s = await state();
    check('Arranging panels never armed anything or changed the mode', s.output_state === 'disarmed' && s.op_mode === 'show', [s.output_state, s.op_mode]);
    const moved = posts.length;
    await reset();
    await drag('clips', ...await at('preview', 0.5, 0.5));
    await pick('undo');
    await pull(V, -50, 0);
    check('Arranging panels sends nothing to the engine', posts.length === moved, posts.slice(moved).map(p => p[0]));
    check('No page errors', errors.length === 0, errors);
  } catch (e) {
    failed++;
    console.log(`FAIL  stopped: ${e.message.split('\n')[0]} ${(e.stack.match(/panels_acceptance\.js:\d+/) || [''])[0]}`);
  } finally {
    if (browser) await browser.close();
    server.kill();
    fs.rmSync(dir, { recursive: true, force: true });
  }
  console.log(`${passed} passed, ${failed} failed`);
  process.exit(failed ? 1 : 0);
})();

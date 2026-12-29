#!/usr/bin/env node
// UX audit findings 10 to 30 (12-23), checked in a real browser on the
// simulator: meters, clip list, small windows, touch sizes, wording, taking a
// reset back, landmarks, tab roles, the skip link, the dimmer's ease and the wheel.
//
// Usage: cargo build && node scripts/audit_rest_acceptance.js [screenshot dir]
// Starts the engine on spare ports (never --allow-usb).
// Env: LC_AUDIT_REST_PORT (28857), LC_AUDIT_REST_OSC_PORT (29857), LC_BIN,
// LC_BROWSER (chromium, or webkit for the engine family of the Mac app).

const { spawn } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');
const playwright = require('playwright');

const PORT = Number(process.env.LC_AUDIT_REST_PORT || 28857);
const OSC_PORT = Number(process.env.LC_AUDIT_REST_OSC_PORT || 29857);
const BASE = `http://127.0.0.1:${PORT}`;
const BIN = process.env.LC_BIN || path.join(__dirname, '..', 'target', 'debug', 'lasercube-control');
const BROWSER = process.env.LC_BROWSER || 'chromium';
const SHOTS = process.argv[2] || '';
const sleep = ms => new Promise(r => setTimeout(r, ms));

let failed = 0, passed = 0;
function check(name, ok, detail = '') {
  ok ? passed++ : failed++;
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail !== '' ? '  (' + detail + ')' : ''}`);
}

(async () => {
  const mediaDir = fs.mkdtempSync(path.join(os.tmpdir(), 'lc-audit-rest-'));
  const server = spawn(BIN, ['serve', '--port', String(PORT), '--osc-port', String(OSC_PORT), '--media-dir', mediaDir], { stdio: 'ignore', env: { ...process.env, RUST_LOG: 'warn' } });
  let browser;
  try {
    for (let i = 0; i < 100; i++) { try { await fetch(`${BASE}/api/state`); break; } catch { await sleep(100); } }
    browser = await playwright[BROWSER].launch();
    const engine = async (url, body) => (await fetch(BASE + url, body === undefined ? {} : { method: 'POST', headers: { 'Content-Type': 'application/json', Origin: BASE }, body: JSON.stringify(body) })).json();
    const errors = [];
    const open = async (width, height, touch) => {
      const ctx = await browser.newContext({ viewport: { width, height }, ...(touch ? { hasTouch: true, isMobile: true } : {}) });
      const page = await ctx.newPage();
      page.on('pageerror', e => errors.push(`${width}x${height}: ${e.message}`));
      await page.goto(BASE);
      await page.waitForSelector('#cue-1');
      await sleep(400);
      if (SHOTS) await page.screenshot({ path: path.join(SHOTS, `rest-${width}x${height}.png`) });
      return page;
    };
    const safety = async (want, ms = 2500) => {
      const t = Date.now();
      let s;
      do { s = (await engine('/api/state')).safety; if (want(s)) return true; await sleep(40); } while (Date.now() - t < ms);
      return false;
    };

    const page = await open(1440, 900);
    const text = id => page.evaluate(id => document.getElementById(id).textContent.trim(), id);

    // ---- 11: the meters show the simulated output ----
    const meters = () => page.evaluate(() => ['ledRv', 'ledGv', 'ledBv'].map(id => Number(document.getElementById(id).textContent)));
    check('Meters read 0 while dark', (await meters()).every(v => v === 0));
    await engine('/api/arm_step', {});
    await engine('/api/laser_on', {});
    const moved = await page.waitForFunction(() => ['ledRv', 'ledGv', 'ledBv'].every(id => Number(document.getElementById(id).textContent) > 0), null, { timeout: 4000 }).then(() => true, () => false);
    check('Meters follow the simulated output', moved, (await meters()).join(', '));
    check('The meters say the output is simulated', /simulated/.test(await page.evaluate(() => document.querySelector('#monitorCard .mon-side').title)));

    // ---- 16: a question does not borrow the Armed color ----
    await page.click('#modeForge');
    await page.waitForSelector('#askDlg[open] .go');
    const ask = await page.evaluate(() => {
      const b = document.querySelector('#askDlg .go'), c = getComputedStyle(b), d = document.createElement('i');
      d.style.color = 'var(--av-warning)';
      document.body.append(d);
      const amber = getComputedStyle(d).color;
      d.remove();
      return { h: b.offsetHeight, amber, bg: c.backgroundColor, body: document.getElementById('askBody').textContent };
    });
    check('Question buttons are 44 px and not the Armed color', ask.h >= 44 && ask.bg !== ask.amber, JSON.stringify(ask));
    await page.click('#askDlg [data-v="stay"]');
    await engine('/api/disarm', {});
    await page.waitForFunction(() => document.body.dataset.state === 'disarmed');
    check('Meters fall to 0 when the laser is off', await page.waitForFunction(() => document.getElementById('ledRv').textContent === '0', null, { timeout: 3000 }).then(() => true, () => false));

    // ---- 20: a reset can be taken back ----
    await page.click('#dockTabGeometry');
    await page.fill('#geoScaleX', '70');
    await page.keyboard.press('Tab');
    await page.fill('#geoOffX', '0.2');
    await page.keyboard.press('Tab');
    check('Setup: a trimmed picture', await safety(s => Math.abs(s.scale_x - 0.7) < 0.001 && Math.abs(s.offset_x - 0.2) < 0.001));
    await page.click('#btnGeoReset');
    check('Reset geometry resets', await safety(s => s.scale_x === 1 && s.offset_x === 0));
    await sleep(500);
    check('Its button then offers Undo', await text('btnGeoReset') === 'Undo reset', await text('btnGeoReset'));
    await page.click('[data-menu="output"]');
    check('So does the Output menu', /Undo geometry reset/.test(await page.textContent('.lc-menu')));
    await page.click('[data-item="geo-reset"]');
    check('Undo puts size and position back', await safety(s => Math.abs(s.scale_x - 0.7) < 0.001 && Math.abs(s.offset_x - 0.2) < 0.001));
    check('Then it is Reset again', await text('btnGeoReset') === 'Reset geometry');
    await page.dblclick('#btnGeoReset');
    check('A double click resets once', await safety(s => s.scale_x === 1) && (await sleep(400), await safety(s => s.scale_x === 1, 1)));
    await page.fill('#geoOffX', '0.1');
    await page.keyboard.press('Tab');
    await safety(s => Math.abs(s.offset_x - 0.1) < 0.001);
    check('A new change ends the offer', await text('btnGeoReset') === 'Reset geometry');
    await page.click('#btnGeoReset');
    const ks = { bl: [-0.9, -1], br: [1, -1], tr: [1, 1], tl: [-1, 1] };
    const now = await engine('/api/state');
    await engine('/api/config', { safety: { ...now.safety, keystone: ks } });
    await page.waitForFunction(() => state.safety.keystone);
    await page.click('#btnKsReset');
    check('Reset keystone resets', await safety(s => !s.keystone));
    await sleep(500);
    await page.click('#btnKsReset');
    check('And Undo brings the corners back', await safety(s => s.keystone && Math.abs(s.keystone.bl[0] + 0.9) < 0.001));
    await page.click('#btnKsReset');
    await safety(s => !s.keystone);
    await page.click('#dockTabColor');
    await page.fill('#cbRMax', '60');
    await page.keyboard.press('Tab');
    await safety(s => Math.abs(s.color_balance.r.max - 0.6) < 0.001);
    await page.click('#btnCbReset');
    await safety(s => s.color_balance.r.max === 1);
    await sleep(500);
    await page.click('#btnCbReset');
    check('Reset color balance can be undone', await safety(s => Math.abs(s.color_balance.r.max - 0.6) < 0.001));
    await page.click('#btnCbReset');

    // ---- 19: the dimmer eases to a far level; the wheel changes no control ----
    const cap = async () => Math.round((await engine('/api/state')).safety.brightness_cap * 100);
    const track = async at => { const b = await (await page.$('#dimmer')).boundingBox(); return [b.x + 6 + (b.width - 12) * at, b.y + b.height / 2]; };
    // Every level the page sends, with its time.
    await page.evaluate(() => {
      window.sentDim = [];
      const real = window.fetch;
      window.fetch = (u, o) => { if (u === '/api/config') sentDim.push([performance.now(), JSON.parse(o.body).safety.brightness_cap * 100]); return real(u, o); };
    });
    const sent = () => page.evaluate(() => sentDim.splice(0));
    const settled = async want => { const t = Date.now(); while (Date.now() - t < 3000) { if (Math.abs(await cap() - want) <= 3) return true; await sleep(40); } return false; };
    await engine('/api/arm_step', {});
    await engine('/api/laser_on', {});
    await page.waitForFunction(() => document.body.dataset.state === 'laser_on');
    await page.mouse.click(...await track(0.9));
    const up = await settled(90);
    let steps = await sent();
    const jump = l => Math.max(...l.map((s, i) => Math.abs(s[1] - (i ? l[i - 1][1] : 10))));
    check('A far click on the dimmer eases up', up && steps.length >= 4 && steps[0][1] < 40 && steps.every((s, i) => !i || s[1] >= steps[i - 1][1] - 0.01) && jump(steps) < 45, steps.map(s => Math.round(s[1])).join(' '));
    check('It gets there in about half a second', steps[steps.length - 1][0] - steps[0][0] < 1200, `${Math.round(steps[steps.length - 1][0] - steps[0][0])} ms`);
    await page.mouse.click(...await track(0.2));
    check('And eases down', await settled(20) && (steps = await sent()).length >= 4, steps.map(s => Math.round(s[1])).join(' '));
    // settled() is true from 3 away, with the ease still running. A drag that
    // starts then goes on easing, so let it finish.
    await page.waitForFunction(() => glide === null);
    await sleep(100);
    const from = await cap();
    await page.mouse.move(...await track(from / 100));
    await page.mouse.down();
    await page.mouse.move(...await track((from + 2) / 100));
    await page.mouse.move(...await track(0.6), { steps: 12 });
    const held = await settled(60);
    await page.mouse.up();
    check('A drag still moves it directly', held && await page.evaluate(() => glide === null), String(await cap()));
    await sent();
    await page.mouse.click(...await track(0.1));
    await settled(10);
    await page.mouse.click(...await track(0.95));
    await page.waitForFunction(() => glide && glide.level > 15, null, { polling: 5 });
    await page.keyboard.press('Space');
    await page.waitForFunction(() => state.output_state === 'armed' && !glide);
    await sleep(700);
    const after = await cap();
    check('Blackout ends the climb where it is', after < 90 && (await engine('/api/state')).output_state === 'armed', `${after}%`);
    await engine('/api/disarm', {});
    await page.waitForFunction(() => document.body.dataset.state === 'disarmed');
    await page.focus('#dimmer');
    await page.keyboard.press('Home');
    await settled(0);
    await sent();
    await page.keyboard.press('End');
    check('End on the keyboard eases too', await settled(100) && (await sent()).length >= 4);
    await page.waitForFunction(() => glide === null);
    await page.keyboard.press('ArrowLeft');
    check('An arrow key steps at once', await settled(99) && await page.evaluate(() => glide === null));
    await page.mouse.click(...await track(0.1));
    await settled(10);

    const wheel = async (tab, id, focus, step = -60) => {
      if (tab) await page.click(`#dockTab${tab}`);
      if (focus) await page.focus(`#${id}`);
      const b = await (await page.$(`#${id}`)).boundingBox(), was = await page.inputValue(`#${id}`);
      await page.mouse.move(b.x + b.width / 2, b.y + b.height / 2);
      for (let i = 0; i < 4; i++) { await page.mouse.wheel(0, step); await sleep(30); }
      for (let i = 0; i < 4; i++) { await page.mouse.wheel(0, -step / 2); await sleep(30); }
      await sleep(150);
      return await page.inputValue(`#${id}`) === was ? '' : `${id} ${was} to ${await page.inputValue(`#${id}`)}`;
    };
    const turned = [];
    for (const focus of [false, true]) for (const [tab, id] of [['', 'dimmer'], ['Level', 'pps'], ['Geometry', 'geoSize'], ['', 'geoOffX'], ['', 'geoScaleX'], ['Zones', 'ymin'], ['Color', 'cbRMax'], ['', 'tlLen']]) turned.push(await wheel(tab, id, focus));
    check('The wheel changes no slider or number, focused or not', !turned.some(Boolean), turned.filter(Boolean).join(', '));
    await page.click('#dockTabGeometry');
    await page.focus('#geoOffX');
    const scrolls = await page.evaluate(() => { const p = document.getElementById('pn-geometry'); p.scrollTop = 0; return p.scrollHeight - p.clientHeight; });
    const g = await (await page.$('#geoSize')).boundingBox();
    await page.mouse.move(g.x + g.width / 2, g.y + g.height / 2);
    await page.mouse.wheel(0, 60);
    await sleep(200);
    check('Over a slider the wheel scrolls its panel', scrolls > 10 && await page.evaluate(() => document.getElementById('pn-geometry').scrollTop) > 0, `${scrolls} px to scroll`);

    // ---- 14: the clip list ----
    await page.click('#tabClips');
    await page.waitForSelector('.media-row');
    const clips = () => page.evaluate(() => {
      const l = document.getElementById('mediaList').getBoundingClientRect(), i = document.getElementById('mediaSearch').getBoundingClientRect();
      return { rows: [...document.querySelectorAll('.media-row')].filter(r => { const b = r.getBoundingClientRect(); return b.top >= l.top - 1 && b.bottom <= l.bottom + 1; }).length, search: Math.round(i.width) };
    });
    const c = await clips();
    check('At least four clips show at 1440 x 900', c.rows >= 4, JSON.stringify(c));
    await page.click('#mediaSearch');
    await page.keyboard.type('tun');
    check('Search opens to a readable width', (await clips()).search >= 150, JSON.stringify(await clips()));
    await page.fill('#mediaSearch', '');
    await page.click('#btnMediaAdd');
    check('SVG framing is with the imports', await page.isVisible('[data-pick="clipFraming"]'));
    await page.click('[data-pick="clipFraming"]');
    await page.click('.pick-opt[data-v="viewbox"]');
    check('Choosing it keeps the menu open', await page.inputValue('#clipFraming') === 'viewbox' && await page.isVisible('#mediaAdd'));
    await page.click('#btnMediaAdd');
    await page.click('#tabShow');

    // ---- 24: one spelling, one name for each state ----
    const words = await page.evaluate(() => {
      const bad = [], w = document.createTreeWalker(document.querySelector('.shell'), NodeFilter.SHOW_TEXT);
      while (w.nextNode()) { const t = w.currentNode, p = t.parentElement; if (!p.closest('script, style, #logList') && (/colour/i.test(t.data) || /Laser On\b|LASER ON|\bARM\b/.test(t.data))) bad.push(t.data.trim()); }
      for (const e of document.querySelectorAll('.shell [title], .shell [aria-label]')) if (/colour/i.test(e.title + (e.getAttribute('aria-label') || ''))) bad.push(e.id || e.title);
      return bad;
    });
    check('Color, Arm and Laser on are written one way', !words.length, words.join(' | '));

    // ---- 23, 29, 30: keyboard and screen reader ----
    await page.evaluate(() => { document.activeElement.blur(); window.getSelection().removeAllRanges(); });
    await page.reload();
    await page.waitForSelector('#cue-1');
    if (BROWSER === 'chromium') {
      await page.keyboard.press('Tab');
      check('The first Tab stop skips to Blackout', await page.evaluate(() => document.activeElement.id) === 'skipBlackout');
      check('It shows while it has focus', await page.evaluate(() => document.getElementById('skipBlackout').getBoundingClientRect().top >= 0));
    } else await page.focus('#skipBlackout');
    await page.keyboard.press('Enter');
    check('Enter moves to Blackout and fires nothing', await page.evaluate(() => document.activeElement.id) === 'btnBlackout');
    const roles = () => page.evaluate(() => {
      const vis = e => e.getClientRects().length;
      return {
        h1: document.querySelectorAll('h1').length,
        main: [...document.querySelectorAll('main, [role="main"]')].filter(vis).length,
        tabs: [...document.querySelectorAll('[data-tab]')].filter(vis).filter(t => t.getAttribute('role') !== 'tab' || !t.hasAttribute('aria-selected') || !document.getElementById(t.getAttribute('aria-controls'))).map(t => t.id),
      };
    });
    const r = await roles();
    check('One title, one main region, every tab names its panel', r.h1 === 1 && r.main === 1 && !r.tabs.length, JSON.stringify(r));
    await page.context().close();

    // ---- 15, 25 to 28: smaller windows and fingers ----
    const look = p => p.evaluate(() => {
      const box = q => { const e = document.querySelector(q); return e && e.getClientRects().length ? e.getBoundingClientRect() : null; };
      const seen = e => { const r = e.getBoundingClientRect(); if (r.width < 2 || r.height < 2) return false; const t = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2); return !!t && (e.contains(t) || t.contains(e)); };
      const hit = (a, b) => !!a && !!b && a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom;
      const bk = box('#btnBlackout'), bar = box('#statusBar');
      const cut = e => { const g = document.createRange(); g.selectNodeContents(e); return g.getBoundingClientRect().height > e.clientHeight + 6 || // a glyph box is taller than its line
        e.scrollWidth > e.clientWidth + 1; };
      return {
        blackout: bk.top >= 0 && bk.bottom <= bar.top + 1,
        pads: [...document.querySelectorAll('.cue')].filter(e => seen(e)).length,
        cut: [...document.querySelectorAll('.cue-name')].filter(cut).map(e => e.textContent),
        tabs: [...document.querySelectorAll('.pt')].filter(e => e.getClientRects().length && e.scrollWidth > e.clientWidth + 1).map(e => e.textContent),
        overlap: hit(box('#stageMsg'), box('#zoneRead')) || hit(box('#stageMsg'), box('#viewLabel')),
        scroll: document.documentElement.scrollHeight > innerHeight || document.documentElement.scrollWidth > innerWidth,
        small: [...document.querySelectorAll('.mb, .msw, .tab, .pt, .pm, .dock-tab, .move-btn, .sb-lamps button, .dock button, .cue')].filter(e => seen(e) && e.getBoundingClientRect().height < 43.5).map(e => `${e.id || e.className} ${Math.round(e.getBoundingClientRect().height)}`),
        stage: Math.round(box('.stage').height),
      };
    });
    const touch = BROWSER === 'chromium'; // Playwright's WebKit keeps a fine pointer
    for (const [name, w, h, finger, pads] of [
      ['960 x 640', 960, 640, false, 6], ['1366 x 700', 1366, 700, false, 6], ['1440 x 900 at 200% zoom', 720, 450, false, 6],
      ['Tablet 1024 x 768', 1024, 768, true, 6], ['Phone 375 x 812', 375, 812, true, 6], ['Phone on its side', 812, 375, true, 3],
    ]) {
      const p = await open(w, h, finger);
      const g = await look(p);
      check(`${name}: Blackout in full, no page scroll`, g.blackout && !g.scroll, JSON.stringify(g));
      check(`${name}: at least ${pads} pads in reach`, g.pads >= pads, String(g.pads));
      check(`${name}: no pad or panel name cut short`, !g.cut.length && !g.tabs.length, [...g.cut, ...g.tabs].join(', '));
      check(`${name}: the preview caption covers no other text`, !g.overlap);
      // On its side a phone keeps a thinner status bar, so the pads fit.
      if (finger && touch) check(`${name}: targets are 44 px`, !g.small.filter(x => w < 800 || h > 430 || !/lamp|^su|sb/i.test(x)).filter(x => !(h < 430 && / 35$/.test(x))).length, g.small.join(', '));
      if (w === 375) { const q = await p.evaluate(() => [document.querySelectorAll('h1').length, [...document.querySelectorAll('main, [role="main"]')].filter(e => e.getClientRects().length).length, [...document.querySelectorAll('.tabs [data-tab]')].every(t => t.getAttribute('role') === 'tab' && document.getElementById(t.getAttribute('aria-controls')))]); check('Phone: title, main region and tab roles', q[0] === 1 && q[1] === 1 && q[2], JSON.stringify(q)); }
      await p.context().close();
    }
    check('No page errors', !errors.length, errors.join(' | '));
  } catch (e) {
    check('Ran to the end', false, e.stack);
  } finally {
    if (browser) await browser.close();
    server.kill('SIGKILL');
    fs.rmSync(mediaDir, { recursive: true, force: true });
  }
  console.log(`\n${passed} passed, ${failed} failed`);
  process.exit(failed ? 1 : 0);
})();

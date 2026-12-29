#!/usr/bin/env node
// The menu bar, status bar, Setup's other pages and the pad menu (T266, menu
// system spec sections 4, 5 and 8), against the simulator. Reaches every row of
// the spec's "Where everything goes" and checks that no menu changes the mode or
// the output state.
// Usage: node scripts/menubar_acceptance.js <engine binary>
const { spawn } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');
const playwright = require('playwright');

const BIN = process.argv[2] || path.join(__dirname, '..', 'target', 'debug', 'lasercube-control');
const PORT = Number(process.env.LC_PORT || 31600);
const OSC_PORT = Number(process.env.LC_OSC_PORT || 31610);
const BASE = `http://127.0.0.1:${PORT}`;
const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'lc-menubar-'));
const sleep = ms => new Promise(r => setTimeout(r, ms));
let passed = 0, failed = 0;
function check(name, ok, got) {
  if (ok) passed++; else { failed++; console.log(`FAIL ${name}${got === undefined ? '' : ` (got ${JSON.stringify(got)})`}`); }
}
const api = async (p, body) => (await fetch(BASE + p, body === undefined ? {} : { method: 'POST', headers: { 'Content-Type': 'application/json', Origin: BASE }, body: JSON.stringify(body) })).json();
const MENUS = ['show', 'media', 'view', 'layout', 'output', 'inputs', 'help'];

(async () => {
  const server = spawn(BIN, ['serve', '--port', String(PORT), '--osc-port', String(OSC_PORT), '--media-dir', path.join(dir, 'media')],
    { stdio: 'ignore', env: { ...process.env, RUST_LOG: 'warn', LASERCUBE_INPUTS_FILE: path.join(dir, 'inputs.json') } });
  let browser;
  try {
    for (let i = 0; i < 80; i++) { try { await fetch(BASE + '/api/state'); break; } catch (_) { await sleep(100); } }
    browser = await playwright[process.env.LC_BROWSER || 'chromium'].launch();
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
    const errors = [], posts = [];
    page.on('pageerror', e => errors.push(e.message));
    page.on('request', r => { if (r.method() === 'POST') posts.push(r.url().slice(BASE.length)); });
    await page.goto(BASE);
    await page.waitForSelector('#cue-1');
    const st = () => api('/api/state');
    const until = async (want, ms = 1500) => { let s; for (const t = Date.now(); Date.now() - t < ms; await sleep(25)) { s = (await st()).output_state; if (s === want) break; } return s; };
    const light = async () => { await api('/api/disarm', {}); await api('/api/arm_step', {}); await api('/api/laser_on', {}); return until('laser_on'); };
    const seen = sel => page.evaluate(s => { const e = document.querySelector(s); return !!e && e.offsetHeight > 0 && getComputedStyle(e).visibility !== 'hidden'; }, sel);
    const setupPage = () => page.evaluate(() => LCSetup.page);
    const menu = name => page.click(`[data-menu="${name}"]`);
    const pick = async (name, item) => { await menu(name); await page.click(`[data-item="${item}"]`); };
    const items = () => page.evaluate(() => [...document.querySelectorAll('.lc-menu [data-item]')].map(b => b.dataset.item));
    const closeSetup = () => page.evaluate(() => LCSetup.close());

    // ---------- Readouts moved to the status bar ----------
    for (const id of ['wdCell', 'outCell', 'fpsCell', 'linkCell', 'lockCell']) check(`Status bar shows ${id}`, await page.evaluate(i => !!document.getElementById(i).closest('.statusbar'), id) && await seen('#' + id));
    for (const gone of ['btnDiag', 'diagDrawer', 'btnTheme', 'btnKeys', 'btnShowSave']) check(`${gone} is gone`, !(await page.$('#' + gone)));

    // ---------- Every menu opens, and none of them can arm or light ----------
    const all = [];
    for (const m of MENUS) {
      await menu(m);
      const list = await page.evaluate(() => [...document.querySelectorAll('.lc-menu button')].map(b => b.textContent.trim()));
      check(`${m} menu opens with items`, list.length > 0, list);
      all.push(...list);
      const fits = await page.evaluate(() => { const r = document.querySelector('.lc-menu').getBoundingClientRect(); return r.left >= 0 && r.top >= 0 && r.right <= innerWidth && r.bottom <= innerHeight; });
      check(`${m} menu fits the window`, fits);
      await page.keyboard.press('Tab');
      check(`Tab closes the ${m} menu`, !(await page.$('.lc-menu')));
    }
    check('No menu item arms, disarms or turns the laser on', !all.some(t => /\barm\b|disarm|laser on|\bfire\b/i.test(t)), all);

    // ---------- Navigation keeps the laser and the mode as they are ----------
    check('Laser on for the navigation walk', await light() === 'laser_on');
    const before = await st();
    posts.length = 0;
    const pages = [['inputs', 'osc', 'osc'], ['inputs', 'dmx', 'dmx'], ['inputs', 'midi', 'midi'], ['inputs', 'map', 'midi'], ['inputs', 'deck', 'osc'], ['inputs', 'fixtures', 'dmx'],
      ['output', 'usb', 'usb'], ['help', 'keys', 'keys'], ['help', 'diag', 'diag'], ['help', 'report', 'reports'], ['help', 'about', 'about'], ['show', 'log', 'log']];
    for (const [m, i, want] of pages) {
      await pick(m, i);
      const got = await setupPage();
      check(`${m} › ${i} opens ${want}`, got === want, got);
      check(`Blackout stays in reach on ${want}`, await page.evaluate(() => { const r = btnBlackout.getBoundingClientRect(); return !!document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2).closest('#btnBlackout'); }));
    }
    await page.click('.setup nav [data-page="usb"]');
    check('Cube and USB holds the USB readouts', await page.evaluate(() => { const p = document.querySelector('.su-page[data-for="usb"]'); return p.offsetHeight > 0 && ['btnUsbConn', 'btnUsbDisc', 'usbAutoReconn', 'lvRing'].every(i => p.contains(document.getElementById(i))); }));
    await page.click('.setup nav [data-page="diag"]');
    check('Diagnostics holds the engine readouts', await seen('#diagBody') && await seen('#live'));
    await page.click('.setup nav [data-page="reports"]');
    check('Problem reports holds the form', await seen('#reportPanel'));
    await page.click('.setup nav [data-page="osc"]');
    check('OSC page holds the OSC readout', await seen('#oscStat'));
    await page.click('.setup nav [data-page="log"]');
    check('Session log page shows the log', await seen('#suLog') && await seen('#suLogExport'));
    await closeSetup();
    for (const p of ['level', 'geometry', 'zones', 'color']) {
      await pick('output', p);
      const id = { level: '#pps', geometry: '#posPad', zones: '#ymin', color: '[data-pick="cbPreset"], #cbPreset' }[p];
      check(`Output › ${p} shows its panel`, await page.evaluate(s => [...document.querySelectorAll(s)].some(e => e.offsetHeight > 0), id));
    }
    await pick('media', 'browse');
    check('Media › Browse shows the library', await seen('#mediaList'));
    await page.keyboard.press('Control+b');
    check('Ctrl B closes it', !(await seen('#mbClose')));
    await page.keyboard.press('Control+b');
    check('Ctrl B shows the library', await seen('#mbClose') && await seen('#mediaList'));
    await pick('view', 'move');
    check('View › Move tool turns it on', await page.getAttribute('#btnMove', 'aria-pressed') === 'true');
    await pick('view', 'move');
    const jumps = await page.isChecked('#showBlank');
    await pick('view', 'jumps');
    check('View › Blanked jumps flips the overlay', await page.isChecked('#showBlank') !== jumps);
    await pick('view', 'jumps');
    check('/report still answers', (await fetch(BASE + '/report')).status === 200);
    const after = await st();
    check('The walk left the laser and the mode alone', after.output_state === 'laser_on' && after.op_mode === before.op_mode && after.active_cue === before.active_cue, [before.op_mode, after.op_mode, after.output_state]);
    check('The walk sent no output or mode command', !posts.some(p => /\/(arm_step|laser_on|disarm|blackout|mode|cue|blind)\b/.test(p)), posts);

    // ---------- Blackout from inside a menu ----------
    for (const [key, name] of [['Space', 'output'], ['Escape', 'inputs']]) {
      await light();
      await menu(name);
      await page.keyboard.press(key);
      check(`${key} blacks out with the ${name} menu open`, await until('armed') === 'armed');
      await page.keyboard.press('Tab');
    }
    await light();
    await menu('help');
    await page.click('#btnBlackout');
    check('The Blackout key works with a menu open', await until('armed') === 'armed');
    await api('/api/disarm', {});

    // ---------- Keyboard ----------
    check('The bar is one tab stop', await page.evaluate(() => [...document.querySelectorAll('#menubar > button')].filter(b => b.tabIndex === 0).length) === 1);
    await page.evaluate(() => document.querySelector('[data-menu="show"]').focus());
    await page.keyboard.press('ArrowRight');
    check('Right moves along the bar', await page.evaluate(() => document.activeElement.dataset.menu) === 'media');
    await page.keyboard.press('ArrowDown');
    check('Down opens the menu', (await items()).includes('browse'), await items());
    await page.keyboard.press('ArrowRight');
    check('Right opens the next menu', (await items()).includes('theme'), await items());
    await page.keyboard.press('ArrowLeft');
    await page.keyboard.press('ArrowLeft');
    check('Left goes back', (await items()).includes('save'), await items());
    await page.keyboard.press('Tab');
    await page.keyboard.press('Shift+Slash');
    check('? opens the Keyboard page', await setupPage() === 'keys');
    await page.keyboard.press('Shift+Slash');
    check('? closes it again', !(await setupPage()));

    // ---------- Show: save asks for a name, open asks for a file ----------
    await page.keyboard.press('Control+s');
    check('Ctrl S asks for a name', await seen('#showName'));
    await page.click('#btnShowSaveCancel');
    const [chooser] = await Promise.all([page.waitForEvent('filechooser'), pick('show', 'open')]);
    check('Show › Open asks for a file', !!chooser);

    // ---------- The fault line ----------
    let fake = null;
    await page.route('**/api/state', async route => {
      const r = await route.fetch(), s = await r.json();
      if (fake) Object.assign(s, fake);
      await route.fulfill({ response: r, json: s });
    });
    fake = { watchdog_ok: false, heartbeat_age_ms: 900, output_state: 'armed' };
    await page.waitForFunction(() => !hdrFault.hidden && /Watchdog/.test(hdrFault.textContent), null, { timeout: 4000 }).catch(() => {});
    check('A late watchdog shows in the header', await page.textContent('#hdrFault') === 'Watchdog late', await page.textContent('#hdrFault'));
    await page.click('#hdrFault');
    check('The fault opens its page', await setupPage() === 'diag');
    fake = null;
    await page.waitForFunction(() => hdrFault.hidden || !/Watchdog/.test(hdrFault.textContent), null, { timeout: 4000 }).catch(() => {});
    check('The fault clears', await page.evaluate(() => hdrFault.hidden || !/Watchdog/.test(hdrFault.textContent)));
    await closeSetup();
    await page.unrouteAll({ behavior: 'ignoreErrors' });

    // ---------- A banner leaves the menus in reach ----------
    await page.evaluate(() => { document.getElementById('bgWarn').hidden = false; });
    check('A banner sits below the menu bar', await page.evaluate(() => bgWarn.getBoundingClientRect().top >= document.getElementById('menubar').getBoundingClientRect().bottom));
    await page.evaluate(() => { document.getElementById('bgWarn').hidden = true; });

    // ---------- Pads: line art and a menu ----------
    check('Every filled pad has its art', await page.evaluate(() => [...document.querySelectorAll('.cues .cue:not(.empty)')].every(b => b.querySelector('svg.hw-g'))));
    check('Pad art stays clear of the name', await page.evaluate(() => [...document.querySelectorAll('.cues .cue:not(.empty)')].every(b => b.querySelector('.hw-g').getBoundingClientRect().bottom <= b.querySelector('.cue-name').getBoundingClientRect().top + 3)));
    posts.length = 0;
    await page.click('#cue-6', { button: 'right' });
    check('Right-click opens the pad menu', JSON.stringify(await items()) === JSON.stringify(['fire', 'put', 'effects', 'learn', 'osc']), await items());
    check('Opening the pad menu fires nothing', !posts.some(p => /cue/.test(p)), posts);
    await page.click('[data-item="fire"]');
    await page.waitForFunction(() => document.querySelector('#cue-6').classList.contains('active'), null, { timeout: 2000 }).catch(() => {});
    const fired = await st();
    check('Fire cue fires that cue and leaves the output disarmed', fired.active_cue === 6 && fired.output_state === 'disarmed', [fired.active_cue, fired.output_state]);
    await page.click('#cue-5', { button: 'right' });
    await page.click('[data-item="put"]');
    check('Put media on this pad opens the library', await seen('#mediaList'));
    await pick('layout', await page.evaluate(() => LCPanels.layouts().find(i => i && /show/i.test(i.label || '') && i.run).id));
    await page.evaluate(() => LCPanels.front('cues'));
    await page.click('.cue.empty', { button: 'right' });
    check('An empty pad offers no Fire', await page.isDisabled('[data-item="fire"]'));
    await page.keyboard.press('Tab');
    let learnt = null;
    await page.route('**/api/midi/learn', r => { learnt = r.request().postDataJSON(); r.fulfill({ json: { ok: true } }); });
    await page.click('#cue-4', { button: 'right' });
    await page.click('[data-item="learn"]');
    await sleep(150);
    check('Learn MIDI control listens for that cue', await setupPage() === 'midi' && !!learnt && learnt.action === 'start' && learnt.target.kind === 'cue' && learnt.target.id === 4, learnt);
    await closeSetup();
    await page.evaluate(() => { window.copied = ''; const w = t => { window.copied = t; return Promise.resolve(); }; Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText: w } }); });
    await page.click('#cue-4', { button: 'right' });
    await page.click('[data-item="osc"]');
    check('Copy OSC address copies the cue address', await page.evaluate(() => window.copied) === '/lasercube/cue/4', await page.evaluate(() => window.copied));
    await page.evaluate(() => { const b = document.getElementById('cue-3'), r = b.getBoundingClientRect(); b.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, pointerType: 'touch', clientX: r.x + 9, clientY: r.y + 9 })); });
    await sleep(700);
    check('A long press opens the pad menu', (await items()).includes('fire'));
    await page.evaluate(() => { const b = document.getElementById('cue-3'); b.dispatchEvent(new PointerEvent('pointerup', { bubbles: true, pointerType: 'touch' })); b.click(); });
    await sleep(150);
    check('Letting go of a long press fires nothing', (await st()).active_cue === 6, (await st()).active_cue);
    await page.keyboard.press('Tab');
    await light();
    await page.click('#cue-3', { button: 'right' });
    await page.keyboard.press('Space');
    check('Space blacks out from the pad menu', await until('armed') === 'armed');
    await page.keyboard.press('Tab');
    await api('/api/disarm', {});

    // ---------- Silver: a pad stays black under the pointer ----------
    await page.evaluate(() => applyTheme('light'));
    await page.hover('#cue-5');
    await sleep(350);
    const hov = await page.evaluate(() => { const c = getComputedStyle(document.getElementById('cue-5')).backgroundColor; return { c, dark: c.match(/[\d.]+/g).slice(0, 3).every(v => Number(v) < 80) }; });
    check('A silver pad stays dark under the pointer', hov.dark, hov.c);

    // ---------- Sizes: no page scroll, Blackout visible, phone Menu button ----------
    for (const theme of ['dark', 'light']) for (const [w, h] of [[2560, 720], [1440, 900], [1024, 700], [390, 844]]) {
      await page.setViewportSize({ width: w, height: h });
      await page.evaluate(t => applyTheme(t), theme);
      await sleep(150);
      const fit = () => page.evaluate(() => {
        const d = document.documentElement, r = btnBlackout.getBoundingClientRect();
        return { blackout: [r.right, r.bottom, innerWidth, innerHeight].map(Math.round).join(), scroll: d.scrollHeight > innerHeight || d.scrollWidth > innerWidth, on: r.right <= innerWidth && r.bottom <= innerHeight, bar: document.getElementById('menubar').offsetHeight > 0, burger: btnMenu.offsetHeight > 0, theme: d.dataset.avTheme || 'dark' };
      });
      const fits = m => !m.scroll && m.on && m.bar === (w > 899) && m.burger === (w <= 899) && m.theme === theme;
      // A loaded runner can still be laying the new size out; it has 2 s to settle.
      let m = await fit();
      for (let i = 0; i < 20 && !fits(m); i++) { await sleep(100); m = await fit(); }
      check(`${theme} fits at ${w}x${h}`, fits(m), m);
    }
    await page.click('#btnMenu');
    check('Phone Menu lists six menus, no Layout', JSON.stringify(await items()) === JSON.stringify(MENUS.filter(m => m !== 'layout').map(m => `menu:${m}`)), await items());
    await page.click('[data-item="menu:inputs"]');
    check('A phone menu opens in place', (await items()).includes('dmx') && (await items())[0] === 'back', await items());
    await page.click('[data-item="dmx"]');
    check('It reaches Setup', await setupPage() === 'dmx');
    check('Setup keeps the phone page still', await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth && document.documentElement.scrollHeight <= innerHeight));

    check('No page errors', errors.length === 0, errors);
  } catch (e) {
    failed++;
    console.log('FAIL run stopped:', e.message);
  } finally {
    if (browser) await browser.close();
    server.kill('SIGINT');
    fs.rmSync(dir, { recursive: true, force: true });
  }
  console.log(`menubar acceptance: ${passed} passed, ${failed} failed`);
  process.exit(failed ? 1 : 0);
})();

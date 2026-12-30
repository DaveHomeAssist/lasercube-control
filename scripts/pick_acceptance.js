#!/usr/bin/env node
// Every pick list in the console: Space and Esc must black out on the first
// press while the list is open (menu system spec, finding 1; simulator only).
//
// Usage: cargo build && node scripts/pick_acceptance.js [screenshot dir]
// Starts the engine on spare ports (never --allow-usb).
// Env: LC_PICK_PORT (28845), LC_PICK_OSC_PORT (29845), LC_BIN,
// LC_BROWSER (chromium, or webkit for the engine family of the Mac app).

const { spawn } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');
const playwright = require('playwright');
// Input settings saved on this computer must not change the run.
process.env.LASERCUBE_INPUTS_FILE = require('path').join(require('os').tmpdir(), `lc-inputs-${process.pid}.json`);

const PORT = Number(process.env.LC_PICK_PORT || 28845);
const OSC_PORT = Number(process.env.LC_PICK_OSC_PORT || 29845);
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
  const mediaDir = fs.mkdtempSync(path.join(os.tmpdir(), 'lc-pick-'));
  const server = spawn(BIN, ['serve', '--port', String(PORT), '--osc-port', String(OSC_PORT), '--media-dir', mediaDir], { stdio: 'ignore', env: { ...process.env, RUST_LOG: 'warn' } });
  let browser;
  try {
    for (let i = 0; i < 100; i++) { try { await fetch(`${BASE}/api/state`); break; } catch { await sleep(100); } }
    browser = await playwright[process.env.LC_BROWSER || 'chromium'].launch();
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 }, deviceScaleFactor: SHOTS ? 2 : 1 });
    const errors = [];
    page.on('pageerror', e => errors.push(e.message));
    const post = (url, body) => page.evaluate(async ([u, b]) => {
      await fetch(u, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(b) });
    }, [url, body || {}]);
    const until = async (want, ms = 2000) => {
      const t = Date.now();
      let s;
      do {
        s = (await page.evaluate(async () => (await fetch('/api/state')).json())).output_state;
        if (s === want) return s;
        await sleep(40);
      } while (Date.now() - t < ms);
      return s;
    };
    const light = async () => { await post('/api/arm_step'); await post('/api/laser_on'); return until('laser_on'); };
    const isOpen = () => page.isVisible('#pickList');
    const shot = async name => { if (SHOTS) await page.screenshot({ path: path.join(SHOTS, `${name}.png`) }); };

    await page.goto(BASE);
    await page.waitForFunction(() => document.querySelectorAll('#cbPreset option').length > 1);

    const tested = new Set();
    // `sel` finds the <select>; its button is the next element.
    const each = async sel => {
      const btn = page.locator(`${sel} + button.pick`);
      const key = await page.locator(sel).evaluate(e => e.id || 'timeline row');
      tested.add(key);
      await btn.scrollIntoViewIfNeeded();
      // Setup's lists fill with the engine's first answer.
      await page.waitForFunction(s => document.querySelector(s).options.length > 0, sel);
      const value = await page.inputValue(sel);
      for (const k of ['Space', 'Escape']) {
        const lit = await light();
        if (!await isOpen()) await btn.click();
        const opened = await isOpen();
        // Only what is on screen counts: is any part of the output bar covered?
        const clear = await page.evaluate(() => {
          const a = document.getElementById('pickList').getBoundingClientRect();
          return ['btnArm', 'btnLaserOn', 'btnDisarm', 'btnBlackout'].every(id => {
            const b = document.getElementById(id).getBoundingClientRect();
            return a.right <= b.left || a.left >= b.right || a.bottom <= b.top || a.top >= b.bottom;
          });
        });
        if (k === 'Space') await shot(`pick-${key.replace(' ', '-')}`);
        await page.keyboard.press(k);
        const now = await until('armed');
        check(`${key}: ${k} with the list open is Blackout on the first press`, lit === 'laser_on' && opened && now === 'armed', `${lit}, open ${opened}, then ${now}`);
        if (k === 'Space') {
          // A browser list ignored Space however often it was pressed.
          let ok = true;
          for (let i = 0; i < 2; i++) {
            ok = await light() === 'laser_on' && await isOpen() && ok;
            await page.keyboard.press('Space');
            ok = await until('armed') === 'armed' && ok;
          }
          check(`${key}: Space keeps working, press after press`, ok);
        }
        check(`${key}: the list leaves the output bar clear`, clear);
        if (k === 'Escape') check(`${key}: Esc closes the list`, !await isOpen());
      }
      check(`${key}: neither key changed the choice`, await page.inputValue(sel) === value);
      await post('/api/disarm');
    };

    // ---------- Color: keyboard, mouse, refresh ----------
    await page.click('#dockTabColor');
    await each('#cbPreset');
    const cb = page.locator('#cbPreset + button.pick');
    const label = () => cb.evaluate(e => e.textContent);
    check('No browser list can open: the select takes no focus and no click', await page.evaluate(() => {
      const s = document.getElementById('cbPreset');
      s.focus();
      return s.inert && document.activeElement !== s;
    }));
    await cb.focus();
    await page.keyboard.press('Enter');
    const start = await page.getAttribute('.pick-opt.active', 'data-v');
    await page.keyboard.press('ArrowDown');
    const next = await page.getAttribute('.pick-opt.active', 'data-v');
    await page.keyboard.press('Enter');
    check('Enter opens, arrows move, Enter picks', next !== start && await page.inputValue('#cbPreset') === next && !await isOpen(), `${start} to ${next}`);
    await sleep(700);
    check('The button shows the choice after the engine answers', await label() === await page.$eval('#cbPreset', s => s.selectedOptions[0].textContent) && await page.inputValue('#cbPreset') === next, await label());
    await cb.click();
    await page.click('.pick-opt[data-v="default"]');
    check('A click picks', await page.inputValue('#cbPreset') === 'default' && !await isOpen());
    await cb.click();
    await page.mouse.click(400, 400);
    check('A click elsewhere closes the list and keeps the choice', !await isOpen() && await page.inputValue('#cbPreset') === 'default');
    await cb.click();
    await page.keyboard.press('Tab');
    check('Tab closes the list and moves on', !await isOpen() && await page.evaluate(() => !document.activeElement.classList.contains('pick')));
    await cb.focus();
    await page.keyboard.press('m');
    check('A letter finds an option and does not reach the Move shortcut', await isOpen() && await page.getAttribute('#btnMove', 'aria-pressed') === 'false');
    await page.keyboard.press('Escape');

    // ---------- Clips and the media browser ----------
    await page.click('#tabClips');
    await page.waitForSelector('.media-row');
    const art = n => ({ name: `turn_${n}.svg`, mimeType: 'image/svg+xml', buffer: Buffer.from(`<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><rect x="${10 + n}" y="20" width="50" height="50" fill="none" stroke="#0f0"/></svg>`) });
    await page.setInputFiles('#clipFiles', [art(1), art(2), art(3)]);
    await page.waitForFunction(() => /imported/.test(document.getElementById('mediaNote').textContent));
    await page.click('#btnMediaAdd'); // the framing sits with the imports
    await each('#clipFraming');
    await page.click('#btnMediaAdd');
    await each('#clipPlayback');
    await page.click('#btnMediaBrowse');
    await each('#mediaSort');
    await page.click('#mbClose');

    // ---------- Timeline rows are built later ----------
    await page.click('#deckToggle'); // an empty timeline starts collapsed
    await page.click('#tlAdd');
    await each('#tlRows tr:first-child select');

    // ---------- Setup ----------
    await page.click('[data-input-lamp="dmx"]');
    await each('#suDmxNet');
    await page.click('.setup nav [data-page="midi"]');
    await each('#suMidiDev');
    await page.evaluate(() => LCSetup.open('watch'));
    await each('#suWatchNet');
    await page.click('[data-for="watch"] .su-close');

    // ---------- Problem report ----------
    await page.evaluate(() => LCSetup.open('reports'));
    for (const id of ['reportFrequency', 'reportImpact', 'physObs']) await each(`#${id}`);
    await page.evaluate(() => LCSetup.close());

    // ---------- Video studio: shown without a movie, only its lists matter here ----------
    await page.evaluate(() => { for (const id of ['studio', 'vsWork']) document.getElementById(id).hidden = false; });
    await each('#vsFps');
    await each('#vsPlayback');
    await each('#vsFormat');
    await page.evaluate(() => { for (const id of ['studio', 'vsWork']) document.getElementById(id).hidden = true; });

    // ---------- Motion editor: a drawing with its first track ----------
    await page.setInputFiles('#moPick', { name: 'box.svg', mimeType: 'image/svg+xml', buffer: Buffer.from('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 9 9"><rect id="box" x="2" y="2" width="5" height="5" fill="none" stroke="#fff"/></svg>') });
    await page.waitForSelector('#moTrack select', { state: 'attached' });
    for (const id of ['moKind', 'moView', 'moPlayback', 'mo-target', 'mo-order', 'mo-ease']) await each(`#${id}`);
    await page.click('#moClose');

    // ---------- Forge ----------
    await page.click('#modeForge');
    await page.waitForFunction(() => document.body.dataset.op === 'forge');
    await each('#burnSpec');
    await each('#gcodeDialect');

    const all = await page.$$eval('select', a => a.map(s => s.id || 'timeline row'));
    check('Every list in the console was tested', all.every(k => tested.has(k)), all.filter(k => !tested.has(k)).join() || `${tested.size} lists`);
    check('No page errors', errors.length === 0, errors.join(' | '));
  } catch (e) {
    check('The run finished', false, e.stack);
  } finally {
    if (browser) await browser.close();
    server.kill();
    fs.rmSync(mediaDir, { recursive: true, force: true });
  }
  console.log(`\n${passed} passed, ${failed} failed`);
  process.exit(failed ? 1 : 0);
})();

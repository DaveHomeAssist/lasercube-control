#!/usr/bin/env node
// Headless acceptance checks for text clips (T256, simulator only).
//
// Usage: cargo build && node scripts/text_acceptance.js [screenshot dir]
// Starts the engine on spare ports (never --allow-usb) and follows typed words
// from the editor to a pad and the simulated output, then changes them.
// Env: LC_TEXT_PORT (28825), LC_TEXT_OSC_PORT (29825), LC_BIN, LC_BROWSER.

const { spawn } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');
const playwright = require('playwright');
// Input settings saved on this computer must not change the run.
process.env.LASERCUBE_INPUTS_FILE = require('path').join(require('os').tmpdir(), `lc-inputs-${process.pid}.json`);

const PORT = Number(process.env.LC_TEXT_PORT || 28825);
const OSC_PORT = Number(process.env.LC_TEXT_OSC_PORT || 29825);
const BASE = `http://127.0.0.1:${PORT}`;
const BIN = process.env.LC_BIN || path.join(__dirname, '..', 'target', 'debug', 'lasercube-control');
const SHOTS = process.argv[2] || '';

let failed = 0, passed = 0;
function check(name, ok, detail = '') {
  ok ? passed++ : failed++;
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail !== '' ? '  (' + detail + ')' : ''}`);
}
const sleep = ms => new Promise(r => setTimeout(r, ms));

(async () => {
  const mediaDir = fs.mkdtempSync(path.join(os.tmpdir(), 'lc-text-'));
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
    const seen = () => page.waitForFunction(() => !document.getElementById('txSave').disabled, null, { timeout: 5000 });
    const type = async text => { await page.fill('#txText', text); await seen(); };
    const pick = async (box, v) => { await page.click(`#${box} [data-v="${v}"]`); await seen(); };
    const text = sel => page.textContent(sel);
    const lit = s => s.preview.filter(p => p.lit);
    const shot = async name => { if (SHOTS) await page.screenshot({ path: path.join(SHOTS, `${name}.png`) }); };
    // Pixels of the preview that carry light.
    const ink = () => page.evaluate(() => {
      const cv = document.getElementById('txOut');
      const d = cv.getContext('2d').getImageData(0, 0, cv.width, cv.height).data;
      let n = 0;
      for (let i = 0; i < d.length; i += 4) if (Math.max(d[i], d[i + 1], d[i + 2]) > 120) n++;
      return n;
    });
    const noScroll = () => page.evaluate(() => {
      const d = document.documentElement;
      return d.scrollHeight <= innerHeight && d.scrollWidth <= innerWidth && scrollY === 0;
    });
    const inView = () => page.evaluate(() => ['txText', 'txSave', 'txPad', 'txClose'].filter(id => {
      const r = document.getElementById(id).getBoundingClientRect();
      return r.width < 1 || r.left < 0 || r.top < 0 || r.right > innerWidth || r.bottom > innerHeight;
    }));

    await page.goto(BASE);
    await page.waitForFunction(() => window.LCText && window.LCMedia);
    await page.click('#tabClips');
    const before = await state();

    // Type, look, save.
    await page.click('#btnMediaAdd');
    await page.click('#btnText');
    await seen();
    check('the editor opens with LASER, drawn', await page.inputValue('#txText') === 'LASER' && await ink() > 300, `${await ink()} px`);
    await page.fill('#txText', '');
    await page.keyboard.type('HAPPY NEW YEAR');
    await seen();
    check('Space types a space', await page.inputValue('#txText') === 'HAPPY NEW YEAR');
    check('the clip is not in the library yet', (await items()).length === 0);
    await pick('txMotions', 'wave');
    await pick('txColours', 'rainbow');
    await shot('1-wave-rainbow');
    const a = await ink(); await sleep(250);
    check('the preview moves', a > 300 && await ink() !== a);
    await page.click('#txSave');
    await page.waitForFunction(() => document.getElementById('txStatus').dataset.kind === 'good');
    let [it] = await items();
    check('saved in the library as a Text item', it && it.kind === 'Text' && it.name === 'HAPPY NEW YEAR' && it.frames > 1, JSON.stringify(it && [it.kind, it.name, it.frames, it.max_points]));
    check('one frame stays inside 600 points', it.max_points <= 600);
    let now = await state();
    check('nothing changed on air or on a pad', now.output_state === before.output_state && now.active_cue === before.active_cue && JSON.stringify(now.cues) === JSON.stringify(before.cues));

    // Onto a pad and out of the simulator.
    await page.click('#txPad');
    await page.waitForSelector('#assignBar:not([hidden])');
    check('Put on a pad closes the editor and saves no second clip', await page.isHidden('#textEd') && (await items()).length === 1);
    await shot('2-choose-pad');
    await page.click('#cueGrid [data-id="4"]').catch(() => page.evaluate(() => document.querySelectorAll('#cueGrid .cue')[3].click()));
    now = await until(s => s.cues.some(c => c.media && c.media.id === it.id));
    const pad = now.cues.find(c => c.media && c.media.id === it.id);
    check('the pad holds the clip', !!pad, pad && `pad ${pad.id}`);
    const post = (u, b) => page.evaluate(async ([x, y]) => (await fetch(x, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(y) })).json(), [u, b || {}]);
    await post('/api/cue', { id: pad.id });
    await post('/api/arm_step'); await post('/api/laser_on');
    now = await until(s => s.output_state === 'laser_on' && lit(s).length > 50);
    check('the simulator plays it', now.output_state === 'laser_on' && lit(now).length > 50, `${now.output_state}, ${lit(now).length} lit`);
    check('in more than one colour', new Set(lit(now).map(p => `${p.r > 9}${p.g > 9}${p.b > 9}`)).size > 2);

    // Change it while it plays.
    await page.click('#tabClips');
    // A slow engine: nothing typed may be overwritten when the clip arrives.
    await page.route('**/api/text?id=*', async r => { await sleep(600); await r.continue(); });
    await page.click('#btnMediaEdit');
    check('the editor waits for the clip', await page.isDisabled('#txSave') && await page.evaluate(() => document.querySelector('.tx-work').inert));
    await seen();
    check('Edit brings the words and the look back', await page.inputValue('#txText') === 'HAPPY NEW YEAR'
      && await page.getAttribute('#txMotions [data-v="wave"]', 'aria-checked') === 'true'
      && await page.getAttribute('#txColours [data-v="rainbow"]', 'aria-checked') === 'true');
    check('the live output stays in view', await page.waitForSelector('#txLive', { timeout: 4000 }).then(() => true, () => false));
    await type('GOODBYE');
    await pick('txMotions', 'still');
    await pick('txColours', '#ff0000');
    await page.click('#txSave');
    await page.waitForFunction(() => /fire its pad again/.test(document.getElementById('txStatus').textContent));
    await shot('3-changed-on-air');
    const [it2, ...more] = await items();
    check('Save changes the same item', it2.id === it.id && it2.name === 'GOODBYE' && more.length === 0);
    now = await state();
    check('on air stays as it was, and says what is next', now.output_state === 'laser_on' && lit(now).some(p => p.g > 9 || p.b > 9) && now.media.pending && now.media.pending.next === 'GOODBYE', JSON.stringify(now.media.pending));
    await post('/api/cue', { id: pad.id });
    now = await until(s => lit(s).length > 20 && lit(s).every(p => p.g === 0 && p.b === 0));
    check('the next fire shows the new words', lit(now).length > 20 && lit(now).every(p => p.g === 0 && p.b === 0) && !now.media.pending);

    // Blackout from inside the text field.
    await page.focus('#txText');
    await page.keyboard.press('Escape');
    now = await until(s => s.output_state !== 'laser_on');
    check('Esc in the text field is Blackout, and stays ARMED', now.output_state === 'armed', now.output_state);
    await post('/api/disarm');

    // Every motion, both fonts, and the refusals.
    await pick('txFonts', 'script');
    for (const m of ['still', 'scroll', 'words', 'type', 'write', 'wave', 'spin', 'pulse']) {
      await pick('txMotions', m);
      await sleep(700);
      const px = await ink();
      await shot(`motion-${m}`);
      check(`${m} draws`, px > 80, `${px} px`);
    }
    await page.fill('#txText', '   ');
    await page.waitForFunction(() => /Type some text/.test(document.getElementById('txStatus').textContent));
    check('empty text cannot be saved', await page.isDisabled('#txSave') && await page.isDisabled('#txPad'));
    await type('Café');
    check('a letter the font lacks is named', /é/.test(await text('#txStatus')));
    await page.click('#txCopy');
    await page.waitForFunction(() => document.getElementById('txStatus').dataset.kind === 'good');
    check('Save as new keeps the first clip', (await items()).length === 2);
    await page.click('#txNew');
    check('New text starts empty', await page.inputValue('#txText') === '' && await page.isHidden('#txCopy'));

    // Layout, light and dark.
    await type('LASER\nLIVE');
    for (const [w, h] of [[1440, 900], [1920, 1080], [2560, 720], [1180, 820], [390, 844]]) {
      await page.setViewportSize({ width: w, height: h });
      await sleep(200);
      const out = await inView();
      check(`no page scroll, controls in view at ${w}x${h}`, await noScroll() && out.length === 0, out.join(' '));
      await shot(`layout-${w}`);
    }
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.evaluate(() => applyTheme('light'));
    await sleep(200);
    await shot('light');
    await page.click('#txClose');
    check('Close brings the console back', await page.isHidden('#textEd') && await page.isVisible('#stageView, .stage'));
    await sleep(300);
    await shot('clips-tab');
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

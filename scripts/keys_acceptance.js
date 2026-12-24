#!/usr/bin/env node
// Keyboard shortcuts (T275), against the simulator: cue keys and their switch,
// held Enter, the Move tool, Esc on questions, Save and Open show, shortcuts in
// a popped-out window, arrows between pads, and Enter in the walkthrough window.
// Usage: node scripts/keys_acceptance.js [engine binary]
// Env: LC_PORT (31900), LC_OSC_PORT (31910), LC_WALK_PORT (31920, uses three),
// LC_BROWSER (chromium, or webkit for the Mac app's engine).
const { spawn } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');
const playwright = require('playwright');

const ROOT = path.join(__dirname, '..');
const BIN = process.argv[2] || path.join(ROOT, 'target', 'debug', 'lasercube-control');
const PORT = Number(process.env.LC_PORT || 31900);
const OSC_PORT = Number(process.env.LC_OSC_PORT || 31910);
const WALK = Number(process.env.LC_WALK_PORT || 31920);
const BASE = `http://127.0.0.1:${PORT}`;
const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'lc-keys-'));
const sleep = ms => new Promise(r => setTimeout(r, ms));
let passed = 0, failed = 0;
function check(name, ok, got) {
  if (ok) passed++; else { failed++; console.log(`FAIL ${name}${got === undefined ? '' : ` (got ${JSON.stringify(got)})`}`); }
}
const api = async (p, body) => (await fetch(BASE + p, body === undefined ? {} : { method: 'POST', headers: { 'Content-Type': 'application/json', Origin: BASE }, body: JSON.stringify(body) })).json();
const st = () => api('/api/state');
async function until(get, want, ms = 2000) {
  let v;
  for (const t = Date.now(); Date.now() - t < ms; await sleep(25)) { v = await get(); if (v === want) break; }
  return v;
}
const out = (want, ms) => until(async () => (await st()).output_state, want, ms);
const cue = (want, ms) => until(async () => (await st()).active_cue, want, ms);
const SVG = '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><rect id="r" x="20" y="20" width="60" height="60" fill="none" stroke="red"/></svg>';

async function walkthrough(browser) {
  const ev = path.join(dir, 'walk');
  const run = spawn(BIN, ['walkthrough', 'run', path.join(ROOT, 'tools/walkthrough/checklist-b-first-light.json'), '--prompter', 'window', '--no-open', '--mute-sfx',
    '--port', String(WALK), '--osc-port', String(WALK + 1), '--window-port', String(WALK + 2), '--evidence', ev], { stdio: 'ignore' });
  const gone = new Promise(r => run.on('exit', r));
  try {
    const page = await browser.newPage();
    for (let i = 0; i < 60; i++) { try { await page.goto(`http://127.0.0.1:${WALK + 2}/`); break; } catch (_) { await sleep(200); } }
    const answers = [];
    page.on('request', r => { if (r.url().endsWith('/answer')) answers.push(JSON.parse(r.postData())); });
    const prompt = n => page.waitForFunction(k => document.querySelector('#card .step-no')?.textContent.startsWith(`POP-UP ${k} OF`) && !document.getElementById('btnYes').disabled, n, { timeout: 20000 });
    await prompt(1);
    await page.keyboard.press('Enter');
    await prompt(2);
    check('Walkthrough: Enter with nothing focused is Yes', answers.length === 1 && answers[0].yes === true, answers);
    await page.focus('#btnYes');
    await page.keyboard.down('Enter');
    await prompt(3);
    for (let i = 0; i < 5; i++) { await page.keyboard.down('Enter'); await sleep(60); }
    await page.keyboard.up('Enter');
    check('Walkthrough: a held Enter answers one step', answers.length === 2, answers);
    await page.focus('#btnMute');
    await page.keyboard.press('Enter');
    await sleep(150);
    check('Walkthrough: Enter on the sound button answers nothing', answers.length === 2, answers);
    await page.focus('#btnNo');
    await page.keyboard.press('Enter');
    await until(async () => answers.length, 3);
    check('Walkthrough: Enter on No is No', answers.length === 3 && answers[2].yes === false, answers);
    await page.waitForFunction(() => document.getElementById('btnYes').textContent.startsWith('OK') && !document.getElementById('btnYes').disabled, null, { timeout: 20000 });
    await page.keyboard.press('Enter'); // No still has focus; only the closing OK is left
    check('Walkthrough: Enter closes a stopped run', await Promise.race([gone, sleep(15000).then(() => 'still running')]) === 2);
    await page.close();
  } finally { run.kill(); }
}

(async () => {
  const server = spawn(BIN, ['serve', '--port', String(PORT), '--osc-port', String(OSC_PORT), '--media-dir', path.join(dir, 'media')],
    { stdio: 'ignore', env: { ...process.env, RUST_LOG: 'warn', LASERCUBE_INPUTS_FILE: path.join(dir, 'inputs.json') } });
  let browser;
  try {
    for (let i = 0; i < 80; i++) { try { await st(); break; } catch (_) { await sleep(100); } }
    browser = await playwright[process.env.LC_BROWSER || 'chromium'].launch();
    const ctx = await browser.newContext({ viewport: { width: 1440, height: 900 }, acceptDownloads: true });
    const page = await ctx.newPage();
    page.setDefaultTimeout(8000);
    const errors = [], posts = [];
    const watch = p => {
      p.on('pageerror', e => errors.push(e.message));
      p.on('request', r => { if (r.method() === 'POST') posts.push([r.url().slice(BASE.length), r.postData() || '']); });
    };
    watch(page);
    const load = async () => { await page.goto(BASE); await page.waitForSelector('#cue-1', { state: 'attached' }); await page.waitForFunction(() => window.LCSetup && state); };
    await load();
    const sent = p => posts.filter(([u]) => u === p).length;
    // Waits for the page both ways: it can still hold the last "laser on".
    const light = async () => { await api('/api/disarm', {}); await page.waitForFunction(() => state.output_state === 'disarmed'); await api('/api/arm_step', {}); await api('/api/laser_on', {}); await out('laser_on'); await page.waitForFunction(() => state.output_state === 'laser_on'); };
    const blur = () => page.evaluate(() => document.activeElement.blur());
    const focused = () => page.evaluate(() => document.activeElement.dataset.pad || document.activeElement.id || document.activeElement.tagName);
    const open = () => page.evaluate(() => (document.querySelector('dialog[open]') || {}).id || null);
    const hold = async (n = 8) => { for (let i = 0; i < n; i++) { await page.keyboard.down('Enter'); await sleep(40); } await page.keyboard.up('Enter'); await sleep(200); };
    const view = async item => { await page.click('[data-menu="view"]'); await page.click(`[data-item="${item}"]`); };
    const moving = async () => await page.getAttribute('#btnMove', 'aria-pressed') === 'true';

    // ---------- Cue keys ----------
    await api('/api/cue', { id: 1 }); await cue(1);
    await blur();
    posts.length = 0;
    for (const k of ['3', 'q', 'g']) await page.keyboard.press(k);
    await sleep(200);
    check('Cue keys start off', sent('/api/cue') === 0 && sent('/api/timeline') === 0 && !(await page.evaluate(() => cueGrid.classList.contains('keyed'))), posts);
    await view('cuekeys');
    check('View › Cue keys shows a key on each pad', await page.evaluate(() => [...document.querySelectorAll('.cues .cue:not(.empty)')].every(b => getComputedStyle(b, '::after').content === `"${b.dataset.key}"`)));
    const keys = '1234qwerasdf', pads = await page.evaluate(() => [...cueGrid.children].map(b => !b.classList.contains('empty')));
    for (let i = 11; i >= 0; i--) {
      await page.keyboard.press(keys[i]);
      if (pads[i]) check(`${keys[i]} fires cue ${i + 1}`, await cue(i + 1) === i + 1, (await st()).active_cue);
      else { await sleep(150); check(`${keys[i]} on an empty pad does nothing`, !(await page.evaluate(() => cueGrid.classList.contains('assigning')))); }
    }
    check('A cue key does not arm', (await st()).output_state === 'disarmed');
    await page.keyboard.press('CapsLock');
    await page.keyboard.press('Q');
    check('A cue key works with Caps Lock', await cue(5) === 5);
    await page.keyboard.press('CapsLock');
    posts.length = 0;
    for (let i = 0; i < 6; i++) { await page.keyboard.down('2'); await sleep(30); }
    await page.keyboard.up('2');
    await sleep(150);
    check('A held cue key fires once', sent('/api/cue') === 1, sent('/api/cue'));
    posts.length = 0;
    await page.evaluate(() => LCPanels.front('clips'));
    await page.focus('#mediaSearch'); await page.keyboard.type('1q'); await page.fill('#mediaSearch', '');
    await page.keyboard.press('Control+1');
    await page.keyboard.press('Shift+?'); await page.keyboard.press('3'); await page.keyboard.press('Shift+?');
    await page.click('#btnMediaBrowse'); await blur(); await page.keyboard.press('3');
    check('No cue key while typing, with Ctrl, in Setup or in Browse', sent('/api/cue') === 0, posts);
    await page.click('#mbClose');
    await page.evaluate(() => LCPanels.front('cues'));
    await api('/api/mode', { op_mode: 'burn' }); await page.waitForFunction(() => state.op_mode === 'burn');
    await blur(); await page.keyboard.press('3'); await sleep(150);
    check('No cue key in Forge', sent('/api/cue') === 0, posts);
    await api('/api/mode', { op_mode: 'show' }); await page.waitForFunction(() => state.op_mode === 'show');

    // ---------- GO, and a held Enter ----------
    await api('/api/timeline/entries', { entries: Array.from({ length: 12 }, (_, i) => ({ cue_id: 1 + i % 4, start_ms: i * 60000, crossfade_ms: 0, label: `e${i}` })) });
    await page.evaluate(() => LCPanels.front('timeline'));
    await page.waitForFunction(() => !tlGo.disabled);
    const goes = () => posts.filter(([u, b]) => u === '/api/timeline' && /"go"/.test(b)).length;
    await blur(); posts.length = 0;
    await page.keyboard.press('g'); await sleep(200);
    check('G is timeline GO', goes() === 1 && (await st()).timeline.active_index !== null, posts);
    posts.length = 0;
    await page.focus('#tlGo'); await hold();
    check('A held Enter on GO runs one entry', goes() === 1, goes());
    await api('/api/timeline', { action: 'stop' });
    posts.length = 0;
    await page.focus('#cue-2'); await hold();
    check('A held Enter on a pad fires once', sent('/api/cue') === 1, sent('/api/cue'));
    await page.focus('#btnArm'); posts.length = 0; await hold();
    check('A held Enter on Arm presses once', sent('/api/arm_step') === 1 && await out('armed') === 'armed', posts);
    await light(); await page.focus('#btnArm'); await page.keyboard.down('Enter'); await page.keyboard.down('Space');
    check('Space still blacks out with Enter held', await out('armed') === 'armed');
    await page.keyboard.up('Space'); await page.keyboard.up('Enter');

    // ---------- Arrows between pads ----------
    check('The pads are one Tab stop', await page.evaluate(() => [...cueGrid.children].filter(b => b.tabIndex === 0).length) === 1);
    posts.length = 0;
    await page.focus('#cue-1');
    const walk = [];
    for (const k of ['ArrowRight', 'ArrowDown', 'ArrowLeft', 'ArrowUp', 'ArrowUp', 'End', 'Home']) { await page.keyboard.press(k); walk.push(await focused()); }
    check('Arrows, Home and End move between pads', walk.join() === '2,5,4,1,1,12,1', walk);
    check('Moving between pads fires nothing', sent('/api/cue') === 0);

    // ---------- Move tool ----------
    const offX = () => page.inputValue('#geoOffX');
    await blur();
    await page.keyboard.press('m');
    const x0 = Number(await offX());
    await page.keyboard.press('ArrowRight');
    check('Arrows nudge right after M', await moving() && Math.abs(Number(await offX()) - x0 - 0.01) < 1e-6, [x0, await offX()]);
    await page.keyboard.press('ArrowLeft');
    await page.keyboard.press('m');
    check('M turns it off again', !(await moving()));
    await page.keyboard.press('Shift+?'); await blur(); await page.keyboard.press('m');
    check('M does nothing behind Setup', !(await moving()));
    await page.keyboard.press('Shift+?');
    await page.keyboard.press('Control+b');
    check('Ctrl B opens Browse', await page.isVisible('#mbClose'));
    await blur(); await page.keyboard.press('m');
    check('M does nothing behind Browse', !(await moving()));
    await page.keyboard.press('Control+b');
    check('Ctrl B closes Browse', !(await page.isVisible('#mbClose')));

    // ---------- Esc on a question ----------
    await light();
    await page.click('#modeForge');
    check('Forge asks while lit', await open() === 'askDlg');
    await page.keyboard.press('Escape');
    check('Esc blacks out and answers Stay', await out('armed') === 'armed' && await open() === null && (await st()).op_mode === 'show');
    check('The page is usable again', await page.evaluate(() => !document.body.dataset.asking && !document.querySelector('[inert]:not(select)')));
    await light();
    await page.keyboard.press('Control+s');
    check('Ctrl S asks for a show name', await open() === 'showDlg');
    await page.keyboard.press('Escape');
    check('Esc blacks out and closes Save show', await out('armed') === 'armed' && await open() === null);

    // ---------- Open show ----------
    fs.writeFileSync(path.join(dir, 'a.lcc'), JSON.stringify(await api('/api/show?name=a')));
    await light();
    let files = 0;
    page.on('filechooser', () => files++);
    await page.keyboard.press('Control+o');
    await page.waitForSelector('#askDlg[open]');
    check('Ctrl O asks first while lit', files === 0 && /disarms/.test(await page.textContent('#askBody')));
    await page.click('#askDlg [data-v="stay"]');
    await sleep(150);
    check('Cancel leaves the laser on', files === 0 && (await st()).output_state === 'laser_on');
    await page.keyboard.press('Control+o');
    const [lit] = await Promise.all([page.waitForEvent('filechooser'), page.click('#askDlg [data-v="go"]')]);
    await lit.setFiles(path.join(dir, 'a.lcc'));
    check('Choosing a file loads it, disarmed', await out('disarmed') === 'disarmed');
    await page.waitForFunction(() => state.output_state === 'disarmed');
    const [dark] = await Promise.all([page.waitForEvent('filechooser'), page.keyboard.press('Control+o')]);
    check('Dark, Ctrl O goes straight to the file', !!dark && await open() === null);

    // ---------- Save inside an editor ----------
    await page.click('[data-menu="media"]'); await page.click('[data-item="text"]');
    await page.fill('#txText', 'KEYS');
    await page.waitForFunction(() => !txSave.disabled);
    await page.keyboard.press('Control+s');
    await page.waitForFunction(() => /is in Clips/.test(textEd.textContent));
    check('Ctrl S in the text editor saves the clip', await open() === null);
    await page.click('#txClose');
    const [svg] = await Promise.all([page.waitForEvent('filechooser'), page.evaluate(() => btnMotion.click())]);
    await svg.setFiles({ name: 'box.svg', mimeType: 'image/svg+xml', buffer: Buffer.from(SVG) });
    await page.waitForFunction(() => !motionEd.hidden && !moSave.disabled);
    await page.keyboard.press('Control+s');
    await page.waitForFunction(() => /is in Clips/.test(motionEd.textContent));
    check('Ctrl S in the motion editor saves the clip', await open() === null);
    await page.click('#moClose');
    await page.click('[data-menu="media"]'); await page.click('[data-item="movie"]');
    await page.waitForSelector('#studio:not([hidden])');
    await page.keyboard.press('Control+s'); await sleep(150);
    check('Ctrl S in an empty video studio does not save the show', await open() === null);
    await page.click('#vsClose');

    // ---------- A popped-out window ----------
    const pop = await ctx.newPage(); watch(pop);
    await pop.goto(`${BASE}/#pop=cues`); await pop.waitForSelector('#cue-1');
    check('A new window follows the cue keys switch', await pop.waitForFunction(() => cueGrid.classList.contains('keyed'), null, { timeout: 3000 }).then(() => true, () => false));
    await pop.keyboard.press('4');
    check('Cue keys fire from a popped-out window', await cue(4) === 4);
    await pop.keyboard.press('Shift+?');
    check('? there opens the page in the main window', await until(() => page.evaluate(() => LCSetup.page), 'keys') === 'keys');
    await pop.keyboard.press('Shift+?');
    check('? there closes it again', await until(() => page.evaluate(() => LCSetup.page), null) === null);
    await pop.keyboard.press('Control+s');
    check('Ctrl S there asks in the main window', await until(open, 'showDlg') === 'showDlg');
    await page.click('#btnShowSaveCancel');
    await pop.keyboard.press('Control+o');
    check('Ctrl O there asks in the main window', await until(open, 'askDlg') === 'askDlg');
    const [far] = await Promise.all([page.waitForEvent('filechooser'), page.click('#askDlg [data-v="go"]')]);
    check('and its button opens the file window', !!far);
    await view('cuekeys');
    check('Turning cue keys off reaches every window', await pop.waitForFunction(() => !cueGrid.classList.contains('keyed'), null, { timeout: 3000 }).then(() => true, () => false));
    await pop.close();

    // ---------- How long the switch lasts ----------
    await view('cuekeys'); await load();
    check('Cue keys survive a reload', await page.evaluate(() => cueGrid.classList.contains('keyed')));
    const fresh = await (await browser.newContext()).newPage();
    await fresh.goto(BASE); await fresh.waitForSelector('#cue-1');
    check('A new start has them off', !(await fresh.evaluate(() => cueGrid.classList.contains('keyed'))));
    await fresh.close();

    await walkthrough(browser);
    check('No page errors', errors.length === 0, errors);
  } catch (e) {
    failed++; console.log(`FAIL stopped: ${e.stack}`);
  } finally {
    if (browser) await browser.close();
    server.kill();
    await sleep(200);
    fs.rmSync(dir, { recursive: true, force: true });
  }
  console.log(`keys acceptance: ${passed} passed, ${failed} failed`);
  process.exit(failed ? 1 : 0);
})();

#!/usr/bin/env node
// Browser check for .lcc show files (simulator only, never --allow-usb).
// Usage: cargo build && node scripts/show_file_check.js
// Saves a show from the UI, resets the engine, loads the file back through the UI,
// and checks the settings, relabelled cue pad, DISARMED state and no page scroll.
// Env: LC_PORT (default 28775), LC_OSC_PORT (default 29075), CHROMIUM_PATH, SHOT_DIR.

const { spawn } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');
const { chromium } = require('playwright');
// Input settings saved on this computer must not change the run.
process.env.LASERCUBE_INPUTS_FILE = require('path').join(require('os').tmpdir(), `lc-inputs-${process.pid}.json`);

const PORT = Number(process.env.LC_PORT || 28775);
const OSC_PORT = Number(process.env.LC_OSC_PORT || 29075);
const BASE = `http://127.0.0.1:${PORT}`;
const BIN = path.join(__dirname, '..', 'target', 'debug', 'lasercube-control');
const results = [];
const check = (name, ok, detail = '') => {
  results.push(ok);
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail ? '  (' + detail + ')' : ''}`);
};
const sleep = ms => new Promise(r => setTimeout(r, ms));

(async () => {
  const srv = spawn(BIN, ['serve', '--port', String(PORT), '--osc-port', String(OSC_PORT),
    '--media-dir', fs.mkdtempSync(path.join(os.tmpdir(), 'lc-media-'))], { stdio: 'ignore' });
  let browser;
  try {
    for (let i = 0; i < 50; i++) {
      try { await fetch(BASE + '/api/state'); break; } catch { await sleep(100); }
    }
    browser = await chromium.launch(process.env.CHROMIUM_PATH ? { executablePath: process.env.CHROMIUM_PATH } : {});
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 }, acceptDownloads: true });
    await page.goto(BASE);
    await page.waitForSelector('#cue-1');
    const api = (m, u, b) => page.evaluate(async ([m, u, b]) => {
      const r = await fetch(u, { method: m, headers: m === 'POST' ? { 'Content-Type': 'application/json' } : {}, body: m === 'POST' ? JSON.stringify(b || {}) : undefined });
      return { ok: r.ok, body: await r.json() };
    }, [m, u, b]);

    // A non-default show: dimmer 37%, flip X, a keep-out mask, cue 3 active.
    const s0 = (await api('GET', '/api/state')).body;
    const cfg = { ...s0.safety, brightness_cap: 0.37, flip_x: true, path_optimizer: true, bow_x: -0.1, flat_field_half_angle_deg: 25,
      keep_out_masks: [{ label: 'door', x_min: 0.1, x_max: 0.3, y_min: -0.1, y_max: 0.2 }] };
    await api('POST', '/api/config', { safety: cfg });
    await api('POST', '/api/cue', { id: 3 });

    let dialogs = 0;
    page.on('dialog', d => { dialogs++; d.dismiss(); });
    await page.click('[data-menu="show"]');
    await page.click('[data-item="save"]');
    await page.fill('#showName', 'Club night');
    const [dl] = await Promise.all([page.waitForEvent('download'), page.click('#btnShowSaveGo')]);
    check('save uses the inline name field, no blocking dialog', dialogs === 0, `dialogs=${dialogs}`);
    const file = path.join(os.tmpdir(), `lc-show-${PORT}.lcc`);
    await dl.saveAs(file);
    const saved = JSON.parse(fs.readFileSync(file, 'utf8'));
    check('save downloads Club-night.lcc', dl.suggestedFilename() === 'Club-night.lcc', dl.suggestedFilename());
    check('file holds format, version and settings',
      saved.format === 'lasercube-show' && saved.version === 1 && Math.abs(saved.safety.brightness_cap - 0.37) < 1e-6
      && saved.safety.flip_x === true && saved.safety.keep_out_masks.length === 1 && saved.active_cue === 3);

    // Relabel a pad in the file, reset the engine, arm it, then load through the UI.
    saved.cues.find(c => c.id === 2).label = 'Opener';
    fs.writeFileSync(file, JSON.stringify(saved));
    await api('POST', '/api/config', { safety: s0.safety });
    await api('POST', '/api/cue', { id: 1 });
    await api('POST', '/api/arm_step');
    await page.setInputFiles('#showFileInput', file);
    await page.waitForFunction(() => /Loaded/.test(document.getElementById('showStatus').textContent), null, { timeout: 3000 });
    const s1 = (await api('GET', '/api/state')).body;
    check('load restores dimmer, flip and mask', Math.abs(s1.safety.brightness_cap - 0.37) < 1e-6 && s1.safety.flip_x
      && s1.safety.keep_out_masks.length === 1, JSON.stringify(s1.safety.keep_out_masks));
    check('load restores bow and wide angle', Math.abs(s1.safety.bow_x + 0.1) < 1e-6 && s1.safety.bow_y === 0 && s1.safety.flat_field_half_angle_deg === 25,
      `${s1.safety.bow_x} ${s1.safety.bow_y} ${s1.safety.flat_field_half_angle_deg}`);
    check('path optimizer: off in a new show, saved and restored', s0.safety.path_optimizer === false
      && saved.safety.path_optimizer === true && s1.safety.path_optimizer === true);
    check('load restores the active cue', s1.active_cue === 3, String(s1.active_cue));
    check('load leaves the engine DISARMED', s1.output_state === 'disarmed', s1.output_state);
    await sleep(600);
    check('relabelled pad shows in the grid', (await page.textContent('#cue-2')).includes('Opener'));
    check('dimmer control follows the loaded show', (await page.inputValue('#dimmer')) === '37');

    // A broken file changes nothing and says why.
    const bad = path.join(os.tmpdir(), `lc-show-bad-${PORT}.lcc`);
    fs.writeFileSync(bad, JSON.stringify({ ...saved, version: 9 }));
    await page.setInputFiles('#showFileInput', bad);
    await page.waitForFunction(() => /Not loaded/.test(document.getElementById('showStatus').textContent), null, { timeout: 3000 });
    const s2 = (await api('GET', '/api/state')).body;
    check('bad file is refused with a reason', /version 9/.test(await page.textContent('#showStatus')));
    check('bad file changes nothing', JSON.stringify(s2.safety) === JSON.stringify(s1.safety));

    const scroll = await page.evaluate(() => [document.documentElement.scrollHeight, window.innerHeight]);
    check('no page scroll', scroll[0] <= scroll[1], scroll.join(' vs '));
    if (process.env.SHOT_DIR) {
      await page.locator('#showSection').scrollIntoViewIfNeeded();
      await page.screenshot({ path: path.join(process.env.SHOT_DIR, 'show-file-ui.png') });
    }
  } catch (e) {
    check('script ran', false, e.message);
  } finally {
    if (browser) await browser.close();
    srv.kill();
  }
  const failed = results.filter(r => !r).length;
  console.log(`${results.length - failed}/${results.length} passed`);
  process.exit(failed ? 1 : 0);
})();

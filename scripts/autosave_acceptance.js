#!/usr/bin/env node
// Autosave and engine-restart checks in a real browser, simulator only.
// Env: LC_PORT (default 28965), LC_OSC_PORT (default 29200), CHROMIUM_PATH (optional).
// Input settings saved on this computer must not change the run.
process.env.LASERCUBE_INPUTS_FILE = require('path').join(require('os').tmpdir(), `lc-inputs-${process.pid}.json`);
const { spawn } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');
const { chromium } = require('playwright');

const BIN = path.join(__dirname, '..', 'target', 'debug', process.platform === 'win32' ? 'lasercube-control.exe' : 'lasercube-control');
const PORT = Number(process.env.LC_PORT || 28965);
const OSC = Number(process.env.LC_OSC_PORT || 29200);
const BASE = `http://127.0.0.1:${PORT}`;
const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'lc-autosave-'));
const sleep = ms => new Promise(r => setTimeout(r, ms));
let failed = 0, total = 0, server;
const check = (name, ok, detail = '') => {
  total++; if (!ok) failed++;
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail === '' ? '' : `  (${detail})`}`);
};
async function start() {
  server = spawn(BIN, ['serve', '--port', PORT, '--osc-port', OSC, '--media-dir', dir, '--report-dir', path.join(dir, 'reports')], { stdio: 'ignore', env: { ...process.env, RUST_LOG: 'warn' } });
  for (let i = 0; i < 100; i++) {
    try { if ((await fetch(BASE + '/api/state')).ok) return; } catch (_) {}
    await sleep(100);
  }
  throw new Error('server did not start');
}
const crash = () => new Promise(r => { server.once('exit', r); server.kill('SIGKILL'); });

(async () => {
  await start();
  const browser = await chromium.launch(process.env.CHROMIUM_PATH ? { executablePath: process.env.CHROMIUM_PATH } : {});
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
    await page.goto(BASE);
    const state = () => page.evaluate(async () => (await fetch('/api/state')).json());
    const shown = () => page.isVisible('#lastShow');
    await page.waitForFunction('state');
    check('A first start offers nothing', !(await shown()));
    await page.evaluate(() => post('/api/config', { safety: { ...state.safety, brightness_cap: 0.35, keep_out_masks: [{ label: 'Audience', x_min: -0.3, x_max: 0.3, y_min: -0.5, y_max: -0.2 }] } }));
    for (let i = 1; i <= 6; i++) await page.evaluate(id => post('/api/cue', { id }), i);
    await sleep(3000);

    await crash();
    await start();
    await page.waitForSelector('#lastShow:not([hidden])', { timeout: 5000 });
    const text = await page.textContent('#lastShowText');
    check('An open console offers the lost show after a crash', /1 keep-out mask/.test(text) && /35%/.test(text), text.trim());
    const rows = await page.textContent('#logList');
    check('The session log starts over with the new engine', /Engine started/.test(rows) && !/Audience/.test(rows));
    let s = await state();
    check('Nothing is restored by itself', s.safety.keep_out_masks.length === 0);
    if (process.env.LC_SHOT) await page.screenshot({ path: process.env.LC_SHOT });
    const hit = await page.evaluate(() => ['btnBlackout', 'btnDisarm', 'btnArm', 'btnLaserOn'].filter(id => {
      const el = document.getElementById(id); if (!el) return false;
      const r = el.getBoundingClientRect();
      return !el.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2));
    }));
    check('The offer covers no safety control', hit.length === 0, hit.join());

    await page.evaluate(() => post('/api/arm_step'));
    await page.click('#lastShowRestore');
    await page.waitForSelector('#lastShow', { state: 'hidden' });
    s = await state();
    check('Restore brings the mask and dimmer back', s.safety.keep_out_masks.length === 1 && Math.abs(s.safety.brightness_cap - 0.35) < 1e-3);
    check('Restore leaves the console disarmed', s.output_state === 'disarmed', s.output_state);

    await sleep(3000);
    await crash();
    await start();
    await page.reload();
    await page.waitForSelector('#lastShow:not([hidden])');
    await page.click('#lastShowDismiss');
    await page.waitForSelector('#lastShow', { state: 'hidden' });
    s = await state();
    check('Not now keeps the fresh show', s.safety.keep_out_masks.length === 0);
    await page.reload();
    await page.waitForFunction('state');
    await sleep(300);
    check('Not now is remembered', !(await shown()));

    const bad = await page.evaluate(async () => {
      await postConfigInOrder({ safety: { brightness_cap: 0.05 } });
      return document.getElementById('bgWarnText').textContent;
    });
    check('A refused setting says so', /Settings not changed: missing field/.test(bad), bad);
  } catch (e) {
    check('Run finished', false, e.stack);
  } finally {
    await browser.close();
    server.kill();
    fs.rmSync(dir, { recursive: true, force: true });
  }
  console.log(`\n${total - failed}/${total} autosave checks passed`);
  process.exit(failed ? 1 : 0);
})();

#!/usr/bin/env node
// Headless UI acceptance checks for the operator console (simulator only).
//
// Usage: cargo build && node scripts/ui_acceptance.js
// Starts `target/debug/lasercube-control serve` on spare ports (never --allow-usb),
// drives the UI with Playwright/Chromium and exits non-zero on any failure.
// Env: LC_PORT (default 28765), LC_OSC_PORT (default 29000), CHROMIUM_PATH (optional).

const { spawn } = require('child_process');
const path = require('path');
const { chromium } = require('playwright');

const PORT = Number(process.env.LC_PORT || 28765);
const OSC_PORT = Number(process.env.LC_OSC_PORT || 29000);
const BASE = `http://127.0.0.1:${PORT}`;
const BIN = path.join(__dirname, '..', 'target', 'debug', 'lasercube-control');

const results = [];
function check(name, ok, detail = '') {
  results.push({ name, ok, detail });
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail ? '  (' + detail + ')' : ''}`);
}
const sleep = ms => new Promise(r => setTimeout(r, ms));

async function api(page, method, url, body) {
  return page.evaluate(async ([m, u, b]) => {
    const res = await fetch(u, {
      method: m,
      headers: m === 'POST' ? { 'Content-Type': 'application/json' } : {},
      body: m === 'POST' ? JSON.stringify(b || {}) : undefined,
    });
    return res.json();
  }, [method, url, body]);
}
const state = page => api(page, 'GET', '/api/state');

async function waitFor(page, pred, ms = 3000) {
  const t0 = Date.now();
  let s;
  while (Date.now() - t0 < ms) {
    s = await state(page);
    if (pred(s)) return s;
    await sleep(50);
  }
  return s;
}

async function goLive(page) {
  await api(page, 'POST', '/api/arm_step');
  await api(page, 'POST', '/api/laser_on');
  return waitFor(page, s => s.output_state === 'laser_on');
}

(async () => {
  const server = spawn(BIN, ['serve', '--port', String(PORT), '--osc-port', String(OSC_PORT)], {
    stdio: ['ignore', 'pipe', 'pipe'],
    env: { ...process.env, RUST_LOG: 'warn' },
  });
  let exitCode = 1;
  let serverExited = false;
  server.on('exit', code => { serverExited = true; if (code) console.error(`server exited with ${code}`); });
  const launchOpts = process.env.CHROMIUM_PATH ? { executablePath: process.env.CHROMIUM_PATH } : {};
  const browser = await chromium.launch(launchOpts);
  try {
    await sleep(600);
    if (serverExited) throw new Error(`server did not start on port ${PORT} (port in use?)`);
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
    await page.goto(BASE);
    await page.waitForFunction(() => document.getElementById('statePill').textContent.length > 0);

    // ---- Gap 1: Esc blacks out from every focus, including the Burn SVG textarea ----
    await api(page, 'POST', '/api/mode', { op_mode: 'burn' });
    await sleep(150);
    for (const [label, sel] of [
      ['Burn SVG textarea', '#burnSvg'],
      ['speed slider', '#burnSpd'],
      ['spectrum select', '#burnSpec'],
      ['Burn tab button', '#tabBurn'],
    ]) {
      const s0 = await goLive(page);
      await page.focus(sel);
      const t0 = Date.now();
      await page.keyboard.press('Escape');
      const s1 = await waitFor(page, s => s.output_state === 'disarmed', 1000);
      check(`Esc blacks out with ${label} focused`, s0.output_state === 'laser_on' && s1.output_state === 'disarmed',
        `${s0.output_state} -> ${s1.output_state} in ${Date.now() - t0} ms`);
    }
    {
      await goLive(page);
      await page.click('#burnSvg');
      await page.keyboard.type('a b');
      const s1 = await state(page);
      const v = await page.inputValue('#burnSvg');
      check('Space still types inside the SVG textarea', s1.output_state === 'laser_on' && v.endsWith('a b'), `value="${v}"`);
      await page.fill('#burnSvg', '');
      await page.focus('#burnSpd');
      await page.keyboard.press('Space');
      const s2 = await waitFor(page, s => s.output_state === 'disarmed', 1000);
      check('Space blacks out with a slider focused', s2.output_state === 'disarmed');
    }
    await api(page, 'POST', '/api/mode', { op_mode: 'show' });

    exitCode = results.every(r => r.ok) ? 0 : 1;
  } catch (e) {
    console.error(e);
  } finally {
    await browser.close();
    server.kill('SIGINT');
  }
  console.log(`\n${results.filter(r => r.ok).length}/${results.length} UI checks passed`);
  process.exit(exitCode);
})();

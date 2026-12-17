#!/usr/bin/env node
// Browser check of the walkthrough window (simulator only, never --allow-usb).
//
// Usage: cargo build && node scripts/walkthrough_window_check.js [shots-dir]
// Runs Checklist B dry in the simulator with --prompter window, clicks YES through
// first light in Chromium, then presses Space (BLACKOUT) while the engine is LASER ON
// and checks the engine disarmed and the run stopped. A second run kills the runner
// mid-prompt and checks the page shows RUNNER LOST. Exits non-zero on any failure.

const { spawn, execFileSync } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');
const { chromium } = require('playwright');

const BIN = path.join(__dirname, '..', 'target', 'debug', 'lasercube-control');
const FILE = path.join(__dirname, '..', 'tools', 'walkthrough', 'checklist-b-first-light.json');
const SHOTS = process.argv[2] || null;
const sleep = ms => new Promise(r => setTimeout(r, ms));
let failed = 0;
function check(name, ok, detail = '') {
  if (!ok) failed++;
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail ? '  (' + detail + ')' : ''}`);
}

const children = [];
function cleanup() {
  for (const c of children) { try { c.kill('SIGKILL'); } catch {} }
  try { execFileSync('pkill', ['-f', 'lasercube-control serve --port 288']); } catch {}
}
function startRun(port, win) {
  const ev = fs.mkdtempSync(path.join(os.tmpdir(), 'lc-win-'));
  const child = spawn(BIN, ['walkthrough', 'run', FILE, '--prompter', 'window', '--no-open', '--mute-sfx',
    '--port', String(port), '--osc-port', String(port + 1000), '--window-port', String(win), '--evidence', ev],
    { stdio: 'ignore' });
  children.push(child);
  return { child, ev };
}

async function engineState(port) {
  try { return await (await fetch(`http://127.0.0.1:${port}/api/state`)).json(); } catch { return null; }
}

async function waitPrompt(page, n) {
  await page.waitForFunction(k => document.querySelector('#card .step-no')?.textContent.startsWith(`POP-UP ${k} OF`), n, { timeout: 20000 });
  await page.waitForFunction(() => !document.getElementById('btnYes').disabled, null, { timeout: 5000 });
}

async function shot(page, name) {
  if (SHOTS) { fs.mkdirSync(SHOTS, { recursive: true }); await page.screenshot({ path: path.join(SHOTS, name) }); }
}

(async () => {
  const browser = await chromium.launch(process.env.CHROMIUM_PATH ? { executablePath: process.env.CHROMIUM_PATH } : {});
  const ctx = await browser.newContext({ viewport: { width: 1440, height: 900 }, deviceScaleFactor: 2 });

  // ---- Run 1: YES through first light, then Space = BLACKOUT while LASER ON ----
  {
    const port = 28866, win = 28868;
    const { child, ev } = startRun(port, win);
    await sleep(800);
    const page = await ctx.newPage();
    await page.goto(`http://127.0.0.1:${win}/`);
    await waitPrompt(page, 1);
    const banner = await page.textContent('#banner');
    check('dry-run banner', banner.includes('DRY RUN - KEYS STAY OFF'), banner);
    check('keys shown OFF', (await page.textContent('#sKeys')) === 'OFF');
    const noScroll = await page.evaluate(() => document.documentElement.scrollHeight <= innerHeight && document.body.scrollHeight <= innerHeight);
    check('no page scroll', noScroll);
    await shot(page, 'window-1-preflight.png');
    // T91: REMAIN counts down live (-m:ss), at least once a second.
    {
      const secs = t => { const m = /-(\d+):(\d{2})/.exec(t || ''); return m ? +m[1] * 60 + +m[2] : NaN; };
      const r0 = secs(await page.textContent('#tLeft'));
      await sleep(2300);
      const r1 = secs(await page.textContent('#tLeft'));
      check('REMAIN counts down every second', r0 > 0 && r1 >= r0 - 3 && r1 <= r0 - 2, `${r0} -> ${r1}`);
    }
    for (let n = 1; n <= 8; n++) { await waitPrompt(page, n); await page.keyboard.press('Enter'); }
    await waitPrompt(page, 9);
    const st = await engineState(port);
    check('engine LASER ON at pop-up 9', st && st.output_state === 'laser_on', st && st.output_state);
    check('border amber, not red, in a dry run', (await page.evaluate(() => document.body.dataset.state)) === 'armed');
    check('software shown LASER ON', (await page.textContent('#tSoft')) === 'LASER ON');
    await shot(page, 'window-2-armed.png');
    await page.keyboard.press('Space');
    await page.waitForFunction(() => document.getElementById('note').textContent.startsWith('Blackout sent to the engine'), null, { timeout: 3000 }).catch(() => {});
    check('Space posted the blackout straight to the engine', (await page.textContent('#note')).includes(`:${port}`));
    await shot(page, 'window-3-blackout.png');
    await waitPrompt(page, 10); // the closing "keys OFF" prompt
    check('closing prompt is OK only', (await page.textContent('#btnYes')).startsWith('OK'));
    await page.click('#btnYes');
    const code = await new Promise(r => child.on('exit', c => r(c)));
    check('run stopped with exit 2', code === 2, String(code));
    const result = JSON.parse(fs.readFileSync(path.join(ev, 'result.json'), 'utf8'));
    const tl = fs.readFileSync(path.join(ev, 'timeline.txt'), 'utf8');
    check('engine disarmed right after the No', /-> No\n.*BLACKOUT \(Stopped: first light looked wrong\) -> OK; state="disarmed"/.test(tl));
    check('stop reason recorded', result.reason === 'Stopped: first light looked wrong', result.reason);
    await page.waitForFunction(() => document.querySelector('#card .step-no')?.textContent === 'STOPPED', null, { timeout: 5000 }).catch(() => {});
    check('page shows STOPPED, not RUNNER LOST', (await page.textContent('#card .step-no')) === 'STOPPED');
    await page.close();
  }

  // ---- Run 2: runner crashes mid-prompt -> RUNNER LOST ----
  {
    const port = 28876, win = 28878;
    const { child, ev } = startRun(port, win);
    await sleep(800);
    const page = await ctx.newPage();
    await page.goto(`http://127.0.0.1:${win}/`);
    for (let n = 1; n <= 8; n++) { await waitPrompt(page, n); await page.keyboard.press('Enter'); }
    await waitPrompt(page, 9);
    child.kill('SIGKILL');
    await page.waitForFunction(() => document.querySelector('#card .step-no')?.textContent === 'RUNNER LOST', null, { timeout: 5000 }).catch(() => {});
    check('page shows RUNNER LOST', (await page.textContent('#card .step-no')) === 'RUNNER LOST');
    await sleep(500);
    const st = await engineState(port);
    check('engine disarmed after runner crash', st && st.output_state === 'disarmed', st && st.output_state);
    await shot(page, 'window-4-runner-lost.png');
    const tl = fs.readFileSync(path.join(ev, 'timeline.txt'), 'utf8');
    const pid = (tl.match(/server PID (\d+)/) || [])[1];
    if (pid) try { execFileSync('kill', [pid]); } catch {}
    await page.close();
  }

  await browser.close();
  console.log(failed ? `${failed} check(s) FAILED` : 'All checks passed');
  process.exit(failed ? 1 : 0);
})().catch(e => { console.error(e); cleanup(); process.exit(1); });

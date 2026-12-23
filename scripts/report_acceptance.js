#!/usr/bin/env node
// Headless acceptance for bug reporting and the /report recovery page.
// Simulator only: never passes --allow-usb.
//
// Usage: cargo build && node scripts/report_acceptance.js [screenshot dir]

const { spawn } = require('child_process');
const path = require('path');
const fs = require('fs');
const { chromium } = require('playwright');
// Input settings saved on this computer must not change the run.
process.env.LASERCUBE_INPUTS_FILE = require('path').join(require('os').tmpdir(), `lc-inputs-${process.pid}.json`);

const PORT = Number(process.env.LC_REPORT_PORT || 28865);
const OSC_PORT = Number(process.env.LC_REPORT_OSC_PORT || 29165);
const BASE = `http://127.0.0.1:${PORT}`;
const BIN = path.join(__dirname, '..', 'target', 'debug', 'lasercube-control');
const SHOTS = process.argv[2] || process.env.SHOTS || '';
const REPORT_DIR = fs.mkdtempSync(path.join(require('os').tmpdir(), 'lc-report-acc-'));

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
    const text = await res.text();
    let json = null;
    try { json = JSON.parse(text); } catch (_) {}
    return { status: res.status, json, text };
  }, [method, url, body]);
}

function startServer() {
  return spawn(BIN, ['serve', '--port', String(PORT), '--osc-port', String(OSC_PORT), '--report-dir', REPORT_DIR, '--host-alias', 'booth'], {
    stdio: ['ignore', 'pipe', 'pipe'],
    env: { ...process.env, RUST_LOG: 'warn' },
  });
}

async function waitUp() {
  for (let i = 0; i < 50; i++) {
    try {
      const r = await fetch(BASE + '/api/state');
      if (r.ok) return;
    } catch (_) {}
    await sleep(100);
  }
  throw new Error('server did not start');
}

(async () => {
  let server = startServer();
  let exitCode = 1;
  const kill = () => { try { server.kill('SIGINT'); } catch (_) {} };
  process.on('exit', kill);
  try {
    await waitUp();
    // Same rule as ui_acceptance.js: CHROMIUM_PATH if set, else Playwright's own browser.
    const browser = await chromium.launch(
      process.env.CHROMIUM_PATH ? { headless: true, executablePath: process.env.CHROMIUM_PATH } : { headless: true },
    );
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
    const blackoutPosts = [];
    page.on('request', req => {
      if (req.method() === 'POST' && /\/api\/(blackout|disarm|laser_on|arm)/.test(req.url())) {
        blackoutPosts.push(req.url());
      }
    });
    await page.goto(BASE + '/', { waitUntil: 'domcontentloaded' });
    await page.click('[data-menu="help"]');
    await page.click('[data-item="report"]');
    await page.waitForSelector('#reportPanel');
    await sleep(250);
    check('Problem reports page has the report form', await page.isVisible('#reportPanel'));
    const scroll = await page.evaluate(() => document.documentElement.scrollHeight <= window.innerHeight + 1);
    check('Console stays viewport-locked with Problem reports open', scroll);
    check('Recent Incidents list is present', await page.isVisible('#incidentList'));
    check('Expected, frequency and impact fields are present', await page.isVisible('#reportExpected') && await page.isVisible('#reportFrequency') && await page.isVisible('#reportImpact'));
    check('Storage usage indicator is present', /reports/.test(await page.textContent('#storageStat')));
    check('Copy for Support preview is present', await page.isVisible('#supportPreview'));
    check('Show payload include option is gone', !(await page.$('#reportIncludeShow')));

    const draft = await api(page, 'POST', '/api/flight/draft', { reason: 'acceptance freeze' });
    check('Opening Report Bug freezes a snapshot token', draft.status === 200 && !!draft.json.token, draft.text);
    await api(page, 'POST', '/api/flight/event', { kind: 'action', message: 'after-open-event', source: 'ui' });

    await page.fill('#reportTitle', 'Acceptance report');
    await page.fill('#reportDesc', 'Simulator playback check');
    await page.fill('#reportExpected', 'Preview should follow the active cue.');
    await page.selectOption('#physObs', 'no_beam', { force: true });
    await page.fill('#physNote', 'no beam seen');
    await page.click('#btnPhys');
    await sleep(200);
    const phys = await page.textContent('#physRead');
    check('Physical observation records source, observation and age', /operator/.test(phys) && /no_beam/.test(phys) && /age/.test(phys), phys);

    await page.evaluate(() => {
      window.__stoppedTracks = 0;
      if (navigator.mediaDevices) {
        navigator.mediaDevices.getDisplayMedia = () => Promise.resolve({
          getTracks: () => [{ stop: () => { window.__stoppedTracks += 1; } }],
          getVideoTracks: () => [{ stop: () => { window.__stoppedTracks += 1; } }],
        });
      }
      window.ImageCapture = function () {
        this.grabFrame = () => Promise.reject(new Error('grab failed'));
      };
    });
    await page.click('#btnCaptureShot');
    await page.waitForFunction(() => {
      const note = document.getElementById('reportNote').textContent || '';
      return /Preview the screenshot|cancelled/.test(note);
    }, { timeout: 8000 }).catch(() => {});
    const stopped = await page.evaluate(() => window.__stoppedTracks);
    check('Capture failure stops MediaStream tracks', stopped >= 1, String(stopped));
    await page.evaluate(() => {
      if (navigator.mediaDevices) {
        navigator.mediaDevices.getDisplayMedia = () => Promise.reject(new Error('denied'));
      }
    });
    await page.click('#btnCaptureShot');
    await page.waitForFunction(() => {
      const note = document.getElementById('reportNote').textContent || '';
      return /Preview the screenshot|cancelled/.test(note);
    }, { timeout: 8000 }).catch(() => {});
    const approvedAfterCapture = await page.isChecked('#reportShotApproved');
    check('Screenshot capture resets the approval checkbox', approvedAfterCapture === false);

    const shotVisible = await page.evaluate(() => !document.getElementById('reportShot').hidden);
    if (shotVisible) {
      await page.locator('#btnApproveShot').scrollIntoViewIfNeeded();
      await page.click('#btnApproveShot');
      check('Approving a screenshot checks consent', await page.isChecked('#reportShotApproved'));
      await page.click('#btnCaptureShot');
      await page.waitForFunction(() => {
        const note = document.getElementById('reportNote').textContent || '';
        return /Preview the screenshot|cancelled/.test(note);
      }, { timeout: 8000 }).catch(() => {});
      check('Replacing a screenshot resets consent', !(await page.isChecked('#reportShotApproved')));
    } else {
      check('Approving a screenshot checks consent', false, 'no screenshot preview');
      check('Replacing a screenshot resets consent', false, 'no screenshot preview');
    }
    await page.locator('#btnRemoveShot').scrollIntoViewIfNeeded();
    await page.click('#btnRemoveShot');
    check('Removing a screenshot resets consent', !(await page.isChecked('#reportShotApproved')));
    await page.evaluate(() => {
      const box = document.getElementById('reportShotApproved');
      box.checked = true;
    });
    await page.locator('#btnSaveReport').scrollIntoViewIfNeeded();
    await page.click('#btnSaveReport');
    await page.waitForFunction(() => /Saved LL-BUG-|Draft kept|frozen|pinned/.test(document.getElementById('reportNote').textContent || ''), { timeout: 8000 }).catch(() => {});
    const note = await page.textContent('#reportNote');
    check('Saving a report from Setup succeeds', /Saved LL-BUG-/.test(note), note);
    check('Saving a report resets screenshot consent', !(await page.isChecked('#reportShotApproved')));

    const listed = await api(page, 'GET', '/api/reports');
    check('Saved report appears in history', Array.isArray(listed.json) && listed.json.length >= 1);
    const id = listed.json[0].id;
    check('Report ID uses LL-BUG-YYYYMMDD-HOST-NNN', /^LL-BUG-\d{8}-BOOTH-\d{3}$/.test(id), id);

    const saved = await api(page, 'GET', '/api/reports/' + id);
    const events = (saved.json.snapshot && saved.json.snapshot.events) || [];
    check('Saved snapshot is the freeze from composer open, not later events', events.every(e => e.message !== 'after-open-event'));
    check('Saved report includes expected, impact, build and platform', !!saved.json.expected && !!saved.json.impact && !!saved.json.app_version && !!saved.json.platform);
    check('Default export omits show payloads option', saved.json.include_show_payloads === undefined);

    await page.click('#reportList button');
    await sleep(150);
    const pinned = await api(page, 'GET', '/api/reports');
    check('Pin toggles on the saved report', pinned.json.some(r => r.id === id && r.pinned));

    const support = await api(page, 'GET', '/api/reports/' + id + '/support');
    check('Copy for Support returns the scannable layout', support.json && /LASER LIVE \| BUG REPORT/.test(support.json.text) && /RECENT ACTIVITY/.test(support.json.text) && /-00.0s/.test(support.json.text));

    await page.fill('#reportSearch', 'Acceptance');
    await sleep(100);
    check('History search keeps the matching report', /Acceptance report/.test(await page.textContent('#reportList')));

    await page.evaluate(() => {
      navigator.clipboard.writeText = () => Promise.reject(new Error('denied'));
    });
    await page.locator('#reportList button', { hasText: 'Copy for Support' }).click();
    await sleep(200);
    const fallbackHidden = await page.evaluate(() => document.getElementById('reportFallback').hidden);
    const fallbackVal = await page.inputValue('#reportFallback');
    check('Clipboard fallback shows the support summary when the API is restricted', !fallbackHidden && /LASER LIVE \| BUG REPORT/.test(fallbackVal));

    if (SHOTS) {
      fs.mkdirSync(SHOTS, { recursive: true });
      for (let i = 0; i < 5; i++) {
        await api(page, 'POST', '/api/flight/event', { kind: 'error', message: 'Timeline exception', source: 'ui' });
      }
      await page.click('#btnReportRefresh');
      await sleep(200);
      await page.evaluate(() => document.getElementById('reportPanel').scrollIntoView({ block: 'start' }));
      await page.screenshot({ path: path.join(SHOTS, 'diagnostics-dark-1440x900.png') });
      await page.evaluate(() => {
        document.documentElement.dataset.avTheme = 'light';
        document.documentElement.dataset.theme = 'light';
      });
      await sleep(100);
      await page.screenshot({ path: path.join(SHOTS, 'diagnostics-light-1440x900.png') });
    }

    kill();
    await sleep(400);
    server = startServer();
    await waitUp();
    const page2 = await browser.newPage({ viewport: { width: 1440, height: 900 } });
    await page2.goto(BASE + '/report', { waitUntil: 'domcontentloaded' });
    const rec = await api(page2, 'GET', '/api/reports');
    check('Saved reports survive an engine restart', rec.json.some(r => r.id === id && r.pinned));

    const broken = await browser.newPage({ viewport: { width: 1440, height: 900 } });
    const recoveryPosts = [];
    broken.on('request', req => {
      if (req.method() === 'POST') recoveryPosts.push(req.url());
    });
    await broken.route(BASE + '/', route => route.fulfill({ status: 200, contentType: 'text/html', body: '<html><body>broken console</body></html>' }));
    await broken.goto(BASE + '/', { waitUntil: 'domcontentloaded' });
    check('Main console can be broken for the recovery check', (await broken.textContent('body')).includes('broken console'));
    await broken.goto(BASE + '/report', { waitUntil: 'domcontentloaded' });
    await broken.evaluate(() => {
      if (navigator.mediaDevices) {
        navigator.mediaDevices.getDisplayMedia = () => Promise.reject(new Error('denied'));
      }
    });
    check('/report loads independently of the console', await broken.isVisible('#btnSaveReport'));
    check('/report has no Blackout button', !(await broken.$('#btnReportBlackout')) && !(await broken.$('button.blackout')));
    await broken.keyboard.press('Escape');
    await broken.keyboard.press('Space');
    await sleep(200);
    const operational = recoveryPosts.filter(u => /\/api\/(blackout|disarm|laser_on|arm_step|arm)/.test(u));
    check('/report Escape and Space do not POST operational commands', operational.length === 0, operational.join(','));
    await broken.fill('#reportTitle', 'Recovery report');
    await broken.fill('#reportDesc', 'Console failed to load');
    await broken.click('#btnSaveReport');
    await sleep(400);
    const recNote = await broken.textContent('#reportNote');
    check('/report can save a report after the console fails', /Saved LL-BUG-/.test(recNote), recNote);

    if (SHOTS) {
      await broken.screenshot({ path: path.join(SHOTS, 'report-recovery-dark-1440x900.png') });
      await broken.evaluate(() => { localStorage.setItem('lc-theme', 'light'); });
      await broken.reload({ waitUntil: 'domcontentloaded' });
      await broken.screenshot({ path: path.join(SHOTS, 'report-recovery-light-1440x900.png') });
    }

    // All-pinned retention: fill remaining slots, pin all, then save must fail and keep the draft.
    const existing = (await api(page2, 'GET', '/api/reports')).json || [];
    for (const row of existing) {
      await api(page2, 'POST', '/api/reports/' + row.id + '/pin', { pinned: true });
    }
    for (let i = existing.length; i < 50; i++) {
      const d = await api(page2, 'POST', '/api/flight/draft', {});
      await api(page2, 'POST', '/api/report', { title: 'pin' + i, description: 'fill', snapshot_token: d.json.token });
      const latest = (await api(page2, 'GET', '/api/reports')).json.slice(-1)[0];
      await api(page2, 'POST', '/api/reports/' + latest.id + '/pin', { pinned: true });
    }
    await page2.fill('#reportTitle', 'Should stay draft');
    await page2.fill('#reportDesc', 'All pinned');
    await page2.click('#btnSaveReport');
    await sleep(400);
    const fullNote = await page2.textContent('#reportNote');
    const stillTitle = await page2.inputValue('#reportTitle');
    check('All-pinned storage rejects save and keeps the composer draft', /pinned|full|Export JSON/.test(fullNote) && stillTitle === 'Should stay draft', fullNote);
    const afterFull = await api(page2, 'GET', '/api/reports');
    check('All-pinned storage does not persist the incoming report', afterFull.json.length === 50 && !afterFull.json.some(r => r.title === 'Should stay draft'));

    await api(page2, 'POST', '/api/arm_step');
    await api(page2, 'POST', '/api/laser_on');
    await sleep(800);
    const live = await api(page2, 'GET', '/api/state');
    const maxUs = live.json.frame_build_us && live.json.frame_build_us.max;
    check('Frame build stays inside the 4 ms budget during simulator playback', maxUs <= 4000, String(maxUs));
    await api(page2, 'POST', '/api/blackout');

    await browser.close();
    const failed = results.filter(r => !r.ok);
    console.log(`\n${results.length - failed.length}/${results.length} passed`);
    exitCode = failed.length ? 1 : 0;
  } catch (e) {
    console.error(e);
    exitCode = 1;
  } finally {
    kill();
    process.exit(exitCode);
  }
})();
